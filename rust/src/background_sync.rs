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
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, HDC,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_INFO, NIIF_ERROR, NIIF_INFO, NIIF_LARGE_ICON, NIIF_NOSOUND, NIIF_USER,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO};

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
    pub level: AlertLevel,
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
                    level: AlertLevel::Error,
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
                level: AlertLevel::Alert,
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
                level: AlertLevel::Alert,
                title: String::new(),
                body: String::new(),
                play_siren: true,
            });
        }
    } else if cfg.notify_status_change {
        let (title, body) = match status.level {
            AlertLevel::Clear if matches!(prev, AlertLevel::Alert | AlertLevel::Warning) => (
                if en { "All Clear" } else { "Відбій тривоги" },
                if en { format!("All clear in {rname}") } else { format!("Спокійно: {rname}") },
            ),
            AlertLevel::Clear => (
                if en { "All Clear" } else { "Тривоги немає" },
                if en { format!("All clear: {rname}") } else { format!("Спокійно: {rname}") },
            ),
            AlertLevel::Nearby => (
                if en { "Alert Nearby" } else { "Тривога поруч" },
                if en { format!("Alert in neighboring region ({rname})") } else { format!("Тривога поруч ({rname})") },
            ),
            AlertLevel::Warning => (
                if en { "Yellow Alert Level" } else { "Жовтий рівень загрози" },
                if en { format!("Yellow threat level: {rname}") } else { format!("Жовтий рівень: {rname}") },
            ),
            AlertLevel::Uncertain => (
                if en { "Source Conflict" } else { "Конфлікт джерел" },
                if en { format!("Sources disagree for {rname}") } else { format!("Конфлікт джерел: {rname}") },
            ),
            AlertLevel::NoData => (
                if en { "No Data" } else { "Немає даних" },
                if en { format!("No data for {rname}") } else { format!("Немає даних: {rname}") },
            ),
            AlertLevel::Alert | AlertLevel::Error => ("", String::new()),
        };
        if !body.is_empty() {
            actions.push(NotificationAction {
                kind: NotificationKind::StatusChange,
                level: status.level,
                title: title.to_string(),
                body,
                play_siren: false,
            });
        }
    }

    actions
}

#[inline]
fn dist_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq > 1e-6 {
        (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cx = ax + t * dx;
    let cy = ay + t * dy;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

#[inline]
fn smooth_cov(signed_dist: f32) -> f32 {
    (0.5 - signed_dist).clamp(0.0, 1.0)
}

#[inline]
fn hex_rgb(hex: u32) -> [f32; 3] {
    [
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
    ]
}

#[inline]
fn blend_rgb(dst: [f32; 3], src: [f32; 3], a: f32) -> [f32; 3] {
    [
        dst[0] * (1.0 - a) + src[0] * a,
        dst[1] * (1.0 - a) + src[1] * a,
        dst[2] * (1.0 - a) + src[2] * a,
    ]
}

/// Builds a crisp anti-aliased 48x48 severity-matched badge `HICON` for Windows toast notifications.
/// Caller must release the returned icon handle with `DestroyIcon`.
pub fn create_notification_badge_icon(level: AlertLevel) -> Option<HICON> {
    const SZ: i32 = 48;
    let (bg_hex, rim_hex) = match level {
        AlertLevel::Alert => (0xd93829u32, 0xff7b72u32),
        AlertLevel::Warning => (0xc98a12u32, 0xf5c451u32),
        AlertLevel::Nearby => (0x2b7a53u32, 0xf29346u32),
        AlertLevel::Clear => (0x198754u32, 0x56c288u32),
        AlertLevel::Uncertain => (0xbe185du32, 0xf472b6u32),
        AlertLevel::Error | AlertLevel::NoData => (0x4b5563u32, 0x9ca3afu32),
    };
    let bg = hex_rgb(bg_hex);
    let rim = hex_rgb(rim_hex);
    let white = [1.0f32, 1.0, 1.0];

    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = SZ;
    bmi.bmiHeader.biHeight = -SZ; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe {
        let color_bmp: HBITMAP =
            CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0).ok()?;
        if bits_ptr.is_null() {
            let _ = DeleteObject(color_bmp);
            return None;
        }
        let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (SZ * SZ * 4) as usize);
        let cx = 23.5f32;
        let cy = 23.5f32;
        let outer_r = 21.5f32;

        for y in 0..SZ {
            for x in 0..SZ {
                let px = x as f32;
                let py = y as f32;
                let d_circle = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() - outer_r;
                let alpha = smooth_cov(d_circle);
                let idx = ((y * SZ + x) * 4) as usize;
                if alpha <= 0.001 {
                    pixels[idx] = 0;
                    pixels[idx + 1] = 0;
                    pixels[idx + 2] = 0;
                    pixels[idx + 3] = 0;
                    continue;
                }

                // Base circle + subtle lighter inner rim
                let rim_band = smooth_cov((d_circle + 1.0).abs() - 0.85);
                let mut rgb = blend_rgb(bg, rim, rim_band * 0.72);

                // Anti-aliased severity glyph
                let glyph_a = match level {
                    AlertLevel::Alert => {
                        let d_stem = dist_segment(px, py, cx, 11.5, cx, 26.5) - 2.6;
                        let d_dot = ((px - cx).powi(2) + (py - 34.5).powi(2)).sqrt() - 2.8;
                        smooth_cov(d_stem.min(d_dot))
                    }
                    AlertLevel::Warning => {
                        let d_stem = dist_segment(px, py, cx, 14.5, cx, 26.0) - 2.15;
                        let d_dot = ((px - cx).powi(2) + (py - 32.0).powi(2)).sqrt() - 2.25;
                        let tx0 = cx;
                        let ty0 = 9.0f32;
                        let tx1 = 10.5f32;
                        let ty1 = 35.5f32;
                        let tx2 = 36.5f32;
                        let ty2 = 35.5f32;
                        let d_tri = dist_segment(px, py, tx0, ty0, tx1, ty1)
                            .min(dist_segment(px, py, tx1, ty1, tx2, ty2))
                            .min(dist_segment(px, py, tx2, ty2, tx0, ty0))
                            - 1.3;
                        smooth_cov(d_stem.min(d_dot)).max(smooth_cov(d_tri) * 0.55)
                    }
                    AlertLevel::Nearby => {
                        let r = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                        let d_r1 = (r - 12.2).abs() - 1.35;
                        let d_r2 = (r - 6.8).abs() - 1.35;
                        let d_dot = r - 2.8;
                        smooth_cov(d_r1.min(d_r2).min(d_dot))
                    }
                    AlertLevel::Clear => {
                        let d1 = dist_segment(px, py, 14.0, 24.5, 20.8, 31.3) - 2.7;
                        let d2 = dist_segment(px, py, 20.8, 31.3, 33.5, 16.8) - 2.7;
                        smooth_cov(d1.min(d2))
                    }
                    AlertLevel::Uncertain => {
                        let d_diam = ((px - cx).abs() + (py - cy).abs() - 12.5).abs() * 0.7071 - 1.35;
                        let d_stem = dist_segment(px, py, cx, 16.5, cx, 24.5) - 2.0;
                        let d_dot = ((px - cx).powi(2) + (py - 29.8).powi(2)).sqrt() - 2.1;
                        smooth_cov(d_diam.min(d_stem).min(d_dot))
                    }
                    AlertLevel::Error | AlertLevel::NoData => {
                        let d1 = dist_segment(px, py, 15.5, 15.5, 31.5, 31.5) - 2.4;
                        let d2 = dist_segment(px, py, 31.5, 15.5, 15.5, 31.5) - 2.4;
                        smooth_cov(d1.min(d2))
                    }
                };
                if glyph_a > 0.001 {
                    rgb = blend_rgb(rgb, white, glyph_a);
                }

                // Store premultiplied BGRA
                pixels[idx] = (rgb[2] * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[idx + 1] = (rgb[1] * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[idx + 2] = (rgb[0] * alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[idx + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }

        let mask_bmp: HBITMAP = CreateBitmap(SZ, SZ, 1, 1, None);
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(mask_bmp);
        let _ = DeleteObject(color_bmp);
        icon
    }
}

#[inline]
fn rounded_rect_sdf(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let out_x = qx.max(0.0);
    let out_y = qy.max(0.0);
    (out_x * out_x + out_y * out_y).sqrt() + qx.max(qy).min(0.0) - r
}

#[inline]
fn point_in_f32_ring(x: f32, y: f32, ring: &[(f32, f32)]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = ring[i];
        let (xj, yj) = ring[j];
        let denom = if (yj - yi).abs() < 1e-6 { 1e-6 } else { yj - yi };
        if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / denom + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Builds a distinctive anti-aliased 32x32 tray icon: dark rounded tile with
/// the real Ukraine map silhouette and a crisp top-right status dot (so it never
/// looks like Discord's plain green circle). Caller must call `DestroyIcon`.
pub fn create_tray_status_icon(level: AlertLevel) -> Option<HICON> {
    const SZ: i32 = 32;
    const COS_LAT: f64 = 0.6560590289905073;

    let (dot_hex, map_hex, border_hex, wash_hex) = match level {
        AlertLevel::Alert => (0xff5a52u32, 0xffd6d3u32, 0xd93829u32, 0xb83932u32),
        AlertLevel::Warning => (0xf2c14eu32, 0xfff3c4u32, 0xc98a12u32, 0xa17218u32),
        AlertLevel::Nearby => (0xf29346u32, 0xc6ecd5u32, 0x38a86fu32, 0x1f5440u32),
        AlertLevel::Uncertain => (0xf472b6u32, 0xfce7f3u32, 0xbe185du32, 0x9d174du32),
        AlertLevel::Clear => (0x56c288u32, 0xe5e7ebu32, 0x2f8f5bu32, 0x1e6b43u32),
        AlertLevel::NoData | AlertLevel::Error => (0x85858bu32, 0xcbd5e1u32, 0x52525bu32, 0x3f3f46u32),
    };
    let tile_bg = hex_rgb(0x181a20);
    let dot_col = hex_rgb(dot_hex);
    let map_col = hex_rgb(map_hex);
    let border_col = hex_rgb(border_hex);
    let wash_col = hex_rgb(wash_hex);

    // Pre-project Ukraine oblast polygons into icon space [4.0..27.5] x [7.0..25.5]
    let geom = crate::regions::load_map_geometry();
    let (min_lon, min_lat, max_lon, max_lat) = geom.bounds;
    let world_w = ((max_lon - min_lon) * COS_LAT).max(1e-6);
    let world_h = (max_lat - min_lat).max(1e-6);
    let box_x0 = 4.0f64;
    let box_y0 = 7.0f64;
    let box_w = 23.5f64;
    let box_h = 18.5f64;
    let scale = (box_w / world_w).min(box_h / world_h);
    let ox = box_x0 + (box_w - world_w * scale) * 0.5;
    let oy = box_y0 + (box_h - world_h * scale) * 0.5;

    let mut proj_rings: Vec<((f32, f32, f32, f32), Vec<(f32, f32)>)> = Vec::new();
    for (_rid, rings) in &geom.polygons {
        for ring in rings {
            if ring.len() < 3 {
                continue;
            }
            let mut pr = Vec::with_capacity(ring.len());
            let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
            for &(lon, lat) in ring {
                let sx = (ox + (lon as f64 - min_lon) * COS_LAT * scale) as f32;
                let sy = (oy + (max_lat - lat as f64) * scale) as f32;
                if sx < x0 { x0 = sx; }
                if sx > x1 { x1 = sx; }
                if sy < y0 { y0 = sy; }
                if sy > y1 { y1 = sy; }
                pr.push((sx, sy));
            }
            proj_rings.push(((x0, y0, x1, y1), pr));
        }
    }

    let mut bmi = BITMAPINFO::default();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = SZ;
    bmi.bmiHeader.biHeight = -SZ;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB.0;

    let mut bits_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe {
        let color_bmp: HBITMAP =
            CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0).ok()?;
        if bits_ptr.is_null() {
            let _ = DeleteObject(color_bmp);
            return None;
        }
        let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u8, (SZ * SZ * 4) as usize);
        let tile_cx = 15.5f32;
        let tile_cy = 15.5f32;
        let tile_half = 14.0f32;
        let tile_r = 7.0f32;
        let dot_cx = 25.5f32;
        let dot_cy = 6.5f32;
        let dot_r = 4.6f32;
        let halo_r = 6.2f32;

        for y in 0..SZ {
            for x in 0..SZ {
                let px = x as f32;
                let py = y as f32;
                let d_tile = rounded_rect_sdf(px, py, tile_cx, tile_cy, tile_half, tile_half, tile_r);
                let d_dot = ((px - dot_cx).powi(2) + (py - dot_cy).powi(2)).sqrt() - dot_r;
                let tile_a = smooth_cov(d_tile);
                let dot_a = smooth_cov(d_dot);
                let out_a = tile_a.max(dot_a);
                let idx = ((y * SZ + x) * 4) as usize;
                if out_a <= 0.001 {
                    pixels[idx] = 0;
                    pixels[idx + 1] = 0;
                    pixels[idx + 2] = 0;
                    pixels[idx + 3] = 0;
                    continue;
                }

                // Dark tile with subtle lower-left diagonal wash matching app identity
                let diag = (((31.0 - px) + py) / 62.0).clamp(0.0, 1.0);
                let wash_a = (diag - 0.35).max(0.0) * 0.55;
                let mut rgb = blend_rgb(tile_bg, wash_col, wash_a);

                // Subtle status-tinted inner border
                let rim_band = smooth_cov((d_tile + 0.7).abs() - 0.7);
                rgb = blend_rgb(rgb, border_col, rim_band * 0.85);

                // 2x2 supersampled Ukraine silhouette
                if px >= box_x0 as f32 - 1.0
                    && px <= (box_x0 + box_w) as f32 + 1.0
                    && py >= box_y0 as f32 - 1.0
                    && py <= (box_y0 + box_h) as f32 + 1.0
                {
                    let mut hits = 0u32;
                    for &(ox_s, oy_s) in &[(-0.25f32, -0.25f32), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)] {
                        let sx = px + ox_s;
                        let sy = py + oy_s;
                        for &((x0, y0, x1, y1), ref ring) in &proj_rings {
                            if sx >= x0 && sx <= x1 && sy >= y0 && sy <= y1 && point_in_f32_ring(sx, sy, ring) {
                                hits += 1;
                                break;
                            }
                        }
                    }
                    if hits > 0 {
                        rgb = blend_rgb(rgb, map_col, hits as f32 * 0.25);
                    }
                }

                // Dark cutout halo around the top-right status dot for sharp separation
                let d_halo = ((px - dot_cx).powi(2) + (py - dot_cy).powi(2)).sqrt() - halo_r;
                let halo_a = smooth_cov(d_halo);
                if halo_a > 0.001 && tile_a > 0.001 {
                    rgb = blend_rgb(rgb, tile_bg, halo_a);
                }

                // Top-right colored status indicator dot
                if dot_a > 0.001 {
                    rgb = blend_rgb(rgb, dot_col, dot_a / out_a);
                }

                pixels[idx] = (rgb[2] * out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[idx + 1] = (rgb[1] * out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[idx + 2] = (rgb[0] * out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                pixels[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }

        let mask_bmp: HBITMAP = CreateBitmap(SZ, SZ, 1, 1, None);
        let ii = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&ii).ok();
        let _ = DeleteObject(mask_bmp);
        let _ = DeleteObject(color_bmp);
        icon
    }
}

/// Sends a native Windows tray balloon notification with a severity-matched custom badge icon.
pub fn show_tray_notification(pill_hwnd: HWND, title: &str, body: &str, level: AlertLevel) {
    if title.is_empty() && body.is_empty() {
        return;
    }
    let custom_icon = create_notification_badge_icon(level);
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: pill_hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: if custom_icon.is_some() {
            NIIF_NOSOUND | NIIF_USER | NIIF_LARGE_ICON
        } else {
            NIIF_NOSOUND | if level == AlertLevel::Error { NIIF_ERROR } else { NIIF_INFO }
        },
        hBalloonIcon: custom_icon.unwrap_or_default(),
        ..Default::default()
    };
    let title_w: Vec<u16> = title.encode_utf16().take(63).collect();
    nid.szInfoTitle[..title_w.len()].copy_from_slice(&title_w);
    let body_w: Vec<u16> = body.encode_utf16().take(255).collect();
    nid.szInfo[..body_w.len()].copy_from_slice(&body_w);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        if let Some(hicon) = custom_icon {
            let _ = DestroyIcon(hicon);
        }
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
            nearby_threat: crate::api::NearbyThreatKind::None,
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
            nearby_threat: crate::api::NearbyThreatKind::None,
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

    #[test]
    fn test_custom_notification_badge_icons_created_for_all_levels() {
        for lvl in [
            AlertLevel::Alert,
            AlertLevel::Warning,
            AlertLevel::Nearby,
            AlertLevel::Clear,
            AlertLevel::Uncertain,
            AlertLevel::NoData,
            AlertLevel::Error,
        ] {
            let icon = create_notification_badge_icon(lvl)
                .expect(&format!("badge icon for {lvl:?}"));
            assert!(!icon.0.is_null(), "icon handle must be non-null for {lvl:?}");
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }

    #[test]
    fn test_tray_status_icons_created_for_all_levels() {
        for lvl in [
            AlertLevel::Alert,
            AlertLevel::Warning,
            AlertLevel::Nearby,
            AlertLevel::Clear,
            AlertLevel::Uncertain,
            AlertLevel::NoData,
            AlertLevel::Error,
        ] {
            let icon = create_tray_status_icon(lvl)
                .expect(&format!("tray icon for {lvl:?}"));
            assert!(!icon.0.is_null(), "tray icon handle must be non-null for {lvl:?}");
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}
