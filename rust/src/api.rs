use serde_json::Value;
use std::collections::HashMap;
use windows::core::PCWSTR;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_OPEN_REQUEST_FLAGS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::config::{log_warn, to_wide_null};
use crate::regions::{neighbors_of, normalize_region_name, region_by_id, resolve_region_by_coords, REGIONS};

const USER_AGENT: &str = "TryvogaWidget/2.0-rs (+https://ubilling.net.ua/aerialalerts/)";
const PRIMARY_PATH: &str = "/aerialalerts/";
const FALLBACK_PATH: &str = "/aerialalerts/?source=aiu";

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
}

pub fn parse_changed_timestamp(raw: &str) -> Option<SimpleDateTime> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let b = s.as_bytes();
    let sep_ok = (b[4] == b'-') && (b[7] == b'-') && (b[10] == b' ' || b[10] == b'T') && (b[13] == b':') && (b[16] == b':');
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
    let ref_dt = now.unwrap_or_else(SimpleDateTime::now_local);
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
    Nearby,
    Clear,
    Error,
}

#[derive(Debug, Clone)]
pub struct AlertSnapshot {
    pub alerts: HashMap<&'static str, bool>,
    pub changed_at: HashMap<&'static str, String>,
    pub fetched_at: Option<SimpleDateTime>,
    pub source: String,
    pub error: Option<String>,
    pub unmapped_keys: Vec<String>,
}

impl AlertSnapshot {
    pub fn error(msg: String) -> Self {
        Self {
            alerts: HashMap::new(),
            changed_at: HashMap::new(),
            fetched_at: None,
            source: String::new(),
            error: Some(msg),
            unmapped_keys: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RegionStatus {
    pub region_id: &'static str,
    pub level: AlertLevel,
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
            nearby_regions: Vec::new(),
            total_active: 0,
            duration_text: String::new(),
            changed_at: String::new(),
            error: Some("Завантаження...".to_string()),
        }
    }
}

pub fn parse_ubilling_payload(raw_json: &str) -> AlertSnapshot {
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return AlertSnapshot::error("Невірний формат JSON".to_string());
    };
    let Some(states) = val.get("states").and_then(|v| v.as_object()) else {
        return AlertSnapshot::error("Невірний формат відповіді API".to_string());
    };
    let mut alerts = HashMap::with_capacity(REGIONS.len());
    let mut changed_at = HashMap::with_capacity(REGIONS.len());
    let mut unmapped = Vec::new();

    for (raw_name, params) in states {
        let Some(obj) = params.as_object() else {
            continue;
        };
        let Some(rid) = normalize_region_name(raw_name) else {
            unmapped.push(raw_name.clone());
            continue;
        };
        let is_alert = obj.get("alertnow").and_then(|v| v.as_bool()).unwrap_or(false);
        alerts.insert(rid, is_alert);
        let ch = obj
            .get("changed")
            .or_else(|| obj.get("last_change"))
            .or_else(|| obj.get("lastchange"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !ch.is_empty() {
            changed_at.insert(rid, ch.to_string());
        }
    }
    for r in REGIONS {
        alerts.entry(r.id).or_insert(false);
    }
    AlertSnapshot {
        alerts,
        changed_at,
        fetched_at: Some(SimpleDateTime::now_local()),
        source: val.get("source").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        error: None,
        unmapped_keys: unmapped,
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
    if snap.error.is_some() && snap.alerts.is_empty() {
        return RegionStatus {
            region_id: rid,
            level: AlertLevel::Error,
            nearby_regions: Vec::new(),
            total_active: 0,
            duration_text: String::new(),
            changed_at: String::new(),
            error: snap.error.clone(),
        };
    }
    let total_active = snap.alerts.values().filter(|&&v| v).count();
    let changed_raw = snap.changed_at.get(rid).cloned().unwrap_or_default();
    let is_alert = *snap.alerts.get(rid).unwrap_or(&false);
    let nearby: Vec<&'static str> = neighbors_of(rid)
        .iter()
        .copied()
        .filter(|nid| *snap.alerts.get(nid).unwrap_or(&false))
        .collect();
    let duration_text = format_duration_uk(&changed_raw, now);

    let level = if is_alert {
        AlertLevel::Alert
    } else if !nearby.is_empty() {
        AlertLevel::Nearby
    } else {
        AlertLevel::Clear
    };

    RegionStatus {
        region_id: rid,
        level,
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

pub fn fetch_alerts() -> AlertSnapshot {
    let mut last_err = String::new();
    for path in [PRIMARY_PATH, FALLBACK_PATH] {
        match winhttp_get("ubilling.net.ua", path, true, 8000) {
            Ok(body) => {
                let snap = parse_ubilling_payload(&body);
                if let Some(ref e) = snap.error {
                    last_err = e.clone();
                    continue;
                }
                if !snap.unmapped_keys.is_empty() {
                    log_warn(&format!("Unmapped API keys: {:?}", snap.unmapped_keys));
                }
                return snap;
            }
            Err(e) => {
                log_warn(&format!("Alert fetch failed for {path}: {e}"));
                last_err = e;
            }
        }
    }
    AlertSnapshot::error(if last_err.is_empty() {
        "Немає з'єднання".to_string()
    } else {
        last_err
    })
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
