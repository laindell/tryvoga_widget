//! Background polling, exponential backoff, freshness-gated caching,
//! provider connection probing, and native Windows tray notifications.
//!
//! Safety guarantees:
//! - WebSockets are strictly disallowed for administrative-only feeds and any
//!   telemetry/route stream (`is_websocket_allowed` returns `false` for all
//!   current providers).
//! - Stale cached snapshots are NEVER returned as current data.
//! - Siren audio plays strictly for verified `EventReliability::Official` alerts,
//!   never for unconfirmed or informational feed messages.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_INFO, NIIF_ERROR, NIIF_INFO, NIIF_NOSOUND, NIM_MODIFY, NOTIFYICONDATAW,
};

use crate::alerts_in_ua_provider::AlertsInUaProvider;
use crate::api::{AlertLevel, AlertSnapshot, RegionStatus, SimpleDateTime};
use crate::config::WidgetConfig;
use crate::event_feed::EventReliability;
use crate::neptun_provider::NeptunProvider;
use crate::provider::{AlertProvider, FetchOptions};
use crate::regions::region_by_id;
use crate::ubilling_provider::UbillingProvider;

const ERROR_NOTIFY_COOLDOWN_SEC: u64 = 300;
const MIN_POLL_SEC: u32 = 10;
const MAX_POLL_SEC: u32 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTransportMode {
    Polling,
    WebSocketIfAllowed,
}

/// Strictly forbids WebSocket streams for telemetry/route providers.
/// Current official providers (`neptun`, `ubilling`, `alerts_in_ua`) use HTTPS polling only.
pub fn is_websocket_allowed(provider_id: &str) -> bool {
    match provider_id.trim().to_ascii_lowercase().as_str() {
        "neptun" | "ubilling" | "alerts_in_ua" => false,
        _ => false,
    }
}

pub fn effective_transport_mode(provider_id: &str, preferred: SyncTransportMode) -> SyncTransportMode {
    if preferred == SyncTransportMode::WebSocketIfAllowed && is_websocket_allowed(provider_id) {
        SyncTransportMode::WebSocketIfAllowed
    } else {
        SyncTransportMode::Polling
    }
}

#[derive(Debug, Clone)]
pub struct ProviderProbeStatus {
    pub id: String,
    pub display_name: String,
    pub ok: bool,
    pub neutral: bool,
    pub latency_ms: Option<u64>,
    pub detail: String,
    pub checked_at: SimpleDateTime,
}

/// Runs live connectivity checks against every configured provider.
pub fn probe_all_providers(cfg: &WidgetConfig) -> Vec<ProviderProbeStatus> {
    let en = cfg.is_en();
    let opts = FetchOptions {
        connect_timeout_ms: 4_000,
        request_timeout_ms: 6_000,
        ..FetchOptions::default()
    };
    let mut out = Vec::with_capacity(4);

    // 1. NEPTUN
    let nep = NeptunProvider::new();
    let checked = SimpleDateTime::now_local();
    match nep.fetch_statuses(opts) {
        Ok(resp) => out.push(ProviderProbeStatus {
            id: "neptun".to_string(),
            display_name: "NEPTUN".to_string(),
            ok: true,
            neutral: false,
            latency_ms: Some(resp.timing.latency_ms),
            detail: if en {
                format!("OK · {} ms", resp.timing.latency_ms)
            } else {
                format!("ОК · {} мс", resp.timing.latency_ms)
            },
            checked_at: checked,
        }),
        Err(e) => out.push(ProviderProbeStatus {
            id: "neptun".to_string(),
            display_name: "NEPTUN".to_string(),
            ok: false,
            neutral: false,
            latency_ms: None,
            detail: e.user_message(en),
            checked_at: checked,
        }),
    }

    // 2. Ubilling
    let ub = UbillingProvider::from_source_key(&cfg.ubilling_source);
    let checked = SimpleDateTime::now_local();
    match ub.fetch_statuses(opts) {
        Ok(resp) => out.push(ProviderProbeStatus {
            id: "ubilling".to_string(),
            display_name: "Ubilling".to_string(),
            ok: true,
            neutral: false,
            latency_ms: Some(resp.timing.latency_ms),
            detail: if en {
                format!("OK · {} ms", resp.timing.latency_ms)
            } else {
                format!("ОК · {} мс", resp.timing.latency_ms)
            },
            checked_at: checked,
        }),
        Err(e) => out.push(ProviderProbeStatus {
            id: "ubilling".to_string(),
            display_name: "Ubilling".to_string(),
            ok: false,
            neutral: false,
            latency_ms: None,
            detail: e.user_message(en),
            checked_at: checked,
        }),
    }

    // 3. Alerts.in.ua (only probe network if token is configured)
    let token = cfg.effective_alerts_in_ua_token();
    let checked = SimpleDateTime::now_local();
    if token.is_empty() {
        out.push(ProviderProbeStatus {
            id: "alerts_in_ua".to_string(),
            display_name: "Alerts.in.ua".to_string(),
            ok: false,
            neutral: true,
            latency_ms: None,
            detail: if en {
                "no token".to_string()
            } else {
                "без токена".to_string()
            },
            checked_at: checked,
        });
    } else {
        let aiu = AlertsInUaProvider::new(token);
        match aiu.fetch_statuses(opts) {
            Ok(resp) => out.push(ProviderProbeStatus {
                id: "alerts_in_ua".to_string(),
                display_name: "Alerts.in.ua".to_string(),
                ok: true,
                neutral: false,
                latency_ms: Some(resp.timing.latency_ms),
                detail: if en {
                    format!("OK · {} ms", resp.timing.latency_ms)
                } else {
                    format!("ОК · {} мс", resp.timing.latency_ms)
                },
                checked_at: checked,
            }),
            Err(e) => out.push(ProviderProbeStatus {
                id: "alerts_in_ua".to_string(),
                display_name: "Alerts.in.ua".to_string(),
                ok: false,
                neutral: false,
                latency_ms: None,
                detail: e.user_message(en),
                checked_at: checked,
            }),
        }
    }

    // 4. Aerial threat feed (when enabled)
    if cfg.show_info_feed && cfg.threat_source != "off" {
        let src = crate::threat_feed::ThreatFeedSource::from_key(&cfg.threat_source);
        let checked = SimpleDateTime::now_local();
        let res = crate::threat_feed::fetch_threat_feed(src, 5_000);
        out.push(ProviderProbeStatus {
            id: "threat_feed".to_string(),
            display_name: if en { "Threats".to_string() } else { "Цілі".to_string() },
            ok: res.error.is_none(),
            neutral: false,
            latency_ms: Some(res.latency_ms),
            detail: match res.error {
                None => if en {
                    format!("{} · {}ms", res.events.len(), res.latency_ms)
                } else {
                    format!("{} · {}мс", res.events.len(), res.latency_ms)
                },
                Some(e) => e,
            },
            checked_at: checked,
        });
    }

    out
}

#[derive(Debug, Default)]
pub struct BackgroundSyncState {
    pub consecutive_failures: u32,
    pub last_error_notify: Option<Instant>,
    pub cached_snapshot: Option<(SimpleDateTime, AlertSnapshot)>,
}

impl BackgroundSyncState {
    pub fn compute_next_poll_sec(&self, base_sec: u32, rate_limit_retry_after: Option<u64>) -> u32 {
        let clamped_base = base_sec.clamp(MIN_POLL_SEC, MAX_POLL_SEC);
        if let Some(retry) = rate_limit_retry_after {
            return (retry as u32).clamp(15, 600);
        }
        if self.consecutive_failures == 0 {
            return clamped_base;
        }
        let mult = 1u32 << self.consecutive_failures.min(4);
        clamped_base.saturating_mul(mult).min(MAX_POLL_SEC)
    }

    pub fn record_snapshot(&mut self, snap: &AlertSnapshot) {
        if snap.error.is_none() && snap.provider_response.is_some() {
            self.consecutive_failures = 0;
            let ts = snap.fetched_at.unwrap_or_else(SimpleDateTime::now_local);
            self.cached_snapshot = Some((ts, snap.clone()));
        } else {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        }
    }

    /// Returns cached snapshot strictly if still fresh; NEVER shows stale state as current.
    pub fn fresh_cached_snapshot(&self, now: SimpleDateTime, max_age_sec: u64) -> Option<&AlertSnapshot> {
        let (ts, ref snap) = self.cached_snapshot.as_ref()?;
        let age = (now.to_epoch_seconds() - ts.to_epoch_seconds()).max(0) as u64;
        if age <= max_age_sec {
            Some(snap)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationKind {
    OfficialAlert,
    StatusChange,
    SourceError,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationAction {
    pub kind: NotificationKind,
    pub title: String,
    pub body: String,
    pub play_siren: bool,
}

/// Siren sound is strictly permitted ONLY for verified official alerts.
/// Unconfirmed or informational messages never trigger the siren.
pub fn should_play_siren(
    is_official_alert: bool,
    reliability: EventReliability,
    sound_enabled: bool,
) -> bool {
    sound_enabled && is_official_alert && reliability == EventReliability::Official
}

pub fn evaluate_transition_notifications(
    prev_level: Option<AlertLevel>,
    status: &RegionStatus,
    snap: &AlertSnapshot,
    cfg: &WidgetConfig,
    sync_state: &mut BackgroundSyncState,
    now_inst: Instant,
) -> Vec<NotificationAction> {
    let en = cfg.is_en();
    let rname = region_by_id(status.region_id)
        .map(|r| r.display_name(en))
        .unwrap_or(status.region_id);
    let mut actions = Vec::new();

    if status.level == AlertLevel::Error {
        if cfg.notify_source_error {
            let can_notify = sync_state
                .last_error_notify
                .map(|last| now_inst.duration_since(last) >= Duration::from_secs(ERROR_NOTIFY_COOLDOWN_SEC))
                .unwrap_or(true);
            if can_notify {
                sync_state.last_error_notify = Some(now_inst);
                let msg = snap
                    .error
                    .clone()
                    .unwrap_or_else(|| if en { "All sources unavailable" } else { "Усі джерела недоступні" }.to_string());
                actions.push(NotificationAction {
                    kind: NotificationKind::SourceError,
                    title: if en { "Alert source error" } else { "Помилка джерела тривог" }.to_string(),
                    body: msg,
                    play_siren: false,
                });
            }
        }
        return actions;
    }

    let is_first = prev_level.is_none();
    if is_first {
        return actions;
    }
    let prev = prev_level.unwrap();
    if prev == status.level {
        return actions;
    }

    if status.level == AlertLevel::Alert {
        let has_conflict = snap
            .conflicts
            .iter()
            .any(|c| c.widget_id.as_deref() == Some(status.region_id));
        let reliability = if has_conflict {
            EventReliability::Conflicting
        } else {
            EventReliability::Official
        };
        let play_siren = should_play_siren(!has_conflict, reliability, cfg.sound_enabled);
        if cfg.notify_official_alert {
            actions.push(NotificationAction {
                kind: NotificationKind::OfficialAlert,
                title: if en { "Air Raid Alert" } else { "Повітряна тривога" }.to_string(),
                body: if en {
                    format!("Alert declared in {rname}")
                } else {
                    format!("Оголошено тривогу: {rname}")
                },
                play_siren,
            });
        } else if play_siren {
            actions.push(NotificationAction {
                kind: NotificationKind::OfficialAlert,
                title: String::new(),
                body: String::new(),
                play_siren: true,
            });
        }
    } else if cfg.notify_status_change {
        let body = match status.level {
            AlertLevel::Clear if prev == AlertLevel::Alert => {
                if en { format!("All clear in {rname}") } else { format!("Відбій тривоги: {rname}") }
            }
            AlertLevel::Clear => {
                if en { format!("All clear: {rname}") } else { format!("Спокійно: {rname}") }
            }
            AlertLevel::Nearby => {
                if en { format!("Alert in neighboring region ({rname})") } else { format!("Тривога поруч ({rname})") }
            }
            AlertLevel::Warning => {
                if en { format!("Yellow threat level: {rname}") } else { format!("Жовтий рівень: {rname}") }
            }
            AlertLevel::Uncertain => {
                if en { format!("Sources disagree for {rname}") } else { format!("Конфлікт джерел: {rname}") }
            }
            AlertLevel::NoData => {
                if en { format!("No data for {rname}") } else { format!("Немає даних: {rname}") }
            }
            AlertLevel::Alert | AlertLevel::Error => String::new(),
        };
        if !body.is_empty() {
            actions.push(NotificationAction {
                kind: NotificationKind::StatusChange,
                title: if en { "Alert status changed" } else { "Зміна статусу" }.to_string(),
                body,
                play_siren: false,
            });
        }
    }

    actions
}

/// Sends a native Windows tray balloon notification without stealing focus.
pub fn show_tray_notification(pill_hwnd: HWND, title: &str, body: &str, is_error: bool) {
    if title.is_empty() && body.is_empty() {
        return;
    }
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: pill_hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_NOSOUND | if is_error { NIIF_ERROR } else { NIIF_INFO },
        ..Default::default()
    };
    let title_w: Vec<u16> = title.encode_utf16().take(63).collect();
    nid.szInfoTitle[..title_w.len()].copy_from_slice(&title_w);
    let body_w: Vec<u16> = body.encode_utf16().take(255).collect();
    nid.szInfo[..body_w.len()].copy_from_slice(&body_w);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{FetchOptions, LocalJsonProvider, AlertProvider};

    fn dt(h: u32, m: u32, s: u32) -> SimpleDateTime {
        SimpleDateTime {
            year: 2026,
            month: 12,
            day: 28,
            hour: h,
            minute: m,
            second: s,
        }
    }

    #[test]
    fn test_backoff_and_rate_limit_poll_scheduling() {
        let mut st = BackgroundSyncState::default();
        assert_eq!(st.compute_next_poll_sec(5, None), 10); // clamped to min 10
        assert_eq!(st.compute_next_poll_sec(15, None), 15);
        st.consecutive_failures = 1;
        assert_eq!(st.compute_next_poll_sec(15, None), 30);
        st.consecutive_failures = 3;
        assert_eq!(st.compute_next_poll_sec(15, None), 120);
        st.consecutive_failures = 10;
        assert_eq!(st.compute_next_poll_sec(15, None), 240); // 15 * 2^4 = 240
        assert_eq!(st.compute_next_poll_sec(30, None), 300); // capped at max 300
        assert_eq!(st.compute_next_poll_sec(15, Some(45)), 45);
    }

    #[test]
    fn test_stale_background_cache_is_never_returned_as_current() {
        let json = r#"{
            "source": "Test",
            "territories": [
                {"id": "UA56000000000066151", "level": "oblast", "widget_id": "rivne", "state": "clear"}
            ]
        }"#;
        let mut resp = LocalJsonProvider::from_json_str("t", "Test", json)
            .fetch_statuses(FetchOptions::default())
            .unwrap();
        resp.timing.fetched_at = dt(12, 0, 0);
        let snap = AlertSnapshot::from_provider_response(resp);

        let mut st = BackgroundSyncState::default();
        st.record_snapshot(&snap);
        assert!(st.fresh_cached_snapshot(dt(12, 1, 0), 120).is_some());
        assert!(st.fresh_cached_snapshot(dt(12, 5, 0), 120).is_none());
    }

    #[test]
    fn test_siren_strictly_blocked_for_unverified_info_messages() {
        assert!(should_play_siren(true, EventReliability::Official, true));
        assert!(!should_play_siren(true, EventReliability::Official, false));
        assert!(!should_play_siren(true, EventReliability::Unconfirmed, true));
        assert!(!should_play_siren(true, EventReliability::Conflicting, true));
        assert!(!should_play_siren(true, EventReliability::Confirmed, true));
        assert!(!should_play_siren(false, EventReliability::Official, true));
    }

    #[test]
    fn test_notification_rules_for_official_alert_status_change_and_error_cooldown() {
        let mut cfg = WidgetConfig::default();
        cfg.sound_enabled = true;
        cfg.notify_official_alert = true;
        cfg.notify_status_change = true;
        cfg.notify_source_error = true;

        let mut st = BackgroundSyncState::default();
        let t0 = Instant::now();
        let err_snap = AlertSnapshot::error("HTTP 503".to_string());
        let err_status = RegionStatus {
            region_id: "rivne",
            level: AlertLevel::Error,
            nearby_regions: vec![],
            total_active: 0,
            duration_text: String::new(),
            changed_at: String::new(),
            error: Some("HTTP 503".to_string()),
        };

        let a1 = evaluate_transition_notifications(Some(AlertLevel::Clear), &err_status, &err_snap, &cfg, &mut st, t0);
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].kind, NotificationKind::SourceError);
        assert!(!a1[0].play_siren);

        // Cooldown suppresses repeated error notification within 5 minutes
        let a2 = evaluate_transition_notifications(Some(AlertLevel::Clear), &err_status, &err_snap, &cfg, &mut st, t0 + Duration::from_secs(30));
        assert!(a2.is_empty());

        // Official Clear -> Alert triggers OfficialAlert notification + siren
        let ok_snap = AlertSnapshot::error(String::new());
        let alert_status = RegionStatus {
            region_id: "rivne",
            level: AlertLevel::Alert,
            nearby_regions: vec![],
            total_active: 1,
            duration_text: String::new(),
            changed_at: String::new(),
            error: None,
        };
        let a3 = evaluate_transition_notifications(Some(AlertLevel::Clear), &alert_status, &ok_snap, &cfg, &mut st, t0);
        assert_eq!(a3.len(), 1);
        assert_eq!(a3[0].kind, NotificationKind::OfficialAlert);
        assert!(a3[0].play_siren);

        // Alert -> Clear triggers StatusChange without siren
        let clear_status = RegionStatus { level: AlertLevel::Clear, ..alert_status.clone() };
        let a4 = evaluate_transition_notifications(Some(AlertLevel::Alert), &clear_status, &ok_snap, &cfg, &mut st, t0);
        assert_eq!(a4.len(), 1);
        assert_eq!(a4[0].kind, NotificationKind::StatusChange);
        assert!(!a4[0].play_siren);
    }

    #[test]
    fn test_forbidden_telemetry_websocket_is_rejected() {
        assert!(!is_websocket_allowed("neptun"));
        assert!(!is_websocket_allowed("ubilling"));
        assert!(!is_websocket_allowed("alerts_in_ua"));
        assert_eq!(
            effective_transport_mode("neptun", SyncTransportMode::WebSocketIfAllowed),
            SyncTransportMode::Polling
        );
    }
}
