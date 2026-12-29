//! Native zero-dependency auto-updater using GitHub Releases, Windows `bcrypt.dll`
//! SHA-256 verification against `SHA256SUMS.txt`, and silent Inno Setup installation.
//!
//! Security rules:
//! - Strictly HTTPS with an explicit GitHub host allowlist.
//! - Rejects draft and pre-release builds.
//! - Always downloads `SHA256SUMS.txt` and verifies the installer SHA-256 via `bcrypt.dll`
//!   before executing; deletes the temp file on any mismatch or missing checksum.

use std::ffi::c_void;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::ptr;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::config::to_wide_null;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const GITHUB_API_HOST: &str = "api.github.com";
const GITHUB_LATEST_PATH: &str = "/repos/laindell/tryvoga_widget/releases/latest";
const MAX_TEXT_BYTES: usize = 1024 * 1024;
const MAX_INSTALLER_BYTES: usize = 64 * 1024 * 1024;

const ALLOWED_GITHUB_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

// ============================================================================
// Version & Release models
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl SemVer {
    /// Parses `X.Y.Z` or `vX.Y.Z`. Rejects pre-release/build suffixes (`-`, `+`).
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
        if s.is_empty() || s.contains('-') || s.contains('+') {
            return None;
        }
        let mut parts = s.split('.');
        let major: u32 = parts.next()?.parse().ok()?;
        let minor: u32 = parts.next()?.parse().ok()?;
        let patch: u32 = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self { major, minor, patch })
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub installer_name: String,
    pub installer_url: String,
    pub checksums_url: String,
    pub html_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    DeferredForAlert(ReleaseInfo),
    Downloading {
        version: String,
    },
    Installing {
        version: String,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub enum UpdaterEvent {
    CheckResult {
        result: Result<Option<ReleaseInfo>, String>,
        manual: bool,
    },
    InstallResult {
        version: String,
        result: Result<(), String>,
    },
}

// ============================================================================
// Pure URL / JSON / SHA256SUMS helpers
// ============================================================================

pub fn is_allowed_github_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    ALLOWED_GITHUB_HOSTS.iter().any(|&allowed| allowed == h)
}

pub fn parse_https_url(url: &str) -> Result<(String, String), String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .ok_or_else(|| "URL must use HTTPS".to_string())?;
    if rest.contains('@') {
        return Err("URL must not contain userinfo".to_string());
    }
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let host_clean = host.trim().to_ascii_lowercase();
    if host_clean.is_empty() || host_clean.contains(':') {
        return Err(format!("Invalid host in URL: '{host}'"));
    }
    if !is_allowed_github_host(&host_clean) {
        return Err(format!("Host not allowed for auto-update: '{host_clean}'"));
    }
    Ok((host_clean, path.to_string()))
}

pub fn parse_latest_release_json(
    raw_json: &str,
    current_version: &str,
) -> Result<Option<ReleaseInfo>, String> {
    let root: Value =
        serde_json::from_str(raw_json).map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;

    if root.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Ok(None);
    }
    if root.get("prerelease").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Ok(None);
    }

    let tag_name = root
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Missing tag_name in GitHub release JSON".to_string())?;

    let Some(cand_ver) = SemVer::parse(&tag_name) else {
        return Ok(None);
    };
    if !is_newer_version(current_version, &tag_name) {
        return Ok(None);
    }

    let assets = root
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "Missing assets array in GitHub release".to_string())?;

    let preferred_name = format!("TryvogaWidget-Setup-{tag_name}.exe");
    let mut installer_opt: Option<(String, String)> = None;
    let mut checksums_url_opt: Option<String> = None;

    for asset in assets {
        let Some(name) = asset.get("name").and_then(|v| v.as_str()).map(|s| s.trim()) else {
            continue;
        };
        let Some(dl_url) = asset
            .get("browser_download_url")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
        else {
            continue;
        };

        if name.eq_ignore_ascii_case("SHA256SUMS.txt") {
            parse_https_url(dl_url)?;
            checksums_url_opt = Some(dl_url.to_string());
        } else if name.eq_ignore_ascii_case(&preferred_name) {
            parse_https_url(dl_url)?;
            installer_opt = Some((name.to_string(), dl_url.to_string()));
        } else if installer_opt.is_none()
            && name.starts_with("TryvogaWidget-Setup-")
            && name.ends_with(".exe")
            && !name.contains('/')
            && !name.contains('\\')
        {
            parse_https_url(dl_url)?;
            installer_opt = Some((name.to_string(), dl_url.to_string()));
        }
    }

    let (installer_name, installer_url) = installer_opt
        .ok_or_else(|| format!("Installer asset not found in release {tag_name}"))?;
    let checksums_url = checksums_url_opt
        .ok_or_else(|| format!("SHA256SUMS.txt not found in release {tag_name}"))?;

    let html_url = root
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            format!("https://github.com/laindell/tryvoga_widget/releases/tag/{tag_name}")
        });

    Ok(Some(ReleaseInfo {
        version: format!("{}.{}.{}", cand_ver.major, cand_ver.minor, cand_ver.patch),
        tag_name,
        installer_name,
        installer_url,
        checksums_url,
        html_url,
    }))
}

pub fn parse_sha256sums(content: &str, filename: &str) -> Option<String> {
    let target = filename.trim();
    if target.is_empty() {
        return None;
    }
    let clean = content.trim_start_matches('\u{feff}');
    for line in clean.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut iter = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let hash = iter.next()?.trim();
        let rest = iter.next()?.trim();
        let entry_name = rest.strip_prefix('*').unwrap_or(rest).trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        if entry_name.eq_ignore_ascii_case(target) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

// ============================================================================
// Native Windows CNG (`bcrypt.dll`) SHA-256
// ============================================================================

type FnBCryptOpenAlgorithmProvider =
    unsafe extern "system" fn(*mut *mut c_void, *const u16, *const u16, u32) -> i32;
type FnBCryptCloseAlgorithmProvider = unsafe extern "system" fn(*mut c_void, u32) -> i32;
type FnBCryptGetProperty =
    unsafe extern "system" fn(*mut c_void, *const u16, *mut u8, u32, *mut u32, u32) -> i32;
type FnBCryptCreateHash =
    unsafe extern "system" fn(*mut c_void, *mut *mut c_void, *mut u8, u32, *const u8, u32, u32) -> i32;
type FnBCryptHashData = unsafe extern "system" fn(*mut c_void, *const u8, u32, u32) -> i32;
type FnBCryptFinishHash = unsafe extern "system" fn(*mut c_void, *mut u8, u32, u32) -> i32;
type FnBCryptDestroyHash = unsafe extern "system" fn(*mut c_void) -> i32;

struct BCryptApi {
    open_alg: FnBCryptOpenAlgorithmProvider,
    close_alg: FnBCryptCloseAlgorithmProvider,
    get_prop: FnBCryptGetProperty,
    create_hash: FnBCryptCreateHash,
    hash_data: FnBCryptHashData,
    finish_hash: FnBCryptFinishHash,
    destroy_hash: FnBCryptDestroyHash,
}

unsafe impl Send for BCryptApi {}
unsafe impl Sync for BCryptApi {}

fn bcrypt() -> Result<&'static BCryptApi, String> {
    static API: OnceLock<Result<BCryptApi, String>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let dll = to_wide_null("bcrypt.dll");
        let hmod = LoadLibraryW(PCWSTR(dll.as_ptr()))
            .map_err(|e| format!("Failed to load bcrypt.dll: {e}"))?;
        let p_open = GetProcAddress(hmod, PCSTR(b"BCryptOpenAlgorithmProvider\0".as_ptr()))
            .ok_or_else(|| "Missing BCryptOpenAlgorithmProvider".to_string())?;
        let p_close = GetProcAddress(hmod, PCSTR(b"BCryptCloseAlgorithmProvider\0".as_ptr()))
            .ok_or_else(|| "Missing BCryptCloseAlgorithmProvider".to_string())?;
        let p_prop = GetProcAddress(hmod, PCSTR(b"BCryptGetProperty\0".as_ptr()))
            .ok_or_else(|| "Missing BCryptGetProperty".to_string())?;
        let p_create = GetProcAddress(hmod, PCSTR(b"BCryptCreateHash\0".as_ptr()))
            .ok_or_else(|| "Missing BCryptCreateHash".to_string())?;
        let p_data = GetProcAddress(hmod, PCSTR(b"BCryptHashData\0".as_ptr()))
            .ok_or_else(|| "Missing BCryptHashData".to_string())?;
        let p_finish = GetProcAddress(hmod, PCSTR(b"BCryptFinishHash\0".as_ptr()))
            .ok_or_else(|| "Missing BCryptFinishHash".to_string())?;
        let p_destroy = GetProcAddress(hmod, PCSTR(b"BCryptDestroyHash\0".as_ptr()))
            .ok_or_else(|| "Missing BCryptDestroyHash".to_string())?;
        Ok(BCryptApi {
            open_alg: std::mem::transmute_copy(&p_open),
            close_alg: std::mem::transmute_copy(&p_close),
            get_prop: std::mem::transmute_copy(&p_prop),
            create_hash: std::mem::transmute_copy(&p_create),
            hash_data: std::mem::transmute_copy(&p_data),
            finish_hash: std::mem::transmute_copy(&p_finish),
            destroy_hash: std::mem::transmute_copy(&p_destroy),
        })
    })
    .as_ref()
    .map_err(|e| e.clone())
}

struct BCryptSha256 {
    api: &'static BCryptApi,
    alg: *mut c_void,
    hash: *mut c_void,
    _hash_obj: Vec<u8>,
}

impl BCryptSha256 {
    fn new() -> Result<Self, String> {
        let api = bcrypt()?;
        let alg_id = to_wide_null("SHA256");
        let prop_obj_len = to_wide_null("ObjectLength");
        unsafe {
            let mut alg: *mut c_void = ptr::null_mut();
            let st = (api.open_alg)(&mut alg, alg_id.as_ptr(), ptr::null(), 0);
            if st < 0 || alg.is_null() {
                return Err(format!("BCryptOpenAlgorithmProvider failed (0x{:08X})", st as u32));
            }
            let mut obj_len: u32 = 0;
            let mut cb_result: u32 = 0;
            let st = (api.get_prop)(
                alg,
                prop_obj_len.as_ptr(),
                &mut obj_len as *mut u32 as *mut u8,
                std::mem::size_of::<u32>() as u32,
                &mut cb_result,
                0,
            );
            if st < 0 || obj_len == 0 {
                let _ = (api.close_alg)(alg, 0);
                return Err(format!("BCryptGetProperty(ObjectLength) failed (0x{:08X})", st as u32));
            }
            let mut hash_obj = vec![0u8; obj_len as usize];
            let mut hash: *mut c_void = ptr::null_mut();
            let st = (api.create_hash)(
                alg,
                &mut hash,
                hash_obj.as_mut_ptr(),
                obj_len,
                ptr::null(),
                0,
                0,
            );
            if st < 0 || hash.is_null() {
                let _ = (api.close_alg)(alg, 0);
                return Err(format!("BCryptCreateHash failed (0x{:08X})", st as u32));
            }
            Ok(Self {
                api,
                alg,
                hash,
                _hash_obj: hash_obj,
            })
        }
    }

    fn update(&mut self, chunk: &[u8]) -> Result<(), String> {
        if chunk.is_empty() {
            return Ok(());
        }
        let st = unsafe { (self.api.hash_data)(self.hash, chunk.as_ptr(), chunk.len() as u32, 0) };
        if st < 0 {
            return Err(format!("BCryptHashData failed (0x{:08X})", st as u32));
        }
        Ok(())
    }

    fn finalize_hex(self) -> Result<String, String> {
        let mut digest = [0u8; 32];
        let st = unsafe { (self.api.finish_hash)(self.hash, digest.as_mut_ptr(), 32, 0) };
        if st < 0 {
            return Err(format!("BCryptFinishHash failed (0x{:08X})", st as u32));
        }
        let mut hex = String::with_capacity(64);
        for b in digest {
            hex.push_str(&format!("{b:02x}"));
        }
        Ok(hex)
    }
}

impl Drop for BCryptSha256 {
    fn drop(&mut self) {
        unsafe {
            if !self.hash.is_null() {
                let _ = (self.api.destroy_hash)(self.hash);
                self.hash = ptr::null_mut();
            }
            if !self.alg.is_null() {
                let _ = (self.api.close_alg)(self.alg, 0);
                self.alg = ptr::null_mut();
            }
        }
    }
}

#[allow(dead_code)]
pub fn sha256_bytes(data: &[u8]) -> Result<String, String> {
    let mut h = BCryptSha256::new()?;
    h.update(data)?;
    h.finalize_hex()
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
    let mut hasher = BCryptSha256::new()?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n])?;
    }
    hasher.finalize_hex()
}

// ============================================================================
// WinHTTP HTTPS helpers (strictly allowlisted GitHub hosts)
// ============================================================================

fn winhttp_get_text(url: &str, accept: &str, timeout_ms: i32) -> Result<String, String> {
    let (host, path) = parse_https_url(url)?;
    let ua = to_wide_null(&format!("TryvogaWidget/{CURRENT_VERSION}"));
    let host_w = to_wide_null(&host);
    let path_w = to_wide_null(&path);
    let verb_w = to_wide_null("GET");
    let hdr_w = to_wide_null(&format!("Accept: {accept}\r\n"));

    unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }
        let _ = WinHttpSetTimeouts(session, 5_000, 5_000, timeout_ms, timeout_ms);
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".to_string());
        }
        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".to_string());
        }

        if WinHttpSendRequest(req, Some(&hdr_w[..hdr_w.len() - 1]), None, 0, 0, 0).is_err()
            || WinHttpReceiveResponse(req, ptr::null_mut()).is_err()
        {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("HTTP request failed".to_string());
        }

        let mut status_code = 0u32;
        let mut status_sz = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut _),
            &mut status_sz,
            ptr::null_mut(),
        );
        if status_code != 200 {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err(format!("HTTP {status_code}"));
        }

        let mut out = Vec::with_capacity(4096);
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req, &mut avail).is_err() || avail == 0 {
                break;
            }
            if out.len().saturating_add(avail as usize) > MAX_TEXT_BYTES {
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err("Response exceeds size limit".to_string());
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read = 0u32;
            if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err()
                || read == 0
            {
                break;
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);

        String::from_utf8(out).map_err(|_| "Response is not valid UTF-8".to_string())
    }
}

fn winhttp_download_to_file(url: &str, dest_path: &Path, max_bytes: usize) -> Result<usize, String> {
    let (host, path) = parse_https_url(url)?;
    let ua = to_wide_null(&format!("TryvogaWidget/{CURRENT_VERSION}"));
    let host_w = to_wide_null(&host);
    let path_w = to_wide_null(&path);
    let verb_w = to_wide_null("GET");
    let hdr_w = to_wide_null("Accept: application/octet-stream\r\n");

    let mut file = File::create(dest_path)
        .map_err(|e| format!("Failed to create temp file: {e}"))?;

    let result = unsafe {
        let session = WinHttpOpen(
            PCWSTR(ua.as_ptr()),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen failed".to_string());
        }
        let _ = WinHttpSetTimeouts(session, 10_000, 10_000, 30_000, 60_000);
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".to_string());
        }
        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if req.is_null() {
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".to_string());
        }

        if WinHttpSendRequest(req, Some(&hdr_w[..hdr_w.len() - 1]), None, 0, 0, 0).is_err()
            || WinHttpReceiveResponse(req, ptr::null_mut()).is_err()
        {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("Download request failed".to_string());
        }

        let mut status_code = 0u32;
        let mut status_sz = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status_code as *mut u32 as *mut _),
            &mut status_sz,
            ptr::null_mut(),
        );
        if status_code != 200 {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err(format!("Download HTTP {status_code}"));
        }

        let mut total = 0usize;
        let mut err: Option<String> = None;
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(req, &mut avail).is_err() {
                err = Some("Failed reading download stream".to_string());
                break;
            }
            if avail == 0 {
                break;
            }
            if total.saturating_add(avail as usize) > max_bytes {
                err = Some("Installer exceeds maximum allowed size".to_string());
                break;
            }
            let mut chunk = vec![0u8; avail as usize];
            let mut read = 0u32;
            if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err() {
                err = Some("Failed reading download chunk".to_string());
                break;
            }
            if read == 0 {
                break;
            }
            if let Err(e) = file.write_all(&chunk[..read as usize]) {
                err = Some(format!("Failed writing temp file: {e}"));
                break;
            }
            total = total.saturating_add(read as usize);
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);

        match err {
            Some(e) => Err(e),
            None if total == 0 => Err("Downloaded installer is empty".to_string()),
            None => Ok(total),
        }
    };

    if result.is_err() {
        drop(file);
        let _ = fs::remove_file(dest_path);
    }
    result
}

// ============================================================================
// Public update operations
// ============================================================================

pub fn check_for_update() -> Result<Option<ReleaseInfo>, String> {
    let url = format!("https://{GITHUB_API_HOST}{GITHUB_LATEST_PATH}");
    let body = winhttp_get_text(&url, "application/vnd.github+json", 10_000)?;
    parse_latest_release_json(&body, CURRENT_VERSION)
}

pub fn download_verify_and_launch(info: &ReleaseInfo) -> Result<(), String> {
    let sums = winhttp_get_text(&info.checksums_url, "text/plain", 10_000)?;
    let expected = parse_sha256sums(&sums, &info.installer_name)
        .ok_or_else(|| format!("Checksum not found for {}", info.installer_name))?;

    let temp_dir = std::env::temp_dir();
    let part_path = temp_dir.join(format!("{}.part", info.installer_name));
    let final_path = temp_dir.join(&info.installer_name);
    let _ = fs::remove_file(&part_path);

    winhttp_download_to_file(&info.installer_url, &part_path, MAX_INSTALLER_BYTES)?;

    let actual = match sha256_file(&part_path) {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            return Err(e);
        }
    };
    if !actual.eq_ignore_ascii_case(&expected) {
        let _ = fs::remove_file(&part_path);
        return Err("SHA-256 mismatch".to_string());
    }

    let _ = fs::remove_file(&final_path);
    if let Err(e) = fs::rename(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        return Err(format!("Failed to finalize temp installer: {e}"));
    }

    let op = to_wide_null("open");
    let exe_w = to_wide_null(&final_path.to_string_lossy());
    let params_w = to_wide_null("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS");
    let ret = unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(op.as_ptr()),
            PCWSTR(exe_w.as_ptr()),
            PCWSTR(params_w.as_ptr()),
            PCWSTR::null(),
            SW_HIDE,
        )
    };
    if (ret.0 as isize) <= 32 {
        return Err(format!("Failed to launch installer (code {})", ret.0 as isize));
    }
    Ok(())
}

pub fn cleanup_old_temp_installers() {
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    let now = SystemTime::now();
    let max_age = Duration::from_secs(5 * 60);
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("TryvogaWidget-Setup-") {
            continue;
        }
        if !name.ends_with(".exe") && !name.ends_with(".part") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let old = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .map(|age| age > max_age)
                .unwrap_or(false);
            if old {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

// ============================================================================
// Offline unit tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_parsing_and_comparison() {
        assert_eq!(
            SemVer::parse("1.4.10"),
            Some(SemVer {
                major: 1,
                minor: 4,
                patch: 10
            })
        );
        assert_eq!(
            SemVer::parse("v1.5.0"),
            Some(SemVer {
                major: 1,
                minor: 5,
                patch: 0
            })
        );
        assert!(is_newer_version("1.4.9", "1.4.10"));
        assert!(is_newer_version("1.4.10", "v1.5.0"));
        assert!(!is_newer_version("1.4.10", "1.4.10"));
        assert!(!is_newer_version("1.4.10", "1.4.9"));
        assert_eq!(SemVer::parse("1.5.0-beta.1"), None);
        assert_eq!(SemVer::parse("1.5"), None);
        assert_eq!(SemVer::parse("invalid"), None);
        assert!(!is_newer_version("1.4.10", "1.5.0-rc1"));
    }

    #[test]
    fn test_parse_latest_release_json_and_host_validation() {
        let valid_json = r#"{
            "tag_name": "v1.4.11",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/laindell/tryvoga_widget/releases/tag/v1.4.11",
            "assets": [
                {
                    "name": "TryvogaWidget-Setup-v1.4.11.exe",
                    "browser_download_url": "https://github.com/laindell/tryvoga_widget/releases/download/v1.4.11/TryvogaWidget-Setup-v1.4.11.exe"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/laindell/tryvoga_widget/releases/download/v1.4.11/SHA256SUMS.txt"
                }
            ]
        }"#;
        let info = parse_latest_release_json(valid_json, "1.4.10")
            .expect("parse newer release")
            .expect("should find update");
        assert_eq!(info.version, "1.4.11");
        assert_eq!(info.tag_name, "v1.4.11");
        assert_eq!(info.installer_name, "TryvogaWidget-Setup-v1.4.11.exe");

        // Up-to-date returns None
        assert!(parse_latest_release_json(valid_json, "1.4.11").unwrap().is_none());

        // Draft and prerelease are ignored
        let draft = valid_json.replace(r#""draft": false"#, r#""draft": true"#);
        assert!(parse_latest_release_json(&draft, "1.4.10").unwrap().is_none());
        let pre = valid_json.replace(r#""prerelease": false"#, r#""prerelease": true"#);
        assert!(parse_latest_release_json(&pre, "1.4.10").unwrap().is_none());

        // Untrusted host rejected
        let evil = valid_json.replace("github.com/laindell", "evil.example.com/laindell");
        assert!(parse_latest_release_json(&evil, "1.4.10").is_err());

        // HTTP rejected
        assert!(parse_https_url("http://github.com/a/b").is_err());
        assert!(parse_https_url("https://github.com@evil.com/a").is_err());
        assert!(parse_https_url("https://release-assets.githubusercontent.com/abc").is_ok());

        // Missing SHA256SUMS.txt rejected
        let no_sums = r#"{
            "tag_name": "v1.4.11",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "TryvogaWidget-Setup-v1.4.11.exe",
                    "browser_download_url": "https://github.com/laindell/tryvoga_widget/releases/download/v1.4.11/TryvogaWidget-Setup-v1.4.11.exe"
                }
            ]
        }"#;
        assert!(parse_latest_release_json(no_sums, "1.4.10").is_err());
    }

    #[test]
    fn test_parse_sha256sums_bom_and_formats() {
        let sums = "\u{feff}# comment\n\
            AABBCCDDEEFF00112233445566778899AABBCCDDEEFF00112233445566778899  TryvogaWidget-Setup-v1.4.11.exe\n\
            1122334455667788990011223344556677889900112233445566778899001122 *Other.exe\n\
            not_a_hash  Bad.exe\n";
        assert_eq!(
            parse_sha256sums(sums, "tryvogawidget-setup-v1.4.11.exe"),
            Some("aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899".to_string())
        );
        assert_eq!(
            parse_sha256sums(sums, "Other.exe"),
            Some("1122334455667788990011223344556677889900112233445566778899001122".to_string())
        );
        assert_eq!(parse_sha256sums(sums, "Bad.exe"), None);
        assert_eq!(parse_sha256sums(sums, "Missing.exe"), None);
    }

    #[test]
    fn test_bcrypt_sha256_known_vectors_and_file() {
        assert_eq!(
            sha256_bytes(b"").expect("sha256 empty"),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_bytes(b"abc").expect("sha256 abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let tmp = std::env::temp_dir().join("tryvoga_sha256_unit_test.tmp");
        fs::write(&tmp, b"abc").expect("write temp file");
        let fh = sha256_file(&tmp).expect("sha256_file");
        let _ = fs::remove_file(&tmp);
        assert_eq!(
            fh,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
