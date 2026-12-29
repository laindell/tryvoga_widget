#![windows_subsystem = "windows"]

mod alerts_in_ua_provider;
mod api;
mod background_sync;
mod config;
mod d2d;
mod event_feed;
mod map_renderer;
mod neptun_provider;
mod provider;
mod provider_manager;
mod regions;
mod secret_store;
mod sqlite;
mod taskbar;
mod theme_sync;
mod threat_categories;
mod threat_feed;
mod ubilling_provider;
mod ui_pill;
mod ui_popup;
mod updater;
mod wash;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_CONTROL, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, KillTimer,
    LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer,
    ShowWindow, TrackPopupMenuEx, TranslateMessage, CW_USEDEFAULT, HICON,
    IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, SW_HIDE,
    SW_SHOW, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use api::{
    detect_geolocation, evaluate_region_status, fetch_alerts_managed, AlertLevel, AlertSnapshot,
    GeoResult,
};
use background_sync::{
    create_tray_status_icon, evaluate_transition_notifications, probe_all_providers,
    show_tray_notification, BackgroundSyncState, ProviderProbeStatus,
};
use config::{
    is_autostart_enabled, log_info, log_warn, read_clipboard_text, set_autostart, to_wide_null,
    WidgetConfig,
};
use d2d::D2dContext;
use event_feed::EventFeed;
use map_renderer::{hit_test_multilevel, MapProjection};
use regions::{region_by_id, sorted_regions_for_ui_lang};
use threat_categories::{ThreatCategoryId, ThreatCategoryRegistry};
use threat_feed::{ThreatFeedFetchResult, ThreatFeedSource};
use taskbar::{
    apply_no_activate_style, compute_popup_geometry, compute_taskbar_layout, enable_per_monitor_dpi,
    ensure_topmost, get_pill_sample_point_phys, is_fullscreen_app_active, TaskbarLayout,
};
use theme_sync::{detect_taskbar_appearance, TaskbarAppearance};
use ubilling_provider::UbillingSource;
use ui_pill::PillRenderer;
use ui_popup::{
    DropdownItem, PopupDropdown, PopupDropdownKind, PopupHit, PopupLayout, PopupState, PopupTab,
    SettingsSection, POPUP_HEIGHT, POPUP_WIDTH,
};
use updater::{UpdateStatus, UpdaterEvent};

const WM_ALERTS_READY: u32 = WM_APP + 1;
const WM_GEO_READY: u32 = WM_APP + 2;
const WM_TRAY_ICON: u32 = WM_APP + 3;
const WM_PROBE_READY: u32 = WM_APP + 4;
const WM_THREATS_READY: u32 = WM_APP + 5;
const WM_UPDATE_EVENT: u32 = WM_APP + 6;

const TIMER_POLL: usize = 1;
const TIMER_MAINTAIN: usize = 2;
const TIMER_THEME: usize = 3;
const TIMER_TOPMOST: usize = 4;
const TIMER_UPDATE_CHECK: usize = 5;

const MENU_OPEN: usize = 101;
const MENU_COLLAPSE: usize = 102;
const MENU_REFRESH: usize = 103;
const MENU_GEO: usize = 104;
const MENU_THEME_AUTO: usize = 110;
const MENU_THEME_TRANS: usize = 111;
const MENU_THEME_DARK: usize = 112;
const MENU_THEME_LIGHT: usize = 113;
const MENU_NUDGE_DEC: usize = 120;
const MENU_NUDGE_INC: usize = 121;
const MENU_POS_RESET: usize = 122;
const MENU_AUTOSTART: usize = 130;
const MENU_LANG_UK: usize = 135;
const MENU_LANG_EN: usize = 136;
const MENU_QUIT: usize = 140;
const MENU_PROVIDER_AIU: usize = 150;
const MENU_TOKEN_PASTE: usize = 151;
const MENU_TOKEN_CLEAR: usize = 152;
const MENU_PROVIDER_NEPTUN: usize = 153;
const MENU_MODE_AUTO: usize = 154;
const MENU_MODE_MANUAL: usize = 155;
const MENU_FALLBACK_UBILLING: usize = 156;
const MENU_FALLBACK_NEPTUN: usize = 157;
const MENU_FALLBACK_AIU: usize = 158;
const MENU_FALLBACK_NONE: usize = 159;
const MENU_TOKEN_GET: usize = 160;
const MENU_THREAT_BASE: usize = 170;
const MENU_REGION_BASE: usize = 1000;
const MENU_SOURCE_BASE: usize = 2000;
const MENU_FEED_OBLAST_ALL: usize = 3000;
const MENU_FEED_OBLAST_BASE: usize = 3001;
const MENU_FEED_CAT_ALL: usize = 3100;
const MENU_FEED_CAT_BASE: usize = 3101;

static FETCH_BUSY: AtomicBool = AtomicBool::new(false);
static GEO_BUSY: AtomicBool = AtomicBool::new(false);
static PROBE_BUSY: AtomicBool = AtomicBool::new(false);
static THREAT_BUSY: AtomicBool = AtomicBool::new(false);
static UPDATE_BUSY: AtomicBool = AtomicBool::new(false);

struct AppState {
    d2d: D2dContext,
    pill_hwnd: HWND,
    popup_hwnd: HWND,
    cfg: WidgetConfig,
    layout: TaskbarLayout,
    appearance: TaskbarAppearance,
    snapshot: Option<AlertSnapshot>,
    feed: EventFeed,
    sync_state: BackgroundSyncState,
    probe_results: Vec<ProviderProbeStatus>,
    geo_note: String,
    last_level: Option<AlertLevel>,
    last_popup_close: Instant,
    rate_limit_until: Option<Instant>,
    menu_open: bool,
    pill_hidden: bool,
    pill_hovered: bool,
    pill_dragging: bool,
    pill_drag_start_pos: i32,
    pill_drag_start_off: i32,
    pill_drag_moved: bool,
    pill_renderer: PillRenderer,
    popup: PopupState,
    alert_rx: mpsc::Receiver<AlertSnapshot>,
    alert_tx: mpsc::Sender<AlertSnapshot>,
    geo_rx: mpsc::Receiver<GeoResult>,
    geo_tx: mpsc::Sender<GeoResult>,
    probe_rx: mpsc::Receiver<Vec<ProviderProbeStatus>>,
    probe_tx: mpsc::Sender<Vec<ProviderProbeStatus>>,
    threat_rx: mpsc::Receiver<ThreatFeedFetchResult>,
    threat_tx: mpsc::Sender<ThreatFeedFetchResult>,
    last_threat_fetch: Option<Instant>,
    update_status: UpdateStatus,
    update_rx: mpsc::Receiver<UpdaterEvent>,
    update_tx: mpsc::Sender<UpdaterEvent>,
    notified_update_version: Option<String>,
    initial_update_timer_done: bool,
    tray_icon: HICON,
    tray_level: Option<AlertLevel>,
}

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut borrow = cell.try_borrow_mut().ok()?;
        borrow.as_mut().map(f)
    })
}

fn trim_working_set() {
    unsafe {
        let _ = K32EmptyWorkingSet(GetCurrentProcess());
    }
}

fn update_tray_icon(app: &mut AppState, level: AlertLevel, tip: &str, add: bool) {
    if !add && app.tray_level == Some(level) {
        return;
    }
    let new_icon = create_tray_status_icon(level).unwrap_or_default();
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: app.pill_hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_ICON,
        hIcon: new_icon,
        ..Default::default()
    };
    let wide: Vec<u16> = tip.encode_utf16().take(127).collect();
    nid.szTip[..wide.len()].copy_from_slice(&wide);
    unsafe {
        let _ = Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &nid);
        if !app.tray_icon.0.is_null() {
            let _ = DestroyIcon(app.tray_icon);
        }
    }
    app.tray_icon = new_icon;
    app.tray_level = Some(level);
}

fn remove_tray_icon(app: &mut AppState) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: app.pill_hwnd,
        uID: 1,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        if !app.tray_icon.0.is_null() {
            let _ = DestroyIcon(app.tray_icon);
            app.tray_icon = HICON::default();
        }
    }
}

fn render_pill(app: &mut AppState) {
    let status = evaluate_region_status(&app.cfg.region_id, app.snapshot.as_ref(), None);
    let empty = HashMap::new();
    let alerts = app.snapshot.as_ref().map(|s| &s.alerts).unwrap_or(&empty);
    let states = app.snapshot.as_ref().map(|s| &s.states);
    let fetched = app.snapshot.as_ref().and_then(|s| s.fetched_at);
    let en = app.cfg.is_en();
    app.pill_renderer.render(
        &app.d2d,
        app.pill_hwnd,
        &app.layout,
        &status,
        alerts,
        states,
        fetched,
        &app.appearance,
        app.cfg.collapsed,
        app.pill_hovered,
        en,
    );
    let rname = region_by_id(status.region_id).map(|r| r.display_name(en)).unwrap_or("");
    let tip = match status.level {
        AlertLevel::Alert => if en { format!("Alert: {rname}") } else { format!("Тривога: {rname}") },
        AlertLevel::Warning => if en { format!("Yellow level: {rname}") } else { format!("Жовтий рівень: {rname}") },
        AlertLevel::Nearby => if en { format!("Alert nearby: {rname}") } else { format!("Поруч тривога: {rname}") },
        AlertLevel::Uncertain => if en { format!("Source conflict: {rname}") } else { format!("Конфлікт джерел: {rname}") },
        AlertLevel::Clear => if en { format!("All clear: {rname}") } else { format!("Спокійно: {rname}") },
        AlertLevel::NoData => if en { format!("No data: {rname}") } else { format!("Немає даних: {rname}") },
        AlertLevel::Error => if en { "Alert Widget" } else { "Віджет Тривога" }.to_string(),
    };
    update_tray_icon(app, status.level, &tip, false);
}

fn render_popup(app: &mut AppState) {
    if !app.popup.visible {
        return;
    }
    let lay = PopupLayout::compute(
        app.cfg.compact_mode,
        app.layout.screen_log.w,
        app.layout.screen_log.h,
        app.popup.show_zoom_reset(),
    );
    let pop_log = compute_popup_geometry(&app.layout, lay.w as i32, lay.h as i32);
    let status = evaluate_region_status(&app.cfg.region_id, app.snapshot.as_ref(), None);
    let empty_a = HashMap::new();
    let empty_c = HashMap::new();
    let alerts = app.snapshot.as_ref().map(|s| &s.alerts).unwrap_or(&empty_a);
    let provider_resp = app.snapshot.as_ref().and_then(|s| s.provider_response.as_ref());
    let changed = app.snapshot.as_ref().map(|s| &s.changed_at).unwrap_or(&empty_c);
    let fetched = app.snapshot.as_ref().and_then(|s| s.fetched_at);
    let active_src = app.snapshot.as_ref().map(|s| s.active_source_label.as_str()).unwrap_or("");
    let used_fb = app.snapshot.as_ref().map(|s| s.used_fallback).unwrap_or(false);
    let err_note = app.snapshot.as_ref().and_then(|s| s.source_error_note.as_deref());
    let last_ok = app.snapshot.as_ref().and_then(|s| s.last_success_at);
    app.popup.render(
        &app.d2d,
        app.popup_hwnd,
        pop_log,
        app.layout.screen_log,
        app.layout.dpr,
        app.layout.mon_origin_phys,
        &status,
        alerts,
        provider_resp,
        changed,
        fetched,
        active_src,
        used_fb,
        err_note,
        last_ok,
        &app.cfg,
        &app.appearance,
        &app.geo_note,
        &app.feed,
        &app.probe_results,
        PROBE_BUSY.load(Ordering::SeqCst),
        &app.update_status,
    );
}

fn trigger_update_check(app: &mut AppState, manual: bool) {
    if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    if manual {
        app.update_status = UpdateStatus::Checking;
        render_popup(app);
    }
    let tx = app.update_tx.clone();
    let hwnd_raw = app.pill_hwnd.0 as isize;
    thread::spawn(move || {
        let result = updater::check_for_update();
        let _ = tx.send(UpdaterEvent::CheckResult { result, manual });
        UPDATE_BUSY.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_UPDATE_EVENT, WPARAM(0), LPARAM(0));
        }
    });
}

fn trigger_update_install(app: &mut AppState, info: updater::ReleaseInfo) {
    if UPDATE_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let version = info.version.clone();
    app.update_status = UpdateStatus::Downloading {
        version: version.clone(),
    };
    render_popup(app);
    let tx = app.update_tx.clone();
    let hwnd_raw = app.pill_hwnd.0 as isize;
    thread::spawn(move || {
        let result = updater::download_verify_and_launch(&info);
        let _ = tx.send(UpdaterEvent::InstallResult { version, result });
        UPDATE_BUSY.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_UPDATE_EVENT, WPARAM(0), LPARAM(0));
        }
    });
}

fn trigger_probe(app: &mut AppState) {
    if PROBE_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let tx = app.probe_tx.clone();
    let hwnd_raw = app.pill_hwnd.0 as isize;
    let cfg_clone = app.cfg.clone();
    render_popup(app);
    thread::spawn(move || {
        let res = probe_all_providers(&cfg_clone);
        let _ = tx.send(res);
        PROBE_BUSY.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_PROBE_READY, WPARAM(0), LPARAM(0));
        }
    });
}

fn render_all(app: &mut AppState) {
    render_pill(app);
    if app.popup.visible {
        render_popup(app);
    }
}

fn trigger_fetch(app: &AppState) {
    if FETCH_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    let tx = app.alert_tx.clone();
    let hwnd_raw = app.pill_hwnd.0 as isize;
    let cfg_clone = app.cfg.clone();
    thread::spawn(move || {
        let snap = fetch_alerts_managed(&cfg_clone);
        let _ = tx.send(snap);
        FETCH_BUSY.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_ALERTS_READY, WPARAM(0), LPARAM(0));
        }
    });
}

fn trigger_threat_fetch(app: &mut AppState) {
    if !app.cfg.show_info_feed || app.cfg.threat_source == "off" {
        return;
    }
    if THREAT_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    app.last_threat_fetch = Some(Instant::now());
    let tx = app.threat_tx.clone();
    let hwnd_raw = app.pill_hwnd.0 as isize;
    let src = ThreatFeedSource::from_key(&app.cfg.threat_source);
    thread::spawn(move || {
        let res = threat_feed::fetch_threat_feed(src, 8_000);
        let _ = tx.send(res);
        THREAT_BUSY.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_THREATS_READY, WPARAM(0), LPARAM(0));
        }
    });
}

fn trigger_geo(app: &mut AppState) {
    if GEO_BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    app.geo_note = "Визначення...".to_string();
    render_popup(app);
    let tx = app.geo_tx.clone();
    let hwnd_raw = app.pill_hwnd.0 as isize;
    thread::spawn(move || {
        let res = detect_geolocation();
        let _ = tx.send(res);
        GEO_BUSY.store(false, Ordering::SeqCst);
        unsafe {
            let _ = PostMessageW(HWND(hwnd_raw as *mut _), WM_GEO_READY, WPARAM(0), LPARAM(0));
        }
    });
}

fn request_close_popup() {
    let hwnds = with_app(|app| {
        if !app.popup.visible {
            return None;
        }
        app.popup.visible = false;
        app.last_popup_close = Instant::now();
        app.popup.release_heavy_buffers();
        Some((app.popup_hwnd, app.pill_hwnd))
    })
    .flatten();
    if let Some((popup_hwnd, pill_hwnd)) = hwnds {
        unsafe {
            let _ = ShowWindow(popup_hwnd, SW_HIDE);
        }
        ensure_topmost(pill_hwnd);
        trim_working_set();
    }
}

fn request_toggle_popup() {
    enum ToggleAction {
        None,
        Close(HWND, HWND),
        Open(HWND),
    }
    let action = with_app(|app| {
        if app.popup.visible {
            app.popup.visible = false;
            app.last_popup_close = Instant::now();
            app.popup.release_heavy_buffers();
            return ToggleAction::Close(app.popup_hwnd, app.pill_hwnd);
        }
        if app.last_popup_close.elapsed() < Duration::from_millis(240) {
            return ToggleAction::None;
        }
        let (sx, sy, is_v) = get_pill_sample_point_phys(&app.layout);
        app.appearance = detect_taskbar_appearance(sx, sy, is_v);
        app.popup.visible = true;
        render_popup(app);
        ToggleAction::Open(app.popup_hwnd)
    })
    .unwrap_or(ToggleAction::None);

    match action {
        ToggleAction::None => {}
        ToggleAction::Close(popup_hwnd, pill_hwnd) => {
            unsafe {
                let _ = ShowWindow(popup_hwnd, SW_HIDE);
            }
            ensure_topmost(pill_hwnd);
            trim_working_set();
        }
        ToggleAction::Open(popup_hwnd) => {
            unsafe {
                let _ = ShowWindow(popup_hwnd, SW_SHOW);
                let _ = SetForegroundWindow(popup_hwnd);
            }
            ensure_topmost(popup_hwnd);
        }
    }
}

fn play_alert_sound() {
    let w = to_wide_null("SystemExclamation");
    unsafe {
        let _ = PlaySoundW(PCWSTR(w.as_ptr()), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
    }
}

fn apply_action_menu_outside(cmd: usize) {
    if cmd == MENU_OPEN {
        request_toggle_popup();
        return;
    }
    let quit_hwnd = with_app(|app| {
        if cmd == MENU_QUIT {
            return Some(app.pill_hwnd);
        }
        apply_action_menu(app, cmd);
        None
    })
    .flatten();
    if let Some(h) = quit_hwnd {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn open_popup_dropdown(app: &mut AppState, kind: PopupDropdownKind, anchor: windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F) {
    let en = app.cfg.is_en();
    let mut items = Vec::new();
    match kind {
        PopupDropdownKind::Region => {
            for (idx, reg) in sorted_regions_for_ui_lang(en).iter().enumerate() {
                items.push(DropdownItem {
                    label: reg.display_name(en).to_string(),
                    checked: reg.id == app.cfg.region_id,
                    action_id: MENU_REGION_BASE + idx,
                });
            }
        }
        PopupDropdownKind::Source => {
            let active_src = UbillingSource::from_key_or_default(&app.cfg.ubilling_source);
            let is_ub = app.cfg.provider == "ubilling";
            items.push(DropdownItem {
                label: if en { "NEPTUN (oblasts + districts)" } else { "NEPTUN (області + райони)" }.to_string(),
                checked: app.cfg.provider == "neptun",
                action_id: MENU_PROVIDER_NEPTUN,
            });
            items.push(DropdownItem {
                label: "Alerts.in.ua (API v2)".to_string(),
                checked: app.cfg.provider == "alerts_in_ua",
                action_id: MENU_PROVIDER_AIU,
            });
            for (idx, &src) in UbillingSource::ALL.iter().enumerate() {
                items.push(DropdownItem {
                    label: src.menu_label(en).to_string(),
                    checked: is_ub && src == active_src,
                    action_id: MENU_SOURCE_BASE + idx,
                });
            }
        }
        PopupDropdownKind::Fallback => {
            let fb = app.cfg.fallback_provider.as_str();
            items.push(DropdownItem { label: "NEPTUN".to_string(), checked: fb == "neptun", action_id: MENU_FALLBACK_NEPTUN });
            items.push(DropdownItem { label: "Ubilling".to_string(), checked: fb == "ubilling", action_id: MENU_FALLBACK_UBILLING });
            items.push(DropdownItem { label: "Alerts.in.ua".to_string(), checked: fb == "alerts_in_ua", action_id: MENU_FALLBACK_AIU });
            items.push(DropdownItem { label: if en { "Disabled" } else { "Вимкнено" }.to_string(), checked: fb == "none", action_id: MENU_FALLBACK_NONE });
        }
        PopupDropdownKind::FeedOblast => {
            let cur = app.popup.feed_filter.oblast_widget_id.as_deref();
            items.push(DropdownItem { label: if en { "All regions" } else { "Усі області" }.to_string(), checked: cur.is_none(), action_id: MENU_FEED_OBLAST_ALL });
            for (idx, reg) in sorted_regions_for_ui_lang(en).iter().enumerate() {
                items.push(DropdownItem {
                    label: reg.display_name(en).to_string(),
                    checked: cur == Some(reg.id),
                    action_id: MENU_FEED_OBLAST_BASE + idx,
                });
            }
        }
        PopupDropdownKind::FeedCategory => {
            let cur = app.popup.feed_filter.category;
            items.push(DropdownItem { label: if en { "All categories" } else { "Усі категорії" }.to_string(), checked: cur.is_none(), action_id: MENU_FEED_CAT_ALL });
            let reg = ThreatCategoryRegistry::global();
            for (idx, &cat) in ThreatCategoryId::ALL.iter().enumerate() {
                items.push(DropdownItem {
                    label: reg.get(cat).display_name(en).to_string(),
                    checked: cur == Some(cat),
                    action_id: MENU_FEED_CAT_BASE + idx,
                });
            }
        }
        PopupDropdownKind::ThreatSource => {
            let cur = ThreatFeedSource::from_key(&app.cfg.threat_source);
            for (idx, &src) in ThreatFeedSource::ALL.iter().enumerate() {
                items.push(DropdownItem {
                    label: src.display_label(en).to_string(),
                    checked: cur == src,
                    action_id: MENU_THREAT_BASE + idx,
                });
            }
        }
    }
    let selected_pos = items.iter().position(|it| it.checked).unwrap_or(0);
    let max_vis = PopupDropdown::MAX_VISIBLE;
    let scroll = if selected_pos >= max_vis {
        (selected_pos - max_vis / 2).min(items.len().saturating_sub(max_vis))
    } else {
        0
    };
    app.popup.dropdown = Some(PopupDropdown {
        kind,
        anchor,
        items,
        scroll,
        hovered_idx: Some(selected_pos),
    });
    render_popup(app);
}

fn commit_token_draft(app: &mut AppState) {
    let cleaned = app
        .popup
        .token_draft
        .trim()
        .trim_matches(|c| c == '"' || c == '\'' || c == '\r' || c == '\n')
        .trim()
        .to_string();
    app.popup.token_editing = false;
    app.popup.token_draft.clear();
    if !cleaned.is_empty() {
        app.cfg.set_alerts_in_ua_token(&cleaned);
        app.cfg.save();
        app.rate_limit_until = None;
        trigger_fetch(app);
        trigger_probe(app);
    }
}

fn append_clipboard_to_token_draft(draft: &mut String) {
    if let Some(raw) = read_clipboard_text() {
        let cleaned = raw
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == '\r' || c == '\n')
            .trim();
        for ch in cleaned.chars() {
            if !ch.is_control() && !ch.is_whitespace() && draft.chars().count() < 256 {
                draft.push(ch);
            }
        }
    }
}

fn apply_action_menu(app: &mut AppState, cmd: usize) {
    match cmd {
        MENU_COLLAPSE => {
            app.cfg.collapsed = !app.cfg.collapsed;
            app.cfg.save();
            app.layout = compute_taskbar_layout(app.cfg.offset_x, app.cfg.collapsed);
            render_all(app);
        }
        MENU_REFRESH => {
            trigger_fetch(app);
            trigger_threat_fetch(app);
        }
        MENU_GEO => {
            app.cfg.auto_geo = true;
            app.cfg.save();
            trigger_geo(app);
        }
        MENU_THEME_AUTO => { app.cfg.popup_theme = "auto".into(); app.cfg.save(); render_all(app); }
        MENU_THEME_TRANS => { app.cfg.popup_theme = "transparent".into(); app.cfg.save(); render_all(app); }
        MENU_THEME_DARK => { app.cfg.popup_theme = "dark".into(); app.cfg.save(); render_all(app); }
        MENU_THEME_LIGHT => { app.cfg.popup_theme = "light".into(); app.cfg.save(); render_all(app); }
        MENU_NUDGE_INC => {
            app.cfg.offset_x = (app.cfg.offset_x + 10).clamp(-400, 1200);
            app.cfg.save();
            app.layout = compute_taskbar_layout(app.cfg.offset_x, app.cfg.collapsed);
            render_all(app);
        }
        MENU_NUDGE_DEC => {
            app.cfg.offset_x = (app.cfg.offset_x - 10).clamp(-400, 1200);
            app.cfg.save();
            app.layout = compute_taskbar_layout(app.cfg.offset_x, app.cfg.collapsed);
            render_all(app);
        }
        MENU_POS_RESET => {
            app.cfg.offset_x = 6;
            app.cfg.save();
            app.layout = compute_taskbar_layout(app.cfg.offset_x, app.cfg.collapsed);
            render_all(app);
        }
        MENU_AUTOSTART => {
            let next = !app.cfg.autostart;
            if set_autostart(next) {
                app.cfg.autostart = next;
                app.cfg.save();
                render_all(app);
            }
        }
        MENU_LANG_UK => { app.cfg.language = "uk".into(); app.cfg.save(); render_all(app); }
        MENU_LANG_EN => { app.cfg.language = "en".into(); app.cfg.save(); render_all(app); }
        MENU_PROVIDER_NEPTUN => {
            app.cfg.provider = "neptun".to_string();
            app.cfg.save();
            app.rate_limit_until = None;
            trigger_fetch(app);
            render_all(app);
        }
        MENU_PROVIDER_AIU => {
            app.cfg.provider = "alerts_in_ua".to_string();
            app.cfg.save();
            app.rate_limit_until = None;
            trigger_fetch(app);
            render_all(app);
        }
        MENU_TOKEN_GET => {
            let op = to_wide_null("open");
            let url = to_wide_null("https://alerts.in.ua/api-request");
            unsafe {
                let _ = ShellExecuteW(
                    HWND::default(),
                    PCWSTR(op.as_ptr()),
                    PCWSTR(url.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOW,
                );
            }
        }
        MENU_TOKEN_PASTE => {
            if let Some(tok) = read_clipboard_text() {
                app.cfg.set_alerts_in_ua_token(&tok);
                app.cfg.save();
                app.rate_limit_until = None;
                trigger_fetch(app);
                trigger_probe(app);
                render_all(app);
            }
        }
        MENU_TOKEN_CLEAR => {
            app.cfg.alerts_in_ua_token.clear();
            if app.cfg.provider == "alerts_in_ua" {
                app.cfg.provider = "ubilling".to_string();
            }
            if app.cfg.fallback_provider == "alerts_in_ua" {
                app.cfg.fallback_provider = "neptun".to_string();
            }
            app.cfg.save();
            app.rate_limit_until = None;
            trigger_fetch(app);
            render_all(app);
        }
        MENU_MODE_AUTO => {
            app.cfg.selection_mode = "auto".to_string();
            app.cfg.save();
            app.rate_limit_until = None;
            trigger_fetch(app);
            render_all(app);
        }
        MENU_MODE_MANUAL => {
            app.cfg.selection_mode = "manual".to_string();
            app.cfg.save();
            app.rate_limit_until = None;
            trigger_fetch(app);
            render_all(app);
        }
        MENU_FALLBACK_UBILLING => {
            app.cfg.fallback_provider = "ubilling".to_string();
            app.cfg.save();
            trigger_fetch(app);
            render_all(app);
        }
        MENU_FALLBACK_NEPTUN => {
            app.cfg.fallback_provider = "neptun".to_string();
            app.cfg.save();
            trigger_fetch(app);
            render_all(app);
        }
        MENU_FALLBACK_AIU => {
            app.cfg.fallback_provider = "alerts_in_ua".to_string();
            app.cfg.save();
            trigger_fetch(app);
            render_all(app);
        }
        MENU_FALLBACK_NONE => {
            app.cfg.fallback_provider = "none".to_string();
            app.cfg.save();
            trigger_fetch(app);
            render_all(app);
        }
        c if (MENU_THREAT_BASE..MENU_THREAT_BASE + ThreatFeedSource::ALL.len()).contains(&c) => {
            let idx = c - MENU_THREAT_BASE;
            if let Some(&src) = ThreatFeedSource::ALL.get(idx) {
                app.cfg.threat_source = src.key().to_string();
                app.cfg.save();
                app.last_threat_fetch = None;
                if src != ThreatFeedSource::Off {
                    trigger_threat_fetch(app);
                }
                render_popup(app);
            }
        }
        MENU_QUIT => {}
        c if c == MENU_FEED_OBLAST_ALL => {
            app.popup.feed_filter.oblast_widget_id = None;
            app.popup.feed_scroll = 0;
            render_popup(app);
        }
        c if (MENU_FEED_OBLAST_BASE..MENU_FEED_CAT_ALL).contains(&c) => {
            let idx = c - MENU_FEED_OBLAST_BASE;
            let regs = sorted_regions_for_ui_lang(app.cfg.is_en());
            if let Some(r) = regs.get(idx) {
                app.popup.feed_filter.oblast_widget_id = Some(r.id.to_string());
                app.popup.feed_scroll = 0;
                render_popup(app);
            }
        }
        c if c == MENU_FEED_CAT_ALL => {
            app.popup.feed_filter.category = None;
            app.popup.feed_scroll = 0;
            render_popup(app);
        }
        c if c >= MENU_FEED_CAT_BASE => {
            let idx = c - MENU_FEED_CAT_BASE;
            if let Some(&cat) = ThreatCategoryId::ALL.get(idx) {
                app.popup.feed_filter.category = Some(cat);
                app.popup.feed_scroll = 0;
                render_popup(app);
            }
        }
        c if c >= MENU_SOURCE_BASE => {
            let idx = c - MENU_SOURCE_BASE;
            if let Some(&src) = UbillingSource::ALL.get(idx) {
                app.cfg.provider = "ubilling".to_string();
                app.cfg.ubilling_source = src.key().to_string();
                app.cfg.save();
                app.rate_limit_until = None;
                trigger_fetch(app);
                render_all(app);
            }
        }
        c if c >= MENU_REGION_BASE => {
            let idx = c - MENU_REGION_BASE;
            let regs = sorted_regions_for_ui_lang(app.cfg.is_en());
            if let Some(r) = regs.get(idx) {
                app.cfg.region_id = r.id.to_string();
                app.cfg.auto_geo = false;
                app.cfg.save();
                app.geo_note.clear();
                app.popup.map_interaction.select_oblast_by_widget_id(&app.popup.map_data, r.id);
                render_all(app);
            }
        }
        _ => {}
    }
}

fn show_context_menu(owner: HWND) {
    let info = with_app(|a| {
        a.menu_open = true;
        (
            a.cfg.collapsed,
            a.cfg.popup_theme.clone(),
            a.cfg.autostart,
            a.layout.is_vertical,
            a.cfg.is_en(),
            a.cfg.ubilling_source.clone(),
            a.cfg.provider.clone(),
            a.cfg.selection_mode.clone(),
            a.cfg.fallback_provider.clone(),
            a.cfg.effective_alerts_in_ua_token(),
        )
    });
    let Some((collapsed, theme, autostart, is_v, en, cur_source, cur_provider, cur_mode, cur_fb, cur_tok)) = info else { return };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add_item = |m, id, label: &str, checked: bool| {
            let w = to_wide_null(label);
            let flags = MF_STRING | if checked { MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(m, flags, id, PCWSTR(w.as_ptr()));
        };
        add_item(menu, MENU_OPEN, if en { "Open alert map" } else { "Відкрити карту тривог" }, false);
        add_item(
            menu,
            MENU_COLLAPSE,
            if collapsed {
                if en { "Expand widget" } else { "Розгорнути віджет" }
            } else if en {
                "Collapse to line"
            } else {
                "Згорнути в лінію"
            },
            false,
        );
        add_item(menu, MENU_REFRESH, if en { "Refresh now" } else { "Оновити зараз" }, false);
        add_item(menu, MENU_GEO, if en { "Detect location" } else { "Визначити за геолокацією" }, false);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());

        if let Ok(src_sub) = CreatePopupMenu() {
            let active_src = UbillingSource::from_key_or_default(&cur_source);
            let is_ub = cur_provider == "ubilling";
            let is_nep = cur_provider == "neptun";
            let is_aiu = cur_provider == "alerts_in_ua";
            for (idx, &src) in UbillingSource::ALL.iter().enumerate() {
                add_item(src_sub, MENU_SOURCE_BASE + idx, src.menu_label(en), is_ub && src == active_src);
            }
            let _ = AppendMenuW(src_sub, MF_SEPARATOR, 0, PCWSTR::null());
            add_item(
                src_sub,
                MENU_PROVIDER_NEPTUN,
                if en { "NEPTUN (oblasts + districts)" } else { "NEPTUN (області + райони)" },
                is_nep,
            );
            add_item(src_sub, MENU_PROVIDER_AIU, "Alerts.in.ua (API v2)", is_aiu);
            let paste_lbl = if cur_tok.is_empty() {
                if en { "Paste Alerts.in.ua token from clipboard" } else { "Вставити токен Alerts.in.ua з буфера" }.to_string()
            } else {
                let m = alerts_in_ua_provider::mask_token(&cur_tok);
                if en { format!("Update Alerts.in.ua token ({m})") } else { format!("Оновити токен Alerts.in.ua ({m})") }
            };
            add_item(src_sub, MENU_TOKEN_PASTE, &paste_lbl, false);
            if !cur_tok.is_empty() {
                add_item(
                    src_sub,
                    MENU_TOKEN_CLEAR,
                    if en { "Clear Alerts.in.ua token" } else { "Очистити токен Alerts.in.ua" },
                    false,
                );
            }
            let _ = AppendMenuW(src_sub, MF_SEPARATOR, 0, PCWSTR::null());
            add_item(
                src_sub,
                MENU_MODE_AUTO,
                if en { "Mode: Auto (with fallback)" } else { "Режим: Авто (з резервом)" },
                cur_mode != "manual",
            );
            add_item(
                src_sub,
                MENU_MODE_MANUAL,
                if en { "Mode: Manual (primary only)" } else { "Режим: Ручний (лише основне)" },
                cur_mode == "manual",
            );
            if let Ok(fb_sub) = CreatePopupMenu() {
                add_item(fb_sub, MENU_FALLBACK_UBILLING, "Ubilling", cur_fb == "ubilling");
                add_item(fb_sub, MENU_FALLBACK_NEPTUN, "NEPTUN", cur_fb == "neptun");
                add_item(fb_sub, MENU_FALLBACK_AIU, "Alerts.in.ua", cur_fb == "alerts_in_ua");
                add_item(
                    fb_sub,
                    MENU_FALLBACK_NONE,
                    if en { "Disabled" } else { "Вимкнено" },
                    cur_fb == "none",
                );
                let fb_w = to_wide_null(if en { "Fallback provider" } else { "Резервне джерело" });
                let _ = AppendMenuW(src_sub, windows::Win32::UI::WindowsAndMessaging::MF_POPUP, fb_sub.0 as usize, PCWSTR(fb_w.as_ptr()));
            }
            let w = to_wide_null(if en { "Source / Provider" } else { "Джерело / Провайдер" });
            let _ = AppendMenuW(menu, windows::Win32::UI::WindowsAndMessaging::MF_POPUP, src_sub.0 as usize, PCWSTR(w.as_ptr()));
        }
        if let Ok(win_sub) = CreatePopupMenu() {
            add_item(win_sub, MENU_THEME_AUTO, if en { "Auto (match taskbar)" } else { "Авто (під панель)" }, theme == "auto");
            add_item(win_sub, MENU_THEME_TRANS, if en { "Transparent" } else { "Прозоре" }, theme == "transparent");
            add_item(win_sub, MENU_THEME_DARK, if en { "Dark" } else { "Темне" }, theme == "dark");
            add_item(win_sub, MENU_THEME_LIGHT, if en { "Light" } else { "Світле" }, theme == "light");
            let w = to_wide_null(if en { "Window style" } else { "Стиль вікна" });
            let _ = AppendMenuW(menu, windows::Win32::UI::WindowsAndMessaging::MF_POPUP, win_sub.0 as usize, PCWSTR(w.as_ptr()));
        }
        if let Ok(lang_sub) = CreatePopupMenu() {
            add_item(lang_sub, MENU_LANG_UK, "Українська (UA)", !en);
            add_item(lang_sub, MENU_LANG_EN, "English (EN)", en);
            let w = to_wide_null("Мова / Language");
            let _ = AppendMenuW(menu, windows::Win32::UI::WindowsAndMessaging::MF_POPUP, lang_sub.0 as usize, PCWSTR(w.as_ptr()));
        }
        if let Ok(pos_sub) = CreatePopupMenu() {
            if is_v {
                add_item(pos_sub, MENU_NUDGE_INC, if en { "Up (-10 px)" } else { "Вище (-10 px)" }, false);
                add_item(pos_sub, MENU_NUDGE_DEC, if en { "Down (+10 px)" } else { "Нижче (+10 px)" }, false);
            } else {
                add_item(pos_sub, MENU_NUDGE_INC, if en { "Left (-10 px)" } else { "Вліво (-10 px)" }, false);
                add_item(pos_sub, MENU_NUDGE_DEC, if en { "Right (+10 px)" } else { "Вправо (+10 px)" }, false);
            }
            add_item(pos_sub, MENU_POS_RESET, if en { "Reset position" } else { "Скинути позицію" }, false);
            let w = to_wide_null(if en { "Taskbar offset" } else { "Зсув на панелі завдань" });
            let _ = AppendMenuW(menu, windows::Win32::UI::WindowsAndMessaging::MF_POPUP, pos_sub.0 as usize, PCWSTR(w.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add_item(menu, MENU_AUTOSTART, if en { "Start with Windows" } else { "Автозапуск з Windows" }, autostart);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add_item(menu, MENU_QUIT, if en { "Quit" } else { "Вийти" }, false);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(owner);
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN).0, pt.x, pt.y, owner, None);
        let _ = DestroyMenu(menu);

        with_app(|a| {
            a.menu_open = false;
        });
        if cmd.0 > 0 {
            apply_action_menu_outside(cmd.0 as usize);
        }
        if let Some(ph) = with_app(|a| a.pill_hwnd) {
            ensure_topmost(ph);
        }
    }
}

fn show_source_dropdown(popup_hwnd: HWND, anchor_x_phys: i32, anchor_y_phys: i32) {
    let info = with_app(|a| {
        a.menu_open = true;
        (
            a.cfg.ubilling_source.clone(),
            a.cfg.provider.clone(),
            a.cfg.selection_mode.clone(),
            a.cfg.fallback_provider.clone(),
            a.cfg.effective_alerts_in_ua_token(),
            a.cfg.is_en(),
        )
    });
    let Some((cur_src, cur_provider, cur_mode, cur_fb, cur_tok, en)) = info else { return };
    let active = UbillingSource::from_key_or_default(&cur_src);
    let is_ub = cur_provider == "ubilling";
    let is_nep = cur_provider == "neptun";
    let is_aiu = cur_provider == "alerts_in_ua";
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add_item = |id, label: &str, checked: bool| {
            let w = to_wide_null(label);
            let flags = MF_STRING | if checked { MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, id, PCWSTR(w.as_ptr()));
        };
        for (idx, &src) in UbillingSource::ALL.iter().enumerate() {
            add_item(MENU_SOURCE_BASE + idx, src.menu_label(en), is_ub && src == active);
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add_item(
            MENU_PROVIDER_NEPTUN,
            if en { "NEPTUN (oblasts + districts)" } else { "NEPTUN (області + райони)" },
            is_nep,
        );
        add_item(MENU_PROVIDER_AIU, "Alerts.in.ua (API v2)", is_aiu);
        let paste_lbl = if cur_tok.is_empty() {
            if en { "Paste Alerts.in.ua token from clipboard" } else { "Вставити токен Alerts.in.ua з буфера" }.to_string()
        } else {
            let m = alerts_in_ua_provider::mask_token(&cur_tok);
            if en { format!("Update Alerts.in.ua token ({m})") } else { format!("Оновити токен Alerts.in.ua ({m})") }
        };
        add_item(MENU_TOKEN_PASTE, &paste_lbl, false);
        if !cur_tok.is_empty() {
            add_item(
                MENU_TOKEN_CLEAR,
                if en { "Clear Alerts.in.ua token" } else { "Очистити токен Alerts.in.ua" },
                false,
            );
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add_item(
            MENU_MODE_AUTO,
            if en { "Mode: Auto (with fallback)" } else { "Режим: Авто (з резервом)" },
            cur_mode != "manual",
        );
        add_item(
            MENU_MODE_MANUAL,
            if en { "Mode: Manual (primary only)" } else { "Режим: Ручний (лише основне)" },
            cur_mode == "manual",
        );
        if let Ok(fb_sub) = CreatePopupMenu() {
            let add_fb = |id, label: &str, checked: bool| {
                let w = to_wide_null(label);
                let flags = MF_STRING | if checked { MF_CHECKED } else { MF_STRING };
                let _ = AppendMenuW(fb_sub, flags, id, PCWSTR(w.as_ptr()));
            };
            add_fb(MENU_FALLBACK_UBILLING, "Ubilling", cur_fb == "ubilling");
            add_fb(MENU_FALLBACK_NEPTUN, "NEPTUN", cur_fb == "neptun");
            add_fb(MENU_FALLBACK_AIU, "Alerts.in.ua", cur_fb == "alerts_in_ua");
            add_fb(
                MENU_FALLBACK_NONE,
                if en { "Disabled" } else { "Вимкнено" },
                cur_fb == "none",
            );
            let fb_w = to_wide_null(if en { "Fallback provider" } else { "Резервне джерело" });
            let _ = AppendMenuW(menu, windows::Win32::UI::WindowsAndMessaging::MF_POPUP, fb_sub.0 as usize, PCWSTR(fb_w.as_ptr()));
        }
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_LEFTALIGN).0, anchor_x_phys, anchor_y_phys, popup_hwnd, None);
        let _ = DestroyMenu(menu);
        with_app(|a| {
            a.menu_open = false;
        });
        if cmd.0 > 0 {
            apply_action_menu_outside(cmd.0 as usize);
        }
        if let Some(ph) = with_app(|a| if a.popup.visible { Some(a.popup_hwnd) } else { None }).flatten() {
            let _ = SetForegroundWindow(ph);
        }
    }
}

fn show_feed_oblast_dropdown(popup_hwnd: HWND, anchor_x_phys: i32, anchor_y_phys: i32) {
    let info = with_app(|a| {
        a.menu_open = true;
        (a.popup.feed_filter.oblast_widget_id.clone(), a.cfg.is_en())
    });
    let Some((cur_id, en)) = info else { return };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let all_w = to_wide_null(if en { "All regions" } else { "Усі області" });
        let all_flags = MF_STRING | if cur_id.is_none() { MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(menu, all_flags, MENU_FEED_OBLAST_ALL, PCWSTR(all_w.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let regs = sorted_regions_for_ui_lang(en);
        for (idx, reg) in regs.iter().enumerate() {
            let w = to_wide_null(reg.display_name(en));
            let flags = MF_STRING | if cur_id.as_deref() == Some(reg.id) { MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, MENU_FEED_OBLAST_BASE + idx, PCWSTR(w.as_ptr()));
        }
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_LEFTALIGN).0, anchor_x_phys, anchor_y_phys, popup_hwnd, None);
        let _ = DestroyMenu(menu);
        with_app(|a| {
            a.menu_open = false;
            if cmd.0 == MENU_FEED_OBLAST_ALL as i32 {
                a.popup.feed_filter.oblast_widget_id = None;
                a.popup.feed_scroll = 0;
                render_popup(a);
            } else if cmd.0 >= MENU_FEED_OBLAST_BASE as i32 {
                let idx = (cmd.0 as usize) - MENU_FEED_OBLAST_BASE;
                if let Some(r) = regs.get(idx) {
                    a.popup.feed_filter.oblast_widget_id = Some(r.id.to_string());
                    a.popup.feed_scroll = 0;
                    render_popup(a);
                }
            }
        });
        if let Some(ph) = with_app(|a| if a.popup.visible { Some(a.popup_hwnd) } else { None }).flatten() {
            let _ = SetForegroundWindow(ph);
        }
    }
}

fn show_feed_category_dropdown(popup_hwnd: HWND, anchor_x_phys: i32, anchor_y_phys: i32) {
    let info = with_app(|a| {
        a.menu_open = true;
        (a.popup.feed_filter.category, a.cfg.is_en())
    });
    let Some((cur_cat, en)) = info else { return };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let all_w = to_wide_null(if en { "All categories" } else { "Усі категорії" });
        let all_flags = MF_STRING | if cur_cat.is_none() { MF_CHECKED } else { MF_STRING };
        let _ = AppendMenuW(menu, all_flags, MENU_FEED_CAT_ALL, PCWSTR(all_w.as_ptr()));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let reg = ThreatCategoryRegistry::global();
        for (idx, &cat) in ThreatCategoryId::ALL.iter().enumerate() {
            let spec = reg.get(cat);
            let w = to_wide_null(spec.display_name(en));
            let flags = MF_STRING | if cur_cat == Some(cat) { MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, MENU_FEED_CAT_BASE + idx, PCWSTR(w.as_ptr()));
        }
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_LEFTALIGN).0, anchor_x_phys, anchor_y_phys, popup_hwnd, None);
        let _ = DestroyMenu(menu);
        with_app(|a| {
            a.menu_open = false;
            if cmd.0 == MENU_FEED_CAT_ALL as i32 {
                a.popup.feed_filter.category = None;
                a.popup.feed_scroll = 0;
                render_popup(a);
            } else if cmd.0 >= MENU_FEED_CAT_BASE as i32 {
                let idx = (cmd.0 as usize) - MENU_FEED_CAT_BASE;
                if let Some(&cat) = ThreatCategoryId::ALL.get(idx) {
                    a.popup.feed_filter.category = Some(cat);
                    a.popup.feed_scroll = 0;
                    render_popup(a);
                }
            }
        });
        if let Some(ph) = with_app(|a| if a.popup.visible { Some(a.popup_hwnd) } else { None }).flatten() {
            let _ = SetForegroundWindow(ph);
        }
    }
}

fn show_fallback_dropdown(popup_hwnd: HWND, anchor_x_phys: i32, anchor_y_phys: i32) {
    let info = with_app(|a| {
        a.menu_open = true;
        (a.cfg.fallback_provider.clone(), a.cfg.is_en())
    });
    let Some((cur_fb, en)) = info else { return };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add_fb = |id, label: &str, checked: bool| {
            let w = to_wide_null(label);
            let flags = MF_STRING | if checked { MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, id, PCWSTR(w.as_ptr()));
        };
        add_fb(MENU_FALLBACK_NEPTUN, "NEPTUN", cur_fb == "neptun");
        add_fb(MENU_FALLBACK_UBILLING, "Ubilling", cur_fb == "ubilling");
        add_fb(MENU_FALLBACK_AIU, "Alerts.in.ua", cur_fb == "alerts_in_ua");
        add_fb(MENU_FALLBACK_NONE, if en { "Disabled" } else { "Вимкнено" }, cur_fb == "none");
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_LEFTALIGN).0, anchor_x_phys, anchor_y_phys, popup_hwnd, None);
        let _ = DestroyMenu(menu);
        with_app(|a| {
            a.menu_open = false;
        });
        if cmd.0 > 0 {
            apply_action_menu_outside(cmd.0 as usize);
        }
        if let Some(ph) = with_app(|a| if a.popup.visible { Some(a.popup_hwnd) } else { None }).flatten() {
            let _ = SetForegroundWindow(ph);
        }
    }
}

fn show_region_dropdown(popup_hwnd: HWND, anchor_x_phys: i32, anchor_y_phys: i32) {
    let info = with_app(|a| {
        a.menu_open = true;
        (a.cfg.region_id.clone(), a.cfg.is_en())
    });
    let Some((cur_id, en)) = info else { return };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        for (idx, reg) in sorted_regions_for_ui_lang(en).iter().enumerate() {
            let w = to_wide_null(reg.display_name(en));
            let flags = MF_STRING | if reg.id == cur_id { MF_CHECKED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, MENU_REGION_BASE + idx, PCWSTR(w.as_ptr()));
        }
        let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_LEFTALIGN).0, anchor_x_phys, anchor_y_phys, popup_hwnd, None);
        let _ = DestroyMenu(menu);
        with_app(|a| {
            a.menu_open = false;
        });
        if cmd.0 >= MENU_REGION_BASE as i32 {
            apply_action_menu_outside(cmd.0 as usize);
        }
        if let Some(ph) = with_app(|a| if a.popup.visible { Some(a.popup_hwnd) } else { None }).flatten() {
            let _ = SetForegroundWindow(ph);
        }
    }
}

unsafe extern "system" fn pill_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ALERTS_READY => {
            with_app(|a| {
                while let Ok(snap) = a.alert_rx.try_recv() {
                    let prev_level = a.last_level;
                    let is_first = a.snapshot.is_none();
                    let active_cnt = snap.states.values().filter(|s| s.is_alert()).count();
                    let err_opt = snap.error.clone();
                    let retry_after = snap.rate_limit_retry_after_sec;
                    if let Some(sec) = retry_after {
                        a.rate_limit_until = Some(Instant::now() + Duration::from_secs(sec.clamp(15, 600)));
                    } else if snap.error.is_none() {
                        a.rate_limit_until = None;
                    }
                    a.sync_state.record_snapshot(&snap);
                    if snap.error.is_none() && a.cfg.show_info_feed {
                        let _ = a.feed.record_snapshot_diff(a.snapshot.as_ref(), &snap);
                    }
                    a.snapshot = Some(snap);
                    let st = evaluate_region_status(&a.cfg.region_id, a.snapshot.as_ref(), None);
                    if is_first || err_opt.is_some() {
                        if let Some(e) = err_opt {
                            log_warn(&format!("Alert poll error: {e}"));
                        } else {
                            log_info(&format!("Alerts updated: {active_cnt} active"));
                        }
                    }
                    let actions = a.snapshot.as_ref().map(|cur_snap| {
                        evaluate_transition_notifications(
                            prev_level,
                            &st,
                            cur_snap,
                            &a.cfg,
                            &mut a.sync_state,
                            Instant::now(),
                        )
                    }).unwrap_or_default();
                    let next_poll = a.sync_state.compute_next_poll_sec(a.cfg.effective_poll_interval_sec(), retry_after);
                    unsafe {
                        let _ = SetTimer(a.pill_hwnd, TIMER_POLL, next_poll * 1000, None);
                    }
                    a.last_level = Some(st.level);
                    // Update tray icon & UI BEFORE sending toast so header dot matches new severity
                    render_all(a);
                    for act in actions {
                        if act.play_siren {
                            play_alert_sound();
                        }
                        if !act.title.is_empty() || !act.body.is_empty() {
                            show_tray_notification(
                                a.pill_hwnd,
                                &act.title,
                                &act.body,
                                act.level,
                            );
                        }
                    }
                    if a.cfg.auto_update && !matches!(st.level, AlertLevel::Alert | AlertLevel::Warning) {
                        if let UpdateStatus::DeferredForAlert(info) = a.update_status.clone() {
                            trigger_update_install(a, info);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_UPDATE_EVENT => {
            with_app(|a| {
                while let Ok(ev) = a.update_rx.try_recv() {
                    match ev {
                        UpdaterEvent::CheckResult { result: Ok(Some(info)), manual } => {
                            if a.cfg.auto_update && !manual {
                                let cur = evaluate_region_status(&a.cfg.region_id, a.snapshot.as_ref(), None);
                                if matches!(cur.level, AlertLevel::Alert | AlertLevel::Warning) {
                                    a.update_status = UpdateStatus::DeferredForAlert(info);
                                } else {
                                    trigger_update_install(a, info);
                                }
                            } else {
                                let ver = info.version.clone();
                                a.update_status = UpdateStatus::Available(info);
                                if a.notified_update_version.as_deref() != Some(ver.as_str()) {
                                    a.notified_update_version = Some(ver.clone());
                                    let en = a.cfg.is_en();
                                    let title = if en { "Update available" } else { "Доступне оновлення" };
                                    let body = if en {
                                        format!("Version v{ver} is ready. Open Settings to install.")
                                    } else {
                                        format!("Версія v{ver} готова. Відкрийте налаштування, щоб оновити.")
                                    };
                                    show_tray_notification(a.pill_hwnd, title, &body, AlertLevel::Clear);
                                }
                            }
                        }
                        UpdaterEvent::CheckResult { result: Ok(None), .. } => {
                            a.update_status = UpdateStatus::UpToDate;
                        }
                        UpdaterEvent::CheckResult { result: Err(e), manual } => {
                            log_warn(&format!("Update check failed: {e}"));
                            if manual {
                                a.update_status = UpdateStatus::Error(e);
                            }
                        }
                        UpdaterEvent::InstallResult { version, result: Ok(()) } => {
                            log_info(&format!("Launched silent installer for v{version}"));
                            a.update_status = UpdateStatus::Installing { version };
                        }
                        UpdaterEvent::InstallResult { version, result: Err(e) } => {
                            log_warn(&format!("Update install v{version} failed: {e}"));
                            a.update_status = UpdateStatus::Error(e);
                        }
                    }
                }
                render_popup(a);
            });
            LRESULT(0)
        }
        WM_PROBE_READY => {
            with_app(|a| {
                while let Ok(res) = a.probe_rx.try_recv() {
                    a.probe_results = res;
                }
                render_popup(a);
            });
            LRESULT(0)
        }
        WM_THREATS_READY => {
            with_app(|a| {
                let mut inserted = 0usize;
                while let Ok(res) = a.threat_rx.try_recv() {
                    if let Some(ref err) = res.error {
                        log_warn(&format!("Threat feed fetch error: {err}"));
                    }
                    for ev in res.events {
                        if let Ok(event_feed::IngestOutcome::Inserted(_)) = a.feed.ingest(ev) {
                            inserted += 1;
                        }
                    }
                }
                if inserted > 0 {
                    log_info(&format!("Threat feed ingested {inserted} new event(s)"));
                }
                if a.popup.visible {
                    render_popup(a);
                }
            });
            LRESULT(0)
        }
        WM_GEO_READY => {
            with_app(|a| {
                while let Ok(res) = a.geo_rx.try_recv() {
                    if let Some(rid) = res.region_id {
                        a.cfg.region_id = rid.to_string();
                        a.cfg.detected_city = res.city.clone();
                        a.cfg.save();
                        a.geo_note.clear();
                        a.popup.map_interaction.select_oblast_by_widget_id(&a.popup.map_data, rid);
                    } else if let Some(err) = res.error {
                        a.geo_note = err;
                    }
                    render_all(a);
                }
            });
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP {
                request_toggle_popup();
            } else if ev == WM_RBUTTONUP {
                show_context_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            match wparam.0 {
                TIMER_POLL => {
                    with_app(|a| {
                        let cooling_down = a
                            .rate_limit_until
                            .map(|until| Instant::now() < until)
                            .unwrap_or(false);
                        if !cooling_down {
                            trigger_fetch(a);
                        }
                        let should_poll_threats = a
                            .last_threat_fetch
                            .map(|t| t.elapsed() >= Duration::from_secs(30))
                            .unwrap_or(true);
                        if should_poll_threats {
                            trigger_threat_fetch(a);
                        }
                    });
                }
                TIMER_TOPMOST => {
                    with_app(|a| {
                        if a.pill_hidden {
                            let hide = !a.popup.visible && is_fullscreen_app_active(&[a.pill_hwnd, a.popup_hwnd]);
                            if !hide {
                                a.pill_hidden = false;
                                unsafe {
                                    let _ = ShowWindow(a.pill_hwnd, SW_SHOWNOACTIVATE);
                                }
                                ensure_topmost(a.pill_hwnd);
                            }
                        } else if !a.menu_open {
                            ensure_topmost(a.pill_hwnd);
                        }
                    });
                }
                TIMER_MAINTAIN => {
                    with_app(|a| {
                        let hide = !a.popup.visible && is_fullscreen_app_active(&[a.pill_hwnd, a.popup_hwnd]);
                        if hide {
                            if !a.pill_hidden {
                                a.pill_hidden = true;
                                unsafe {
                                    let _ = ShowWindow(a.pill_hwnd, SW_HIDE);
                                }
                            }
                            return;
                        }
                        if a.pill_hidden {
                            a.pill_hidden = false;
                            unsafe {
                                let _ = ShowWindow(a.pill_hwnd, SW_SHOWNOACTIVATE);
                            }
                        }
                        let new_layout = compute_taskbar_layout(a.cfg.offset_x, a.cfg.collapsed);
                        if new_layout.pill_log != a.layout.pill_log || new_layout.edge != a.layout.edge || (new_layout.dpr - a.layout.dpr).abs() > 0.01 {
                            a.layout = new_layout;
                            render_all(a);
                        }
                        ensure_topmost(a.pill_hwnd);
                    });
                }
                TIMER_THEME => {
                    with_app(|a| {
                        let (sx, sy, is_v) = get_pill_sample_point_phys(&a.layout);
                        let new_app = detect_taskbar_appearance(sx, sy, is_v);
                        if new_app != a.appearance {
                            a.appearance = new_app;
                            render_all(a);
                        }
                    });
                }
                TIMER_UPDATE_CHECK => {
                    with_app(|a| {
                        if !a.initial_update_timer_done {
                            a.initial_update_timer_done = true;
                            unsafe {
                                let _ = SetTimer(a.pill_hwnd, TIMER_UPDATE_CHECK, 6 * 3600 * 1000, None);
                            }
                        }
                        trigger_update_check(a, false);
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            with_app(|a| {
                if a.pill_dragging {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let cur = if a.layout.is_vertical { pt.y } else { pt.x };
                    let delta = ((cur - a.pill_drag_start_pos) as f32 / a.layout.dpr).round() as i32;
                    if delta.abs() > 2 {
                        a.pill_drag_moved = true;
                    }
                    a.cfg.offset_x = (a.pill_drag_start_off - delta).clamp(-400, 1200);
                    a.layout = compute_taskbar_layout(a.cfg.offset_x, a.cfg.collapsed);
                    render_all(a);
                    return;
                }
                if !a.pill_hovered {
                    a.pill_hovered = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    render_pill(a);
                }
            });
            LRESULT(0)
        }
        0x02A3 /* WM_MOUSELEAVE */ => {
            with_app(|a| {
                if a.pill_hovered {
                    a.pill_hovered = false;
                    render_pill(a);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let shift = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
            if shift {
                with_app(|a| {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    a.pill_dragging = true;
                    a.pill_drag_moved = false;
                    a.pill_drag_start_pos = if a.layout.is_vertical { pt.y } else { pt.x };
                    a.pill_drag_start_off = a.cfg.offset_x;
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
                });
            } else {
                request_toggle_popup();
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let should_toggle = with_app(|a| {
                if a.pill_dragging {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    a.pill_dragging = false;
                    if a.pill_drag_moved {
                        a.cfg.save();
                        false
                    } else {
                        true
                    }
                } else {
                    false
                }
            })
            .unwrap_or(false);
            if should_toggle {
                request_toggle_popup();
            }
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            with_app(|a| apply_action_menu(a, MENU_COLLAPSE));
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            show_context_menu(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(hwnd, TIMER_POLL);
            let _ = KillTimer(hwnd, TIMER_MAINTAIN);
            let _ = KillTimer(hwnd, TIMER_THEME);
            let _ = KillTimer(hwnd, TIMER_TOPMOST);
            let _ = KillTimer(hwnd, TIMER_UPDATE_CHECK);
            with_app(remove_tray_icon);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn popup_wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let mouse_xy = |lp: LPARAM, dpr: f32| -> (f32, f32) {
        let x = (lp.0 & 0xFFFF) as i16 as f32 / dpr;
        let y = ((lp.0 >> 16) & 0xFFFF) as i16 as f32 / dpr;
        (x, y)
    };

    match msg {
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) != 0;
            if !active {
                let should_close = with_app(|a| !a.menu_open && a.popup.visible).unwrap_or(false);
                if should_close {
                    request_close_popup();
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            let ctrl_down = unsafe { (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
            let handled_token = with_app(|a| {
                if a.popup.token_editing {
                    match vk {
                        0x1B /* VK_ESCAPE */ => {
                            a.popup.token_editing = false;
                            a.popup.token_draft.clear();
                            render_popup(a);
                        }
                        0x0D /* VK_RETURN */ => {
                            commit_token_draft(a);
                            render_all(a);
                        }
                        0x08 /* VK_BACK */ => {
                            if ctrl_down {
                                a.popup.token_draft.clear();
                            } else {
                                a.popup.token_draft.pop();
                            }
                            render_popup(a);
                        }
                        0x2E /* VK_DELETE */ => {
                            a.popup.token_draft.clear();
                            render_popup(a);
                        }
                        0x56 /* 'V' */ if ctrl_down => {
                            append_clipboard_to_token_draft(&mut a.popup.token_draft);
                            render_popup(a);
                        }
                        _ => {}
                    }
                    return true;
                }
                if a.popup.active_tab == PopupTab::Settings
                    && a.popup.settings_section == SettingsSection::Sources
                    && ctrl_down
                    && vk == 0x56 /* 'V' */
                {
                    a.popup.token_editing = true;
                    append_clipboard_to_token_draft(&mut a.popup.token_draft);
                    render_popup(a);
                    return true;
                }
                false
            })
            .unwrap_or(false);
            if handled_token {
                return LRESULT(0);
            }
            if vk == 0x1B /* VK_ESCAPE */ {
                let closed_dd = with_app(|a| {
                    if a.popup.dropdown.take().is_some() {
                        render_popup(a);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
                if !closed_dd {
                    request_close_popup();
                }
            } else {
                with_app(|a| match vk {
                    0xBB /* VK_OEM_PLUS */ | 0x6B /* VK_ADD */ => {
                        a.popup.set_zoom(a.popup.zoom * 1.25, None, a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h);
                        render_popup(a);
                    }
                    0xBD /* VK_OEM_MINUS */ | 0x6D /* VK_SUBTRACT */ => {
                        a.popup.set_zoom(a.popup.zoom / 1.25, None, a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h);
                        render_popup(a);
                    }
                    0x30 /* '0' */ | 0x60 /* VK_NUMPAD0 */ => {
                        a.popup.reset_view();
                        render_popup(a);
                    }
                    _ => {}
                });
            }
            LRESULT(0)
        }
        WM_CHAR => {
            with_app(|a| {
                if a.popup.token_editing {
                    if let Some(ch) = char::from_u32(wparam.0 as u32) {
                        if !ch.is_control()
                            && !ch.is_whitespace()
                            && a.popup.token_draft.chars().count() < 256
                        {
                            a.popup.token_draft.push(ch);
                            render_popup(a);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f64;
            if delta.abs() > 0.0 {
                with_app(|a| {
                    let lay = PopupLayout::compute(a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h, a.popup.show_zoom_reset());
                    if let Some(ref mut dd) = a.popup.dropdown {
                        let max_s = dd.max_scroll(lay.w, lay.h);
                        if delta > 0.0 {
                            dd.scroll = dd.scroll.saturating_sub(1);
                        } else {
                            dd.scroll = (dd.scroll + 1).min(max_s);
                        }
                        render_popup(a);
                        return;
                    }
                    if a.popup.active_tab == PopupTab::Feed {
                        if delta > 0.0 {
                            a.popup.feed_scroll = a.popup.feed_scroll.saturating_sub(1);
                        } else {
                            a.popup.feed_scroll = a.popup.feed_scroll.saturating_add(1);
                        }
                        render_popup(a);
                        return;
                    }
                    if a.popup.active_tab != PopupTab::Map {
                        return;
                    }
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let mut r = windows::Win32::Foundation::RECT::default();
                    let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut r);
                    let lx = (pt.x - r.left) as f32 / a.layout.dpr;
                    let ly = (pt.y - r.top) as f32 / a.layout.dpr;
                    let factor = 1.18f64.powf(delta / 120.0);
                    a.popup.set_zoom(a.popup.zoom * factor, Some((lx, ly)), a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h);
                    render_popup(a);
                });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            with_app(|a| {
                let (x, y) = mouse_xy(lparam, a.layout.dpr);
                if a.popup.drag_active {
                    let dist = ((x - a.popup.drag_start.0).powi(2) + (y - a.popup.drag_start.1).powi(2)).sqrt();
                    if !a.popup.drag_moved && dist >= 5.0 {
                        a.popup.drag_moved = true;
                        if let Ok(cur) = LoadCursorW(None, IDC_SIZEALL) {
                            let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(cur);
                        }
                    }
                    if a.popup.drag_moved {
                        a.popup.pan_x += (x - a.popup.drag_last.0) as f64;
                        a.popup.pan_y += (y - a.popup.drag_last.1) as f64;
                        a.popup.clamp_pan(a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h);
                        render_popup(a);
                    }
                    a.popup.drag_last = (x, y);
                    return;
                }
                let lay = PopupLayout::compute(a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h, a.popup.show_zoom_reset());
                if let Some(ref mut dd) = a.popup.dropdown {
                    let new_hov = dd.hit_test_item(x, y, lay.w, lay.h);
                    if new_hov != dd.hovered_idx {
                        dd.hovered_idx = new_hov;
                        render_popup(a);
                    }
                    if let Ok(cur) = LoadCursorW(None, if new_hov.is_some() { IDC_HAND } else { IDC_ARROW }) {
                        let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(cur);
                    }
                    return;
                }
                let new_hit = lay.hit_test(x, y, a.popup.active_tab, a.popup.settings_section, a.popup.show_zoom_reset());
                let hit_changed = new_hit != a.popup.hover_hit;
                a.popup.hover_hit = new_hit;
                let has_dist_st = a
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.provider_response.as_ref())
                    .map(|pr| a.popup.map_data.districts.iter().any(|d| pr.records.contains_key(&d.id)))
                    .unwrap_or(false);
                let map_changed = if new_hit == PopupHit::Map {
                    a.popup.update_hover_map(
                        x,
                        y,
                        a.cfg.compact_mode,
                        a.layout.screen_log.w,
                        a.layout.screen_log.h,
                        a.cfg.district_detail_overview,
                        has_dist_st,
                    )
                } else {
                    let had = a.popup.hover_region.is_some()
                        || a.popup.hover_neighbor.is_some()
                        || a.popup.map_interaction.clear_hover();
                    a.popup.hover_region = None;
                    a.popup.hover_neighbor = None;
                    had
                };
                let cur_id = if new_hit == PopupHit::TokenInput {
                    IDC_IBEAM
                } else if (new_hit != PopupHit::None && new_hit != PopupHit::Map)
                    || a.popup.map_interaction.hovered_id.is_some()
                {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                if let Ok(cur) = LoadCursorW(None, cur_id) {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(cur);
                }
                if hit_changed || map_changed {
                    render_popup(a);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            enum ClickOut {
                None,
                Close,
                Quit(HWND),
            }
            let out = with_app(|a| {
                let (x, y) = mouse_xy(lparam, a.layout.dpr);
                let lay = PopupLayout::compute(a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h, a.popup.show_zoom_reset());
                if let Some(dd) = a.popup.dropdown.take() {
                    if let Some(idx) = dd.hit_test_item(x, y, lay.w, lay.h) {
                        if let Some(item) = dd.items.get(idx) {
                            let act = item.action_id;
                            apply_action_menu(a, act);
                            return ClickOut::None;
                        }
                    }
                    render_popup(a);
                    return ClickOut::None;
                }
                let hit = lay.hit_test(x, y, a.popup.active_tab, a.popup.settings_section, a.popup.show_zoom_reset());
                if a.popup.token_editing
                    && !matches!(hit, PopupHit::TokenInput | PopupHit::TokenPaste | PopupHit::TokenClear | PopupHit::TestConnection)
                {
                    a.popup.token_editing = false;
                    render_popup(a);
                }
                match hit {
                    PopupHit::Close => ClickOut::Close,
                    PopupHit::FeedToggle => {
                        a.popup.toggle_tab(PopupTab::Feed);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::LegendToggle => {
                        a.popup.toggle_tab(PopupTab::Legend);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::SettingsToggle => {
                        a.popup.toggle_tab(PopupTab::Settings);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::SettingsSection(sec) => {
                        a.popup.set_settings_section(sec);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::FeedFilterOblast => {
                        open_popup_dropdown(a, PopupDropdownKind::FeedOblast, lay.feed_filter_oblast);
                        ClickOut::None
                    }
                    PopupHit::FeedFilterCategory => {
                        open_popup_dropdown(a, PopupDropdownKind::FeedCategory, lay.feed_filter_cat);
                        ClickOut::None
                    }
                    PopupHit::FeedMarkAllRead => {
                        let _ = a.feed.mark_all_read();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::FeedItem(idx) => {
                        if let Some(eid) = a.popup.visible_feed_ids.get(idx).cloned() {
                            let rows = a.feed.query(&a.popup.feed_filter);
                            if let Some(ev) = rows.iter().find(|e| e.event_id == eid) {
                                if ev.is_read {
                                    let _ = a.feed.mark_unread(&eid);
                                } else {
                                    let _ = a.feed.mark_read(&eid);
                                }
                            }
                            render_popup(a);
                        }
                        ClickOut::None
                    }
                    PopupHit::ZoomIn => { a.popup.set_zoom(a.popup.zoom * 1.25, None, a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h); render_popup(a); ClickOut::None }
                    PopupHit::ZoomOut => { a.popup.set_zoom(a.popup.zoom / 1.25, None, a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h); render_popup(a); ClickOut::None }
                    PopupHit::ZoomReset => { a.popup.reset_view(); render_popup(a); ClickOut::None }
                    PopupHit::RegionCombo => {
                        open_popup_dropdown(a, PopupDropdownKind::Region, lay.region_combo);
                        ClickOut::None
                    }
                    PopupHit::SourceCombo => {
                        open_popup_dropdown(a, PopupDropdownKind::Source, lay.source_combo);
                        ClickOut::None
                    }
                    PopupHit::ModeToggle => {
                        a.cfg.selection_mode = if a.cfg.selection_mode == "manual" { "auto" } else { "manual" }.to_string();
                        a.cfg.save();
                        trigger_fetch(a);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::FallbackCombo => {
                        open_popup_dropdown(a, PopupDropdownKind::Fallback, lay.fallback_combo);
                        ClickOut::None
                    }
                    PopupHit::PollDec => {
                        let min_p = config::min_poll_interval_for_provider(&a.cfg.provider);
                        a.cfg.poll_interval_sec = a.cfg.poll_interval_sec.saturating_sub(5).max(min_p);
                        a.cfg.save();
                        let _ = SetTimer(a.pill_hwnd, TIMER_POLL, a.cfg.effective_poll_interval_sec() * 1000, None);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::PollInc => {
                        a.cfg.poll_interval_sec = (a.cfg.poll_interval_sec + 5).min(300);
                        a.cfg.save();
                        let _ = SetTimer(a.pill_hwnd, TIMER_POLL, a.cfg.effective_poll_interval_sec() * 1000, None);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::TokenInput => {
                        a.popup.token_editing = true;
                        a.popup.dropdown = None;
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::TokenGet => { apply_action_menu(a, MENU_TOKEN_GET); ClickOut::None }
                    PopupHit::TokenPaste => {
                        if a.popup.token_editing && !a.popup.token_draft.is_empty() {
                            commit_token_draft(a);
                            render_all(a);
                        } else {
                            apply_action_menu(a, MENU_TOKEN_PASTE);
                        }
                        ClickOut::None
                    }
                    PopupHit::TokenClear => {
                        a.popup.token_editing = false;
                        a.popup.token_draft.clear();
                        apply_action_menu(a, MENU_TOKEN_CLEAR);
                        ClickOut::None
                    }
                    PopupHit::TestConnection => {
                        if a.popup.token_editing && !a.popup.token_draft.is_empty() {
                            commit_token_draft(a);
                            render_all(a);
                        } else if a.popup.token_editing {
                            a.popup.token_editing = false;
                            render_popup(a);
                            trigger_probe(a);
                        } else {
                            trigger_probe(a);
                        }
                        ClickOut::None
                    }
                    PopupHit::ThreatSourceCombo => {
                        open_popup_dropdown(a, PopupDropdownKind::ThreatSource, lay.threat_source_combo);
                        ClickOut::None
                    }
                    PopupHit::AutoGeo => {
                        a.cfg.auto_geo = !a.cfg.auto_geo;
                        a.cfg.save();
                        if a.cfg.auto_geo {
                            trigger_geo(a);
                        } else {
                            a.geo_note.clear();
                            render_popup(a);
                        }
                        ClickOut::None
                    }
                    PopupHit::Refresh => { trigger_fetch(a); trigger_threat_fetch(a); ClickOut::None }
                    PopupHit::ThemeAuto => { a.cfg.popup_theme = "auto".into(); a.cfg.save(); render_all(a); ClickOut::None }
                    PopupHit::ThemeTransparent => { a.cfg.popup_theme = "transparent".into(); a.cfg.save(); render_all(a); ClickOut::None }
                    PopupHit::ThemeDark => { a.cfg.popup_theme = "dark".into(); a.cfg.save(); render_all(a); ClickOut::None }
                    PopupHit::ThemeLight => { a.cfg.popup_theme = "light".into(); a.cfg.save(); render_all(a); ClickOut::None }
                    PopupHit::NudgeLeft => { apply_action_menu(a, MENU_NUDGE_INC); ClickOut::None }
                    PopupHit::NudgeRight => { apply_action_menu(a, MENU_NUDGE_DEC); ClickOut::None }
                    PopupHit::ChkDistrictOverview => {
                        a.cfg.district_detail_overview = !a.cfg.district_detail_overview;
                        a.cfg.save();
                        trigger_fetch(a);
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkShelters => {
                        a.cfg.show_shelters = !a.cfg.show_shelters;
                        a.cfg.save();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkInfoFeed => {
                        a.cfg.show_info_feed = !a.cfg.show_info_feed;
                        a.cfg.save();
                        if a.cfg.show_info_feed {
                            trigger_threat_fetch(a);
                        }
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkNotifyAlert => {
                        a.cfg.notify_official_alert = !a.cfg.notify_official_alert;
                        a.cfg.save();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkNotifyStatus => {
                        a.cfg.notify_status_change = !a.cfg.notify_status_change;
                        a.cfg.save();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkNotifyError => {
                        a.cfg.notify_source_error = !a.cfg.notify_source_error;
                        a.cfg.save();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkCompact => {
                        a.cfg.compact_mode = !a.cfg.compact_mode;
                        a.cfg.save();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkSound => {
                        a.cfg.sound_enabled = !a.cfg.sound_enabled;
                        a.cfg.save();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::ChkCollapse => { apply_action_menu(a, MENU_COLLAPSE); ClickOut::None }
                    PopupHit::ChkAutostart => { apply_action_menu(a, MENU_AUTOSTART); ClickOut::None }
                    PopupHit::ChkAutoUpdate => {
                        a.cfg.auto_update = !a.cfg.auto_update;
                        a.cfg.save();
                        render_popup(a);
                        ClickOut::None
                    }
                    PopupHit::UpdateAction => {
                        match a.update_status.clone() {
                            UpdateStatus::Available(info) | UpdateStatus::DeferredForAlert(info) => {
                                trigger_update_install(a, info);
                            }
                            UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Error(_) => {
                                trigger_update_check(a, true);
                            }
                            _ => {}
                        }
                        ClickOut::None
                    }
                    PopupHit::LangUk => { apply_action_menu(a, MENU_LANG_UK); ClickOut::None }
                    PopupHit::LangEn => { apply_action_menu(a, MENU_LANG_EN); ClickOut::None }
                    PopupHit::Quit => ClickOut::Quit(a.pill_hwnd),
                    PopupHit::Map => {
                        a.popup.drag_active = true;
                        a.popup.drag_moved = false;
                        a.popup.drag_start = (x, y);
                        a.popup.drag_last = (x, y);
                        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
                        ClickOut::None
                    }
                    PopupHit::None => ClickOut::None,
                }
            })
            .unwrap_or(ClickOut::None);
            match out {
                ClickOut::None => {}
                ClickOut::Close => request_close_popup(),
                ClickOut::Quit(ph) => { let _ = DestroyWindow(ph); }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with_app(|a| {
                if a.popup.drag_active {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    let was_drag = a.popup.drag_moved;
                    a.popup.drag_active = false;
                    a.popup.drag_moved = false;
                    if !was_drag {
                        let (x, y) = mouse_xy(lparam, a.layout.dpr);
                        let lay = PopupLayout::compute(a.cfg.compact_mode, a.layout.screen_log.w, a.layout.screen_log.h, a.popup.show_zoom_reset());
                        let inner = rectf(
                            lay.map_rect.left + 1.0,
                            lay.map_rect.top + 1.0,
                            (lay.map_rect.right - lay.map_rect.left) - 2.0,
                            (lay.map_rect.bottom - lay.map_rect.top) - 2.0,
                        );
                        a.popup.ensure_map_levels_loaded();
                        let proj = MapProjection::from_bounds(
                            a.popup.map_data.bounds,
                            inner,
                            2.0,
                            true,
                            a.popup.zoom,
                            a.popup.pan_x,
                            a.popup.pan_y,
                        );
                        let has_dist_st = a
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.provider_response.as_ref())
                            .map(|pr| a.popup.map_data.districts.iter().any(|d| pr.records.contains_key(&d.id)))
                            .unwrap_or(false);
                        let active_level = a.popup.effective_hit_level(a.cfg.district_detail_overview, has_dist_st);
                        if let Some(hit) = hit_test_multilevel(&a.popup.map_data, x, y, &proj, active_level) {
                            a.popup.map_interaction.select_territory(&a.popup.map_data, &hit.id);
                            let wid_opt = hit
                                .widget_id
                                .as_deref()
                                .or_else(|| a.popup.map_data.widget_id_for_territory(&hit.id))
                                .and_then(|w| region_by_id(w).map(|r| r.id));
                            if let Some(rid) = wid_opt {
                                a.cfg.region_id = rid.to_string();
                                a.cfg.auto_geo = false;
                                a.cfg.save();
                                a.geo_note.clear();
                                render_all(a);
                            } else {
                                render_popup(a);
                            }
                        }
                    } else {
                        render_popup(a);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            with_app(|a| {
                a.popup.reset_view();
                render_popup(a);
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            request_close_popup();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[inline]
fn rectf(x: f32, y: f32, w: f32, h: f32) -> windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
    windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        log_warn(&format!("PANIC: {info}"));
    }));
    enable_per_monitor_dpi();

    let mutex_name = to_wide_null("Local\\TryvogaWidgetSingleInstanceMutex");
    unsafe {
        let _ = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
    }

    updater::cleanup_old_temp_installers();
    let mut cfg = WidgetConfig::load();
    cfg.autostart = is_autostart_enabled();
    log_info("Starting native Rust TryvogaWidget (Win32 + Direct2D)");

    let d2d = match D2dContext::new() {
        Ok(c) => c,
        Err(e) => {
            log_warn(&format!("Failed to initialize Direct2D: {e}"));
            return;
        }
    };

    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let pill_cls_w = to_wide_null("TryvogaPillWnd");
    let popup_cls_w = to_wide_null("TryvogaPopupWnd");

    unsafe {
        let wc_pill = WNDCLASSW {
            lpfnWndProc: Some(pill_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(pill_cls_w.as_ptr()),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc_pill);

        let wc_popup = WNDCLASSW {
            lpfnWndProc: Some(popup_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(popup_cls_w.as_ptr()),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        let _ = RegisterClassW(&wc_popup);

        let layout = compute_taskbar_layout(cfg.offset_x, cfg.collapsed);
        let (px, py, pw, ph) = layout.to_phys(layout.pill_log);

        let pill_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
            PCWSTR(pill_cls_w.as_ptr()),
            PCWSTR(to_wide_null("TryvogaWidget").as_ptr()),
            WS_POPUP,
            px,
            py,
            pw,
            ph,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("CreateWindowExW pill failed");
        apply_no_activate_style(pill_hwnd);

        let popup_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            PCWSTR(popup_cls_w.as_ptr()),
            PCWSTR(to_wide_null("Карта тривог").as_ptr()),
            WS_POPUP,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            POPUP_WIDTH,
            POPUP_HEIGHT,
            HWND::default(),
            None,
            hinst,
            None,
        )
        .expect("CreateWindowExW popup failed");

        let (sx, sy, is_v) = get_pill_sample_point_phys(&layout);
        let appearance = detect_taskbar_appearance(sx, sy, is_v);
        let (alert_tx, alert_rx) = mpsc::channel();
        let (geo_tx, geo_rx) = mpsc::channel();
        let (probe_tx, probe_rx) = mpsc::channel();
        let (threat_tx, threat_rx) = mpsc::channel();
        let (update_tx, update_rx) = mpsc::channel();

        let feed = match EventFeed::open(&config::get_events_db_path()) {
            Ok(f) => {
                log_info(&format!("EventFeed SQLite ready (v{})", f.sqlite_version()));
                f
            }
            Err(e) => {
                log_warn(&format!("Failed to open events SQLite DB ({e}); falling back to in-memory"));
                EventFeed::open_in_memory().expect("in-memory sqlite fallback")
            }
        };

        let mut state = AppState {
            d2d,
            pill_hwnd,
            popup_hwnd,
            cfg: cfg.clone(),
            layout,
            appearance,
            snapshot: None,
            feed,
            sync_state: BackgroundSyncState::default(),
            probe_results: Vec::new(),
            geo_note: String::new(),
            last_level: None,
            last_popup_close: Instant::now() - Duration::from_secs(1),
            rate_limit_until: None,
            menu_open: false,
            pill_hidden: false,
            pill_hovered: false,
            pill_dragging: false,
            pill_drag_start_pos: 0,
            pill_drag_start_off: 0,
            pill_drag_moved: false,
            pill_renderer: PillRenderer::new(),
            popup: PopupState::new(),
            alert_rx,
            alert_tx,
            geo_rx,
            geo_tx,
            probe_rx,
            probe_tx,
            threat_rx,
            threat_tx,
            last_threat_fetch: None,
            update_status: UpdateStatus::Idle,
            update_rx,
            update_tx,
            notified_update_version: None,
            initial_update_timer_done: false,
            tray_icon: HICON::default(),
            tray_level: None,
        };

        update_tray_icon(&mut state, AlertLevel::Error, "Віджет Тривога", true);
        render_pill(&mut state);
        let _ = ShowWindow(pill_hwnd, SW_SHOWNOACTIVATE);
        ensure_topmost(pill_hwnd);

        let poll_ms = (cfg.poll_interval_sec.max(5) * 1000) as u32;
        let _ = SetTimer(pill_hwnd, TIMER_POLL, poll_ms, None);
        let _ = SetTimer(pill_hwnd, TIMER_MAINTAIN, 1500, None);
        let _ = SetTimer(pill_hwnd, TIMER_THEME, 4000, None);
        let _ = SetTimer(pill_hwnd, TIMER_TOPMOST, 200, None);
        let _ = SetTimer(pill_hwnd, TIMER_UPDATE_CHECK, 20_000, None);

        trigger_fetch(&state);
        trigger_threat_fetch(&mut state);
        if cfg.auto_geo {
            trigger_geo(&mut state);
        }

        APP.with(|cell| *cell.borrow_mut() = Some(state));
        trim_working_set();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        APP.with(|cell| *cell.borrow_mut() = None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{format_duration_uk, parse_ubilling_payload, SimpleDateTime};
    use crate::regions::{load_map_geometry, load_neighbor_data, neighbors_of, normalize_region_name, resolve_region_by_coords, REGIONS};
    use crate::taskbar::{compute_popup_geometry, LogRect, TaskbarEdge, TaskbarLayout};
    use crate::theme_sync::{parse_translucent_tb_settings, relative_luminance, resolve_popup_surface};
    use crate::wash::{generate_wash_bgra, wash_grid_size};

    const SAMPLE_API: &str = r#"{
        "source": "Vadym Klymenko API",
        "states": {
            "Севастополь": {"alertnow": true, "changed": "2022-12-11 00:22:00"},
            "Рівненська область": {"alertnow": false, "changed": "2026-12-27 19:12:08"},
            "Житомирська область": {"alertnow": true, "changed": "2026-12-27 17:57:10"},
            "м. Київ": {"alertnow": false, "changed": "2026-12-27 19:22:46"},
            "Київська область": {"alertnow": true, "changed": "2026-12-27 18:03:38"},
            "Львівська область": {"alertnow": false, "changed": "2026-12-27 19:22:46"}
        }
    }"#;

    #[test]
    fn test_regions_and_symmetric_neighbors() {
        assert_eq!(REGIONS.len(), 27);
        for r in REGIONS {
            let nbs = neighbors_of(r.id);
            assert!(!nbs.is_empty());
            assert!(!nbs.contains(&r.id));
            for nb in nbs {
                assert!(neighbors_of(nb).contains(&r.id));
            }
        }
        assert_eq!(normalize_region_name("АР Крим"), Some("crimea"));
        assert_eq!(normalize_region_name("м. Київ"), Some("kyiv_city"));
        assert_eq!(normalize_region_name("Kyiv Oblast"), Some("kyiv_oblast"));
        assert_eq!(resolve_region_by_coords(50.4501, 30.5234), "kyiv_city");
        assert_eq!(resolve_region_by_coords(49.8397, 24.0297), "lviv");
    }

    #[test]
    fn test_embedded_geometry_and_neighbors() {
        let geom = load_map_geometry();
        assert_eq!(geom.polygons.len(), 25);
        let nd = load_neighbor_data();
        assert!(nd.regions.len() >= 100);
        assert!(nd.foreign_borders.len() >= 7);
        assert!(!nd.ukraine_borders.is_empty());
        for nb in &nd.regions {
            let low = nb.name.to_lowercase();
            assert!(!low.contains("крим") && !low.contains("crimea"));
        }
    }

    #[test]
    fn test_api_parsing_status_and_duration() {
        let snap = parse_ubilling_payload(SAMPLE_API);
        assert!(snap.error.is_none());
        assert!(snap.unmapped_keys.is_empty());
        assert_eq!(snap.alerts.len(), 6);
        let st_rivne = evaluate_region_status("rivne", Some(&snap), None);
        assert_eq!(st_rivne.level, AlertLevel::Nearby);
        let st_zhyt = evaluate_region_status("zhytomyr", Some(&snap), None);
        assert_eq!(st_zhyt.level, AlertLevel::Alert);
        let st_lviv = evaluate_region_status("lviv", Some(&snap), None);
        assert_eq!(st_lviv.level, AlertLevel::Clear);
        // Missing region MUST resolve to NoData, NEVER Clear
        let st_crimea = evaluate_region_status("crimea", Some(&snap), None);
        assert_eq!(st_crimea.level, AlertLevel::NoData);

        let now = SimpleDateTime { year: 2026, month: 12, day: 27, hour: 20, minute: 0, second: 0 };
        assert_eq!(format_duration_uk("2026-12-27 19:59:40", Some(now)), "<1 хв");
        assert_eq!(format_duration_uk("2026-12-27 19:45:00", Some(now)), "15 хв");
        assert_eq!(format_duration_uk("2026-12-27 18:00:00", Some(now)), "2 год");
        assert_eq!(format_duration_uk("2026-12-27 17:35:00", Some(now)), "2 год 25 хв");
    }

    #[test]
    fn test_theme_and_popup_geometry() {
        assert_eq!(relative_luminance((0, 0, 0)), 0.0);
        assert!((relative_luminance((255, 255, 255)) - 1.0).abs() < 0.01);
        assert_eq!(parse_translucent_tb_settings(r#"{"desktop_appearance":{"accent":"clear"}}"#), "clear");
        let app = TaskbarAppearance {
            translucent_tb_running: true,
            translucent_tb_mode: "clear".into(),
            ..Default::default()
        };
        let surf = resolve_popup_surface("auto", &app);
        assert!(surf.outer_bg.a < 0.7);

        let l_right = TaskbarLayout {
            edge: TaskbarEdge::Right,
            is_vertical: true,
            dpr: 1.25,
            mon_origin_phys: (0, 0),
            pill_log: LogRect { x: 1478, y: 560, w: 54, h: 68 },
            tray_log: LogRect { x: 1474, y: 0, w: 62, h: 864 },
            screen_log: LogRect { x: 0, y: 0, w: 1536, h: 864 },
        };
        let pr = compute_popup_geometry(&l_right, 690, 524);
        assert!(pr.right() < l_right.tray_log.left());
    }

    #[test]
    fn test_wash_silhouette_and_distinct_colors() {
        assert!(generate_wash_bgra(AlertLevel::Error, 690, 524, false).is_none());
        let (gw, gh) = wash_grid_size(690, 524);
        let wn = generate_wash_bgra(AlertLevel::Nearby, 690, 524, false).unwrap();
        let wa = generate_wash_bgra(AlertLevel::Alert, 690, 524, false).unwrap();
        assert_ne!(wn, wa);
        let alpha_at = |buf: &[u8], x: u32, y: u32| buf[((y * gw + x) * 4 + 3) as usize];
        assert!(alpha_at(&wn, 12, gh - 12) > 60);
        assert!(alpha_at(&wn, (gw as f32 * 0.42) as u32, gh - 12) > 20);
        assert_eq!(alpha_at(&wn, 12, 12), 0);
        assert_eq!(alpha_at(&wn, gw - 12, 12), 0);
        assert_eq!(alpha_at(&wn, gw - 12, gh - 12), 0);

        assert!(alpha_at(&wa, 12, gh - 12) > 60);
        assert_eq!(alpha_at(&wa, 12, 12), 0);
        assert_eq!(alpha_at(&wa, gw - 12, 12), 0);
        assert_eq!(alpha_at(&wa, gw - 12, gh - 12), 0);
    }

    #[test]
    fn test_nearby_wash_halfway_fade_to_green() {
        use crate::api::NearbyThreatKind;
        use crate::wash::generate_wash_bgra_with_nearby;

        let (gw, gh) = wash_grid_size(690, 524);
        let wn = generate_wash_bgra_with_nearby(
            AlertLevel::Nearby,
            NearbyThreatKind::Red,
            690,
            524,
            false,
        )
        .unwrap();
        let px_at = |u: f32, v: f32| {
            let x = (u * (gw - 1) as f32).round() as u32;
            let y = (v * (gh - 1) as f32).round() as u32;
            let i = ((y * gw + x) * 4) as usize;
            (wn[i + 2], wn[i + 1], wn[i], wn[i + 3]) // premul (R, G, B, A)
        };

        // Near bottom-left (s < 0.2): warm red tint blended over emerald green
        let (r0, g0, _b0, a0) = px_at(0.08, 0.92);
        assert!(a0 > 40, "expected visible bottom-left wash alpha, got {a0}");
        assert!(r0 > 0 && r0 > g0 / 2, "expected warm tint near bottom-left: R={r0}, G={g0}, A={a0}");

        // Past halfway along stroke (u=0.48, v=0.62 -> s ~ 0.61 > 0.45): pure emerald green
        let (r1, g1, _b1, a1) = px_at(0.48, 0.62);
        assert!(a1 > 20, "expected visible mid-stroke wash alpha, got {a1}");
        let unpremul_r1 = (r1 as u32) * 255 / (a1 as u32);
        let unpremul_g1 = (g1 as u32) * 255 / (a1 as u32);
        assert!(
            unpremul_g1 > unpremul_r1 + 90 && unpremul_r1 < 75 && unpremul_g1 > 150,
            "expected pure emerald green past halfway: R={r1}, G={g1}, A={a1} (unpremul R={unpremul_r1}, G={unpremul_g1})"
        );
    }

    #[test]
    fn test_english_localization_and_duration() {
        use crate::api::format_duration_lang;
        let now = SimpleDateTime { year: 2026, month: 12, day: 27, hour: 20, minute: 0, second: 0 };
        assert_eq!(format_duration_lang("2026-12-27 19:59:40", Some(now), true), "<1m");
        assert_eq!(format_duration_lang("2026-12-27 19:45:00", Some(now), true), "15m");
        assert_eq!(format_duration_lang("2026-12-27 18:00:00", Some(now), true), "2h");
        assert_eq!(format_duration_lang("2026-12-27 17:35:00", Some(now), true), "2h 25m");
        assert_eq!(format_duration_lang("2026-12-25 20:00:00", Some(now), true), "2d");
        let kc = region_by_id("kyiv_city").unwrap();
        assert_eq!(kc.display_name(true), "Kyiv City");
        assert_eq!(kc.display_short(true), "Kyiv");
        assert_eq!(regions::country_display("POL", "Польща", true), "Poland");
        assert_eq!(sorted_regions_for_ui_lang(true).len(), 27);
    }
}
