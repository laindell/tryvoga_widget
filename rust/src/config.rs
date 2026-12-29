use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

pub const APP_NAME: &str = "TryvogaWidget";
const SHORTCUT_NAME: &str = "Віджет Тривога.lnk";
const RUN_REG_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALID_POPUP_THEMES: &[&str] = &["auto", "transparent", "dark", "light"];
const VALID_LANGUAGES: &[&str] = &["uk", "en"];
const VALID_PROVIDERS: &[&str] = &["ubilling", "alerts_in_ua", "neptun"];
const VALID_SELECTION_MODES: &[&str] = &["auto", "manual"];
const VALID_FALLBACK_PROVIDERS: &[&str] = &["ubilling", "alerts_in_ua", "neptun", "none"];
const VALID_THREAT_SOURCES: &[&str] = &["kpszsu", "war_monitor", "radar_raketaa", "all", "off"];
const MAX_LOG_BYTES: u64 = 512 * 1024;

static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

pub fn get_app_data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Roaming")))
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join(APP_NAME);
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn get_config_path() -> PathBuf {
    get_app_data_dir().join("config.json")
}

pub fn get_log_path() -> PathBuf {
    get_app_data_dir().join("widget.log")
}

pub fn get_events_db_path() -> PathBuf {
    get_app_data_dir().join("events.db")
}

pub fn get_shelters_path() -> PathBuf {
    get_app_data_dir().join("shelters.json")
}

pub fn log_msg(level: &str, msg: &str) {
    let lock = LOG_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock.lock().ok();
    let path = get_log_path();
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let bak = get_app_data_dir().join("widget.log.1");
            let _ = fs::rename(&path, bak);
        }
    }
    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} [{}] {}: {}\r\n",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, level, APP_NAME, msg
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn log_info(msg: &str) {
    log_msg("INFO", msg);
}

pub fn log_warn(msg: &str) {
    log_msg("WARNING", msg);
}

pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn default_region_id() -> String {
    "kyiv_city".to_string()
}
fn default_true() -> bool {
    true
}
fn default_offset_x() -> i32 {
    6
}
fn default_poll_sec() -> u32 {
    15
}
fn default_popup_theme() -> String {
    "auto".to_string()
}
fn default_language() -> String {
    "uk".to_string()
}
fn default_ubilling_source() -> String {
    "default".to_string()
}
fn default_provider() -> String {
    "neptun".to_string()
}
fn default_selection_mode() -> String {
    "auto".to_string()
}
fn default_fallback_provider() -> String {
    "ubilling".to_string()
}
fn default_threat_source() -> String {
    "kpszsu".to_string()
}

pub fn min_poll_interval_for_provider(provider: &str) -> u32 {
    match provider.trim().to_ascii_lowercase().as_str() {
        "neptun" | "ubilling" | "alerts_in_ua" => 10,
        _ => 10,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WidgetConfig {
    #[serde(default = "default_region_id")]
    pub region_id: String,
    #[serde(default = "default_true")]
    pub auto_geo: bool,
    #[serde(default = "default_offset_x")]
    pub offset_x: i32,
    #[serde(default = "default_poll_sec")]
    pub poll_interval_sec: u32,
    #[serde(default)]
    pub sound_enabled: bool,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default)]
    pub detected_city: String,
    #[serde(default = "default_popup_theme")]
    pub popup_theme: String,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_ubilling_source")]
    pub ubilling_source: String,
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default = "default_selection_mode")]
    pub selection_mode: String,
    #[serde(default = "default_fallback_provider")]
    pub fallback_provider: String,
    #[serde(default)]
    pub alerts_in_ua_token: String,
    #[serde(default = "default_true")]
    pub district_detail_overview: bool,
    #[serde(default)]
    pub show_shelters: bool,
    #[serde(default = "default_true")]
    pub show_info_feed: bool,
    #[serde(default = "default_true")]
    pub notify_official_alert: bool,
    #[serde(default = "default_true")]
    pub notify_status_change: bool,
    #[serde(default = "default_true")]
    pub notify_source_error: bool,
    #[serde(default)]
    pub compact_mode: bool,
    #[serde(default = "default_threat_source")]
    pub threat_source: String,
    #[serde(default = "default_true")]
    pub auto_update: bool,
}

impl Default for WidgetConfig {
    fn default() -> Self {
        Self {
            region_id: default_region_id(),
            auto_geo: true,
            offset_x: 6,
            poll_interval_sec: 15,
            sound_enabled: false,
            autostart: false,
            detected_city: String::new(),
            popup_theme: "auto".to_string(),
            collapsed: false,
            language: "uk".to_string(),
            ubilling_source: "default".to_string(),
            provider: default_provider(),
            selection_mode: "auto".to_string(),
            fallback_provider: default_fallback_provider(),
            alerts_in_ua_token: String::new(),
            district_detail_overview: true,
            show_shelters: false,
            show_info_feed: true,
            notify_official_alert: true,
            notify_status_change: true,
            notify_source_error: true,
            compact_mode: false,
            threat_source: default_threat_source(),
            auto_update: true,
        }
    }
}

impl WidgetConfig {
    pub fn load() -> Self {
        let path = get_config_path();
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&raw) {
            Ok(mut cfg) => {
                cfg.sanitize();
                // Migrate legacy plaintext token to DPAPI immediately so secrets never remain on disk
                if !cfg.alerts_in_ua_token.is_empty()
                    && !crate::secret_store::is_protected(&cfg.alerts_in_ua_token)
                {
                    if let Ok(enc) = crate::secret_store::protect_secret(&cfg.alerts_in_ua_token) {
                        cfg.alerts_in_ua_token = enc;
                        cfg.save();
                    }
                }
                cfg
            }
            Err(e) => {
                log_warn(&format!("Failed to parse config ({e}); using defaults"));
                Self::default()
            }
        }
    }

    pub fn sanitize(&mut self) {
        self.offset_x = self.offset_x.clamp(-400, 1200);
        if !VALID_POPUP_THEMES.contains(&self.popup_theme.as_str()) {
            self.popup_theme = "auto".to_string();
        }
        if !VALID_LANGUAGES.contains(&self.language.as_str()) {
            self.language = "uk".to_string();
        }
        self.ubilling_source =
            crate::ubilling_provider::UbillingSource::from_key_or_default(&self.ubilling_source)
                .key()
                .to_string();
        if !VALID_PROVIDERS.contains(&self.provider.as_str()) {
            self.provider = default_provider();
        }
        if !VALID_SELECTION_MODES.contains(&self.selection_mode.as_str()) {
            self.selection_mode = "auto".to_string();
        }
        if !VALID_FALLBACK_PROVIDERS.contains(&self.fallback_provider.as_str()) {
            self.fallback_provider = default_fallback_provider();
        }
        let min_poll = min_poll_interval_for_provider(&self.provider);
        self.poll_interval_sec = self.poll_interval_sec.clamp(min_poll, 300);
        if !VALID_THREAT_SOURCES.contains(&self.threat_source.as_str()) {
            self.threat_source = default_threat_source();
        }
        self.alerts_in_ua_token = self.alerts_in_ua_token.trim().to_string();
    }

    pub fn effective_poll_interval_sec(&self) -> u32 {
        let min_poll = min_poll_interval_for_provider(&self.provider);
        self.poll_interval_sec.clamp(min_poll, 300)
    }

    pub fn set_alerts_in_ua_token(&mut self, plaintext: &str) {
        let trimmed = plaintext
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == '\r' || c == '\n')
            .trim();
        if trimmed.is_empty() {
            self.alerts_in_ua_token.clear();
            return;
        }
        match crate::secret_store::protect_secret(trimmed) {
            Ok(enc) => self.alerts_in_ua_token = enc,
            Err(e) => {
                log_warn(&format!("DPAPI protect failed ({e}); token not saved in plaintext"));
            }
        }
    }

    pub fn effective_alerts_in_ua_token(&self) -> String {
        let local = self.alerts_in_ua_token.trim();
        if !local.is_empty() {
            if let Ok(plain) = crate::secret_store::unprotect_secret(local) {
                if !plain.is_empty() {
                    return plain;
                }
            }
        }
        std::env::var("ALERTS_IN_UA_TOKEN")
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    pub fn has_alerts_in_ua_token(&self) -> bool {
        !self.effective_alerts_in_ua_token().is_empty()
    }

    pub fn is_en(&self) -> bool {
        self.language == "en"
    }

    pub fn save(&self) {
        let path = get_config_path();
        let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        let tmp = dir.join("cfg_tmp.json");
        let mut to_save = self.clone();
        if !to_save.alerts_in_ua_token.is_empty()
            && !crate::secret_store::is_protected(&to_save.alerts_in_ua_token)
        {
            match crate::secret_store::protect_secret(&to_save.alerts_in_ua_token) {
                Ok(enc) => to_save.alerts_in_ua_token = enc,
                Err(e) => {
                    log_warn(&format!("Refusing to save unprotected API token: {e}"));
                    to_save.alerts_in_ua_token.clear();
                }
            }
        }
        match serde_json::to_string_pretty(&to_save) {
            Ok(data) => {
                if fs::write(&tmp, data).is_ok() {
                    let _ = fs::rename(&tmp, &path).or_else(|_| {
                        let _ = fs::remove_file(&path);
                        fs::rename(&tmp, &path)
                    });
                }
            }
            Err(e) => log_warn(&format!("Failed to serialize config: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_backward_compat_and_dpapi_protection() {
        let legacy_json = r#"{
            "region_id": "rivne",
            "auto_geo": false,
            "offset_x": 6,
            "poll_interval_sec": 5,
            "sound_enabled": false,
            "autostart": true,
            "detected_city": "Varash",
            "popup_theme": "auto",
            "collapsed": false,
            "language": "uk",
            "ubilling_source": "default",
            "provider": "ubilling",
            "selection_mode": "auto",
            "fallback_provider": "neptun",
            "alerts_in_ua_token": ""
        }"#;
        let mut cfg: WidgetConfig = serde_json::from_str(legacy_json).expect("legacy config parses");
        cfg.sanitize();
        assert_eq!(cfg.region_id, "rivne");
        assert_eq!(cfg.poll_interval_sec, 10); // clamped to provider minimum
        assert!(cfg.district_detail_overview);
        assert!(cfg.show_info_feed);
        assert!(!cfg.show_shelters);
        assert!(cfg.notify_official_alert);
        assert!(cfg.notify_status_change);
        assert!(cfg.notify_source_error);
        assert!(!cfg.compact_mode);

        let secret = "my-super-secret-aiu-token-42";
        cfg.set_alerts_in_ua_token(secret);
        assert!(crate::secret_store::is_protected(&cfg.alerts_in_ua_token));
        let serialized = serde_json::to_string(&cfg).unwrap();
        assert!(!serialized.contains(secret));
        assert_eq!(cfg.effective_alerts_in_ua_token(), secret);
    }
}

pub fn read_clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let mut out = None;
        if let Ok(hmem) = GetClipboardData(CF_UNICODETEXT) {
            let hglobal = windows::Win32::Foundation::HGLOBAL(hmem.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while len < 512 && *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let text = String::from_utf16_lossy(slice).trim().to_string();
                if !text.is_empty() {
                    out = Some(text);
                }
                let _ = GlobalUnlock(hglobal);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

pub fn get_startup_shortcut_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("AppData").join("Roaming")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Startup")
        .join(SHORTCUT_NAME)
}

fn remove_legacy_startup_shortcut() {
    let lnk = get_startup_shortcut_path();
    if lnk.exists() {
        let _ = fs::remove_file(&lnk);
    }
}

pub fn is_autostart_enabled() -> bool {
    let sub = to_wide_null(RUN_REG_PATH);
    let val = to_wide_null(APP_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut kind = 0u32;
        let mut size = 0u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            Some(&mut kind as *mut u32 as *mut _),
            None,
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok
    }
}

pub fn set_autostart(enabled: bool) -> bool {
    // Remove legacy Startup folder shortcut so Task Manager reads PE metadata directly from Run key
    remove_legacy_startup_shortcut();
    let sub = to_wide_null(RUN_REG_PATH);
    let val = to_wide_null(APP_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_SET_VALUE, &mut hkey).is_err() {
            return false;
        }
        let ok = if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = format!("\"{}\"", exe.display());
                let wide = to_wide_null(&cmd);
                let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                RegSetValueExW(hkey, PCWSTR(val.as_ptr()), 0, REG_SZ, Some(bytes)).is_ok()
            } else {
                false
            }
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(val.as_ptr()));
            true
        };
        let _ = RegCloseKey(hkey);
        let _ = PWSTR::null();
        ok
    }
}
