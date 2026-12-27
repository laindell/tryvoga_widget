//! Unified, service-independent air raid alert provider contract.
//!
//! All alert providers implement [`AlertProvider`] and return a validated
//! [`ProviderResponse`] that strictly preserves missing/unknown territories as
//! [`TerritoryAlertState::NoData`] — never turning missing data into `"clear"`.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use serde_json::Value;
use windows::core::PCWSTR;
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::api::{parse_changed_timestamp, SimpleDateTime};
use crate::config::{log_warn, to_wide_null};
use crate::map_renderer::{katottg_for_widget_id, AdminLevel, TerritoryStatus};
use crate::regions::{neighbors_of, normalize_region_name, region_by_id, REGIONS};

const USER_AGENT: &str = "TryvogaWidget/2.0-rs (+https://ubilling.net.ua/aerialalerts/)";
const UBILLING_PRIMARY_PATH: &str = "/aerialalerts/";
const UBILLING_FALLBACK_PATH: &str = "/aerialalerts/?source=aiu";
const WINHTTP_ERROR_TIMEOUT: u32 = 12002;
const WINHTTP_QUERY_RETRY_AFTER: u32 = 46;

// ============================================================================
// Source metadata & request options
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProviderGranularity {
    Oblast,
    District,
    Hromada,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSourceInfo {
    pub id: String,
    pub display_name: String,
    pub base_url: Option<String>,
    pub max_granularity: ProviderGranularity,
    pub requires_auth: bool,
    pub min_poll_interval_sec: u32,
    pub attribution: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchOptions {
    pub connect_timeout_ms: u32,
    pub request_timeout_ms: u32,
    pub max_payload_bytes: usize,
    pub allow_partial_data: bool,
}

impl Default for FetchOptions {
    fn default() -> Self {
        Self {
            connect_timeout_ms: 5_000,
            request_timeout_ms: 8_000,
            max_payload_bytes: 4 * 1024 * 1024,
            allow_partial_data: true,
        }
    }
}

// ============================================================================
// Structured errors (timeouts, HTTP 429, format validation, network, I/O)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    Timeout {
        timeout_ms: u32,
        stage: String,
    },
    RateLimited {
        retry_after_sec: Option<u64>,
        message: String,
    },
    HttpStatus {
        status_code: u16,
        message: String,
    },
    Network {
        message: String,
    },
    InvalidFormat {
        reason: String,
    },
    Io {
        message: String,
    },
}

impl ProviderError {
    pub fn is_rate_limited(&self) -> bool {
        matches!(self, Self::RateLimited { .. })
    }

    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout { .. })
    }

    pub fn retry_after_sec(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_sec, .. } => *retry_after_sec,
            _ => None,
        }
    }

    pub fn user_message(&self, en: bool) -> String {
        match self {
            Self::Timeout { timeout_ms, .. } => {
                if en {
                    format!("Request timed out ({} ms)", timeout_ms)
                } else {
                    format!("Час очікування вичерпано ({} мс)", timeout_ms)
                }
            }
            Self::RateLimited { retry_after_sec, .. } => match (retry_after_sec, en) {
                (Some(s), true) => format!("Rate limited (HTTP 429), retry in {s}s"),
                (Some(s), false) => format!("Ліміт запитів (HTTP 429), повтор через {s} с"),
                (None, true) => "Rate limited (HTTP 429)".to_string(),
                (None, false) => "Ліміт запитів (HTTP 429)".to_string(),
            },
            Self::HttpStatus { status_code, .. } => format!("HTTP {status_code}"),
            Self::Network { message } => {
                if message.is_empty() {
                    if en { "Network error" } else { "Помилка мережі" }.to_string()
                } else {
                    message.clone()
                }
            }
            Self::InvalidFormat { reason } => {
                if en {
                    format!("Invalid response format: {reason}")
                } else {
                    format!("Невірний формат відповіді: {reason}")
                }
            }
            Self::Io { message } => {
                if en {
                    format!("File error: {message}")
                } else {
                    format!("Помилка файлу: {message}")
                }
            }
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message(false))
    }
}

impl std::error::Error for ProviderError {}

pub fn parse_retry_after_header(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

// ============================================================================
// Unified response model (never fabricates Clear for missing data)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerritoryAlertState {
    Alert,
    PartialAlert,
    Clear,
    NoData,
}

impl TerritoryAlertState {
    pub fn to_map_status(self) -> TerritoryStatus {
        match self {
            Self::Alert => TerritoryStatus::Alert,
            Self::PartialAlert => TerritoryStatus::PartialAlert,
            Self::Clear => TerritoryStatus::Clear,
            Self::NoData => TerritoryStatus::NoData,
        }
    }

    pub fn is_alert(self) -> bool {
        matches!(self, Self::Alert | Self::PartialAlert)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerritoryAlertRecord {
    pub id: String,
    pub widget_id: Option<String>,
    pub level: AdminLevel,
    pub state: TerritoryAlertState,
    pub changed_at: Option<String>,
    pub alert_type: Option<String>,
    pub raw_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseTiming {
    pub fetched_at: SimpleDateTime,
    pub source_updated_at: Option<String>,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub struct ProviderResponse {
    pub source: ProviderSourceInfo,
    pub timing: ResponseTiming,
    pub records: HashMap<String, TerritoryAlertRecord>,
    pub by_widget_id: HashMap<String, String>,
    pub unmapped_keys: Vec<String>,
    pub raw_source_label: Option<String>,
}

impl ProviderResponse {
    /// Returns explicit state for `id`, or `NoData` if absent. NEVER returns `Clear` for missing data.
    pub fn state_for_id(&self, id: &str) -> TerritoryAlertState {
        self.records
            .get(id)
            .map(|r| r.state)
            .unwrap_or(TerritoryAlertState::NoData)
    }

    /// Returns explicit state for `widget_id`, or `NoData` if absent. NEVER returns `Clear` for missing data.
    pub fn state_for_widget_id(&self, widget_id: &str) -> TerritoryAlertState {
        self.record_for_widget_id(widget_id)
            .map(|r| r.state)
            .unwrap_or(TerritoryAlertState::NoData)
    }

    pub fn record_for_widget_id(&self, widget_id: &str) -> Option<&TerritoryAlertRecord> {
        let id = self.by_widget_id.get(widget_id)?;
        self.records.get(id)
    }

    pub fn active_count(&self, level: AdminLevel) -> usize {
        self.records
            .values()
            .filter(|r| r.level == level && r.state.is_alert())
            .count()
    }

    pub fn known_count(&self, level: AdminLevel) -> usize {
        self.records
            .values()
            .filter(|r| r.level == level && r.state != TerritoryAlertState::NoData)
            .count()
    }

    pub fn missing_oblast_widget_ids(&self) -> Vec<&'static str> {
        REGIONS
            .iter()
            .filter(|r| self.state_for_widget_id(r.id) == TerritoryAlertState::NoData)
            .map(|r| r.id)
            .collect()
    }

    /// Convert to map renderer status lookup. Missing or null oblasts map strictly to `NoData`.
    pub fn to_map_statuses(&self, selected_widget_region_id: &str) -> HashMap<String, TerritoryStatus> {
        let sel_state = self.state_for_widget_id(selected_widget_region_id);
        let sel_has_nb_alert = sel_state == TerritoryAlertState::Clear
            && neighbors_of(selected_widget_region_id)
                .iter()
                .any(|n| self.state_for_widget_id(n).is_alert());

        let mut out = HashMap::with_capacity(self.records.len().max(REGIONS.len()));
        for (id, rec) in &self.records {
            let mut st = rec.state.to_map_status();
            if rec.level == AdminLevel::Oblast
                && rec.widget_id.as_deref() == Some(selected_widget_region_id)
                && sel_has_nb_alert
            {
                st = TerritoryStatus::Nearby;
            }
            out.insert(id.clone(), st);
        }
        // Explicitly mark absent oblasts as NoData so map layers never default to Clear
        for info in REGIONS {
            if let Some(oid) = katottg_for_widget_id(info.id) {
                out.entry(oid.to_string()).or_insert(TerritoryStatus::NoData);
            }
        }
        out
    }
}

// ============================================================================
// Trait & compliance harness
// ============================================================================

pub trait AlertProvider: Send + Sync {
    fn source_info(&self) -> ProviderSourceInfo;
    fn fetch_statuses(&self, options: FetchOptions) -> Result<ProviderResponse, ProviderError>;
    fn fetch_default(&self) -> Result<ProviderResponse, ProviderError> {
        self.fetch_statuses(FetchOptions::default())
    }
}

pub fn validate_provider_response(resp: &ProviderResponse) -> Result<(), ProviderError> {
    if resp.source.id.trim().is_empty() {
        return Err(ProviderError::InvalidFormat {
            reason: "source.id is empty".to_string(),
        });
    }
    if resp.source.display_name.trim().is_empty() {
        return Err(ProviderError::InvalidFormat {
            reason: "source.display_name is empty".to_string(),
        });
    }
    if resp.records.is_empty() {
        return Err(ProviderError::InvalidFormat {
            reason: "response contains no territory records".to_string(),
        });
    }
    for (wid, rec_id) in &resp.by_widget_id {
        if !resp.records.contains_key(rec_id) {
            return Err(ProviderError::InvalidFormat {
                reason: format!("by_widget_id[{wid}] references missing record {rec_id}"),
            });
        }
    }
    Ok(())
}

pub fn verify_provider_contract(
    provider: &dyn AlertProvider,
    options: FetchOptions,
) -> Result<ProviderResponse, ProviderError> {
    let info = provider.source_info();
    if info.id.trim().is_empty() || info.display_name.trim().is_empty() {
        return Err(ProviderError::InvalidFormat {
            reason: "provider source_info missing id or display_name".to_string(),
        });
    }
    let resp = provider.fetch_statuses(options)?;
    validate_provider_response(&resp)?;
    Ok(resp)
}

// ============================================================================
// Strict JSON parsing & format validation (unified + ubilling schemas)
// ============================================================================

fn validate_optional_timestamp(raw: Option<&Value>, field: &str) -> Result<Option<String>, ProviderError> {
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                return Ok(None);
            }
            if parse_changed_timestamp(t).is_none() {
                return Err(ProviderError::InvalidFormat {
                    reason: format!("invalid timestamp in '{field}': '{t}'"),
                });
            }
            Ok(Some(t.to_string()))
        }
        Some(_) => Err(ProviderError::InvalidFormat {
            reason: format!("'{field}' must be a string or null"),
        }),
    }
}

fn parse_admin_level(raw: Option<&Value>) -> Result<AdminLevel, ProviderError> {
    match raw {
        None | Some(Value::Null) => Ok(AdminLevel::Oblast),
        Some(Value::String(s)) => match s.trim().to_lowercase().as_str() {
            "oblast" | "region" | "state" | "adm1" => Ok(AdminLevel::Oblast),
            "district" | "raion" | "adm2" => Ok(AdminLevel::District),
            "hromada" | "community" | "adm3" => Ok(AdminLevel::Hromada),
            other => Err(ProviderError::InvalidFormat {
                reason: format!("unknown admin level '{other}'"),
            }),
        },
        Some(_) => Err(ProviderError::InvalidFormat {
            reason: "'level' must be a string".to_string(),
        }),
    }
}

fn parse_unified_state(val: &Value) -> Result<TerritoryAlertState, ProviderError> {
    match val {
        Value::Null => Ok(TerritoryAlertState::NoData),
        Value::Bool(true) => Ok(TerritoryAlertState::Alert),
        Value::Bool(false) => Ok(TerritoryAlertState::Clear),
        Value::String(s) => match s.trim().to_lowercase().as_str() {
            "alert" | "active" => Ok(TerritoryAlertState::Alert),
            "partial_alert" | "partial" => Ok(TerritoryAlertState::PartialAlert),
            "clear" | "calm" | "none" => Ok(TerritoryAlertState::Clear),
            "no_data" | "nodata" | "unknown" => Ok(TerritoryAlertState::NoData),
            other => Err(ProviderError::InvalidFormat {
                reason: format!("unknown alert state '{other}'"),
            }),
        },
        _ => Err(ProviderError::InvalidFormat {
            reason: "'state' must be string, bool, or null".to_string(),
        }),
    }
}

fn parse_unified_territories(
    root: &serde_json::Map<String, Value>,
    arr: &[Value],
    source: ProviderSourceInfo,
    latency_ms: u64,
) -> Result<ProviderResponse, ProviderError> {
    if arr.is_empty() {
        return Err(ProviderError::InvalidFormat {
            reason: "'territories' array is empty".to_string(),
        });
    }
    let source_updated_at = validate_optional_timestamp(root.get("updated_at"), "updated_at")?;
    let raw_source_label = root
        .get("source")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut records = HashMap::with_capacity(arr.len());
    let mut by_widget_id = HashMap::new();
    let mut unmapped_keys = Vec::new();

    for (idx, item) in arr.iter().enumerate() {
        let obj = item.as_object().ok_or_else(|| ProviderError::InvalidFormat {
            reason: format!("territories[{idx}] must be an object"),
        })?;
        let raw_id = obj
            .get("id")
            .or_else(|| obj.get("katottg"))
            .or_else(|| obj.get("region"))
            .or_else(|| obj.get("name"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| ProviderError::InvalidFormat {
                reason: format!("territories[{idx}] missing non-empty 'id'"),
            })?;

        let level = parse_admin_level(obj.get("level"))?;
        let state_val = obj.get("state").ok_or_else(|| ProviderError::InvalidFormat {
            reason: format!("territories[{idx}] missing 'state' field"),
        })?;
        let state = parse_unified_state(state_val)?;

        let changed_val = obj
            .get("changed_at")
            .or_else(|| obj.get("changed"))
            .or_else(|| obj.get("last_change"));
        let changed_at = validate_optional_timestamp(changed_val, "changed_at")?;

        let alert_type = obj
            .get("alert_type")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let raw_name = obj
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let widget_id = if level == AdminLevel::Oblast {
            obj.get("widget_id")
                .and_then(|v| v.as_str())
                .and_then(|w| region_by_id(w.trim()).map(|r| r.id))
                .or_else(|| raw_name.as_deref().and_then(normalize_region_name))
                .or_else(|| normalize_region_name(raw_id))
                .map(|s| s.to_string())
        } else {
            None
        };

        if level == AdminLevel::Oblast && widget_id.is_none() {
            unmapped_keys.push(raw_id.to_string());
        }
        if let Some(ref wid) = widget_id {
            by_widget_id.insert(wid.clone(), raw_id.to_string());
        }

        records.insert(
            raw_id.to_string(),
            TerritoryAlertRecord {
                id: raw_id.to_string(),
                widget_id,
                level,
                state,
                changed_at,
                alert_type,
                raw_name,
            },
        );
    }

    let resp = ProviderResponse {
        source,
        timing: ResponseTiming {
            fetched_at: SimpleDateTime::now_local(),
            source_updated_at,
            latency_ms,
        },
        records,
        by_widget_id,
        unmapped_keys,
        raw_source_label,
    };
    validate_provider_response(&resp)?;
    Ok(resp)
}

fn parse_ubilling_states(
    root: &serde_json::Map<String, Value>,
    states: &serde_json::Map<String, Value>,
    source: ProviderSourceInfo,
    latency_ms: u64,
) -> Result<ProviderResponse, ProviderError> {
    if states.is_empty() {
        return Err(ProviderError::InvalidFormat {
            reason: "'states' object is empty".to_string(),
        });
    }
    let source_updated_at = validate_optional_timestamp(
        root.get("last_update").or_else(|| root.get("updated_at")),
        "last_update",
    )?;
    let raw_source_label = root
        .get("source")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut records = HashMap::with_capacity(states.len());
    let mut by_widget_id = HashMap::with_capacity(states.len());
    let mut unmapped_keys = Vec::new();

    for (raw_name, params) in states {
        let obj = params.as_object().ok_or_else(|| ProviderError::InvalidFormat {
            reason: format!("states['{raw_name}'] must be an object"),
        })?;
        let alert_val = obj.get("alertnow").ok_or_else(|| ProviderError::InvalidFormat {
            reason: format!("states['{raw_name}'] missing 'alertnow' field"),
        })?;
        let state = match alert_val {
            Value::Bool(true) => TerritoryAlertState::Alert,
            Value::Bool(false) => TerritoryAlertState::Clear,
            Value::Null => TerritoryAlertState::NoData,
            _ => {
                return Err(ProviderError::InvalidFormat {
                    reason: format!("states['{raw_name}'].alertnow must be bool or null"),
                });
            }
        };

        let changed_val = obj
            .get("changed")
            .or_else(|| obj.get("last_change"))
            .or_else(|| obj.get("lastchange"));
        let changed_at = validate_optional_timestamp(changed_val, "changed")?;

        let Some(wid) = normalize_region_name(raw_name) else {
            unmapped_keys.push(raw_name.clone());
            continue;
        };
        let canonical_id = katottg_for_widget_id(wid).unwrap_or(wid).to_string();
        by_widget_id.insert(wid.to_string(), canonical_id.clone());
        records.insert(
            canonical_id.clone(),
            TerritoryAlertRecord {
                id: canonical_id,
                widget_id: Some(wid.to_string()),
                level: AdminLevel::Oblast,
                state,
                changed_at,
                alert_type: if state.is_alert() {
                    Some("air_raid".to_string())
                } else {
                    None
                },
                raw_name: Some(raw_name.clone()),
            },
        );
    }

    // NOTE: Missing oblasts are intentionally NOT inserted as Clear!
    let resp = ProviderResponse {
        source,
        timing: ResponseTiming {
            fetched_at: SimpleDateTime::now_local(),
            source_updated_at,
            latency_ms,
        },
        records,
        by_widget_id,
        unmapped_keys,
        raw_source_label,
    };
    validate_provider_response(&resp)?;
    Ok(resp)
}

pub fn parse_and_validate_json_payload(
    raw_json: &str,
    source: ProviderSourceInfo,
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
    let root = val.as_object().ok_or_else(|| ProviderError::InvalidFormat {
        reason: "root JSON value must be an object".to_string(),
    })?;

    if let Some(arr_val) = root.get("territories") {
        let arr = arr_val.as_array().ok_or_else(|| ProviderError::InvalidFormat {
            reason: "'territories' must be an array".to_string(),
        })?;
        return parse_unified_territories(root, arr, source, latency_ms);
    }
    if let Some(states_val) = root.get("states") {
        let states = states_val.as_object().ok_or_else(|| ProviderError::InvalidFormat {
            reason: "'states' must be an object".to_string(),
        })?;
        return parse_ubilling_states(root, states, source, latency_ms);
    }

    Err(ProviderError::InvalidFormat {
        reason: "missing 'territories' or 'states' root field".to_string(),
    })
}

// ============================================================================
// Live WinHTTP provider: ubilling.net.ua
// ============================================================================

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

fn winhttp_get_provider(
    host: &str,
    path: &str,
    https: bool,
    options: FetchOptions,
) -> Result<(String, u64), ProviderError> {
    let start = Instant::now();
    let ua = to_wide_null(USER_AGENT);
    let host_w = to_wide_null(host);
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
        let port = if https { 443u16 } else { 80u16 };
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if conn.is_null() {
            let code = GetLastError().0;
            let _ = WinHttpCloseHandle(session);
            return Err(map_winhttp_err(code, options.connect_timeout_ms, "connect"));
        }
        let flags = if https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let req = WinHttpOpenRequest(
            conn,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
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
            let retry_after_sec =
                query_header_string(req, WINHTTP_QUERY_RETRY_AFTER).and_then(|s| parse_retry_after_header(&s));
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err(ProviderError::RateLimited {
                retry_after_sec,
                message: "HTTP 429 Too Many Requests".to_string(),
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
        Ok((body, start.elapsed().as_millis() as u64))
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct UbillingProvider;

impl UbillingProvider {
    pub fn new() -> Self {
        Self
    }
}

impl AlertProvider for UbillingProvider {
    fn source_info(&self) -> ProviderSourceInfo {
        ProviderSourceInfo {
            id: "ubilling".to_string(),
            display_name: "Ubilling Aerial Alerts".to_string(),
            base_url: Some("https://ubilling.net.ua/aerialalerts/".to_string()),
            max_granularity: ProviderGranularity::Oblast,
            requires_auth: false,
            min_poll_interval_sec: 15,
            attribution: "ubilling.net.ua / Vadym Klymenko API".to_string(),
        }
    }

    fn fetch_statuses(&self, options: FetchOptions) -> Result<ProviderResponse, ProviderError> {
        let info = self.source_info();
        let mut last_err = None;
        for path in [UBILLING_PRIMARY_PATH, UBILLING_FALLBACK_PATH] {
            match winhttp_get_provider("ubilling.net.ua", path, true, options) {
                Ok((body, latency_ms)) => {
                    match parse_and_validate_json_payload(&body, info.clone(), latency_ms, options) {
                        Ok(resp) => {
                            if !resp.unmapped_keys.is_empty() {
                                log_warn(&format!("Unmapped API keys: {:?}", resp.unmapped_keys));
                            }
                            return Ok(resp);
                        }
                        Err(e) => {
                            log_warn(&format!("Invalid payload from {path}: {e}"));
                            last_err = Some(e);
                        }
                    }
                }
                Err(err @ ProviderError::RateLimited { .. }) => {
                    log_warn(&format!("Rate limited by {path}: {err}"));
                    // Never hammer fallback endpoint on HTTP 429
                    return Err(err);
                }
                Err(e) => {
                    log_warn(&format!("Alert fetch failed for {path}: {e}"));
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| ProviderError::Network {
            message: "No data received".to_string(),
        }))
    }
}

// ============================================================================
// Offline local JSON provider (for tests, replay, and local fixtures)
// ============================================================================

#[derive(Debug, Clone)]
enum LocalProviderSource {
    InlineJson(String),
    File(PathBuf),
    SimulatedHttp429 { retry_after_sec: Option<u64> },
    SimulatedTimeout { delay_ms: u32 },
    SimulatedHttpError { status_code: u16 },
}

#[derive(Debug, Clone)]
pub struct LocalJsonProvider {
    info: ProviderSourceInfo,
    source: LocalProviderSource,
}

impl LocalJsonProvider {
    fn base_info(id: impl Into<String>, display_name: impl Into<String>) -> ProviderSourceInfo {
        ProviderSourceInfo {
            id: id.into(),
            display_name: display_name.into(),
            base_url: None,
            max_granularity: ProviderGranularity::Hromada,
            requires_auth: false,
            min_poll_interval_sec: 1,
            attribution: "Local offline JSON fixture".to_string(),
        }
    }

    pub fn from_json_str(
        id: impl Into<String>,
        display_name: impl Into<String>,
        json: impl Into<String>,
    ) -> Self {
        Self {
            info: Self::base_info(id, display_name),
            source: LocalProviderSource::InlineJson(json.into()),
        }
    }

    pub fn from_file(
        id: impl Into<String>,
        display_name: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            info: Self::base_info(id, display_name),
            source: LocalProviderSource::File(path.into()),
        }
    }

    pub fn simulated_http_429(id: impl Into<String>, retry_after_sec: Option<u64>) -> Self {
        Self {
            info: Self::base_info(id, "Simulated HTTP 429 Provider"),
            source: LocalProviderSource::SimulatedHttp429 { retry_after_sec },
        }
    }

    pub fn simulated_timeout(id: impl Into<String>, simulated_delay_ms: u32) -> Self {
        Self {
            info: Self::base_info(id, "Simulated Timeout Provider"),
            source: LocalProviderSource::SimulatedTimeout {
                delay_ms: simulated_delay_ms,
            },
        }
    }

    pub fn simulated_http_error(id: impl Into<String>, status_code: u16) -> Self {
        Self {
            info: Self::base_info(id, "Simulated HTTP Error Provider"),
            source: LocalProviderSource::SimulatedHttpError { status_code },
        }
    }
}

impl AlertProvider for LocalJsonProvider {
    fn source_info(&self) -> ProviderSourceInfo {
        self.info.clone()
    }

    fn fetch_statuses(&self, options: FetchOptions) -> Result<ProviderResponse, ProviderError> {
        let start = Instant::now();
        let raw = match &self.source {
            LocalProviderSource::InlineJson(s) => s.clone(),
            LocalProviderSource::File(path) => fs::read_to_string(path).map_err(|e| ProviderError::Io {
                message: format!("{}: {e}", path.display()),
            })?,
            LocalProviderSource::SimulatedHttp429 { retry_after_sec } => {
                return Err(ProviderError::RateLimited {
                    retry_after_sec: *retry_after_sec,
                    message: "HTTP 429 Too Many Requests (simulated)".to_string(),
                });
            }
            LocalProviderSource::SimulatedTimeout { delay_ms } => {
                if *delay_ms > options.request_timeout_ms {
                    return Err(ProviderError::Timeout {
                        timeout_ms: options.request_timeout_ms,
                        stage: "simulated_fetch".to_string(),
                    });
                }
                return Err(ProviderError::InvalidFormat {
                    reason: "simulated timeout provider has no payload".to_string(),
                });
            }
            LocalProviderSource::SimulatedHttpError { status_code } => {
                return Err(ProviderError::HttpStatus {
                    status_code: *status_code,
                    message: format!("HTTP {status_code} (simulated)"),
                });
            }
        };
        parse_and_validate_json_payload(
            &raw,
            self.info.clone(),
            start.elapsed().as_millis() as u64,
            options,
        )
    }
}

// ============================================================================
// Offline unit tests (zero network usage)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("sample_provider_alerts.json")
    }

    #[test]
    fn test_local_json_provider_from_file_full_contract_offline() {
        let provider = LocalJsonProvider::from_file(
            "local_fixture",
            "Local Offline Test Provider",
            fixture_path(),
        );
        let resp = verify_provider_contract(&provider, FetchOptions::default())
            .expect("offline fixture must satisfy AlertProvider contract");

        // Source metadata & timing
        assert_eq!(resp.source.id, "local_fixture");
        assert_eq!(resp.source.display_name, "Local Offline Test Provider");
        assert_eq!(resp.source.max_granularity, ProviderGranularity::Hromada);
        assert_eq!(resp.timing.source_updated_at.as_deref(), Some("2026-12-28 00:30:00"));
        assert_eq!(resp.raw_source_label.as_deref(), Some("Local Offline Fixture"));

        // Multi-level records
        assert_eq!(resp.active_count(AdminLevel::Oblast), 3); // kyiv_oblast, zhytomyr, kharkiv (partial)
        assert_eq!(resp.active_count(AdminLevel::District), 1);
        assert_eq!(resp.active_count(AdminLevel::Hromada), 1);
        assert_eq!(resp.known_count(AdminLevel::Oblast), 5); // sevastopol is explicit null -> NoData

        // Explicit states
        assert_eq!(resp.state_for_widget_id("kyiv_oblast"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_widget_id("rivne"), TerritoryAlertState::Clear);
        assert_eq!(resp.state_for_widget_id("kharkiv"), TerritoryAlertState::PartialAlert);
        assert_eq!(resp.state_for_id("UA32080000000053839"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_id("UA32080030000049007"), TerritoryAlertState::Alert);

        // Missing or null territories MUST be NoData, NEVER Clear
        assert_eq!(resp.state_for_widget_id("sevastopol"), TerritoryAlertState::NoData);
        assert_eq!(resp.state_for_widget_id("crimea"), TerritoryAlertState::NoData);
        assert_eq!(resp.state_for_id("UA56060470000029785"), TerritoryAlertState::NoData);
        assert!(resp.missing_oblast_widget_ids().contains(&"crimea"));
        assert!(resp.missing_oblast_widget_ids().contains(&"sevastopol"));

        // Map statuses conversion: rivne is Clear bordering alerted zhytomyr -> Nearby; crimea -> NoData
        let map_st = resp.to_map_statuses("rivne");
        assert_eq!(map_st.get("UA56000000000066151"), Some(&TerritoryStatus::Nearby));
        assert_eq!(map_st.get("UA63000000000041885"), Some(&TerritoryStatus::PartialAlert));
        assert_eq!(map_st.get("UA01000000000013043"), Some(&TerritoryStatus::NoData));
        assert_eq!(map_st.get("UA85000000000065278"), Some(&TerritoryStatus::NoData));
    }

    #[test]
    fn test_local_json_provider_ubilling_schema_forbids_missing_as_clear() {
        let json = r#"{
            "source": "Offline Ubilling Snapshot",
            "states": {
                "Рівненська область": {"alertnow": false, "changed": "2026-12-27 22:00:00"},
                "Житомирська область": {"alertnow": true, "changed": "2026-12-27 23:00:00"},
                "АР Крим": {"alertnow": null, "changed": null}
            }
        }"#;
        let provider = LocalJsonProvider::from_json_str("ub_local", "Offline Ubilling", json);
        let resp = verify_provider_contract(&provider, FetchOptions::default()).expect("valid ubilling");
        assert_eq!(resp.state_for_widget_id("rivne"), TerritoryAlertState::Clear);
        assert_eq!(resp.state_for_widget_id("zhytomyr"), TerritoryAlertState::Alert);
        assert_eq!(resp.state_for_widget_id("crimea"), TerritoryAlertState::NoData);
        assert_eq!(resp.state_for_widget_id("lviv"), TerritoryAlertState::NoData);
        assert_eq!(resp.known_count(AdminLevel::Oblast), 2);
    }

    #[test]
    fn test_provider_http_429_rate_limit_handling() {
        assert_eq!(parse_retry_after_header(" 45 "), Some(45));
        assert_eq!(parse_retry_after_header("invalid"), None);
        assert_eq!(parse_retry_after_header(""), None);

        let p = LocalJsonProvider::simulated_http_429("rl_test", Some(30));
        let err = p.fetch_default().expect_err("expected 429");
        assert!(err.is_rate_limited());
        assert_eq!(err.retry_after_sec(), Some(30));
        assert!(err.user_message(false).contains("429"));
        assert!(err.user_message(true).contains("429"));
    }

    #[test]
    fn test_provider_timeout_enforcement_offline() {
        let p = LocalJsonProvider::simulated_timeout("to_test", 10_000);
        let opts = FetchOptions {
            request_timeout_ms: 1_500,
            ..Default::default()
        };
        let err = p.fetch_statuses(opts).expect_err("expected timeout");
        assert!(err.is_timeout());
        assert!(err.user_message(true).contains("1500"));
    }

    #[test]
    fn test_provider_format_validation_rejects_bad_payloads() {
        let bad_cases = [
            "not json",
            "[1, 2, 3]",
            r#"{"foo": "bar"}"#,
            r#"{"states": {}}"#,
            r#"{"territories": []}"#,
            r#"{"states": {"Львівська область": {"alertnow": "yes"}}}"#,
            r#"{"states": {"Львівська область": {"changed": "2026-12-27 22:00:00"}}}"#,
            r#"{"territories": [{"id": "UA01", "state": "panic"}]}"#,
            r#"{"territories": [{"id": "UA01", "state": "clear", "changed_at": "bad-date"}]}"#,
        ];
        for raw in bad_cases {
            let p = LocalJsonProvider::from_json_str("bad", "Bad", raw);
            let err = p.fetch_default().expect_err(&format!("must reject: {raw}"));
            assert!(
                matches!(err, ProviderError::InvalidFormat { .. }),
                "expected InvalidFormat for {raw}, got {err:?}"
            );
        }

        // Oversized payload rejected
        let tiny_opts = FetchOptions {
            max_payload_bytes: 16,
            ..Default::default()
        };
        let big = LocalJsonProvider::from_json_str(
            "big",
            "Big",
            r#"{"states": {"Львівська область": {"alertnow": false}}}"#,
        );
        assert!(matches!(big.fetch_statuses(tiny_opts), Err(ProviderError::InvalidFormat { .. })));
    }

    #[test]
    fn test_provider_http_status_and_missing_file_errors() {
        let p503 = LocalJsonProvider::simulated_http_error("err503", 503);
        let e503 = p503.fetch_default().expect_err("expected 503");
        assert!(matches!(e503, ProviderError::HttpStatus { status_code: 503, .. }));

        let missing = LocalJsonProvider::from_file(
            "missing",
            "Missing",
            PathBuf::from("d:/tryvoga_widget/rust/data/does_not_exist.json"),
        );
        let em = missing.fetch_default().expect_err("expected io error");
        assert!(matches!(em, ProviderError::Io { .. }));
    }
}
