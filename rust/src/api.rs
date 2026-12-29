use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

use crate::alerts_in_ua_provider::AlertsInUaProvider;
use crate::config::{log_warn, to_wide_null, WidgetConfig};
use crate::neptun_provider::NeptunProvider;
use crate::provider::{
    AlertProvider, FetchOptions, ProviderResponse, ProviderSourceInfo, TerritoryAlertState,
};
use crate::provider_manager::{
    FreshnessPolicy, ManagedFetchResult, ProviderManager, ProviderManagerConfig,
    ProviderSelectionMode, StatusConflict,
};
use crate::regions::{neighbors_of, normalize_region_name, region_by_id, resolve_region_by_coords, REGIONS};
use crate::ubilling_provider::{parse_ubilling_response, UbillingProvider, UbillingSource};

const USER_AGENT: &str = "TryvogaWidget/2.0-rs (+https://ubilling.net.ua/aerialalerts/)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimpleDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl SimpleDateTime {
    pub fn now_local() -> Self {
        let st: SYSTEMTIME = unsafe { GetLocalTime() };
        Self {
            year: st.wYear as i32,
            month: st.wMonth as u32,
            day: st.wDay as u32,
            hour: st.wHour as u32,
            minute: st.wMinute as u32,
            second: st.wSecond as u32,
        }
    }

    pub fn now_utc() -> Self {
        let st: SYSTEMTIME = unsafe { GetSystemTime() };
        Self {
            year: st.wYear as i32,
            month: st.wMonth as u32,
            day: st.wDay as u32,
            hour: st.wHour as u32,
            minute: st.wMinute as u32,
            second: st.wSecond as u32,
        }
    }

    pub fn format_hhmm(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn format_iso(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// Convert civil date/time to seconds since Unix epoch (Howard Hinnant algorithm).
    pub fn to_epoch_seconds(&self) -> i64 {
        let y = self.year as i64 - if self.month <= 2 { 1 } else { 0 };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u64;
        let m = self.month as u64;
        let d = self.day as u64;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146097 + doe as i64 - 719468;
        days * 86400 + self.hour as i64 * 3600 + self.minute as i64 * 60 + self.second as i64
    }

    /// Convert Unix epoch seconds back to civil date/time (inverse Howard Hinnant algorithm).
    pub fn from_epoch_seconds(epoch: i64) -> Self {
        let days = epoch.div_euclid(86400);
        let sod = epoch.rem_euclid(86400);
        let z = days + 719468;
        let era = if z >= 0 { z } else { z - 146096 } / 146097;
        let doe = (z - era * 146097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
        Self {
            year,
            month: m,
            day: d,
            hour: (sod / 3600) as u32,
            minute: ((sod % 3600) / 60) as u32,
            second: (sod % 60) as u32,
        }
    }
}

pub fn local_utc_offset_seconds() -> i64 {
    SimpleDateTime::now_local().to_epoch_seconds() - SimpleDateTime::now_utc().to_epoch_seconds()
}

pub fn parse_iso_to_local(raw: &str, local_utc_offset_sec: i64) -> Option<SimpleDateTime> {
    let dt = parse_changed_timestamp(raw)?;
    let s = raw.trim();
    if s.len() <= 19 {
        return Some(dt);
    }
    let mut tail = s[19..].trim_start();
    if let Some(rest) = tail.strip_prefix('.') {
        let digits_end = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        tail = rest[digits_end..].trim_start();
    }
    if tail.is_empty() {
        return Some(dt);
    }
    if tail.starts_with('Z') || tail.starts_with('z') {
        return Some(SimpleDateTime::from_epoch_seconds(
            dt.to_epoch_seconds() + local_utc_offset_sec,
        ));
    }
    let sign = if tail.starts_with('+') {
        1i64
    } else if tail.starts_with('-') {
        -1i64
    } else {
        return Some(dt);
    };
    let rest = &tail[1..];
    let hh: i64 = rest.get(0..2)?.parse().ok()?;
    let mm: i64 = if rest.get(2..3) == Some(":") {
        rest.get(3..5)?.parse().ok()?
    } else {
        rest.get(2..4).and_then(|v| v.parse().ok()).unwrap_or(0)
    };
    let src_off = sign * (hh * 3600 + mm * 60);
    Some(SimpleDateTime::from_epoch_seconds(
        dt.to_epoch_seconds() + local_utc_offset_sec - src_off,
    ))
}

pub fn parse_changed_timestamp(raw: &str) -> Option<SimpleDateTime> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let b = s.as_bytes();
    let sep_ok = (b[4] == b'-' || b[4] == b'/')
        && (b[7] == b'-' || b[7] == b'/')
        && (b[10] == b' ' || b[10] == b'T')
        && (b[13] == b':')
        && (b[16] == b':');
    if !sep_ok {
        return None;
    }
    let year: i32 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    let hour: u32 = s[11..13].parse().ok()?;
    let minute: u32 = s[14..16].parse().ok()?;
    let second: u32 = s[17..19].parse().ok()?;
    Some(SimpleDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    })
}

pub fn format_duration_lang(raw_changed: &str, now: Option<SimpleDateTime>, en: bool) -> String {
    let Some(dt) = parse_changed_timestamp(raw_changed) else {
        return String::new();
    };
    let trimmed = raw_changed.trim();
    let is_utc = trimmed.ends_with('Z')
        || trimmed.ends_with('z')
        || trimmed.ends_with("+0000")
        || trimmed.ends_with("+00:00");
    let ref_dt = now.unwrap_or_else(|| {
        if is_utc {
            SimpleDateTime::now_utc()
        } else {
            SimpleDateTime::now_local()
        }
    });
    let delta_sec = ref_dt.to_epoch_seconds() - dt.to_epoch_seconds();
    if delta_sec < 0 {
        return if en { "just now" } else { "щойно" }.to_string();
    }
    let minutes = delta_sec / 60;
    if minutes < 1 {
        return if en { "<1m" } else { "<1 хв" }.to_string();
    }
    if minutes < 60 {
        return if en { format!("{minutes}m") } else { format!("{minutes} хв") };
    }
    let hours = minutes / 60;
    let rem_min = minutes % 60;
    if hours < 24 {
        if en {
            return if rem_min > 0 { format!("{hours}h {rem_min}m") } else { format!("{hours}h") };
        }
        return if rem_min > 0 { format!("{hours} год {rem_min} хв") } else { format!("{hours} год") };
    }
    let days = hours / 24;
    if en { format!("{days}d") } else { format!("{days} дн") }
}

pub fn format_duration_uk(raw_changed: &str, now: Option<SimpleDateTime>) -> String {
    format_duration_lang(raw_changed, now, false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertLevel {
    Alert,
    Warning,
    Nearby,
    Uncertain,
    Clear,
    NoData,
    Error,
}

#[derive(Debug, Clone)]
pub struct AlertSnapshot {
    pub alerts: HashMap<&'static str, bool>,
    pub states: HashMap<&'static str, TerritoryAlertState>,
    pub changed_at: HashMap<&'static str, String>,
    pub fetched_at: Option<SimpleDateTime>,
    pub last_success_at: Option<SimpleDateTime>,
    pub source: String,
    pub active_source_label: String,
    pub used_fallback: bool,
    pub source_error_note: Option<String>,
    pub conflicts: Vec<StatusConflict>,
    pub source_info: Option<ProviderSourceInfo>,
    pub provider_response: Option<ProviderResponse>,
    pub rate_limit_retry_after_sec: Option<u64>,
    pub error: Option<String>,
    pub unmapped_keys: Vec<String>,
}

impl AlertSnapshot {
    pub fn error(msg: String) -> Self {
        Self {
            alerts: HashMap::new(),
            states: HashMap::new(),
            changed_at: HashMap::new(),
            fetched_at: None,
            last_success_at: None,
            source: String::new(),
            active_source_label: String::new(),
            used_fallback: false,
            source_error_note: Some(msg.clone()),
            conflicts: Vec::new(),
            source_info: None,
            provider_response: None,
            rate_limit_retry_after_sec: None,
            error: Some(msg),
            unmapped_keys: Vec::new(),
        }
    }

    pub fn from_provider_response(resp: ProviderResponse) -> Self {
        let mut alerts = HashMap::new();
        let mut states = HashMap::new();
        let mut changed_at = HashMap::new();

        for info in REGIONS {
            let Some(rec) = resp.record_for_widget_id(info.id) else {
                continue;
            };
            states.insert(info.id, rec.state);
            match rec.state {
                TerritoryAlertState::Alert | TerritoryAlertState::PartialAlert | TerritoryAlertState::Warning => {
                    alerts.insert(info.id, true);
                }
                TerritoryAlertState::Clear => {
                    alerts.insert(info.id, false);
                }
                // Explicit null/no_data/uncertain must NEVER be added to `alerts` as false
                TerritoryAlertState::NoData | TerritoryAlertState::Uncertain => {}
            }
            if let Some(ref ch) = rec.changed_at {
                changed_at.insert(info.id, ch.clone());
            }
        }

        let source_label = resp
            .raw_source_label
            .clone()
            .unwrap_or_else(|| resp.source.display_name.clone());
        let fetched_at = Some(resp.timing.fetched_at);
        let unmapped_keys = resp.unmapped_keys.clone();
        let source_info = Some(resp.source.clone());

        Self {
            alerts,
            states,
            changed_at,
            fetched_at,
            last_success_at: fetched_at,
            source: source_label.clone(),
            active_source_label: source_label,
            used_fallback: false,
            source_error_note: None,
            conflicts: Vec::new(),
            source_info,
            provider_response: Some(resp),
            rate_limit_retry_after_sec: None,
            error: None,
            unmapped_keys,
        }
    }

    pub fn from_managed_result(res: ManagedFetchResult) -> Self {
        let active_label = res.active_source_label.clone();
        let used_fallback = res.used_fallback;
        let last_success_at = res.last_success_at;
        let primary_err = res.primary_error.clone();
        let conflicts = res.conflicts.conflicts.clone();
        let first_err = res.errors.first().map(|(_, e)| e.clone());

        if let Some(resp) = res.response {
            let mut snap = Self::from_provider_response(resp);
            if !active_label.is_empty() {
                snap.active_source_label = active_label;
            }
            snap.used_fallback = used_fallback;
            snap.last_success_at = last_success_at.or(snap.fetched_at);
            snap.source_error_note = primary_err.map(|e| e.user_message(false));
            snap.conflicts = conflicts;
            snap
        } else {
            let err_opt = primary_err.or(first_err);
            let msg = err_opt
                .as_ref()
                .map(|e| e.user_message(false))
                .unwrap_or_else(|| "Усі джерела недоступні".to_string());
            let mut snap = Self::error(msg);
            snap.last_success_at = last_success_at;
            snap.used_fallback = used_fallback;
            snap.rate_limit_retry_after_sec = err_opt.and_then(|e| e.retry_after_sec());
            snap.conflicts = conflicts;
            snap
        }
    }

    /// Returns explicit state for a widget region ID, or `NoData` if absent (never `Clear`).
    pub fn state_for_widget_id(&self, widget_id: &str) -> TerritoryAlertState {
        self.states
            .get(widget_id)
            .copied()
            .unwrap_or(TerritoryAlertState::NoData)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NearbyThreatKind {
    None,
    Yellow,
    Orange,
    Red,
}

impl NearbyThreatKind {
    pub fn accent_color(self, is_light: bool) -> crate::theme_sync::Rgba {
        use crate::theme_sync::Rgba;
        match (self, is_light) {
            (Self::Yellow, false) => Rgba::hex(0xf2c14e, 1.0),
            (Self::Yellow, true) => Rgba::hex(0xb7791f, 1.0),
            (Self::Red, false) => Rgba::hex(0xf06a56, 1.0),
            (Self::Red, true) => Rgba::hex(0xc43628, 1.0),
            (Self::Orange | Self::None, false) => Rgba::hex(0xf29346, 1.0),
            (Self::Orange | Self::None, true) => Rgba::hex(0xc25e1a, 1.0),
        }
    }

    pub fn tint_rgb_hex(self, is_light: bool) -> u32 {
        match (self, is_light) {
            (Self::Yellow, false) => 0xf2c14e,
            (Self::Yellow, true) => 0xd99b16,
            (Self::Red, false) => 0xeb4840,
            (Self::Red, true) => 0xd93829,
            (Self::Orange | Self::None, false) => 0xf58634,
            (Self::Orange | Self::None, true) => 0xe06c24,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RegionStatus {
    pub region_id: &'static str,
    pub level: AlertLevel,
    pub nearby_threat: NearbyThreatKind,
    pub nearby_regions: Vec<&'static str>,
    pub total_active: usize,
    pub duration_text: String,
    pub changed_at: String,
    pub error: Option<String>,
}

impl RegionStatus {
    pub fn loading(region_id: &'static str) -> Self {
        Self {
            region_id,
            level: AlertLevel::Error,
            nearby_threat: NearbyThreatKind::None,
            nearby_regions: Vec::new(),
            total_active: 0,
            duration_text: String::new(),
            changed_at: String::new(),
            error: Some("Завантаження...".to_string()),
        }
    }
}

pub fn parse_ubilling_payload(raw_json: &str) -> AlertSnapshot {
    let provider = UbillingProvider::new();
    match parse_ubilling_response(
        raw_json,
        UbillingSource::Default,
        provider.source_info(),
        0,
        FetchOptions::default(),
    ) {
        Ok(resp) => AlertSnapshot::from_provider_response(resp),
        Err(e) => AlertSnapshot::error(e.user_message(false)),
    }
}

pub fn evaluate_region_status(
    region_id: &str,
    snapshot: Option<&AlertSnapshot>,
    now: Option<SimpleDateTime>,
) -> RegionStatus {
    let rid = region_by_id(region_id).map(|r| r.id).unwrap_or("kyiv_city");
    let Some(snap) = snapshot else {
        return RegionStatus::loading(rid);
    };
    if snap.error.is_some() && snap.states.is_empty() && snap.alerts.is_empty() {
        return RegionStatus {
            region_id: rid,
            level: AlertLevel::Error,
            nearby_threat: NearbyThreatKind::None,
            nearby_regions: Vec::new(),
            total_active: 0,
            duration_text: String::new(),
            changed_at: String::new(),
            error: snap.error.clone(),
        };
    }
    let total_active = snap
        .states
        .values()
        .filter(|s| s.is_active_threat())
        .count();
    let changed_raw = snap.changed_at.get(rid).cloned().unwrap_or_default();
    let own_state = snap.state_for_widget_id(rid);
    let nearby: Vec<&'static str> = neighbors_of(rid)
        .iter()
        .copied()
        .filter(|nid| snap.state_for_widget_id(nid).is_active_threat())
        .collect();
    let duration_text = format_duration_uk(&changed_raw, now);

    // Strictly forbid turning missing data (NoData) or conflicting data (Uncertain) into Clear
    let level = match own_state {
        TerritoryAlertState::Alert | TerritoryAlertState::PartialAlert => AlertLevel::Alert,
        TerritoryAlertState::Warning => AlertLevel::Warning,
        TerritoryAlertState::Uncertain => AlertLevel::Uncertain,
        TerritoryAlertState::Clear if !nearby.is_empty() => AlertLevel::Nearby,
        TerritoryAlertState::Clear => AlertLevel::Clear,
        TerritoryAlertState::NoData => AlertLevel::NoData,
    };

    let nearby_threat = if own_state == TerritoryAlertState::Clear && !nearby.is_empty() {
        let mut has_red = false;
        let mut has_orange = false;
        let mut has_yellow = false;
        for &nid in &nearby {
            match snap.state_for_widget_id(nid) {
                TerritoryAlertState::Alert => has_red = true,
                TerritoryAlertState::PartialAlert => has_orange = true,
                TerritoryAlertState::Warning => has_yellow = true,
                _ => {}
            }
        }
        if has_red {
            NearbyThreatKind::Red
        } else if has_orange {
            NearbyThreatKind::Orange
        } else if has_yellow {
            NearbyThreatKind::Yellow
        } else {
            NearbyThreatKind::None
        }
    } else {
        NearbyThreatKind::None
    };

    RegionStatus {
        region_id: rid,
        level,
        nearby_threat,
        nearby_regions: nearby,
        total_active,
        duration_text,
        changed_at: changed_raw,
        error: snap.error.clone(),
    }
}

fn winhttp_get(host: &str, path: &str, https: bool, timeout_ms: i32) -> Result<String, String> {
    let ua = to_wide_null(USER_AGENT);
    let host_w = to_wide_null(host);
    let path_w = to_wide_null(path);
    let verb_w = to_wide_null("GET");
    let accept_hdr = to_wide_null("Accept: application/json\r\n");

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
        let _ = WinHttpSetTimeouts(session, timeout_ms, timeout_ms, timeout_ms, timeout_ms);
        let port = if https { 443u16 } else { 80u16 };
        let conn = WinHttpConnect(session, PCWSTR(host_w.as_ptr()), port, 0);
        if conn.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpConnect failed".to_string());
        }
        let flags = if https { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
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
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("WinHttpOpenRequest failed".to_string());
        }
        let send_ok = WinHttpSendRequest(
            req,
            Some(&accept_hdr[..accept_hdr.len() - 1]),
            None,
            0,
            0,
            0,
        )
        .is_ok();
        let recv_ok = send_ok && WinHttpReceiveResponse(req, std::ptr::null_mut()).is_ok();
        if !recv_ok {
            let _ = WinHttpCloseHandle(req);
            let _ = WinHttpCloseHandle(conn);
            let _ = WinHttpCloseHandle(session);
            return Err("HTTP запит не вдався".to_string());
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
            let mut chunk = vec![0u8; avail as usize];
            let mut read = 0u32;
            if WinHttpReadData(req, chunk.as_mut_ptr() as *mut _, avail, &mut read).is_err() || read == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..read as usize]);
        }

        let _ = WinHttpCloseHandle(req);
        let _ = WinHttpCloseHandle(conn);
        let _ = WinHttpCloseHandle(session);

        String::from_utf8(out).map_err(|_| "Невірне UTF-8 кодування відповіді".to_string())
    }
}

pub fn fetch_alerts_with_provider(provider: &dyn AlertProvider) -> AlertSnapshot {
    match provider.fetch_statuses(FetchOptions::default()) {
        Ok(resp) => AlertSnapshot::from_provider_response(resp),
        Err(err) => {
            log_warn(&format!("Provider ({}) fetch failed: {err}", provider.source_info().id));
            let mut snap = AlertSnapshot::error(err.user_message(false));
            snap.rate_limit_retry_after_sec = err.retry_after_sec();
            snap.source_info = Some(provider.source_info());
            snap
        }
    }
}

pub fn fetch_alerts_for_source(source_key: &str) -> AlertSnapshot {
    let provider = UbillingProvider::from_source_key(source_key);
    fetch_alerts_with_provider(&provider)
}

static AIU_PROVIDER_CACHE: OnceLock<Mutex<Option<(String, Arc<AlertsInUaProvider>)>>> = OnceLock::new();
static NEPTUN_PROVIDER_CACHE: OnceLock<Arc<NeptunProvider>> = OnceLock::new();
static PROVIDER_MANAGER_CACHE: OnceLock<Mutex<ProviderManager>> = OnceLock::new();

fn cached_aiu_provider(token: &str) -> Option<Arc<AlertsInUaProvider>> {
    let trimmed = token.trim().to_string();
    let cache_mutex = AIU_PROVIDER_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache_mutex.lock().ok()?;
    let needs_new = guard
        .as_ref()
        .map(|(tok, _)| tok != &trimmed)
        .unwrap_or(true);
    if needs_new {
        *guard = Some((trimmed.clone(), Arc::new(AlertsInUaProvider::new(trimmed))));
    }
    guard.as_ref().map(|(_, p)| Arc::clone(p))
}

fn cached_neptun_provider() -> Arc<NeptunProvider> {
    Arc::clone(NEPTUN_PROVIDER_CACHE.get_or_init(|| Arc::new(NeptunProvider::new())))
}

pub fn fetch_alerts_managed(cfg: &WidgetConfig) -> AlertSnapshot {
    let mode = ProviderSelectionMode::from_key_or_default(&cfg.selection_mode);
    // In Auto mode with sub-oblast district overview enabled, prefer district-capable NEPTUN
    // over oblast-only Ubilling so partial oblast alerts highlight only alerted raions.
    let (primary_id, fallback_id) = if mode == ProviderSelectionMode::Auto
        && cfg.district_detail_overview
        && cfg.provider == "ubilling"
        && cfg.fallback_provider == "neptun"
    {
        ("neptun".to_string(), Some("ubilling".to_string()))
    } else {
        let fb = if cfg.fallback_provider == "none" || cfg.fallback_provider == cfg.provider {
            None
        } else {
            Some(cfg.fallback_provider.clone())
        };
        (cfg.provider.clone(), fb)
    };
    let mgr_cfg = ProviderManagerConfig {
        mode,
        primary_id: primary_id.clone(),
        fallback_id,
        freshness: FreshnessPolicy::default(),
    };

    let mgr_mutex = PROVIDER_MANAGER_CACHE
        .get_or_init(|| Mutex::new(ProviderManager::new(ProviderManagerConfig::default())));
    let mut mgr = match mgr_mutex.lock() {
        Ok(g) => g,
        Err(_) => return AlertSnapshot::error("Provider manager lock error".to_string()),
    };

    mgr.set_config(mgr_cfg);
    mgr.register_with_id(
        "ubilling",
        Arc::new(UbillingProvider::from_source_key(&cfg.ubilling_source)),
    );
    mgr.register_with_id("neptun", cached_neptun_provider());
    let token = cfg.effective_alerts_in_ua_token();
    if !token.is_empty() || cfg.provider == "alerts_in_ua" || cfg.fallback_provider == "alerts_in_ua" {
        if let Some(aiu) = cached_aiu_provider(&token) {
            mgr.register_with_id("alerts_in_ua", aiu);
        }
    }

    let res = mgr.fetch(FetchOptions::default());
    if let Some(ref pe) = res.primary_error {
        if res.used_fallback {
            log_warn(&format!(
                "Primary provider '{primary_id}' failed ({pe}); switched to fallback '{}'",
                res.active_provider_id.as_deref().unwrap_or("?")
            ));
        }
    }
    AlertSnapshot::from_managed_result(res)
}

pub fn fetch_alerts_for_config(provider_key: &str, ubilling_source: &str, aiu_token: &str) -> AlertSnapshot {
    if provider_key == "neptun" {
        let provider = cached_neptun_provider();
        return fetch_alerts_with_provider(provider.as_ref());
    }
    if provider_key == "alerts_in_ua" {
        let Some(provider) = cached_aiu_provider(aiu_token) else {
            return AlertSnapshot::error("Alerts.in.ua provider unavailable".to_string());
        };
        return fetch_alerts_with_provider(provider.as_ref());
    }
    fetch_alerts_for_source(ubilling_source)
}

pub fn fetch_alerts() -> AlertSnapshot {
    fetch_alerts_for_source("default")
}

#[derive(Debug, Clone)]
pub struct GeoResult {
    pub region_id: Option<&'static str>,
    pub city: String,
    pub in_ukraine: bool,
    pub error: Option<String>,
}

fn build_geo(cc: &str, region_name: &str, city: &str, lat: Option<f64>, lon: Option<f64>) -> GeoResult {
    if !cc.eq_ignore_ascii_case("UA") {
        let label = if !city.is_empty() { city } else { cc };
        return GeoResult {
            region_id: None,
            city: label.to_string(),
            in_ukraine: false,
            error: Some(format!("IP поза Україною ({label})")),
        };
    }
    let mut rid = None;
    if let (Some(la), Some(lo)) = (lat, lon) {
        rid = Some(resolve_region_by_coords(la, lo));
    }
    if rid.is_none() && !region_name.is_empty() {
        rid = normalize_region_name(region_name);
    }
    if rid.is_none() && !city.is_empty() {
        rid = normalize_region_name(city);
    }
    let final_city = if !city.is_empty() {
        city.to_string()
    } else {
        rid.and_then(region_by_id).map(|r| r.short_name.to_string()).unwrap_or_default()
    };
    GeoResult {
        region_id: rid,
        city: final_city,
        in_ukraine: true,
        error: None,
    }
}

pub fn detect_geolocation() -> GeoResult {
    // 1. ipwho.is
    if let Ok(body) = winhttp_get("ipwho.is", "/", true, 5000) {
        if let Ok(d) = serde_json::from_str::<Value>(&body) {
            if d.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
                return build_geo(
                    d.get("country_code").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("region").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("city").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("latitude").and_then(|v| v.as_f64()),
                    d.get("longitude").and_then(|v| v.as_f64()),
                );
            }
        }
    }
    // 2. ipapi.co
    if let Ok(body) = winhttp_get("ipapi.co", "/json/", true, 5000) {
        if let Ok(d) = serde_json::from_str::<Value>(&body) {
            if d.get("error").is_none() {
                return build_geo(
                    d.get("country_code").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("region").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("city").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("latitude").and_then(|v| v.as_f64()),
                    d.get("longitude").and_then(|v| v.as_f64()),
                );
            }
        }
    }
    // 3. ip-api.com
    if let Ok(body) = winhttp_get(
        "ip-api.com",
        "/json/?fields=status,countryCode,regionName,city,lat,lon",
        false,
        5000,
    ) {
        if let Ok(d) = serde_json::from_str::<Value>(&body) {
            if d.get("status").and_then(|v| v.as_str()) == Some("success") {
                return build_geo(
                    d.get("countryCode").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("regionName").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("city").and_then(|v| v.as_str()).unwrap_or(""),
                    d.get("lat").and_then(|v| v.as_f64()),
                    d.get("lon").and_then(|v| v.as_f64()),
                );
            }
        }
    }
    GeoResult {
        region_id: None,
        city: String::new(),
        in_ukraine: false,
        error: Some("Не вдалося визначити геолокацію".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_slash_and_millis_timestamps() {
        let dt_slash = parse_changed_timestamp("2026/12/29 20:52:55 +0000")
            .expect("should parse slash timestamp");
        assert_eq!(dt_slash.year, 2026);
        assert_eq!(dt_slash.month, 12);
        assert_eq!(dt_slash.day, 29);
        assert_eq!(dt_slash.hour, 20);
        assert_eq!(dt_slash.minute, 52);
        assert_eq!(dt_slash.second, 55);

        let local_slash = parse_iso_to_local("2026/12/29 20:52:55 +0000", 7200)
            .expect("should convert slash UTC timestamp to local");
        assert_eq!(local_slash.hour, 22);
        assert_eq!(local_slash.minute, 52);
        assert_eq!(local_slash.second, 55);

        let local_millis = parse_iso_to_local("2024-05-20T09:31:37.000Z", 10800)
            .expect("should convert fractional-second Z timestamp to local");
        assert_eq!(local_millis.year, 2024);
        assert_eq!(local_millis.month, 5);
        assert_eq!(local_millis.day, 20);
        assert_eq!(local_millis.hour, 12);
        assert_eq!(local_millis.minute, 31);
        assert_eq!(local_millis.second, 37);

        let now_utc = SimpleDateTime {
            year: 2026,
            month: 12,
            day: 29,
            hour: 21,
            minute: 0,
            second: 0,
        };
        let dur = format_duration_lang("2026/12/29 20:52:55 +0000", Some(now_utc), true);
        assert_eq!(dur, "7m");
    }
}
