//! Dedicated Ubilling API aggregator provider (`https://ubilling.net.ua/aerialalerts/`).
//!
//! IMPORTANT: `default`, `skog`, `klimenko`, `jaam`, `aiu`, and `ual` are all
//! `source` query variants inside the **same** Ubilling API aggregator, not six
//! independent backend services.

use std::collections::HashMap;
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
use crate::map_renderer::{katottg_for_widget_id, AdminLevel};
use crate::provider::{
    parse_retry_after_header, validate_optional_timestamp, validate_provider_response,
    AlertProvider, FetchOptions, ProviderError, ProviderGranularity, ProviderResponse,
    ProviderSourceInfo, ResponseTiming, TerritoryAlertRecord, TerritoryAlertState,
};
use crate::regions::normalize_region_name;

const USER_AGENT: &str = "TryvogaWidget/2.0-rs (+https://ubilling.net.ua/aerialalerts/)";
const UBILLING_HOST: &str = "ubilling.net.ua";
const WINHTTP_ERROR_TIMEOUT: u32 = 12002;
const WINHTTP_QUERY_RETRY_AFTER: u32 = 46;

const MYKOLAIV_HROMADA_KATOTTG: &str = "UA48060150000071713";
const JAAM_MYKOLAIV_HROMADA_KEY: &str = "м. миколаїв та миколаївська територіальна громада";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UbillingSource {
    Default,
    Skog,
    Klimenko,
    Jaam,
    Aiu,
    Ual,
}

impl UbillingSource {
    pub const ALL: &'static [UbillingSource] = &[
        Self::Default,
        Self::Skog,
        Self::Klimenko,
        Self::Jaam,
        Self::Aiu,
        Self::Ual,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Skog => "skog",
            Self::Klimenko => "klimenko",
            Self::Jaam => "jaam",
            Self::Aiu => "aiu",
            Self::Ual => "ual",
        }
    }

    pub fn query_path(self) -> &'static str {
        match self {
            Self::Default => "/aerialalerts/",
            Self::Skog => "/aerialalerts/?source=skog",
            Self::Klimenko => "/aerialalerts/?source=klimenko",
            Self::Jaam => "/aerialalerts/?source=jaam",
            Self::Aiu => "/aerialalerts/?source=aiu",
            Self::Ual => "/aerialalerts/?source=ual",
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Default => "Ubilling · default",
            Self::Skog => "Ubilling · skog",
            Self::Klimenko => "Ubilling · klimenko",
            Self::Jaam => "Ubilling · jaam",
            Self::Aiu => "Ubilling · aiu",
            Self::Ual => "Ubilling · ual",
        }
    }

    pub fn menu_label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Default, false) => "default (Vadym Klymenko, основне)",
            (Self::Default, true) => "default (Vadym Klymenko, primary)",
            (Self::Skog, _) => "skog (Mørk Skogen API)",
            (Self::Klimenko, _) => "klimenko (Vadym Klymenko API)",
            (Self::Jaam, _) => "jaam (JAAM data server API)",
            (Self::Aiu, _) => "aiu (alerts.in.ua API)",
            (Self::Ual, _) => "ual (ukrainealarm.com API)",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_lowercase().as_str() {
            "default" | "" => Some(Self::Default),
            "skog" => Some(Self::Skog),
            "klimenko" => Some(Self::Klimenko),
            "jaam" => Some(Self::Jaam),
            "aiu" => Some(Self::Aiu),
            "ual" => Some(Self::Ual),
            _ => None,
        }
    }

    pub fn from_key_or_default(raw: &str) -> Self {
        Self::from_key(raw).unwrap_or(Self::Default)
    }
}

/// Normalize a Ubilling `states` object into a unified [`ProviderResponse`].
///
/// Normalization rules:
/// - `cachedat` (fallback `last_update` / `updated_at`) -> `timing.source_updated_at`.
/// - Epoch placeholder timestamps (`year <= 1970`, e.g. `1970-01-01 03:00:00`) -> `changed_at: None`.
/// - `jaam`'s special key `"м. Миколаїв та Миколаївська територіальна громада"` -> `UA48060150000071713`
///   (`AdminLevel::Hromada`) so it never collides with `Миколаївська область`.
/// - Missing oblasts are NEVER inserted as `Clear` (they remain absent -> `NoData`).
pub fn parse_ubilling_states_map(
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
        root.get("cachedat")
            .or_else(|| root.get("last_update"))
            .or_else(|| root.get("updated_at")),
        "cachedat",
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
        let raw_changed = validate_optional_timestamp(changed_val, "changed")?;
        // Normalize Ubilling's Unix-epoch placeholder ("1970-01-01 03:00:00") to None
        let changed_at = raw_changed.filter(|ts| {
            parse_changed_timestamp(ts)
                .map(|dt| dt.year > 1970)
                .unwrap_or(false)
        });

        let cleaned_key = raw_name
            .trim()
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");

        if cleaned_key == JAAM_MYKOLAIV_HROMADA_KEY {
            records.insert(
                MYKOLAIV_HROMADA_KATOTTG.to_string(),
                TerritoryAlertRecord {
                    id: MYKOLAIV_HROMADA_KATOTTG.to_string(),
                    widget_id: None,
                    level: AdminLevel::Hromada,
                    state,
                    changed_at,
                    alert_type: if state.is_alert() {
                        Some("air_raid".to_string())
                    } else {
                        None
                    },
                    threat_category: None,
                    raw_name: Some(raw_name.clone()),
                },
            );
            continue;
        }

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
                threat_category: None,
                raw_name: Some(raw_name.clone()),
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

pub fn parse_ubilling_response(
    raw_json: &str,
    _variant: UbillingSource,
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
    let root = val.as_object().ok_or_else(|| ProviderError::InvalidFormat {
        reason: "root JSON value must be an object".to_string(),
    })?;
    let states = root
        .get("states")
        .and_then(|v| v.as_object())
        .ok_or_else(|| ProviderError::InvalidFormat {
            reason: "missing 'states' object in Ubilling response".to_string(),
        })?;
    parse_ubilling_states_map(root, states, source_info, latency_ms)
}

// ============================================================================
// WinHTTP transport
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

fn winhttp_get_ubilling(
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

// ============================================================================
// UbillingProvider
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UbillingProvider {
    source: UbillingSource,
}

impl Default for UbillingProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl UbillingProvider {
    pub fn new() -> Self {
        Self {
            source: UbillingSource::Default,
        }
    }

    pub fn with_source(source: UbillingSource) -> Self {
        Self { source }
    }

    pub fn from_source_key(key: &str) -> Self {
        Self {
            source: UbillingSource::from_key_or_default(key),
        }
    }

    pub fn selected_source(&self) -> UbillingSource {
        self.source
    }
}

impl AlertProvider for UbillingProvider {
    fn source_info(&self) -> ProviderSourceInfo {
        ProviderSourceInfo {
            id: format!("ubilling:{}", self.source.key()),
            display_name: self.source.display_label().to_string(),
            base_url: Some(format!("https://{}{}", UBILLING_HOST, self.source.query_path())),
            max_granularity: if self.source == UbillingSource::Jaam {
                ProviderGranularity::Hromada
            } else {
                ProviderGranularity::Oblast
            },
            requires_auth: false,
            min_poll_interval_sec: 15,
            attribution: format!("ubilling.net.ua (source={})", self.source.key()),
        }
    }

    fn fetch_statuses(&self, options: FetchOptions) -> Result<ProviderResponse, ProviderError> {
        let info = self.source_info();
        let path = self.source.query_path();
        match winhttp_get_ubilling(UBILLING_HOST, path, true, options) {
            Ok((body, latency_ms)) => {
                let resp = parse_ubilling_response(&body, self.source, info, latency_ms, options)?;
                if !resp.unmapped_keys.is_empty() {
                    log_warn(&format!(
                        "Unmapped keys from Ubilling ({}): {:?}",
                        self.source.key(),
                        resp.unmapped_keys
                    ));
                }
                Ok(resp)
            }
            Err(e) => {
                log_warn(&format!("Ubilling ({}) fetch failed: {e}", self.source.key()));
                Err(e)
            }
        }
    }
}

// ============================================================================
// Tests (offline + ignored live test across all 6 aggregator variants)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::fetch_alerts_with_provider;
    use crate::provider::LocalJsonProvider;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn test_all_six_ubilling_source_variants_and_aggregator_metadata() {
        assert_eq!(UbillingSource::ALL.len(), 6);
        let expected = [
            (UbillingSource::Default, "default", "/aerialalerts/"),
            (UbillingSource::Skog, "skog", "/aerialalerts/?source=skog"),
            (UbillingSource::Klimenko, "klimenko", "/aerialalerts/?source=klimenko"),
            (UbillingSource::Jaam, "jaam", "/aerialalerts/?source=jaam"),
            (UbillingSource::Aiu, "aiu", "/aerialalerts/?source=aiu"),
            (UbillingSource::Ual, "ual", "/aerialalerts/?source=ual"),
        ];
        for (variant, key, path) in expected {
            assert_eq!(variant.key(), key);
            assert_eq!(variant.query_path(), path);
            assert_eq!(UbillingSource::from_key(key), Some(variant));
            let p = UbillingProvider::with_source(variant);
            assert_eq!(p.selected_source(), variant);
            let info = p.source_info();
            assert_eq!(info.id, format!("ubilling:{key}"));
            assert!(info.display_name.contains("Ubilling"));
            assert!(info.base_url.as_deref().unwrap().starts_with("https://ubilling.net.ua/aerialalerts/"));
            assert!(info.attribution.contains("ubilling.net.ua"));
        }
        assert_eq!(UbillingSource::from_key("unknown_xyz"), None);
        assert_eq!(UbillingSource::from_key_or_default("unknown_xyz"), UbillingSource::Default);
    }

    #[test]
    fn test_ubilling_normalization_cachedat_epoch_and_jaam_hromada() {
        let jaam_json = r#"{
            "source": "JAAM data server API",
            "cachedat": "2026-12-28 00:50:46",
            "states": {
                "Миколаївська область": {"alertnow": false, "changed": "2026-12-27 21:00:00"},
                "м. Миколаїв та Миколаївська територіальна громада": {"alertnow": true, "changed": "2026-12-28 00:10:00"},
                "Волинська область": {"alertnow": false, "changed": "1970-01-01 03:00:00"}
            }
        }"#;
        let p = UbillingProvider::with_source(UbillingSource::Jaam);
        let resp = parse_ubilling_response(
            jaam_json,
            UbillingSource::Jaam,
            p.source_info(),
            12,
            FetchOptions::default(),
        )
        .expect("parse jaam response");

        assert_eq!(resp.timing.source_updated_at.as_deref(), Some("2026-12-28 00:50:46"));
        assert_eq!(resp.raw_source_label.as_deref(), Some("JAAM data server API"));
        assert!(resp.unmapped_keys.is_empty());

        // Mykolaiv oblast MUST remain Clear and NOT be overwritten by the hromada key!
        assert_eq!(resp.state_for_widget_id("mykolaiv"), TerritoryAlertState::Clear);
        let h_rec = resp.records.get(MYKOLAIV_HROMADA_KATOTTG).expect("mykolaiv hromada record");
        assert_eq!(h_rec.level, AdminLevel::Hromada);
        assert_eq!(h_rec.state, TerritoryAlertState::Alert);
        assert_eq!(h_rec.changed_at.as_deref(), Some("2026-12-28 00:10:00"));

        // Epoch placeholder normalized to None
        let volyn = resp.record_for_widget_id("volyn").expect("volyn record");
        assert_eq!(volyn.state, TerritoryAlertState::Clear);
        assert_eq!(volyn.changed_at, None);
    }

    #[test]
    fn test_ubilling_missing_oblasts_remain_nodata() {
        let json_25 = r#"{
            "source": "alerts.in.ua API",
            "cachedat": "2026-12-28 00:51:24",
            "states": {
                "Львівська область": {"alertnow": false, "changed": "1970-01-01 03:00:00"},
                "Харківська область": {"alertnow": true, "changed": "2026-12-27 23:00:00"}
            }
        }"#;
        let p = UbillingProvider::with_source(UbillingSource::Aiu);
        let resp = parse_ubilling_response(
            json_25,
            UbillingSource::Aiu,
            p.source_info(),
            5,
            FetchOptions::default(),
        )
        .expect("parse aiu");
        assert_eq!(resp.state_for_widget_id("crimea"), TerritoryAlertState::NoData);
        assert_eq!(resp.state_for_widget_id("sevastopol"), TerritoryAlertState::NoData);
        assert_eq!(resp.state_for_widget_id("lviv"), TerritoryAlertState::Clear);
        assert_eq!(resp.state_for_widget_id("kharkiv"), TerritoryAlertState::Alert);
    }

    #[test]
    fn test_ubilling_invalid_json_and_error_isolation() {
        let p = UbillingProvider::new();
        let bad = [
            "{broken json",
            "<html>502 Bad Gateway</html>",
            r#"{"source":"x","states":{}}"#,
            r#"{"source":"x","states":{"Львівська область":{"alertnow":123}}}"#,
        ];
        for raw in bad {
            assert!(matches!(
                parse_ubilling_response(raw, UbillingSource::Default, p.source_info(), 0, FetchOptions::default()),
                Err(ProviderError::InvalidFormat { .. })
            ));
        }

        // One failing variant produces a safe error snapshot without crashing; switching succeeds
        let failing = LocalJsonProvider::simulated_http_error("ubilling:skog", 502);
        let err_snap = fetch_alerts_with_provider(&failing);
        assert!(err_snap.error.is_some());
        assert!(err_snap.states.is_empty());

        let healthy = LocalJsonProvider::from_json_str(
            "ubilling:default",
            "Ubilling · default",
            r#"{"source":"Vadym Klymenko API","states":{"Львівська область":{"alertnow":false,"changed":"2026-12-28 00:10:00"}}}"#,
        );
        let ok_snap = fetch_alerts_with_provider(&healthy);
        assert!(ok_snap.error.is_none());
        assert_eq!(ok_snap.state_for_widget_id("lviv"), TerritoryAlertState::Clear);
    }

    #[test]
    #[ignore]
    fn test_live_all_six_ubilling_variants() {
        let opts = FetchOptions::default();
        let mut ok_count = 0usize;
        for (i, &variant) in UbillingSource::ALL.iter().enumerate() {
            if i > 0 {
                thread::sleep(Duration::from_secs(2));
            }
            let provider = UbillingProvider::with_source(variant);
            match provider.fetch_statuses(opts) {
                Ok(resp) => {
                    ok_count += 1;
                    println!(
                        "[OK] {} | raw={:?} | cachedat={:?} | known_obl={} | active_obl={} | missing={:?} | unmapped={:?}",
                        variant.key(),
                        resp.raw_source_label,
                        resp.timing.source_updated_at,
                        resp.known_count(AdminLevel::Oblast),
                        resp.active_count(AdminLevel::Oblast),
                        resp.missing_oblast_widget_ids(),
                        resp.unmapped_keys
                    );
                    assert!(
                        resp.unmapped_keys.is_empty(),
                        "unmapped keys in {}: {:?}",
                        variant.key(),
                        resp.unmapped_keys
                    );
                    assert_eq!(resp.state_for_widget_id("crimea"), TerritoryAlertState::NoData);
                }
                Err(e) => {
                    println!("[ERR] {} | {e}", variant.key());
                }
            }
        }
        assert!(ok_count >= 1, "expected at least one Ubilling source variant to succeed");
    }
}
