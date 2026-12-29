//! Standalone Alerts.in.ua API v2 provider adapter.
//!
//! Supports oblasts, districts (raions), and territorial communities (hromadas)
//! with red (`Alert`), yellow (`Warning`), partial (`PartialAlert`), clear
//! (`Clear`), and missing/unknown (`NoData`) threat levels, plus `If-Modified-Since`
//! HTTP 304 caching, sliding-window rate limiting, and HTTP 401/403/429 handling.
//!
//! Security: personal API tokens are NEVER hardcoded in source or committed to Git.
//! They are supplied at runtime via local `%APPDATA%\TryvogaWidget\config.json` or
//! the `ALERTS_IN_UA_TOKEN` environment variable.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows::core::PCWSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::api::SimpleDateTime;
use crate::config::{log_warn, to_wide_null};
use crate::map_renderer::{AdminLevel, MultiLevelMapData};
use crate::provider::{
    parse_retry_after_header, validate_optional_timestamp, validate_provider_response,
    AlertProvider, FetchOptions, ProviderError, ProviderGranularity, ProviderResponse,
    ProviderSourceInfo, ResponseTiming, TerritoryAlertRecord, TerritoryAlertState,
};
use crate::regions::normalize_region_name;
use crate::threat_categories::{ThreatCategoryId, ThreatCategoryRegistry};

const USER_AGENT: &str = "TryvogaWidget/2.0-rs (+https://api.alerts.in.ua)";
const ALERTS_HOST: &str = "api.alerts.in.ua";
pub const ALERTS_V2_ACTIVE_PATH: &str = "/v2/alerts/active.json";
pub const ALERTS_V1_ACTIVE_PATH: &str = "/v1/alerts/active.json";
const WINHTTP_ERROR_TIMEOUT: u32 = 12002;
const WINHTTP_QUERY_LAST_MODIFIED: u32 = 11;
const WINHTTP_QUERY_RETRY_AFTER: u32 = 46;

/// Canonical static mapping of all 27 `alerts.in.ua` oblast UIDs -> `(widget_id, katottg)`.
/// Verified against `geodata/region_mapping.json`.
pub const OBLAST_UIDS: &[(u32, &str, &str)] = &[
    (3, "khmelnytskyi", "UA68000000000099709"),
    (4, "vinnytsia", "UA05000000000010236"),
    (5, "rivne", "UA56000000000066151"),
    (8, "volyn", "UA07000000000024379"),
    (9, "dnipro", "UA12000000000090473"),
    (10, "zhytomyr", "UA18000000000041385"),
    (11, "zakarpattia", "UA21000000000011690"),
    (12, "zaporizhzhia", "UA23000000000064947"),
    (13, "ivano_frankivsk", "UA26000000000069363"),
    (14, "kyiv_oblast", "UA32000000000030281"),
    (15, "kirovohrad", "UA35000000000016081"),
    (16, "luhansk", "UA44000000000018893"),
    (17, "mykolaiv", "UA48000000000039575"),
    (18, "odesa", "UA51000000000030770"),
    (19, "poltava", "UA53000000000028050"),
    (20, "sumy", "UA59000000000057109"),
    (21, "ternopil", "UA61000000000060328"),
    (22, "kharkiv", "UA63000000000041885"),
    (23, "kherson", "UA65000000000030969"),
    (24, "cherkasy", "UA71000000000010357"),
    (25, "chernihiv", "UA74000000000025378"),
    (26, "chernivtsi", "UA73000000000044923"),
    (27, "lviv", "UA46000000000026241"),
    (28, "donetsk", "UA14000000000091971"),
    (29, "crimea", "UA01000000000013043"),
    (30, "sevastopol", "UA85000000000065278"),
    (31, "kyiv_city", "UA80000000000093317"),
];

pub fn mask_token(token: &str) -> String {
    let t = token.trim();
    if t.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= 8 {
        return "****".to_string();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 3..].iter().collect();
    format!("{head}…{tail}")
}

// ============================================================================
// UID -> KATOTTG mapping (oblasts + districts + hromadas + unmonitored set)
// ============================================================================

#[derive(Debug, Clone)]
pub struct UidTarget {
    pub katottg: String,
    pub level: AdminLevel,
    pub widget_id: Option<String>,
    pub oblast_id: String,
    pub district_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AlertsInUaUidMap {
    by_uid: HashMap<u32, UidTarget>,
    by_katottg: HashMap<String, u32>,
    unmonitored_katottg: HashSet<String>,
}

impl Default for AlertsInUaUidMap {
    fn default() -> Self {
        Self::from_static_oblasts()
    }
}

impl AlertsInUaUidMap {
    pub fn from_static_oblasts() -> Self {
        let mut by_uid = HashMap::with_capacity(OBLAST_UIDS.len());
        let mut by_katottg = HashMap::with_capacity(OBLAST_UIDS.len());
        for &(uid, wid, kat) in OBLAST_UIDS {
            by_uid.insert(
                uid,
                UidTarget {
                    katottg: kat.to_string(),
                    level: AdminLevel::Oblast,
                    widget_id: Some(wid.to_string()),
                    oblast_id: kat.to_string(),
                    district_id: None,
                },
            );
            by_katottg.insert(kat.to_string(), uid);
        }
        Self {
            by_uid,
            by_katottg,
            unmonitored_katottg: HashSet::new(),
        }
    }

    pub fn from_entries(
        entries: Vec<(u32, UidTarget)>,
        unmonitored: Vec<String>,
    ) -> Self {
        let mut by_uid = HashMap::with_capacity(entries.len());
        let mut by_katottg = HashMap::with_capacity(entries.len());
        for (uid, t) in entries {
            by_katottg.insert(t.katottg.clone(), uid);
            by_uid.insert(uid, t);
        }
        Self {
            by_uid,
            by_katottg,
            unmonitored_katottg: unmonitored.into_iter().collect(),
        }
    }

    pub fn load_from_region_mapping(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        let root: Value =
            serde_json::from_str(&raw).map_err(|e| format!("Invalid region_mapping.json: {e}"))?;

        let mut by_uid = HashMap::with_capacity(1700);
        let mut by_katottg = HashMap::with_capacity(1700);
        let mut unmonitored = HashSet::new();

        let ingest_layer = |section: &str,
                            level: AdminLevel,
                            by_uid: &mut HashMap<u32, UidTarget>,
                            by_kat: &mut HashMap<String, u32>,
                            unmon: &mut HashSet<String>| {
            let Some(map) = root.get(section).and_then(|v| v.as_object()) else {
                return;
            };
            for (kat, obj_v) in map {
                let Some(obj) = obj_v.as_object() else { continue };
                let uid_opt = obj
                    .get("alerts_in_ua_uid")
                    .and_then(|v| v.as_u64())
                    .map(|u| u as u32);
                let Some(uid) = uid_opt else {
                    unmon.insert(kat.clone());
                    continue;
                };
                let oblast_id = obj
                    .get("oblast_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or(kat.as_str())
                    .to_string();
                let district_id = match level {
                    AdminLevel::Oblast => None,
                    AdminLevel::District => Some(kat.clone()),
                    AdminLevel::Hromada => obj
                        .get("district_id")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string()),
                };
                let widget_id = obj
                    .get("widget_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                by_kat.insert(kat.clone(), uid);
                by_uid.insert(
                    uid,
                    UidTarget {
                        katottg: kat.clone(),
                        level,
                        widget_id,
                        oblast_id,
                        district_id,
                    },
                );
            }
        };

        ingest_layer("oblasts", AdminLevel::Oblast, &mut by_uid, &mut by_katottg, &mut unmonitored);
        ingest_layer("districts", AdminLevel::District, &mut by_uid, &mut by_katottg, &mut unmonitored);
        ingest_layer("hromadas", AdminLevel::Hromada, &mut by_uid, &mut by_katottg, &mut unmonitored);

        // Also register known missing-geometry territories (e.g. 303 Crimea hromadas) as unmonitored
        if let Some(arr) = root.get("missing_geometry_territories").and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(kat) = item.get("id").and_then(|v| v.as_str()) {
                    if !by_katottg.contains_key(kat) {
                        unmonitored.insert(kat.to_string());
                    }
                }
            }
        }

        if by_uid.is_empty() {
            return Ok(Self::from_static_oblasts());
        }
        Ok(Self {
            by_uid,
            by_katottg,
            unmonitored_katottg: unmonitored,
        })
    }

    pub fn load_default() -> Self {
        if let Some(dir) = MultiLevelMapData::discover_geodata_dir() {
            let p = dir.join("region_mapping.json");
            if p.is_file() {
                if let Ok(m) = Self::load_from_region_mapping(&p) {
                    return m;
                }
            }
        }
        Self::from_static_oblasts()
    }

    pub fn by_uid(&self, uid: u32) -> Option<&UidTarget> {
        self.by_uid.get(&uid)
    }

    pub fn uid_for_katottg(&self, kat: &str) -> Option<u32> {
        self.by_katottg.get(kat).copied()
    }
}

// ============================================================================
// HTTP transport abstraction (live WinHTTP + mockable for offline tests)
// ============================================================================

#[derive(Debug, Clone)]
pub enum HttpFetchOutcome {
    Ok {
        body: String,
        last_modified: Option<String>,
        latency_ms: u64,
    },
    NotModified {
        last_modified: Option<String>,
        latency_ms: u64,
    },
}

pub trait AlertsHttpTransport: Send + Sync {
    fn get(
        &self,
        path: &str,
        token: &str,
        if_modified_since: Option<&str>,
        options: FetchOptions,
    ) -> Result<HttpFetchOutcome, ProviderError>;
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
pub struct WinHttpAlertsTransport;

impl AlertsHttpTransport for WinHttpAlertsTransport {
    fn get(
        &self,
        path: &str,
        token: &str,
        if_modified_since: Option<&str>,
        options: FetchOptions,
    ) -> Result<HttpFetchOutcome, ProviderError> {
        let start = Instant::now();
        let ua = to_wide_null(USER_AGENT);
        let host_w = to_wide_null(ALERTS_HOST);
        let path_w = to_wide_null(path);
        let verb_w = to_wide_null("GET");

        let mut hdr_str = format!(
            "Accept: application/json\r\nAuthorization: Bearer {}\r\n",
            token.trim()
        );
        if let Some(ims) = if_modified_since {
            let trimmed = ims.trim();
            if !trimmed.is_empty() {
                hdr_str.push_str(&format!("If-Modified-Since: {trimmed}\r\n"));
            }
        }
        let hdr_w = to_wide_null(&hdr_str);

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

            if WinHttpSendRequest(req, Some(&hdr_w[..hdr_w.len() - 1]), None, 0, 0, 0).is_err() {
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
            let last_modified = query_header_string(req, WINHTTP_QUERY_LAST_MODIFIED);

            match status_code {
                304 => {
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Ok(HttpFetchOutcome::NotModified {
                        last_modified,
                        latency_ms: start.elapsed().as_millis() as u64,
                    });
                }
                401 => {
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Err(ProviderError::Unauthorized {
                        status_code: 401,
                        message: "Invalid or missing alerts.in.ua API token".to_string(),
                    });
                }
                403 => {
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Err(ProviderError::Forbidden {
                        status_code: 403,
                        message: "Access forbidden by alerts.in.ua API".to_string(),
                    });
                }
                429 => {
                    let retry_after_sec = query_header_string(req, WINHTTP_QUERY_RETRY_AFTER)
                        .and_then(|s| parse_retry_after_header(&s));
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Err(ProviderError::RateLimited {
                        retry_after_sec,
                        message: "HTTP 429 Too Many Requests from alerts.in.ua".to_string(),
                    });
                }
                200 => {}
                other => {
                    let _ = WinHttpCloseHandle(req);
                    let _ = WinHttpCloseHandle(conn);
                    let _ = WinHttpCloseHandle(session);
                    return Err(ProviderError::HttpStatus {
                        status_code: other as u16,
                        message: format!("Unexpected HTTP status {other}"),
                    });
                }
            }

            let mut out = Vec::with_capacity(4096);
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
            Ok(HttpFetchOutcome::Ok {
                body,
                last_modified,
                latency_ms: start.elapsed().as_millis() as u64,
            })
        }
    }
}

// ============================================================================
// API v2 payload parser & normalizer (oblasts + districts + hromadas)
// ============================================================================

fn parse_uid_value(val: &Value) -> Option<u32> {
    if let Some(u) = val.as_u64() {
        return Some(u as u32);
    }
    if let Some(s) = val.as_str() {
        return s.trim().parse::<u32>().ok();
    }
    None
}

fn parse_level_str(s: &str) -> Result<TerritoryAlertState, ProviderError> {
    match s.trim().to_lowercase().as_str() {
        "red" | "r" | "a" | "alert" | "active" => Ok(TerritoryAlertState::Alert),
        "yellow" | "y" | "warning" => Ok(TerritoryAlertState::Warning),
        "partial" | "p" | "partial_alert" => Ok(TerritoryAlertState::PartialAlert),
        "clear" | "n" | "none" | "calm" => Ok(TerritoryAlertState::Clear),
        "no_data" | "nodata" | "unknown" => Ok(TerritoryAlertState::NoData),
        other => Err(ProviderError::InvalidFormat {
            reason: format!("unknown alerts.in.ua v2 level '{other}'"),
        }),
    }
}

fn parse_v2_threat_state(obj: &serde_json::Map<String, Value>) -> Result<TerritoryAlertState, ProviderError> {
    let level_val = obj
        .get("level")
        .or_else(|| obj.get("alert_level"))
        .or_else(|| obj.get("state"));
    match level_val {
        Some(Value::Null) => return Ok(TerritoryAlertState::NoData),
        Some(Value::String(s)) => return parse_level_str(s),
        Some(_) => {
            return Err(ProviderError::InvalidFormat {
                reason: "alerts.in.ua v2 'level' must be string or null".to_string(),
            });
        }
        None => {}
    }

    if let Some(al_val) = obj.get("al") {
        match al_val {
            Value::Null => return Ok(TerritoryAlertState::NoData),
            Value::Number(n) => {
                return match n.as_u64() {
                    Some(0) => Ok(TerritoryAlertState::Alert),
                    Some(1) => Ok(TerritoryAlertState::Warning),
                    Some(2) => Ok(TerritoryAlertState::PartialAlert),
                    other => Err(ProviderError::InvalidFormat {
                        reason: format!("unknown alerts.in.ua v2 compact 'al' code '{other:?}'"),
                    }),
                };
            }
            Value::String(s) => return parse_level_str(s),
            _ => {
                return Err(ProviderError::InvalidFormat {
                    reason: "alerts.in.ua v2 'al' must be integer, string, or null".to_string(),
                });
            }
        }
    }

    // Compact v2 alerts omit `al` when active level is red (matching live /v1 where `at: 1`/`2` carry `"alert_level": "red"`).
    if obj.contains_key("luid") {
        return Ok(TerritoryAlertState::Alert);
    }

    // Fallback: infer severity from alert_type when explicit `level` is absent
    let atype = obj
        .get("alert_type")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_default();
    match atype.as_str() {
        "artillery_shelling" | "urban_fights" => Ok(TerritoryAlertState::Warning),
        "chemical" | "nuclear" | "air_raid" | "" => Ok(TerritoryAlertState::Alert),
        _ => Ok(TerritoryAlertState::Alert),
    }
}

fn parse_alert_timestamp(obj: &serde_json::Map<String, Value>) -> Result<Option<String>, ProviderError> {
    if let Some(raw) = obj
        .get("started_at")
        .or_else(|| obj.get("changed_at"))
        .or_else(|| obj.get("updated_at"))
    {
        return validate_optional_timestamp(Some(raw), "started_at");
    }
    let epoch = obj
        .get("s")
        .or_else(|| obj.get("u"))
        .and_then(|v| v.as_i64());
    if let Some(ts) = epoch {
        let dt = SimpleDateTime::from_epoch_seconds(ts);
        return Ok(Some(format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
        )));
    }
    Ok(None)
}

fn parse_alert_type(obj: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(s) = obj
        .get("alert_type")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        return Some(s);
    }
    if let Some(code) = obj.get("at").and_then(|v| v.as_u64()) {
        let mapped = match code {
            0 => "air_raid",
            1 => "artillery_shelling",
            2 => "urban_fights",
            3 => "chemical",
            4 => "nuclear",
            _ => return None,
        };
        return Some(mapped.to_string());
    }
    if obj.contains_key("luid") {
        return Some("air_raid".to_string());
    }
    None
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

fn parse_alerts_array(
    arr: &[Value],
    source_updated_at: Option<String>,
    no_data_uids: &HashSet<u32>,
    uid_map: &AlertsInUaUidMap,
    source_info: ProviderSourceInfo,
    latency_ms: u64,
) -> Result<ProviderResponse, ProviderError> {
    let mut records: HashMap<String, TerritoryAlertRecord> =
        HashMap::with_capacity(uid_map.by_uid.len().max(arr.len()));
    let mut by_widget_id: HashMap<String, String> = HashMap::with_capacity(OBLAST_UIDS.len());
    let mut unmapped_keys = Vec::new();

    // Seed all monitored territories as Clear, explicitly marking unmonitored / no_data_uids as NoData
    for (&uid, t) in &uid_map.by_uid {
        let initial_state = if no_data_uids.contains(&uid) {
            TerritoryAlertState::NoData
        } else {
            TerritoryAlertState::Clear
        };
        if let Some(ref wid) = t.widget_id {
            by_widget_id.insert(wid.clone(), t.katottg.clone());
        }
        records.insert(
            t.katottg.clone(),
            TerritoryAlertRecord {
                id: t.katottg.clone(),
                widget_id: t.widget_id.clone(),
                level: t.level,
                state: initial_state,
                changed_at: None,
                alert_type: None,
                threat_category: None,
                raw_name: None,
            },
        );
    }
    for kat in &uid_map.unmonitored_katottg {
        let level = if kat.ends_with("000000000000") {
            AdminLevel::District
        } else {
            AdminLevel::Hromada
        };
        records.entry(kat.clone()).or_insert(TerritoryAlertRecord {
            id: kat.clone(),
            widget_id: None,
            level,
            state: TerritoryAlertState::NoData,
            changed_at: None,
            alert_type: None,
            threat_category: None,
            raw_name: None,
        });
    }

    // Track parents that have active child alerts (preserving Warning vs red PartialAlert severity)
    let mut partial_districts: HashMap<String, (TerritoryAlertState, Option<String>)> = HashMap::new();
    let mut partial_oblasts: HashMap<String, (TerritoryAlertState, Option<String>)> = HashMap::new();

    for (idx, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| ProviderError::InvalidFormat {
            reason: format!("alerts[{idx}] must be an object"),
        })?;
        let state = parse_v2_threat_state(obj)?;
        let changed_at = parse_alert_timestamp(obj)?;
fn extract_threat_category_from_alert_obj(
    obj: &serde_json::Map<String, Value>,
) -> Option<ThreatCategoryId> {
    let reg = ThreatCategoryRegistry::global();
    if let Some(arr) = obj.get("threats").and_then(|v| v.as_array()) {
        for item in arr {
            let candidate = if let Some(s) = item.as_str() {
                Some(s)
            } else if let Some(o) = item.as_object() {
                o.get("threat_type")
                    .or_else(|| o.get("type"))
                    .or_else(|| o.get("category"))
                    .or_else(|| o.get("name"))
                    .and_then(|v| v.as_str())
            } else {
                None
            };
            if let Some(raw) = candidate {
                let cat = reg.classify(Some(raw));
                if cat.is_known() {
                    return Some(cat);
                }
            }
        }
    }
    for key in ["threat_category", "threat_type"] {
        if let Some(raw) = obj.get(key).and_then(|v| v.as_str()) {
            let cat = reg.classify(Some(raw));
            if cat.is_known() {
                return Some(cat);
            }
        }
    }
    None
}

        let alert_type = parse_alert_type(obj);
        let threat_category = extract_threat_category_from_alert_obj(obj);
        let title = obj
            .get("location_title")
            .or_else(|| obj.get("n"))
            .or_else(|| obj.get("location_oblast"))
            .or_else(|| obj.get("lo"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let loc_type = obj
            .get("location_type")
            .or_else(|| obj.get("t"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_lowercase());
        let is_city = matches!(loc_type.as_deref(), Some("city") | Some("c"));
        let allow_oblast_name_fallback = matches!(loc_type.as_deref(), None | Some("o") | Some("oblast"));

        let uid_opt = obj
            .get("location_uid")
            .or_else(|| obj.get("luid"))
            .and_then(parse_uid_value);
        let target_opt = uid_opt
            .and_then(|uid| uid_map.by_uid(uid))
            .or_else(|| {
                obj.get("lhuid")
                    .and_then(parse_uid_value)
                    .and_then(|uid| uid_map.by_uid(uid))
            })
            .or_else(|| {
                if is_city {
                    obj.get("location_oblast_uid")
                        .and_then(parse_uid_value)
                        .and_then(|uid| uid_map.by_uid(uid))
                        .filter(|t| matches!(t.level, AdminLevel::Hromada | AdminLevel::District))
                } else {
                    None
                }
            })
            .or_else(|| {
                obj.get("lruid")
                    .and_then(parse_uid_value)
                    .and_then(|uid| uid_map.by_uid(uid))
            });

        let (katottg, level, widget_id, oblast_id, district_id) = if let Some(t) = target_opt {
            (
                t.katottg.clone(),
                t.level,
                t.widget_id.clone(),
                Some(t.oblast_id.clone()),
                t.district_id.clone(),
            )
        } else if allow_oblast_name_fallback {
            if let Some(wid) = title.as_deref().and_then(normalize_region_name) {
                let kat = OBLAST_UIDS
                    .iter()
                    .find(|&&(_, w, _)| w == wid)
                    .map(|&(_, _, k)| k.to_string())
                    .unwrap_or_else(|| wid.to_string());
                (kat.clone(), AdminLevel::Oblast, Some(wid.to_string()), Some(kat), None)
            } else {
                let key = uid_opt
                    .map(|u| format!("uid:{u}"))
                    .or(title.clone())
                    .unwrap_or_else(|| format!("alerts[{idx}]"));
                unmapped_keys.push(key);
                continue;
            }
        } else {
            let key = uid_opt
                .map(|u| format!("uid:{u}"))
                .or(title.clone())
                .unwrap_or_else(|| format!("alerts[{idx}]"));
            unmapped_keys.push(key);
            continue;
        };

        if let Some(ref wid) = widget_id {
            by_widget_id.insert(wid.clone(), katottg.clone());
        }

        if state.is_active_threat() {
            let record_parent = |map: &mut HashMap<String, (TerritoryAlertState, Option<String>)>, key: &str| {
                let entry = map
                    .entry(key.to_string())
                    .or_insert((state, changed_at.clone()));
                if state_priority(state) > state_priority(entry.0) {
                    *entry = (state, changed_at.clone());
                } else if entry.1.is_none() && changed_at.is_some() {
                    entry.1 = changed_at.clone();
                }
            };
            if level == AdminLevel::Hromada {
                if let Some(ref did) = district_id {
                    record_parent(&mut partial_districts, did);
                }
                if let Some(ref oid) = oblast_id {
                    record_parent(&mut partial_oblasts, oid);
                }
            } else if level == AdminLevel::District {
                if let Some(ref oid) = oblast_id {
                    record_parent(&mut partial_oblasts, oid);
                }
            }
        }

        let replace = records
            .get(&katottg)
            .map(|existing| state_priority(state) >= state_priority(existing.state))
            .unwrap_or(true);
        if replace {
            let changed_copy = changed_at.clone();
            let alert_type_copy = alert_type.clone();
            let threat_cat_copy = threat_category;
            let is_full_oblast = level == AdminLevel::Oblast && state.is_active_threat();
            let kat_copy = katottg.clone();
            records.insert(
                katottg,
                TerritoryAlertRecord {
                    id: kat_copy.clone(),
                    widget_id,
                    level,
                    state,
                    changed_at,
                    alert_type,
                    threat_category,
                    raw_name: title,
                },
            );
            // Full-oblast alert propagates down to child districts that do not already have higher priority
            if is_full_oblast {
                for t in uid_map.by_uid.values() {
                    if t.level == AdminLevel::District && t.oblast_id == kat_copy {
                        let should_update = records
                            .get(&t.katottg)
                            .map(|r| state_priority(state) > state_priority(r.state))
                            .unwrap_or(true);
                        if should_update {
                            if let Some(rec) = records.get_mut(&t.katottg) {
                                rec.state = state;
                                rec.changed_at = changed_copy.clone();
                                rec.alert_type = alert_type_copy.clone();
                                if rec.threat_category.is_none() {
                                    rec.threat_category = threat_cat_copy;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Promote Clear parent districts/oblasts preserving Warning (yellow-only) vs PartialAlert (red)
    for (did, (child_state, child_ts)) in partial_districts {
        if let Some(rec) = records.get_mut(&did) {
            if rec.state == TerritoryAlertState::Clear {
                rec.state = if child_state == TerritoryAlertState::Warning {
                    TerritoryAlertState::Warning
                } else {
                    TerritoryAlertState::PartialAlert
                };
                if rec.changed_at.is_none() {
                    rec.changed_at = child_ts;
                }
            }
        }
    }
    for (oid, (child_state, child_ts)) in partial_oblasts {
        if let Some(rec) = records.get_mut(&oid) {
            if rec.state == TerritoryAlertState::Clear {
                rec.state = if child_state == TerritoryAlertState::Warning {
                    TerritoryAlertState::Warning
                } else {
                    TerritoryAlertState::PartialAlert
                };
                if rec.changed_at.is_none() {
                    rec.changed_at = child_ts;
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
        raw_source_label: Some("alerts.in.ua API v2".to_string()),
    };
    validate_provider_response(&resp)?;
    Ok(resp)
}

fn parse_compact_iot_string(
    raw_flags: &str,
    source_info: ProviderSourceInfo,
    latency_ms: u64,
) -> Result<ProviderResponse, ProviderError> {
    let chars: Vec<char> = raw_flags.trim().chars().collect();
    if chars.is_empty() {
        return Err(ProviderError::InvalidFormat {
            reason: "empty v2 IoT alert string".to_string(),
        });
    }
    let mut records = HashMap::with_capacity(OBLAST_UIDS.len());
    let mut by_widget_id = HashMap::with_capacity(OBLAST_UIDS.len());
    for (idx, &(_, wid, kat)) in OBLAST_UIDS.iter().enumerate() {
        let state = match chars.get(idx).copied() {
            Some('R') | Some('A') | Some('r') | Some('a') => TerritoryAlertState::Alert,
            Some('Y') | Some('y') => TerritoryAlertState::Warning,
            Some('P') | Some('p') => TerritoryAlertState::PartialAlert,
            Some('N') | Some('n') => TerritoryAlertState::Clear,
            Some('?') | Some('-') | None => TerritoryAlertState::NoData,
            Some(other) => {
                return Err(ProviderError::InvalidFormat {
                    reason: format!("invalid v2 IoT flag '{other}' at index {idx}"),
                });
            }
        };
        by_widget_id.insert(wid.to_string(), kat.to_string());
        records.insert(
            kat.to_string(),
            TerritoryAlertRecord {
                id: kat.to_string(),
                widget_id: Some(wid.to_string()),
                level: AdminLevel::Oblast,
                state,
                changed_at: None,
                alert_type: if state.is_active_threat() {
                    Some("air_raid".to_string())
                } else {
                    None
                },
                threat_category: None,
                raw_name: None,
            },
        );
    }
    let resp = ProviderResponse {
        source: source_info,
        timing: ResponseTiming {
            fetched_at: SimpleDateTime::now_local(),
            source_updated_at: None,
            latency_ms,
        },
        records,
        by_widget_id,
        unmapped_keys: Vec::new(),
        raw_source_label: Some("alerts.in.ua API v2 (IoT)".to_string()),
    };
    validate_provider_response(&resp)?;
    Ok(resp)
}

pub fn parse_alerts_in_ua_v2_payload(
    raw_json: &str,
    uid_map: &AlertsInUaUidMap,
    source_info: ProviderSourceInfo,
    latency_ms: u64,
    options: FetchOptions,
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

    match val {
        Value::String(s) => parse_compact_iot_string(&s, source_info, latency_ms),
        Value::Array(arr) => parse_alerts_array(&arr, None, &HashSet::new(), uid_map, source_info, latency_ms),
        Value::Object(map) => {
            if let Some(flags) = map.get("alerts_by_oblast").and_then(|v| v.as_str()) {
                return parse_compact_iot_string(flags, source_info, latency_ms);
            }
            let arr = map
                .get("alerts")
                .and_then(|v| v.as_array())
                .ok_or_else(|| ProviderError::InvalidFormat {
                    reason: "missing 'alerts' array in alerts.in.ua v2 response".to_string(),
                })?;
            let source_updated_at = validate_optional_timestamp(
                map.get("meta")
                    .and_then(|m| m.get("last_updated_at"))
                    .or_else(|| map.get("last_updated_at"))
                    .or_else(|| map.get("updated_at")),
                "last_updated_at",
            )?;
            let mut no_data_uids = HashSet::new();
            if let Some(nd_arr) = map.get("no_data_uids").and_then(|v| v.as_array()) {
                for v in nd_arr {
                    if let Some(uid) = parse_uid_value(v) {
                        no_data_uids.insert(uid);
                    }
                }
            }
            parse_alerts_array(arr, source_updated_at, &no_data_uids, uid_map, source_info, latency_ms)
        }
        _ => Err(ProviderError::InvalidFormat {
            reason: "unsupported root JSON type for alerts.in.ua v2".to_string(),
        }),
    }
}

// ============================================================================
// AlertsInUaProvider with If-Modified-Since cache & sliding-window rate limiter
// ============================================================================

#[derive(Default)]
struct AlertsInUaCache {
    active_endpoint: Option<String>,
    last_modified: Option<String>,
    cached_response: Option<ProviderResponse>,
    request_times: VecDeque<Instant>,
    blocked_until: Option<Instant>,
}

pub struct AlertsInUaProvider {
    token: String,
    endpoint: String,
    min_poll_interval: Duration,
    max_requests_per_min: usize,
    uid_map: Arc<AlertsInUaUidMap>,
    transport: Arc<dyn AlertsHttpTransport>,
    cache: Mutex<AlertsInUaCache>,
}

impl AlertsInUaProvider {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into().trim().to_string(),
            endpoint: ALERTS_V2_ACTIVE_PATH.to_string(),
            min_poll_interval: Duration::from_secs(8),
            max_requests_per_min: 8,
            uid_map: Arc::new(AlertsInUaUidMap::load_default()),
            transport: Arc::new(WinHttpAlertsTransport),
            cache: Mutex::new(AlertsInUaCache::default()),
        }
    }

    pub fn with_transport(
        token: impl Into<String>,
        uid_map: Arc<AlertsInUaUidMap>,
        transport: Arc<dyn AlertsHttpTransport>,
        min_poll_interval: Duration,
        max_requests_per_min: usize,
    ) -> Self {
        Self {
            token: token.into().trim().to_string(),
            endpoint: ALERTS_V2_ACTIVE_PATH.to_string(),
            min_poll_interval,
            max_requests_per_min,
            uid_map,
            transport,
            cache: Mutex::new(AlertsInUaCache::default()),
        }
    }

    pub fn has_token(&self) -> bool {
        !self.token.is_empty()
    }
}

impl AlertProvider for AlertsInUaProvider {
    fn source_info(&self) -> ProviderSourceInfo {
        ProviderSourceInfo {
            id: "alerts_in_ua:v2".to_string(),
            display_name: "Alerts.in.ua · v2".to_string(),
            base_url: Some(format!("https://{ALERTS_HOST}{}", self.endpoint)),
            max_granularity: ProviderGranularity::Hromada,
            requires_auth: true,
            min_poll_interval_sec: self.min_poll_interval.as_secs().max(1) as u32,
            attribution: "alerts.in.ua API v2".to_string(),
        }
    }

    fn fetch_statuses(&self, options: FetchOptions) -> Result<ProviderResponse, ProviderError> {
        if self.token.is_empty() {
            return Err(ProviderError::Unauthorized {
                status_code: 401,
                message: "alerts.in.ua API token is not configured".to_string(),
            });
        }

        let now = Instant::now();
        let (if_modified_since, target_endpoint) = {
            let mut cache = self.cache.lock().map_err(|_| ProviderError::Network {
                message: "cache lock poisoned".to_string(),
            })?;

            // Prune sliding 60-second rate-limit window
            while let Some(&front) = cache.request_times.front() {
                if now.saturating_duration_since(front) >= Duration::from_secs(60) {
                    cache.request_times.pop_front();
                } else {
                    break;
                }
            }

            if let Some(until) = cache.blocked_until {
                if now < until {
                    let rem = until.saturating_duration_since(now).as_secs().max(1);
                    return Err(ProviderError::RateLimited {
                        retry_after_sec: Some(rem),
                        message: "alerts.in.ua cooldown active".to_string(),
                    });
                }
                cache.blocked_until = None;
            }

            // Respect min_poll_interval by returning cached snapshot when still fresh
            if let Some(&last) = cache.request_times.back() {
                if !self.min_poll_interval.is_zero()
                    && now.saturating_duration_since(last) < self.min_poll_interval
                {
                    if let Some(ref cached) = cache.cached_response {
                        return Ok(cached.clone());
                    }
                }
            }

            // Never exceed max_requests_per_min
            if cache.request_times.len() >= self.max_requests_per_min {
                if let Some(ref cached) = cache.cached_response {
                    return Ok(cached.clone());
                }
                return Err(ProviderError::RateLimited {
                    retry_after_sec: Some(15),
                    message: "alerts.in.ua client rate limit reached".to_string(),
                });
            }

            cache.request_times.push_back(now);
            let ep = cache
                .active_endpoint
                .clone()
                .unwrap_or_else(|| self.endpoint.clone());
            (cache.last_modified.clone(), ep)
        };

        let mut used_endpoint = target_endpoint.clone();
        let mut result = self.transport.get(
            &target_endpoint,
            &self.token,
            if_modified_since.as_deref(),
            options,
        );
        if matches!(
            result,
            Err(ProviderError::HttpStatus { status_code: 404, .. })
        ) && target_endpoint == ALERTS_V2_ACTIVE_PATH
        {
            used_endpoint = ALERTS_V1_ACTIVE_PATH.to_string();
            result = self.transport.get(
                &used_endpoint,
                &self.token,
                if_modified_since.as_deref(),
                options,
            );
        }

        match result {
            Ok(HttpFetchOutcome::NotModified { last_modified, latency_ms }) => {
                let mut cache = self.cache.lock().map_err(|_| ProviderError::Network {
                    message: "cache lock poisoned".to_string(),
                })?;
                if let Some(lm) = last_modified {
                    cache.last_modified = Some(lm);
                }
                if let Some(ref mut cached) = cache.cached_response {
                    cached.timing.fetched_at = SimpleDateTime::now_local();
                    cached.timing.latency_ms = latency_ms;
                    return Ok(cached.clone());
                }
                Err(ProviderError::InvalidFormat {
                    reason: "HTTP 304 received without cached response".to_string(),
                })
            }
            Ok(HttpFetchOutcome::Ok {
                body,
                last_modified,
                latency_ms,
            }) => {
                let resp = match parse_alerts_in_ua_v2_payload(
                    &body,
                    &self.uid_map,
                    self.source_info(),
                    latency_ms,
                    options,
                ) {
                    Ok(r) => r,
                    Err(err) => {
                        log_warn(&format!("alerts.in.ua parse failed: {err}"));
                        return Err(err);
                    }
                };
                let mut cache = self.cache.lock().map_err(|_| ProviderError::Network {
                    message: "cache lock poisoned".to_string(),
                })?;
                cache.active_endpoint = Some(used_endpoint);
                cache.last_modified = last_modified;
                cache.cached_response = Some(resp.clone());
                Ok(resp)
            }
            Err(err @ ProviderError::RateLimited { retry_after_sec, .. }) => {
                log_warn(&format!("alerts.in.ua rate limited: {err}"));
                let cooldown = retry_after_sec.unwrap_or(60).max(15);
                if let Ok(mut cache) = self.cache.lock() {
                    cache.blocked_until = Some(Instant::now() + Duration::from_secs(cooldown));
                }
                Err(err)
            }
            Err(err) => {
                log_warn(&format!("alerts.in.ua fetch failed: {err}"));
                Err(err)
            }
        }
    }
}

// ============================================================================
// Offline unit tests (zero network, zero real API token)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockAlertsTransport {
        calls: AtomicUsize,
        last_ims: Mutex<Option<String>>,
        last_token: Mutex<Option<String>>,
        responses: Mutex<VecDeque<Result<HttpFetchOutcome, ProviderError>>>,
    }

    impl MockAlertsTransport {
        fn new(responses: Vec<Result<HttpFetchOutcome, ProviderError>>) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                last_ims: Mutex::new(None),
                last_token: Mutex::new(None),
                responses: Mutex::new(responses.into()),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl AlertsHttpTransport for MockAlertsTransport {
        fn get(
            &self,
            _path: &str,
            token: &str,
            if_modified_since: Option<&str>,
            _options: FetchOptions,
        ) -> Result<HttpFetchOutcome, ProviderError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.last_token.lock().unwrap() = Some(token.to_string());
            *self.last_ims.lock().unwrap() = if_modified_since.map(|s| s.to_string());
            self.responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(ProviderError::Network { message: "mock exhausted".into() }))
        }
    }

    #[test]
    fn test_v2_oblasts_districts_hromadas_and_levels_conversion() {
        let mapping_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("geodata")
            .join("region_mapping.json");
        let uid_map = if mapping_path.is_file() {
            Arc::new(AlertsInUaUidMap::load_from_region_mapping(&mapping_path).expect("load mapping"))
        } else {
            Arc::new(AlertsInUaUidMap::from_entries(
                vec![
                    (10, UidTarget { katottg: "UA18000000000041385".into(), level: AdminLevel::Oblast, widget_id: Some("zhytomyr".into()), oblast_id: "UA18000000000041385".into(), district_id: None }),
                    (14, UidTarget { katottg: "UA32000000000030281".into(), level: AdminLevel::Oblast, widget_id: Some("kyiv_oblast".into()), oblast_id: "UA32000000000030281".into(), district_id: None }),
                    (22, UidTarget { katottg: "UA63000000000041885".into(), level: AdminLevel::Oblast, widget_id: Some("kharkiv".into()), oblast_id: "UA63000000000041885".into(), district_id: None }),
                    (5, UidTarget { katottg: "UA56000000000066151".into(), level: AdminLevel::Oblast, widget_id: Some("rivne".into()), oblast_id: "UA56000000000066151".into(), district_id: None }),
                    (75, UidTarget { katottg: "UA32080000000084076".into(), level: AdminLevel::District, widget_id: None, oblast_id: "UA32000000000030281".into(), district_id: Some("UA32080000000084076".into()) }),
                    (702, UidTarget { katottg: "UA32080070000050759".into(), level: AdminLevel::Hromada, widget_id: None, oblast_id: "UA32000000000030281".into(), district_id: Some("UA32080000000084076".into()) }),
                    (29, UidTarget { katottg: "UA01000000000013043".into(), level: AdminLevel::Oblast, widget_id: Some("crimea".into()), oblast_id: "UA01000000000013043".into(), district_id: None }),
                ],
                vec!["UA01020000000022387".into()],
            ))
        };

        let payload = r#"{
            "meta": {"last_updated_at": "2026-12-28T00:55:12Z", "type": "full"},
            "no_data_uids": [29],
            "alerts": [
                {"location_uid": 22, "location_type": "oblast", "level": "red", "alert_type": "air_raid", "started_at": "2026-12-28T00:10:00Z"},
                {"location_uid": 10, "location_type": "oblast", "level": "yellow", "alert_type": "artillery_shelling", "started_at": "2026-12-28T00:20:00Z"},
                {"location_uid": 702, "location_type": "hromada", "level": "red", "alert_type": "air_raid", "started_at": "2026-12-28T00:30:00Z"}
            ]
        }"#;

        let transport = Arc::new(MockAlertsTransport::new(vec![Ok(HttpFetchOutcome::Ok {
            body: payload.to_string(),
            last_modified: Some("Sun, 28 Dec 2026 00:55:12 GMT".into()),
            latency_ms: 15,
        })]));
        let provider = AlertsInUaProvider::with_transport(
            "demo_test_token_12345",
            uid_map,
            transport,
            Duration::from_secs(0),
            8,
        );
        let resp = provider.fetch_default().expect("parse v2 payload");

        assert_eq!(resp.timing.source_updated_at.as_deref(), Some("2026-12-28T00:55:12Z"));
        // Red oblast
        assert_eq!(resp.state_for_widget_id("kharkiv"), TerritoryAlertState::Alert);
        // Yellow oblast
        assert_eq!(resp.state_for_widget_id("zhytomyr"), TerritoryAlertState::Warning);
        // Red hromada -> promotes parent district & oblast to PartialAlert!
        assert_eq!(resp.state_for_id("UA32080070000050759"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_id("UA32080000000084076"), TerritoryAlertState::PartialAlert);
        assert_eq!(resp.state_for_widget_id("kyiv_oblast"), TerritoryAlertState::PartialAlert);
        // Clear oblast bordering yellow Zhytomyr -> Nearby on map
        assert_eq!(resp.state_for_widget_id("rivne"), TerritoryAlertState::Clear);
        let map_st = resp.to_map_statuses("rivne");
        assert_eq!(map_st.get("UA56000000000066151"), Some(&crate::map_renderer::TerritoryStatus::Nearby));
        // NoData explicit + unmonitored Crimea raion
        assert_eq!(resp.state_for_widget_id("crimea"), TerritoryAlertState::NoData);
        assert_eq!(resp.state_for_id("UA01020000000022387"), TerritoryAlertState::NoData);
    }

    #[test]
    fn test_v2_compact_iot_format_red_yellow_partial_clear_nodata() {
        let flags = "RYPN?NNNNNNNNNNNNNNNNNNNNNN";
        let p = AlertsInUaProvider::new("demo_token");
        let resp = parse_alerts_in_ua_v2_payload(
            &format!("\"{flags}\""),
            &AlertsInUaUidMap::from_static_oblasts(),
            p.source_info(),
            5,
            FetchOptions::default(),
        )
        .expect("parse compact v2");
        assert_eq!(resp.state_for_widget_id("khmelnytskyi"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_widget_id("vinnytsia"), TerritoryAlertState::Warning);
        assert_eq!(resp.state_for_widget_id("rivne"), TerritoryAlertState::PartialAlert);
        assert_eq!(resp.state_for_widget_id("volyn"), TerritoryAlertState::Clear);
        assert_eq!(resp.state_for_widget_id("dnipro"), TerritoryAlertState::NoData);
    }

    #[test]
    fn test_http_401_403_429_and_missing_token_handling() {
        let uid_map = Arc::new(AlertsInUaUidMap::from_static_oblasts());

        // Missing token -> Unauthorized without hitting transport
        let tr_empty = Arc::new(MockAlertsTransport::new(vec![]));
        let p_empty = AlertsInUaProvider::with_transport("", uid_map.clone(), tr_empty.clone(), Duration::ZERO, 8);
        assert!(matches!(p_empty.fetch_default(), Err(ProviderError::Unauthorized { status_code: 401, .. })));
        assert_eq!(tr_empty.calls(), 0);

        // HTTP 401 & 403
        let tr_401 = Arc::new(MockAlertsTransport::new(vec![Err(ProviderError::Unauthorized {
            status_code: 401,
            message: "bad token".into(),
        })]));
        let p_401 = AlertsInUaProvider::with_transport("bad_tok", uid_map.clone(), tr_401, Duration::ZERO, 8);
        assert!(p_401.fetch_default().unwrap_err().is_auth_error());

        let tr_403 = Arc::new(MockAlertsTransport::new(vec![Err(ProviderError::Forbidden {
            status_code: 403,
            message: "forbidden".into(),
        })]));
        let p_403 = AlertsInUaProvider::with_transport("forb_tok", uid_map.clone(), tr_403, Duration::ZERO, 8);
        assert!(matches!(p_403.fetch_default(), Err(ProviderError::Forbidden { status_code: 403, .. })));

        // HTTP 429 blocks immediate retry
        let tr_429 = Arc::new(MockAlertsTransport::new(vec![Err(ProviderError::RateLimited {
            retry_after_sec: Some(45),
            message: "too many".into(),
        })]));
        let p_429 = AlertsInUaProvider::with_transport("rl_tok", uid_map, tr_429.clone(), Duration::ZERO, 8);
        let e1 = p_429.fetch_default().unwrap_err();
        assert_eq!(e1.retry_after_sec(), Some(45));
        let e2 = p_429.fetch_default().unwrap_err();
        assert!(e2.is_rate_limited());
        assert_eq!(tr_429.calls(), 1);
    }

    #[test]
    fn test_if_modified_since_304_cache_and_rate_limit_protection() {
        let uid_map = Arc::new(AlertsInUaUidMap::from_static_oblasts());
        let body = r#"{"alerts":[{"location_uid":22,"level":"red"}]}"#;
        let tr = Arc::new(MockAlertsTransport::new(vec![
            Ok(HttpFetchOutcome::Ok {
                body: body.to_string(),
                last_modified: Some("Sun, 28 Dec 2026 00:50:00 GMT".into()),
                latency_ms: 10,
            }),
            Ok(HttpFetchOutcome::NotModified {
                last_modified: Some("Sun, 28 Dec 2026 00:50:00 GMT".into()),
                latency_ms: 4,
            }),
        ]));

        // Max 2 requests per min; 3rd call must serve cached response without hitting transport
        let p = AlertsInUaProvider::with_transport("tok_cache_999", uid_map, tr.clone(), Duration::ZERO, 2);

        let r1 = p.fetch_default().expect("call 1");
        assert_eq!(r1.state_for_widget_id("kharkiv"), TerritoryAlertState::Alert);
        assert_eq!(tr.calls(), 1);
        assert_eq!(tr.last_token.lock().unwrap().as_deref(), Some("tok_cache_999"));
        assert_eq!(*tr.last_ims.lock().unwrap(), None);

        let r2 = p.fetch_default().expect("call 2 (304)");
        assert_eq!(r2.state_for_widget_id("kharkiv"), TerritoryAlertState::Alert);
        assert_eq!(tr.calls(), 2);
        assert_eq!(
            tr.last_ims.lock().unwrap().as_deref(),
            Some("Sun, 28 Dec 2026 00:50:00 GMT")
        );

        let r3 = p.fetch_default().expect("call 3 served from rate-limit cache");
        assert_eq!(r3.state_for_widget_id("kharkiv"), TerritoryAlertState::Alert);
        assert_eq!(tr.calls(), 2);
    }

    #[test]
    fn test_token_masking_and_no_hardcoded_secret() {
        assert_eq!(mask_token(""), "");
        assert_eq!(mask_token("short"), "****");
        let masked = mask_token("abcdef123456xyz");
        assert_eq!(masked, "abc…xyz");
        assert!(!masked.contains("123456"));
    }

    #[test]
    fn test_alerts_in_ua_parses_threats_array_without_guessing() {
        let uid_map = Arc::new(AlertsInUaUidMap::load_default());
        let json = r#"{
            "alerts": [
                {"location_uid": 22, "location_type": "oblast", "level": "red", "alert_type": "air_raid", "threats": [{"type": "Shahed-136"}], "started_at": "2026-12-28T00:10:00Z"},
                {"location_uid": 10, "location_type": "oblast", "level": "red", "alert_type": "air_raid", "started_at": "2026-12-28T00:20:00Z"}
            ]
        }"#;
        let resp = parse_alerts_in_ua_v2_payload(
            json,
            &uid_map,
            AlertsInUaProvider::new("tok").source_info(),
            12,
            FetchOptions::default(),
        )
        .expect("parse v2 with threats");
        assert_eq!(
            resp.record_for_widget_id("kharkiv").unwrap().threat_category,
            Some(ThreatCategoryId::Shahed)
        );
        assert_eq!(
            resp.record_for_widget_id("zhytomyr").unwrap().threat_category,
            None
        );
    }

    #[test]
    fn test_alerts_in_ua_404_falls_back_from_v2_to_v1() {
        let uid_map = Arc::new(AlertsInUaUidMap::load_default());
        let body = r#"{"alerts":[{"location_uid":22,"location_type":"oblast","level":"red","alert_type":"air_raid"}]}"#;
        let tr = Arc::new(MockAlertsTransport::new(vec![
            Err(ProviderError::HttpStatus {
                status_code: 404,
                message: "Not found".to_string(),
            }),
            Ok(HttpFetchOutcome::Ok {
                body: body.to_string(),
                last_modified: None,
                latency_ms: 21,
            }),
        ]));
        let p = AlertsInUaProvider::with_transport("tok_v1", uid_map, tr.clone(), Duration::ZERO, 8);
        let r = p.fetch_default().expect("fallback v2 -> v1");
        assert_eq!(r.state_for_widget_id("kharkiv"), TerritoryAlertState::Alert);
        assert_eq!(tr.calls(), 2);
    }

    #[test]
    fn test_v2_live_compact_payload_with_slash_timestamp_and_city_lhuid() {
        let mapping_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("geodata")
            .join("region_mapping.json");
        let uid_map = Arc::new(
            AlertsInUaUidMap::load_from_region_mapping(&mapping_path).expect("load mapping"),
        );

        let payload = r#"{
            "meta": {"last_updated_at": "2026/12/29 20:52:55 +0000", "type": "compact"},
            "alerts": [
                {"u":1793589631,"s":1649090739,"i":8757,"n":"Луганська","t":"o","src":0,"luid":16},
                {"u":1798574631,"s":1798528703,"al":1,"i":355542,"n":"Чернігівський","t":"r","src":4,"luid":140,"lo":"Чернігівська"},
                {"u":1716197499,"s":1716197497,"at":1,"i":76016,"n":"Вовчанська","t":"h","src":0,"lo":"Харківська","lr":"Чугуївський","lruid":122,"luid":1313},
                {"u":1790800653,"s":1789639569,"al":1,"i":262473,"n":"Покровська","t":"h","src":4,"lo":"Дніпропетровська","lr":"Нікопольський","lruid":47,"luid":353},
                {"u":1793687929,"s":1793687925,"at":1,"i":317032,"n":"м. Марганець","t":"c","src":4,"lo":"Дніпропетровська","lr":"Нікопольський","lruid":47,"lhuid":349,"luid":5349}
            ]
        }"#;

        let resp = parse_alerts_in_ua_v2_payload(
            payload,
            &uid_map,
            AlertsInUaProvider::new("tok").source_info(),
            42,
            FetchOptions::default(),
        )
        .expect("parse live compact v2 payload");

        assert_eq!(
            resp.timing.source_updated_at.as_deref(),
            Some("2026/12/29 20:52:55 +0000")
        );
        assert!(
            resp.unmapped_keys.is_empty(),
            "unexpected unmapped keys: {:?}",
            resp.unmapped_keys
        );

        // Oblast red + Unix epoch s -> ISO UTC timestamp
        let luhansk = resp.record_for_widget_id("luhansk").unwrap();
        assert_eq!(luhansk.state, TerritoryAlertState::Alert);
        assert_eq!(luhansk.alert_type.as_deref(), Some("air_raid"));
        assert_eq!(luhansk.changed_at.as_deref(), Some("2022-04-04T16:45:39Z"));

        // Yellow raion (al: 1) promotes Clear oblast Chernihiv to Warning
        assert_eq!(resp.state_for_id("UA74100000000047140"), TerritoryAlertState::Warning);
        assert_eq!(resp.state_for_widget_id("chernihiv"), TerritoryAlertState::Warning);

        // Red hromada (at: 1, no al -> red) promotes Kharkiv oblast to PartialAlert
        let vovchansk = resp.records.get("UA63140010000049419").unwrap();
        assert_eq!(vovchansk.state, TerritoryAlertState::Alert);
        assert_eq!(vovchansk.alert_type.as_deref(), Some("artillery_shelling"));
        assert_eq!(resp.state_for_widget_id("kharkiv"), TerritoryAlertState::PartialAlert);

        // Yellow hromada (luid: 353, al: 1) is Warning
        assert_eq!(resp.state_for_id("UA12080110000055958"), TerritoryAlertState::Warning);

        // City Marhanets (luid: 5349, t: "c", lhuid: 349, at: 1) maps to hromada 349 as Alert
        // and promotes Nikopolskyi district + Dnipropetrovsk oblast to PartialAlert
        let marhanets = resp.records.get("UA12080010000029838").unwrap();
        assert_eq!(marhanets.state, TerritoryAlertState::Alert);
        assert_eq!(marhanets.alert_type.as_deref(), Some("artillery_shelling"));
        assert_eq!(resp.state_for_id("UA12080000000023578"), TerritoryAlertState::PartialAlert);
        assert_eq!(resp.state_for_widget_id("dnipro"), TerritoryAlertState::PartialAlert);
    }

    #[test]
    fn test_v1_full_payload_with_slash_meta_and_millis_timestamp() {
        let mapping_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("geodata")
            .join("region_mapping.json");
        let uid_map = Arc::new(
            AlertsInUaUidMap::load_from_region_mapping(&mapping_path).expect("load mapping"),
        );

        let payload = r#"{
            "meta": {"last_updated_at": "2026/12/29 20:52:55 +0000", "type": "full"},
            "alerts": [
                {"id":257385,"location_title":"Червоногригорівська територіальна громада","location_type":"hromada","started_at":"2026-09-07T07:26:02.439Z","finished_at":null,"updated_at":"2026-09-07T07:26:08.649Z","alert_type":"artillery_shelling","location_oblast":"Дніпропетровська область","location_uid":"356","alert_level":"red","location_raion":"Нікопольський район","location_oblast_uid":356},
                {"id":317032,"location_title":"м. Марганець","location_type":"city","started_at":"2026-11-03T06:38:45.581Z","finished_at":null,"updated_at":"2026-11-03T06:38:49.040Z","alert_type":"artillery_shelling","location_oblast":"Дніпропетровська область","location_uid":"5349","alert_level":"red","location_raion":"Нікопольський район","location_oblast_uid":349}
            ]
        }"#;

        let resp = parse_alerts_in_ua_v2_payload(
            payload,
            &uid_map,
            AlertsInUaProvider::new("tok").source_info(),
            50,
            FetchOptions::default(),
        )
        .expect("parse live full v1 payload");

        assert_eq!(
            resp.timing.source_updated_at.as_deref(),
            Some("2026/12/29 20:52:55 +0000")
        );
        assert!(
            resp.unmapped_keys.is_empty(),
            "unexpected unmapped keys: {:?}",
            resp.unmapped_keys
        );
        assert_eq!(resp.state_for_id("UA12080150000061416"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_id("UA12080010000029838"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_widget_id("dnipro"), TerritoryAlertState::PartialAlert);
    }
}
