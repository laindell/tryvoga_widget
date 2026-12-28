//! Standalone NEPTUN administrative air-raid alert provider (`https://neptun.in.ua/api/v1/alerts`).
//!
//! STRICT CONSTRAINT: This module connects ONLY to `/api/v1/alerts` and consumes
//! exclusively official administrative alert statuses for oblasts and districts
//! (raions). It strictly rejects `/threats`, `/messages`, `/predictions`, WebSocket
//! streams, and ignores any coordinate/heading/speed/route fields.
//!
//! Mandatory attribution: "Дані: NEPTUN (neptun.in.ua)" / "Alert data by NEPTUN (neptun.in.ua)".

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use windows::core::PCWSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::alerts_in_ua_provider::OBLAST_UIDS;
use crate::api::{parse_changed_timestamp, SimpleDateTime};
use crate::config::{log_warn, to_wide_null};
use crate::map_renderer::{AdminLevel, MultiLevelMapData};
use crate::provider::{
    parse_retry_after_header, validate_optional_timestamp, validate_provider_response,
    AlertProvider, FetchOptions, ProviderError, ProviderGranularity, ProviderResponse,
    ProviderSourceInfo, ResponseTiming, TerritoryAlertRecord, TerritoryAlertState,
};
use crate::regions::normalize_region_name;

const USER_AGENT: &str = "TryvogaWidget/2.0-rs (+https://neptun.in.ua/api/v1/alerts)";
pub const NEPTUN_HOST: &str = "neptun.in.ua";
pub const NEPTUN_ALERTS_PATH: &str = "/api/v1/alerts";
pub const NEPTUN_ATTRIBUTION_UK: &str = "Дані: NEPTUN (neptun.in.ua)";
pub const NEPTUN_ATTRIBUTION_EN: &str = "Alert data by NEPTUN (neptun.in.ua)";
const WINHTTP_ERROR_TIMEOUT: u32 = 12002;
const WINHTTP_QUERY_RETRY_AFTER: u32 = 46;

/// Official post-2020 raion renaming aliases observed in NEPTUN administrative payloads.
const RAION_RENAME_ALIASES: &[(&str, &str)] = &[
    ("красноградський", "берестинський"),
    ("новоград-волинський", "звягельський"),
    ("новомосковський", "самарівський"),
    ("володимир-волинський", "володимирський"),
    ("червоноградський", "шептицький"),
    ("красногвардійський", "курманський"),
    ("красноперекопський", "перекопський"),
];

/// Strictly allow ONLY the official administrative alerts endpoint.
/// Blocks `/threats`, `/messages`, `/predictions`, WebSocket streams, etc.
pub fn ensure_allowed_neptun_path(path: &str) -> Result<(), ProviderError> {
    let trimmed = path.trim();
    if trimmed == NEPTUN_ALERTS_PATH {
        Ok(())
    } else {
        Err(ProviderError::InvalidFormat {
            reason: format!(
                "disallowed NEPTUN endpoint '{trimmed}': only administrative '{NEPTUN_ALERTS_PATH}' is permitted"
            ),
        })
    }
}

/// Validates official 19-character KATOTTG administrative code (`^UA\d{17}$`).
pub fn is_valid_katottg_id(id: &str) -> bool {
    let b = id.as_bytes();
    b.len() == 19 && b[0] == b'U' && b[1] == b'A' && b[2..].iter().all(|c| c.is_ascii_digit())
}

/// Normalize Ukrainian administrative territory name for deterministic matching.
pub fn normalize_territory_name(raw: &str) -> String {
    let mut s = raw
        .trim()
        .to_lowercase()
        .replace('’', "'")
        .replace('ʼ', "'")
        .replace('`', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(rest) = s.strip_prefix("м. ") {
        s = rest.trim().to_string();
    } else if let Some(rest) = s.strip_prefix("місто ") {
        s = rest.trim().to_string();
    }
    for suffix in [" район", " р-н", " область", " обл."] {
        if let Some(rest) = s.strip_suffix(suffix) {
            s = rest.trim().to_string();
            break;
        }
    }
    s
}

fn resolve_raion_alias(norm_name: &str) -> &str {
    for &(old_name, new_name) in RAION_RENAME_ALIASES {
        if norm_name == old_name {
            return new_name;
        }
    }
    norm_name
}

// ============================================================================
// Administrative ID validation & territory index (oblasts + districts)
// ============================================================================

#[derive(Debug, Clone)]
pub struct NeptunDistrictEntry {
    pub katottg: String,
    pub oblast_id: String,
}

#[derive(Debug, Clone)]
pub struct NeptunOblastEntry {
    pub katottg: String,
    pub widget_id: String,
}

#[derive(Debug, Clone)]
pub struct NeptunAdminIndex {
    oblasts: Vec<NeptunOblastEntry>,
    districts: Vec<NeptunDistrictEntry>,
    oblast_by_widget: HashMap<String, String>,
    district_by_oblast_and_name: HashMap<(String, String), String>,
    unique_district_by_name: HashMap<String, String>,
}

impl Default for NeptunAdminIndex {
    fn default() -> Self {
        Self::from_static_oblasts()
    }
}

impl NeptunAdminIndex {
    pub fn from_static_oblasts() -> Self {
        let mut oblasts = Vec::with_capacity(OBLAST_UIDS.len());
        let mut oblast_by_widget = HashMap::with_capacity(OBLAST_UIDS.len());
        for &(_, wid, kat) in OBLAST_UIDS {
            if !is_valid_katottg_id(kat) {
                continue;
            }
            oblasts.push(NeptunOblastEntry {
                katottg: kat.to_string(),
                widget_id: wid.to_string(),
            });
            oblast_by_widget.insert(wid.to_string(), kat.to_string());
        }
        Self {
            oblasts,
            districts: Vec::new(),
            oblast_by_widget,
            district_by_oblast_and_name: HashMap::new(),
            unique_district_by_name: HashMap::new(),
        }
    }

    pub fn load_from_region_mapping(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        let root: Value =
            serde_json::from_str(&raw).map_err(|e| format!("Invalid region_mapping.json: {e}"))?;

        let mut oblasts = Vec::new();
        let mut oblast_by_widget = HashMap::new();
        if let Some(omap) = root.get("oblasts").and_then(|v| v.as_object()) {
            for (kat, val) in omap {
                if !is_valid_katottg_id(kat) {
                    continue;
                }
                let Some(wid) = val.get("widget_id").and_then(|v| v.as_str()) else {
                    continue;
                };
                oblasts.push(NeptunOblastEntry {
                    katottg: kat.clone(),
                    widget_id: wid.to_string(),
                });
                oblast_by_widget.insert(wid.to_string(), kat.clone());
            }
        }
        if oblasts.is_empty() {
            return Ok(Self::from_static_oblasts());
        }

        let mut districts = Vec::new();
        let mut by_obl_name = HashMap::new();
        let mut name_counts: HashMap<String, Vec<String>> = HashMap::new();
        if let Some(dmap) = root.get("districts").and_then(|v| v.as_object()) {
            for (kat, val) in dmap {
                if !is_valid_katottg_id(kat) {
                    continue;
                }
                let Some(oid) = val.get("oblast_id").and_then(|v| v.as_str()) else {
                    continue;
                };
                if !is_valid_katottg_id(oid) {
                    continue;
                }
                let raw_name = val
                    .get("name_uk")
                    .or_else(|| val.get("full_name_uk"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let norm = normalize_territory_name(raw_name);
                if norm.is_empty() {
                    continue;
                }
                districts.push(NeptunDistrictEntry {
                    katottg: kat.clone(),
                    oblast_id: oid.to_string(),
                });
                by_obl_name.insert((oid.to_string(), norm.clone()), kat.clone());
                name_counts.entry(norm).or_default().push(kat.clone());
            }
        }
        let mut unique_district_by_name = HashMap::new();
        for (name, ids) in name_counts {
            if ids.len() == 1 {
                unique_district_by_name.insert(name, ids[0].clone());
            }
        }

        Ok(Self {
            oblasts,
            districts,
            oblast_by_widget,
            district_by_oblast_and_name: by_obl_name,
            unique_district_by_name,
        })
    }

    pub fn load_default() -> Self {
        if let Some(dir) = MultiLevelMapData::discover_geodata_dir() {
            let p = dir.join("region_mapping.json");
            if p.is_file() {
                if let Ok(idx) = Self::load_from_region_mapping(&p) {
                    return idx;
                }
            }
        }
        Self::from_static_oblasts()
    }

    pub fn resolve_oblast(&self, key: &str, name: &str, oblast_field: &str) -> Option<(String, String)> {
        // Check `key` and `name` FIRST so Sevastopol / Kyiv City are never shadowed by parent oblast field
        for cand in [key, name, oblast_field] {
            if cand.trim().is_empty() {
                continue;
            }
            if let Some(wid) = normalize_region_name(cand) {
                if let Some(kat) = self.oblast_by_widget.get(wid) {
                    if is_valid_katottg_id(kat) {
                        return Some((wid.to_string(), kat.clone()));
                    }
                }
            }
        }
        None
    }

    pub fn resolve_district(&self, key: &str, name: &str, oblast_field: &str) -> Option<(String, String)> {
        let oblast_kat = if !oblast_field.trim().is_empty() {
            normalize_region_name(oblast_field)
                .and_then(|wid| self.oblast_by_widget.get(wid))
                .cloned()
        } else {
            None
        };

        for cand in [name, key] {
            let norm = normalize_territory_name(cand);
            if norm.is_empty() {
                continue;
            }
            let aliased = resolve_raion_alias(&norm);
            for lookup in [norm.as_str(), aliased] {
                if let Some(ref oid) = oblast_kat {
                    if let Some(dkat) = self.district_by_oblast_and_name.get(&(oid.clone(), lookup.to_string())) {
                        if is_valid_katottg_id(dkat) {
                            return Some((dkat.clone(), oid.clone()));
                        }
                    }
                }
                if let Some(dkat) = self.unique_district_by_name.get(lookup) {
                    if is_valid_katottg_id(dkat) {
                        let parent = oblast_kat.clone().unwrap_or_else(|| {
                            self.districts
                                .iter()
                                .find(|d| d.katottg == *dkat)
                                .map(|d| d.oblast_id.clone())
                                .unwrap_or_default()
                        });
                        if is_valid_katottg_id(&parent) {
                            return Some((dkat.clone(), parent));
                        }
                    }
                }
            }
        }
        None
    }
}

// ============================================================================
// Clock & HTTP transport abstractions (live + deterministic offline mocks)
// ============================================================================

pub trait NeptunClock: Send + Sync {
    fn now_utc_unix_sec(&self) -> u64;
}

#[derive(Debug, Default)]
pub struct SystemUtcClock;

impl NeptunClock for SystemUtcClock {
    fn now_utc_unix_sec(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

pub trait NeptunHttpTransport: Send + Sync {
    fn get(&self, path: &str, options: FetchOptions) -> Result<(String, u64), ProviderError>;
}

fn map_winhttp_err(err_code: u32, timeout_ms: u32, stage: &str) -> ProviderError {
    if err_code == WINHTTP_ERROR_TIMEOUT {
        ProviderError::Timeout {
            timeout_ms,
            stage: stage.to_string(),
        }
    } else {
        ProviderError::Network {
            message: format!("{stage} failed (WinHTTP {err_code})"),
        }
    }
}

fn query_header_string(req: *mut std::ffi::c_void, query: u32) -> Option<String> {
    unsafe {
        let mut size = 0u32;
        let _ = WinHttpQueryHeaders(req, query, PCWSTR::null(), None, &mut size, std::ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u16; (size as usize / 2) + 1];
        if WinHttpQueryHeaders(
            req,
            query,
            PCWSTR::null(),
            Some(buf.as_mut_ptr() as *mut _),
            &mut size,
            std::ptr::null_mut(),
        )
        .is_err()
        {
            return None;
        }
        let len = (size as usize / 2).min(buf.len());
        let end = buf[..len].iter().position(|&c| c == 0).unwrap_or(len);
        let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    }
}

#[derive(Debug, Default)]
pub struct WinHttpNeptunTransport;

impl NeptunHttpTransport for WinHttpNeptunTransport {
    fn get(&self, path: &str, options: FetchOptions) -> Result<(String, u64), ProviderError> {
        ensure_allowed_neptun_path(path)?;
        let start = Instant::now();
        let ua = to_wide_null(USER_AGENT);
        let host_w = to_wide_null(NEPTUN_HOST);
        let path_w = to_wide_null(path);
        let verb_w = to_wide_null("GET");
        let accept_hdr = to_wide_null("Accept: application/json\r\n");

        let connect_ms = options.connect_timeout_ms.max(500) as i32;
        let req_ms = options.request_timeout_ms.max(500) as i32;

        unsafe {
            let session = WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            if session.is_null() {
                return Err(ProviderError::Network {
                    message: "WinHttpOpen failed".to_string(),
                });
            }
            let _ = WinHttpSetTimeouts(session, connect_ms, connect_ms, req_ms, req_ms);
            let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), 443, 0);
            if conn.is_null() {
                let code = GetLastError().0;
                let _ = WinHttpCloseHandle(session);
                return Err(map_winhttp_err(code, options.connect_timeout_ms, "connect"));
            }
            let req = WinHttpOpenRequest(
                conn,
                PCWSTR(verb_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if req.is_null() {
                let code = GetLastError().0;
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err(map_winhttp_err(code, options.connect_timeout_ms, "open_request"));
            }
            if WinHttpSendRequest(req, Some(&accept_hdr[..accept_hdr.len() - 1]), None, 0, 0, 0).is_err() {
                let code = GetLastError().0;
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err(map_winhttp_err(code, options.request_timeout_ms, "send"));
            }
            if WinHttpReceiveResponse(req, std::ptr::null_mut()).is_err() {
                let code = GetLastError().0;
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err(map_winhttp_err(code, options.request_timeout_ms, "receive"));
            }

            let mut status_code = 0u32;
            let mut status_sz = std::mem::size_of::<u32>() as u32;
            let _ = WinHttpQueryHeaders(
                req,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status_code as *mut u32 as *mut _),
                &mut status_sz,
                std::ptr::null_mut(),
            );
            if status_code == 429 {
                let retry_after_sec = query_header_string(req, WINHTTP_QUERY_RETRY_AFTER)
                    .and_then(|s| parse_retry_after_header(&s));
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err(ProviderError::RateLimited {
                    retry_after_sec,
                    message: "HTTP 429 Too Many Requests from NEPTUN".to_string(),
                });
            }
            if status_code != 200 {
                let _ = WinHttpCloseHandle(req);
                let _ = WinHttpCloseHandle(conn);
                let _ = WinHttpCloseHandle(session);
                return Err(ProviderError::HttpStatus {
                    status_code: status_code as u16,
                    message: format!("Unexpected HTTP status {status_code}"),
                });
            }

            let mut out = Vec::with_capacity(8192);
            loop {
                let mut avail = 0u32;
                if WinHttpQueryDataAvailable(req, &mut avail).is_err() {
                    let code = GetLastError().0;
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Err(map_winhttp_err(code, options.request_timeout_ms, "read_avail"));
                }
                if avail == 0 {
                    break;
                }
                if out.len().saturating_add(avail as usize) > options.max_payload_bytes {
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Err(ProviderError::InvalidFormat {
                        reason: format!("response exceeds max_payload_bytes {}", options.max_payload_bytes),
                    });
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read = 0u32;
                if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err() {
                    let code = GetLastError().0;
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Err(map_winhttp_err(code, options.request_timeout_ms, "read"));
                }
                if read == 0 {
                    break;
                }
                out.extend_from_slice(&chunk[..read as usize]);
            }

            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);

            let body = String::from_utf8(out).map_err(|_| ProviderError::InvalidFormat {
                reason: "response body is not valid UTF-8".to_string(),
            })?;
            Ok((body, start.elapsed().as_millis() as u64))
        }
    }
}

// ============================================================================
// Administrative JSON parser & stale-data check
// ============================================================================

fn parse_neptun_level(val: Option<&Value>) -> Result<TerritoryAlertState, ProviderError> {
    match val {
        None | Some(Value::Null) => Ok(TerritoryAlertState::Alert),
        Some(Value::String(s)) => match s.trim().to_lowercase().as_str() {
            "red" | "alert" | "active" => Ok(TerritoryAlertState::Alert),
            "yellow" | "warning" => Ok(TerritoryAlertState::Warning),
            "partial" | "partial_alert" => Ok(TerritoryAlertState::PartialAlert),
            "clear" | "none" | "calm" => Ok(TerritoryAlertState::Clear),
            "no_data" | "nodata" | "unknown" => Ok(TerritoryAlertState::NoData),
            other => Err(ProviderError::InvalidFormat {
                reason: format!("unknown NEPTUN alert level '{other}'"),
            }),
        },
        Some(_) => Err(ProviderError::InvalidFormat {
            reason: "NEPTUN 'level' must be string or null".to_string(),
        }),
    }
}

fn state_priority(s: TerritoryAlertState) -> u8 {
    match s {
        TerritoryAlertState::Alert => 5,
        TerritoryAlertState::Warning => 4,
        TerritoryAlertState::PartialAlert => 3,
        TerritoryAlertState::Uncertain => 2,
        TerritoryAlertState::Clear => 1,
        TerritoryAlertState::NoData => 0,
    }
}

/// Parse official NEPTUN administrative alerts JSON (`oblasts` + `raions` only).
/// Any non-administrative fields (if ever present) are strictly ignored.
pub fn parse_neptun_alerts_payload(
    raw_json: &str,
    index: &NeptunAdminIndex,
    source_info: ProviderSourceInfo,
    latency_ms: u64,
    options: FetchOptions,
    now_utc_unix_sec: u64,
    max_stale_age_sec: u64,
) -> Result<ProviderResponse, ProviderError> {
    if raw_json.len() > options.max_payload_bytes {
        return Err(ProviderError::InvalidFormat {
            reason: format!(
                "payload size {} exceeds limit {}",
                raw_json.len(),
                options.max_payload_bytes
            ),
        });
    }
    let val: Value = serde_json::from_str(raw_json).map_err(|e| ProviderError::InvalidFormat {
        reason: format!("invalid JSON: {e}"),
    })?;
    let root = val.as_object().ok_or_else(|| ProviderError::InvalidFormat {
        reason: "root JSON value must be an object".to_string(),
    })?;

    let oblasts_arr = root
        .get("oblasts")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ProviderError::InvalidFormat {
            reason: "missing 'oblasts' array in NEPTUN alerts payload".to_string(),
        })?;
    let raions_arr = root
        .get("raions")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ProviderError::InvalidFormat {
            reason: "missing 'raions' array in NEPTUN alerts payload".to_string(),
        })?;

    let source_updated_at = validate_optional_timestamp(
        root.get("updatedAt").or_else(|| root.get("updated_at")),
        "updatedAt",
    )?;
    let payload_utc_sec = source_updated_at
        .as_deref()
        .and_then(parse_changed_timestamp)
        .map(|dt| dt.to_epoch_seconds())
        .filter(|&s| s > 0)
        .map(|s| s as u64)
        .or_else(|| root.get("version").and_then(|v| v.as_u64()));

    if max_stale_age_sec > 0 {
        if let Some(ts_sec) = payload_utc_sec {
            if now_utc_unix_sec > ts_sec {
                let age_sec = now_utc_unix_sec - ts_sec;
                if age_sec > max_stale_age_sec {
                    return Err(ProviderError::StaleData {
                        age_sec,
                        max_age_sec: max_stale_age_sec,
                        message: format!(
                            "NEPTUN payload is {age_sec}s old (max allowed {max_stale_age_sec}s)"
                        ),
                    });
                }
            }
        }
    }

    let mut records: HashMap<String, TerritoryAlertRecord> =
        HashMap::with_capacity(index.oblasts.len() + index.districts.len());
    let mut by_widget_id: HashMap<String, String> = HashMap::with_capacity(index.oblasts.len());
    let mut unmapped_keys = Vec::new();

    for o in &index.oblasts {
        by_widget_id.insert(o.widget_id.clone(), o.katottg.clone());
        records.insert(
            o.katottg.clone(),
            TerritoryAlertRecord {
                id: o.katottg.clone(),
                widget_id: Some(o.widget_id.clone()),
                level: AdminLevel::Oblast,
                state: TerritoryAlertState::Clear,
                changed_at: None,
                alert_type: None,
                threat_category: None,
                raw_name: None,
            },
        );
    }
    for d in &index.districts {
        records.insert(
            d.katottg.clone(),
            TerritoryAlertRecord {
                id: d.katottg.clone(),
                widget_id: None,
                level: AdminLevel::District,
                state: TerritoryAlertState::Clear,
                changed_at: None,
                alert_type: None,
                threat_category: None,
                raw_name: None,
            },
        );
    }

    // 1. Active oblast alerts
    for (idx, item) in oblasts_arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| ProviderError::InvalidFormat {
            reason: format!("oblasts[{idx}] must be an object"),
        })?;
        let key = obj.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let oblast_f = obj.get("oblast").and_then(|v| v.as_str()).unwrap_or("");
        let state = parse_neptun_level(obj.get("level"))?;
        let since = validate_optional_timestamp(obj.get("since"), "since")?;

        let Some((wid, kat)) = index.resolve_oblast(key, name, oblast_f) else {
            unmapped_keys.push(if !name.is_empty() {
                name.to_string()
            } else {
                key.to_string()
            });
            continue;
        };
        if !is_valid_katottg_id(&kat) {
            unmapped_keys.push(kat);
            continue;
        }
        by_widget_id.insert(wid.clone(), kat.clone());
        let replace = records
            .get(&kat)
            .map(|r| state_priority(state) >= state_priority(r.state))
            .unwrap_or(true);
        if replace {
            let changed_copy = since.clone();
            records.insert(
                kat.clone(),
                TerritoryAlertRecord {
                    id: kat.clone(),
                    widget_id: Some(wid),
                    level: AdminLevel::Oblast,
                    state,
                    changed_at: since,
                    alert_type: if state.is_active_threat() {
                        Some("air_raid".to_string())
                    } else {
                        None
                    },
                    threat_category: None,
                    raw_name: if name.is_empty() { None } else { Some(name.to_string()) },
                },
            );
            // Full-oblast alert propagates down to all child districts unless already higher priority
            if state.is_active_threat() {
                for d in index.districts.iter().filter(|d| d.oblast_id == kat) {
                    let should_update = records
                        .get(&d.katottg)
                        .map(|r| state_priority(state) > state_priority(r.state))
                        .unwrap_or(true);
                    if should_update {
                        if let Some(rec) = records.get_mut(&d.katottg) {
                            rec.state = state;
                            rec.changed_at = changed_copy.clone();
                            rec.alert_type = Some("air_raid".to_string());
                        }
                    }
                }
            }
        }
    }

    // 2. Active district (raion) alerts + severity-preserving parent oblast promotion
    //    Yellow-only children promote Clear parent -> Warning; red children promote Clear parent -> PartialAlert.
    let mut partial_oblasts: HashMap<String, (TerritoryAlertState, Option<String>)> = HashMap::new();
    for (idx, item) in raions_arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| ProviderError::InvalidFormat {
            reason: format!("raions[{idx}] must be an object"),
        })?;
        let key = obj.get("key").and_then(|v| v.as_str()).unwrap_or("");
        let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let oblast_f = obj.get("oblast").and_then(|v| v.as_str()).unwrap_or("");
        let state = parse_neptun_level(obj.get("level"))?;
        let since = validate_optional_timestamp(obj.get("since"), "since")?;

        let Some((dkat, okat)) = index.resolve_district(key, name, oblast_f) else {
            unmapped_keys.push(if !name.is_empty() {
                format!("{name} ({oblast_f})")
            } else {
                format!("{key} ({oblast_f})")
            });
            continue;
        };
        if !is_valid_katottg_id(&dkat) || !is_valid_katottg_id(&okat) {
            unmapped_keys.push(dkat);
            continue;
        }
        if state.is_active_threat() {
            let entry = partial_oblasts.entry(okat).or_insert((state, since.clone()));
            if state_priority(state) > state_priority(entry.0) {
                *entry = (state, since.clone());
            } else if entry.1.is_none() && since.is_some() {
                entry.1 = since.clone();
            }
        }
        let replace = records
            .get(&dkat)
            .map(|r| state_priority(state) >= state_priority(r.state))
            .unwrap_or(true);
        if replace {
            records.insert(
                dkat.clone(),
                TerritoryAlertRecord {
                    id: dkat,
                    widget_id: None,
                    level: AdminLevel::District,
                    state,
                    changed_at: since,
                    alert_type: if state.is_active_threat() {
                        Some("air_raid".to_string())
                    } else {
                        None
                    },
                    threat_category: None,
                    raw_name: if name.is_empty() { None } else { Some(name.to_string()) },
                },
            );
        }
    }

    for (okat, (child_state, child_since)) in partial_oblasts {
        if let Some(rec) = records.get_mut(&okat) {
            if rec.state == TerritoryAlertState::Clear {
                rec.state = if child_state == TerritoryAlertState::Warning {
                    TerritoryAlertState::Warning
                } else {
                    TerritoryAlertState::PartialAlert
                };
                if rec.changed_at.is_none() {
                    rec.changed_at = child_since;
                }
            }
        }
    }

    let resp = ProviderResponse {
        source: source_info,
        timing: ResponseTiming {
            fetched_at: SimpleDateTime::now_local(),
            source_updated_at,
            latency_ms,
        },
        records,
        by_widget_id,
        unmapped_keys,
        raw_source_label: Some("NEPTUN (neptun.in.ua)".to_string()),
    };
    validate_provider_response(&resp)?;
    Ok(resp)
}

// ============================================================================
// NeptunProvider (auto-reconnect, refresh-rate control, stale-data protection)
// ============================================================================

#[derive(Default)]
struct NeptunRuntimeState {
    cached_response: Option<ProviderResponse>,
    cached_at_utc_sec: Option<u64>,
    request_times: VecDeque<Instant>,
    blocked_until: Option<Instant>,
    consecutive_failures: u32,
}

pub struct NeptunProvider {
    endpoint: String,
    min_poll_interval: Duration,
    max_requests_per_min: usize,
    max_stale_age_sec: u64,
    max_reconnect_attempts: u32,
    reconnect_base_delay: Duration,
    index: Arc<NeptunAdminIndex>,
    transport: Arc<dyn NeptunHttpTransport>,
    clock: Arc<dyn NeptunClock>,
    state: Mutex<NeptunRuntimeState>,
}

impl Default for NeptunProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl NeptunProvider {
    pub fn new() -> Self {
        Self {
            endpoint: NEPTUN_ALERTS_PATH.to_string(),
            min_poll_interval: Duration::from_secs(10),
            max_requests_per_min: 12,
            // NEPTUN's `updatedAt` tracks the last alert state change (not a heartbeat),
            // so allow up to 6 hours during calm periods before flagging stale data.
            max_stale_age_sec: 6 * 3600,
            max_reconnect_attempts: 2,
            reconnect_base_delay: Duration::from_millis(250),
            index: Arc::new(NeptunAdminIndex::load_default()),
            transport: Arc::new(WinHttpNeptunTransport),
            clock: Arc::new(SystemUtcClock),
            state: Mutex::new(NeptunRuntimeState::default()),
        }
    }

    pub fn with_components(
        index: Arc<NeptunAdminIndex>,
        transport: Arc<dyn NeptunHttpTransport>,
        clock: Arc<dyn NeptunClock>,
        min_poll_interval: Duration,
        max_requests_per_min: usize,
        max_stale_age_sec: u64,
        max_reconnect_attempts: u32,
        reconnect_base_delay: Duration,
    ) -> Self {
        Self {
            endpoint: NEPTUN_ALERTS_PATH.to_string(),
            min_poll_interval,
            max_requests_per_min,
            max_stale_age_sec,
            max_reconnect_attempts,
            reconnect_base_delay,
            index,
            transport,
            clock,
            state: Mutex::new(NeptunRuntimeState::default()),
        }
    }

    pub fn attribution(en: bool) -> &'static str {
        if en {
            NEPTUN_ATTRIBUTION_EN
        } else {
            NEPTUN_ATTRIBUTION_UK
        }
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.state.lock().map(|s| s.consecutive_failures).unwrap_or(0)
    }

    fn is_transient_error(err: &ProviderError) -> bool {
        match err {
            ProviderError::Network { .. } | ProviderError::Timeout { .. } => true,
            ProviderError::HttpStatus { status_code, .. } => *status_code >= 500,
            _ => false,
        }
    }
}

impl AlertProvider for NeptunProvider {
    fn source_info(&self) -> ProviderSourceInfo {
        ProviderSourceInfo {
            id: "neptun:v1".to_string(),
            display_name: "NEPTUN · neptun.in.ua".to_string(),
            base_url: Some(format!("https://{NEPTUN_HOST}{}", self.endpoint)),
            max_granularity: ProviderGranularity::District,
            requires_auth: false,
            min_poll_interval_sec: self.min_poll_interval.as_secs().max(1) as u32,
            attribution: NEPTUN_ATTRIBUTION_UK.to_string(),
        }
    }

    fn fetch_statuses(&self, options: FetchOptions) -> Result<ProviderResponse, ProviderError> {
        ensure_allowed_neptun_path(&self.endpoint)?;
        let now_inst = Instant::now();
        let now_utc = self.clock.now_utc_unix_sec();

        {
            let mut st = self.state.lock().map_err(|_| ProviderError::Network {
                message: "state lock poisoned".to_string(),
            })?;
            while let Some(&front) = st.request_times.front() {
                if now_inst.saturating_duration_since(front) >= Duration::from_secs(60) {
                    st.request_times.pop_front();
                } else {
                    break;
                }
            }
            if let Some(until) = st.blocked_until {
                if now_inst < until {
                    let rem = until.saturating_duration_since(now_inst).as_secs().max(1);
                    return Err(ProviderError::RateLimited {
                        retry_after_sec: Some(rem),
                        message: "NEPTUN cooldown active".to_string(),
                    });
                }
                st.blocked_until = None;
            }

            let cache_fresh = st
                .cached_at_utc_sec
                .map(|ts| self.max_stale_age_sec == 0 || now_utc.saturating_sub(ts) <= self.max_stale_age_sec)
                .unwrap_or(false);

            if let Some(&last) = st.request_times.back() {
                if !self.min_poll_interval.is_zero()
                    && now_inst.saturating_duration_since(last) < self.min_poll_interval
                {
                    if cache_fresh {
                        if let Some(ref cached) = st.cached_response {
                            return Ok(cached.clone());
                        }
                    }
                }
            }
            if st.request_times.len() >= self.max_requests_per_min {
                if cache_fresh {
                    if let Some(ref cached) = st.cached_response {
                        return Ok(cached.clone());
                    }
                }
                return Err(ProviderError::RateLimited {
                    retry_after_sec: Some(15),
                    message: "NEPTUN client refresh-rate limit reached".to_string(),
                });
            }
            st.request_times.push_back(now_inst);
        }

        let mut last_err = None;
        for attempt in 0..=self.max_reconnect_attempts {
            if attempt > 0 && !self.reconnect_base_delay.is_zero() {
                let shift = (attempt - 1).min(4);
                let delay = self.reconnect_base_delay * (1u32 << shift);
                thread::sleep(delay);
            }
            match self.transport.get(&self.endpoint, options) {
                Ok((body, latency_ms)) => {
                    match parse_neptun_alerts_payload(
                        &body,
                        &self.index,
                        self.source_info(),
                        latency_ms,
                        options,
                        self.clock.now_utc_unix_sec(),
                        self.max_stale_age_sec,
                    ) {
                        Ok(resp) => {
                            if !resp.unmapped_keys.is_empty() {
                                log_warn(&format!(
                                    "Unmapped NEPTUN administrative territories: {:?}",
                                    resp.unmapped_keys
                                ));
                            }
                            if let Ok(mut st) = self.state.lock() {
                                st.cached_response = Some(resp.clone());
                                st.cached_at_utc_sec = Some(self.clock.now_utc_unix_sec());
                                st.consecutive_failures = 0;
                            }
                            return Ok(resp);
                        }
                        Err(e) => {
                            if let Ok(mut st) = self.state.lock() {
                                st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                            }
                            return Err(e);
                        }
                    }
                }
                Err(err @ ProviderError::RateLimited { retry_after_sec, .. }) => {
                    let cooldown = retry_after_sec.unwrap_or(60).max(15);
                    if let Ok(mut st) = self.state.lock() {
                        st.blocked_until = Some(Instant::now() + Duration::from_secs(cooldown));
                        st.consecutive_failures = st.consecutive_failures.saturating_add(1);
                    }
                    return Err(err);
                }
                Err(err) => {
                    let retryable = Self::is_transient_error(&err);
                    log_warn(&format!(
                        "NEPTUN fetch attempt {} failed: {err}",
                        attempt + 1
                    ));
                    last_err = Some(err);
                    if !retryable {
                        break;
                    }
                }
            }
        }

        if let Ok(mut st) = self.state.lock() {
            st.consecutive_failures = st.consecutive_failures.saturating_add(1);
        }
        Err(last_err.unwrap_or_else(|| ProviderError::Network {
            message: "NEPTUN reconnect attempts exhausted".to_string(),
        }))
    }
}

// ============================================================================
// Tests (offline standalone + ignored live administrative verification)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FixedClock(u64);
    impl NeptunClock for FixedClock {
        fn now_utc_unix_sec(&self) -> u64 {
            self.0
        }
    }

    struct MockNeptunTransport {
        calls: AtomicUsize,
        responses: Mutex<VecDeque<Result<(String, u64), ProviderError>>>,
    }

    impl MockNeptunTransport {
        fn new(responses: Vec<Result<(String, u64), ProviderError>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                responses: Mutex::new(responses.into()),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl NeptunHttpTransport for MockNeptunTransport {
        fn get(&self, path: &str, _options: FetchOptions) -> Result<(String, u64), ProviderError> {
            ensure_allowed_neptun_path(path)?;
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(ProviderError::Network { message: "mock exhausted".into() }))
        }
    }

    fn load_test_index() -> Arc<NeptunAdminIndex> {
        let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("geodata")
            .join("region_mapping.json");
        if p.is_file() {
            Arc::new(NeptunAdminIndex::load_from_region_mapping(&p).expect("load mapping"))
        } else {
            Arc::new(NeptunAdminIndex::from_static_oblasts())
        }
    }

    #[test]
    fn test_neptun_oblasts_and_districts_standalone_from_payload() {
        let idx = load_test_index();
        let now_sec = parse_changed_timestamp("2026-12-28T00:56:00Z")
            .unwrap()
            .to_epoch_seconds() as u64;
        let payload = r#"{
            "version": 1798412150,
            "updatedAt": "2026-12-28T00:55:50Z",
            "oblasts": [
                {"key": "автономна республіка крим", "name": "Автономна Республіка Крим", "oblast": "Автономна Республіка Крим", "since": "2022-12-10T22:22:00Z", "level": "red"},
                {"key": "севастополь", "name": "Севастополь", "oblast": "Автономна Республіка Крим", "since": "2022-12-10T22:22:00Z", "level": "red"}
            ],
            "raions": [
                {"key": "бучанський", "name": "Бучанський район", "oblast": "Київська область", "since": "2026-12-28T00:40:00Z", "level": "yellow"},
                {"key": "красноградський", "name": "Красноградський район", "oblast": "Харківська область", "since": "2026-12-28T00:41:00Z", "level": "red"},
                {"key": "новоград-волинський", "name": "Звягельський район", "oblast": "Житомирська область", "since": "2026-12-28T00:42:00Z", "level": "red"},
                {"key": "новомосковський", "name": "Самарівський район", "oblast": "Дніпропетровська область", "since": "2026-12-28T00:43:00Z", "level": "red"}
            ],
            "ignored_extra_field": {"lat": 50.0, "lon": 30.0, "heading": 90}
        }"#;

        let tr = Arc::new(MockNeptunTransport::new(vec![Ok((payload.to_string(), 14))]));
        let p = NeptunProvider::with_components(
            idx,
            tr,
            Arc::new(FixedClock(now_sec)),
            Duration::ZERO,
            12,
            300,
            2,
            Duration::ZERO,
        );

        let info = p.source_info();
        assert!(info.attribution.contains("NEPTUN"));
        assert!(NeptunProvider::attribution(true).contains("NEPTUN"));
        assert!(NeptunProvider::attribution(false).contains("NEPTUN"));

        let resp = p.fetch_default().expect("parse neptun payload");
        assert!(resp.unmapped_keys.is_empty());
        assert_eq!(resp.state_for_widget_id("crimea"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_widget_id("sevastopol"), TerritoryAlertState::Alert);
        // Yellow-only district promotes Clear parent oblast to Warning (yellow, not red!)
        // Red district promotes Clear parent oblast to PartialAlert
        assert_eq!(resp.state_for_widget_id("kyiv_oblast"), TerritoryAlertState::Warning);
        assert_eq!(resp.state_for_widget_id("kharkiv"), TerritoryAlertState::PartialAlert);
        assert_eq!(resp.state_for_widget_id("zhytomyr"), TerritoryAlertState::PartialAlert);
        assert_eq!(resp.state_for_widget_id("dnipro"), TerritoryAlertState::PartialAlert);
        // Bucha district is Yellow (Warning)
        let mp = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("geodata")
            .join("region_mapping.json");
        if mp.is_file() {
            assert_eq!(resp.state_for_id("UA32080000000084076"), TerritoryAlertState::Warning);
        }
        assert!(resp.records.keys().all(|k| is_valid_katottg_id(k)));
        assert_eq!(resp.raw_source_label.as_deref(), Some("NEPTUN (neptun.in.ua)"));
    }

    #[test]
    fn test_neptun_rejects_disallowed_telemetry_endpoints() {
        assert!(ensure_allowed_neptun_path("/api/v1/alerts").is_ok());
        for forbidden in [
            "/api/v1/threats",
            "/api/v1/messages",
            "/api/v1/predictions",
            "/api/v1/ws",
            "wss://neptun.in.ua/ws",
        ] {
            assert!(
                matches!(ensure_allowed_neptun_path(forbidden), Err(ProviderError::InvalidFormat { .. })),
                "must forbid {forbidden}"
            );
        }
    }

    #[test]
    fn test_neptun_auto_reconnect_and_network_error() {
        let idx = load_test_index();
        let now_sec = parse_changed_timestamp("2026-12-28T00:56:00Z")
            .unwrap()
            .to_epoch_seconds() as u64;
        let ok_body = r#"{"updatedAt":"2026-12-28T00:55:55Z","oblasts":[],"raions":[]}"#.to_string();

        // 2 transient network errors followed by success -> auto-reconnect succeeds on 3rd attempt
        let tr = Arc::new(MockNeptunTransport::new(vec![
            Err(ProviderError::Network { message: "reset".into() }),
            Err(ProviderError::Timeout { timeout_ms: 5000, stage: "receive".into() }),
            Ok((ok_body, 11)),
        ]));
        let p = NeptunProvider::with_components(
            idx.clone(),
            tr.clone(),
            Arc::new(FixedClock(now_sec)),
            Duration::ZERO,
            12,
            300,
            2,
            Duration::ZERO,
        );
        assert!(p.fetch_default().is_ok());
        assert_eq!(tr.calls(), 3);
        assert_eq!(p.consecutive_failures(), 0);

        // 3 consecutive network errors -> returns Network error after exhausting retries
        let tr_fail = Arc::new(MockNeptunTransport::new(vec![
            Err(ProviderError::Network { message: "down1".into() }),
            Err(ProviderError::Network { message: "down2".into() }),
            Err(ProviderError::Network { message: "down3".into() }),
        ]));
        let p_fail = NeptunProvider::with_components(
            idx,
            tr_fail.clone(),
            Arc::new(FixedClock(now_sec)),
            Duration::ZERO,
            12,
            300,
            2,
            Duration::ZERO,
        );
        assert!(matches!(p_fail.fetch_default(), Err(ProviderError::Network { .. })));
        assert_eq!(tr_fail.calls(), 3);
        assert_eq!(p_fail.consecutive_failures(), 1);
    }

    #[test]
    fn test_neptun_stale_data_error() {
        let idx = load_test_index();
        let now_sec = parse_changed_timestamp("2026-12-28T01:10:00Z")
            .unwrap()
            .to_epoch_seconds() as u64;
        // 15 minutes old while max_stale_age_sec = 300 (5 min)
        let stale_body = r#"{"updatedAt":"2026-12-28T00:55:00Z","oblasts":[],"raions":[]}"#.to_string();
        let tr = Arc::new(MockNeptunTransport::new(vec![Ok((stale_body, 10))]));
        let p = NeptunProvider::with_components(
            idx,
            tr,
            Arc::new(FixedClock(now_sec)),
            Duration::ZERO,
            12,
            300,
            2,
            Duration::ZERO,
        );
        let err = p.fetch_default().expect_err("must reject stale data");
        assert!(err.is_stale());
        assert!(err.user_message(false).contains("Застарілі дані"));
        assert!(err.user_message(true).contains("Stale data"));
    }

    #[test]
    fn test_neptun_refresh_rate_control_and_http_429() {
        let idx = load_test_index();
        let now_sec = parse_changed_timestamp("2026-12-28T00:56:00Z")
            .unwrap()
            .to_epoch_seconds() as u64;
        let ok_body = r#"{"updatedAt":"2026-12-28T00:55:55Z","oblasts":[],"raions":[]}"#.to_string();
        let tr = Arc::new(MockNeptunTransport::new(vec![Ok((ok_body, 8))]));
        let p = NeptunProvider::with_components(
            idx.clone(),
            tr.clone(),
            Arc::new(FixedClock(now_sec)),
            Duration::from_secs(30),
            12,
            300,
            2,
            Duration::ZERO,
        );
        assert!(p.fetch_default().is_ok());
        assert!(p.fetch_default().is_ok()); // served from cache within min_poll_interval
        assert_eq!(tr.calls(), 1);

        let tr_429 = Arc::new(MockNeptunTransport::new(vec![Err(ProviderError::RateLimited {
            retry_after_sec: Some(25),
            message: "429".into(),
        })]));
        let p_429 = NeptunProvider::with_components(
            idx,
            tr_429.clone(),
            Arc::new(FixedClock(now_sec)),
            Duration::ZERO,
            12,
            300,
            2,
            Duration::ZERO,
        );
        assert_eq!(p_429.fetch_default().unwrap_err().retry_after_sec(), Some(25));
        assert!(p_429.fetch_default().unwrap_err().is_rate_limited());
        assert_eq!(tr_429.calls(), 1);
    }

    #[test]
    fn test_neptun_invalid_json_and_unmapped_territories() {
        let idx = load_test_index();
        let now_sec = parse_changed_timestamp("2026-12-28T00:56:00Z")
            .unwrap()
            .to_epoch_seconds() as u64;
        let p = NeptunProvider::with_components(
            idx,
            Arc::new(MockNeptunTransport::new(vec![
                Ok(("{bad json".into(), 1)),
                Ok((r#"{"updatedAt":"2026-12-28T00:55:55Z","oblasts":[],"raions":[{"key":"x","name":"Невідомий район","oblast":"Львівська область","level":"red"}]}"#.into(), 1)),
            ])),
            Arc::new(FixedClock(now_sec)),
            Duration::ZERO,
            12,
            300,
            0,
            Duration::ZERO,
        );
        assert!(matches!(p.fetch_default(), Err(ProviderError::InvalidFormat { .. })));
        let resp = p.fetch_default().expect("unmapped kept out of records");
        assert_eq!(resp.unmapped_keys.len(), 1);
        assert!(resp.records.keys().all(|k| is_valid_katottg_id(k)));
    }

    #[test]
    #[ignore]
    fn test_live_neptun_administrative_alerts() {
        let p = NeptunProvider::new();
        let resp = p.fetch_default().expect("live NEPTUN administrative fetch");
        println!(
            "[OK] neptun | updatedAt={:?} | known_obl={} | active_obl={} | active_dist={} | unmapped={:?} | attr={}",
            resp.timing.source_updated_at,
            resp.known_count(AdminLevel::Oblast),
            resp.active_count(AdminLevel::Oblast),
            resp.active_count(AdminLevel::District),
            resp.unmapped_keys,
            resp.source.attribution
        );
        assert!(resp.unmapped_keys.is_empty(), "unmapped NEPTUN keys: {:?}", resp.unmapped_keys);
        assert!(resp.records.keys().all(|k| is_valid_katottg_id(k)));
    }
}
