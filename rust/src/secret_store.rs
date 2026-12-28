//! Windows DPAPI secret protection (`crypt32.dll`) for API tokens.
//!
//! Tokens stored in `config.json` are encrypted with the current Windows user's
//! DPAPI key and prefixed with `"dpapi:"` so secrets are never persisted in plaintext.

use std::ffi::c_void;
use std::ptr;
use std::sync::OnceLock;

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::config::to_wide_null;

const DPAPI_PREFIX: &str = "dpapi:";
const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;
const APP_ENTROPY: &[u8] = b"TryvogaWidget-DPAPI-v1";

#[repr(C)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

type FnCryptProtectData = unsafe extern "system" fn(
    *const DataBlob,
    *const u16,
    *const DataBlob,
    *mut c_void,
    *mut c_void,
    u32,
    *mut DataBlob,
) -> i32;

type FnCryptUnprotectData = unsafe extern "system" fn(
    *const DataBlob,
    *mut *mut u16,
    *const DataBlob,
    *mut c_void,
    *mut c_void,
    u32,
    *mut DataBlob,
) -> i32;

struct Crypt32Api {
    protect: FnCryptProtectData,
    unprotect: FnCryptUnprotectData,
}

unsafe impl Send for Crypt32Api {}
unsafe impl Sync for Crypt32Api {}

fn crypt32() -> Result<&'static Crypt32Api, String> {
    static API: OnceLock<Result<Crypt32Api, String>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let dll = to_wide_null("crypt32.dll");
        let hmod = LoadLibraryW(PCWSTR(dll.as_ptr()))
            .map_err(|e| format!("Failed to load crypt32.dll: {e}"))?;
        let p_enc = GetProcAddress(hmod, PCSTR(b"CryptProtectData\0".as_ptr()))
            .ok_or_else(|| "Missing CryptProtectData export".to_string())?;
        let p_dec = GetProcAddress(hmod, PCSTR(b"CryptUnprotectData\0".as_ptr()))
            .ok_or_else(|| "Missing CryptUnprotectData export".to_string())?;
        Ok(Crypt32Api {
            protect: std::mem::transmute_copy(&p_enc),
            unprotect: std::mem::transmute_copy(&p_dec),
        })
    })
    .as_ref()
    .map_err(|e| e.clone())
}

pub fn is_protected(raw: &str) -> bool {
    raw.trim().starts_with(DPAPI_PREFIX)
}

pub fn protect_secret(plaintext: &str) -> Result<String, String> {
    let trimmed = plaintext.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if is_protected(trimmed) {
        return Ok(trimmed.to_string());
    }
    let api = crypt32()?;
    let mut in_bytes = trimmed.as_bytes().to_vec();
    let mut entropy_bytes = APP_ENTROPY.to_vec();
    let in_blob = DataBlob {
        cb_data: in_bytes.len() as u32,
        pb_data: in_bytes.as_mut_ptr(),
    };
    let entropy_blob = DataBlob {
        cb_data: entropy_bytes.len() as u32,
        pb_data: entropy_bytes.as_mut_ptr(),
    };
    let mut out_blob = DataBlob {
        cb_data: 0,
        pb_data: ptr::null_mut(),
    };
    let descr = to_wide_null("TryvogaWidget API Token");
    let ok = unsafe {
        (api.protect)(
            &in_blob,
            descr.as_ptr(),
            &entropy_blob,
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pb_data.is_null() {
        return Err("CryptProtectData failed".to_string());
    }
    let encrypted = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize);
        let v = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pb_data as *mut c_void));
        v
    };
    Ok(format!("{DPAPI_PREFIX}{}", b64_encode(&encrypted)))
}

pub fn unprotect_secret(stored: &str) -> Result<String, String> {
    let trimmed = stored.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let Some(b64) = trimmed.strip_prefix(DPAPI_PREFIX) else {
        // Legacy plaintext backward compatibility (caller migrates on load).
        return Ok(trimmed.to_string());
    };
    let mut cipher = b64_decode(b64)?;
    if cipher.is_empty() {
        return Ok(String::new());
    }
    let api = crypt32()?;
    let mut entropy_bytes = APP_ENTROPY.to_vec();
    let in_blob = DataBlob {
        cb_data: cipher.len() as u32,
        pb_data: cipher.as_mut_ptr(),
    };
    let entropy_blob = DataBlob {
        cb_data: entropy_bytes.len() as u32,
        pb_data: entropy_bytes.as_mut_ptr(),
    };
    let mut out_blob = DataBlob {
        cb_data: 0,
        pb_data: ptr::null_mut(),
    };
    let ok = unsafe {
        (api.unprotect)(
            &in_blob,
            ptr::null_mut(),
            &entropy_blob,
            ptr::null_mut(),
            ptr::null_mut(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pb_data.is_null() {
        return Err("CryptUnprotectData failed".to_string());
    }
    let plain = unsafe {
        let slice = std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize);
        let v = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pb_data as *mut c_void));
        v
    };
    String::from_utf8(plain).map_err(|_| "Decrypted secret is not valid UTF-8".to_string())
}

// ============================================================================
// Self-contained RFC 4648 Base64 codec
// ============================================================================

const B64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_CHARS[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64_CHARS[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_CHARS[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_CHARS[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn b64_val(b: u8) -> Result<u32, String> {
    match b {
        b'A'..=b'Z' => Ok((b - b'A') as u32),
        b'a'..=b'z' => Ok((b - b'a' + 26) as u32),
        b'0'..=b'9' => Ok((b - b'0' + 52) as u32),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(format!("Invalid base64 byte: {b}")),
    }
}

fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 != 0 {
        return Err("Invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for chunk in clean.chunks(4) {
        let v0 = b64_val(chunk[0])?;
        let v1 = b64_val(chunk[1])?;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';
        let v2 = if pad2 { 0 } else { b64_val(chunk[2])? };
        let v3 = if pad3 { 0 } else { b64_val(chunk[3])? };
        let n = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
        out.push(((n >> 16) & 0xFF) as u8);
        if !pad2 {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !pad3 {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dpapi_roundtrip_and_prefix() {
        let secret = "test-alerts-token-9f8e7d6c";
        let enc = protect_secret(secret).expect("DPAPI protect");
        assert!(is_protected(&enc));
        assert!(enc.starts_with(DPAPI_PREFIX));
        assert!(!enc.contains(secret), "ciphertext must not expose plaintext");
        // Calling protect twice is idempotent
        assert_eq!(protect_secret(&enc).unwrap(), enc);

        let dec = unprotect_secret(&enc).expect("DPAPI unprotect");
        assert_eq!(dec, secret);
    }

    #[test]
    fn test_dpapi_empty_and_legacy_plaintext() {
        assert_eq!(protect_secret("").unwrap(), "");
        assert_eq!(protect_secret("   ").unwrap(), "");
        assert_eq!(unprotect_secret("").unwrap(), "");
        assert!(!is_protected("legacy_plain_123"));
        assert_eq!(unprotect_secret("  legacy_plain_123  ").unwrap(), "legacy_plain_123");
    }

    #[test]
    fn test_dpapi_invalid_base64_fails_cleanly() {
        assert!(unprotect_secret("dpapi:not-valid!").is_err());
    }
}
