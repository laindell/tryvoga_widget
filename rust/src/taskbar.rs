use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect,
    GetWindowThreadProcessId, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};

use crate::config::to_wide_null;

pub const PILL_HORIZ_W: i32 = 172;
pub const PILL_HORIZ_H: i32 = 36;
pub const PILL_VERT_H: i32 = 68;
pub const PILL_COLLAPSED_HORIZ_W: i32 = 16;
pub const PILL_COLLAPSED_VERT_H: i32 = 16;

const DESKTOP_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "Windows.UI.Core.CoreWindow",
    "Xaml_WindowedPopupClass",
];

const OVERLAY_EXEMPT_EXES: &[&str] = &[
    "screenclippinghost.exe",
    "snippingtool.exe",
    "screensketch.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "sharex.exe",
    "lightshot.exe",
    "greenshot.exe",
    "flameshot.exe",
    "snipaste.exe",
    "picpick.exe",
    "gyazo.exe",
];

fn foreground_process_basename(hwnd: HWND) -> Option<String> {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        let name = full.rsplit(['\\', '/']).next().unwrap_or(&full);
        Some(name.to_ascii_lowercase())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskbarEdge {
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl LogRect {
    pub fn left(&self) -> i32 {
        self.x
    }
    pub fn top(&self) -> i32 {
        self.y
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn center_x(&self) -> i32 {
        self.x + self.w / 2
    }
    pub fn center_y(&self) -> i32 {
        self.y + self.h / 2
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TaskbarLayout {
    pub edge: TaskbarEdge,
    pub is_vertical: bool,
    pub dpr: f32,
    pub mon_origin_phys: (i32, i32),
    pub pill_log: LogRect,
    pub tray_log: LogRect,
    pub screen_log: LogRect,
}

impl TaskbarLayout {
    pub fn to_phys(&self, r: LogRect) -> (i32, i32, i32, i32) {
        let d = self.dpr;
        let x = self.mon_origin_phys.0 + (r.x as f32 * d).round() as i32;
        let y = self.mon_origin_phys.1 + (r.y as f32 * d).round() as i32;
        let w = (r.w as f32 * d).round().max(1.0) as i32;
        let h = (r.h as f32 * d).round().max(1.0) as i32;
        (x, y, w, h)
    }
}

pub fn enable_per_monitor_dpi() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn get_window_dpr(hwnd: HWND) -> f32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi >= 96 {
            dpi as f32 / 96.0
        } else {
            1.0
        }
    }
}

fn get_win_rect(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_ok() && r.right > r.left && r.bottom > r.top {
            Some((r.left, r.top, r.right, r.bottom))
        } else {
            None
        }
    }
}

fn get_monitor_info_and_dpi(hwnd: HWND) -> Option<((i32, i32, i32, i32), f32)> {
    unsafe {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        if hmon.0.is_null() {
            return None;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return None;
        }
        let mut dx = 96u32;
        let mut dy = 96u32;
        let dpr = if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_ok() && dx >= 72 {
            dx as f32 / 96.0
        } else {
            1.0
        };
        let r = mi.rcMonitor;
        Some(((r.left, r.top, r.right, r.bottom), dpr))
    }
}

fn phys_to_log(r: (i32, i32, i32, i32), ox: i32, oy: i32, dpr: f32) -> LogRect {
    let x = ((r.0 - ox) as f32 / dpr).round() as i32;
    let y = ((r.1 - oy) as f32 / dpr).round() as i32;
    let w = ((r.2 - r.0) as f32 / dpr).round() as i32;
    let h = ((r.3 - r.1) as f32 / dpr).round() as i32;
    LogRect { x, y, w, h }
}

pub fn compute_taskbar_layout(offset: i32, collapsed: bool) -> TaskbarLayout {
    let eff_hw = if collapsed { PILL_COLLAPSED_HORIZ_W } else { PILL_HORIZ_W };
    let eff_vh = if collapsed { PILL_COLLAPSED_VERT_H } else { PILL_VERT_H };

    let fallback_sg = LogRect {
        x: 0,
        y: 0,
        w: 1536,
        h: 864,
    };
    let fallback = TaskbarLayout {
        edge: TaskbarEdge::Bottom,
        is_vertical: false,
        dpr: 1.0,
        mon_origin_phys: (0, 0),
        pill_log: LogRect {
            x: fallback_sg.w - 280 - eff_hw - offset,
            y: fallback_sg.h - 48 + (48 - PILL_HORIZ_H) / 2,
            w: eff_hw,
            h: PILL_HORIZ_H,
        },
        tray_log: LogRect {
            x: 0,
            y: fallback_sg.h - 48,
            w: fallback_sg.w,
            h: 48,
        },
        screen_log: fallback_sg,
    };

    let tray_cls = to_wide_null("Shell_TrayWnd");
    let notify_cls = to_wide_null("TrayNotifyWnd");

    unsafe {
        let Ok(tray_hwnd) = FindWindowW(PCWSTR(tray_cls.as_ptr()), PCWSTR::null()) else {
            return fallback;
        };
        let Some(tray_phys) = get_win_rect(tray_hwnd) else {
            return fallback;
        };
        let notify_phys = FindWindowExW(tray_hwnd, HWND::default(), PCWSTR(notify_cls.as_ptr()), PCWSTR::null())
            .ok()
            .and_then(get_win_rect);

        let Some((mon_phys, dpr)) = get_monitor_info_and_dpi(tray_hwnd) else {
            return fallback;
        };
        let (ox, oy) = (mon_phys.0, mon_phys.1);
        let sg = phys_to_log(mon_phys, ox, oy, dpr);
        let tray_log = phys_to_log(tray_phys, ox, oy, dpr);
        let notify_log = notify_phys.map(|np| phys_to_log(np, ox, oy, dpr));

        let is_vertical = tray_log.h > tray_log.w;
        if is_vertical {
            let edge = if tray_log.center_x() < sg.center_x() {
                TaskbarEdge::Left
            } else {
                TaskbarEdge::Right
            };
            let pill_w = (tray_log.w - 6).clamp(44, 64);
            let pill_h = if collapsed {
                eff_vh
            } else {
                eff_vh.min((tray_log.h / 6).max(54))
            };
            let left_edge = tray_log.left() + (tray_log.w - pill_w) / 2;
            let bottom_edge = match notify_log {
                Some(nl) if nl.top() > tray_log.top() + 120 => nl.top() - offset,
                _ => tray_log.bottom() - 220 - offset,
            };
            let top_edge = (bottom_edge - pill_h).clamp(tray_log.top() + 8, tray_log.bottom() - pill_h - 8);
            return TaskbarLayout {
                edge,
                is_vertical: true,
                dpr,
                mon_origin_phys: (ox, oy),
                pill_log: LogRect {
                    x: left_edge,
                    y: top_edge,
                    w: pill_w,
                    h: pill_h,
                },
                tray_log,
                screen_log: sg,
            };
        }

        let edge = if tray_log.center_y() < sg.center_y() {
            TaskbarEdge::Top
        } else {
            TaskbarEdge::Bottom
        };
        let eff_h = PILL_HORIZ_H.min((tray_log.h - 4).max(24));
        let right_edge = match notify_log {
            Some(nl) if nl.left() > tray_log.left() + 120 => nl.left() - offset,
            _ => tray_log.right() - 240 - offset,
        };
        let left_edge = (right_edge - eff_hw).clamp(sg.left() + 8, sg.right() - eff_hw - 4);
        let top_edge = tray_log.top() + (tray_log.h - eff_h) / 2;
        TaskbarLayout {
            edge,
            is_vertical: false,
            dpr,
            mon_origin_phys: (ox, oy),
            pill_log: LogRect {
                x: left_edge,
                y: top_edge,
                w: eff_hw,
                h: eff_h,
            },
            tray_log,
            screen_log: sg,
        }
    }
}

pub fn compute_popup_geometry(layout: &TaskbarLayout, popup_w: i32, popup_h: i32) -> LogRect {
    let margin = 10;
    let sg = layout.screen_log;
    let pr = layout.pill_log;
    let tr = layout.tray_log;

    let (mut x, mut y) = match layout.edge {
        TaskbarEdge::Right => (tr.left() - popup_w - margin, pr.bottom() - popup_h + 12),
        TaskbarEdge::Left => (tr.right() + margin, pr.bottom() - popup_h + 12),
        TaskbarEdge::Top => (pr.right() - popup_w + 18, tr.bottom() + margin),
        TaskbarEdge::Bottom => (pr.right() - popup_w + 18, tr.top() - popup_h - margin),
    };

    x = x.clamp(sg.left() + margin, (sg.right() - popup_w - margin).max(sg.left() + margin));
    y = y.clamp(sg.top() + margin, (sg.bottom() - popup_h - margin).max(sg.top() + margin));
    LogRect {
        x,
        y,
        w: popup_w,
        h: popup_h,
    }
}

pub fn apply_no_activate_style(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as i32);
    }
}

pub fn ensure_topmost(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

pub fn is_fullscreen_app_active(self_hwnds: &[HWND]) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || self_hwnds.contains(&fg) {
            return false;
        }
        let mut buf = [0u16; 128];
        let len = GetClassNameW(fg, &mut buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&buf[..len as usize]);
            if DESKTOP_CLASSES.contains(&cls.as_str()) {
                return false;
            }
        }
        if let Some(exe) = foreground_process_basename(fg) {
            if OVERLAY_EXEMPT_EXES.contains(&exe.as_str()) {
                return false;
            }
        }
        let ex = GetWindowLongW(fg, GWL_EXSTYLE);
        if (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) as i32) != 0 {
            return false;
        }
        let Some(fg_rect) = get_win_rect(fg) else {
            return false;
        };
        let tray_cls = to_wide_null("Shell_TrayWnd");
        let target = FindWindowW(PCWSTR(tray_cls.as_ptr()), PCWSTR::null()).unwrap_or(fg);
        let Some((mon_rect, _)) = get_monitor_info_and_dpi(target) else {
            return false;
        };
        fg_rect.0 <= mon_rect.0 + 1
            && fg_rect.1 <= mon_rect.1 + 1
            && fg_rect.2 >= mon_rect.2 - 1
            && fg_rect.3 >= mon_rect.3 - 1
    }
}

pub fn get_pill_sample_point_phys(layout: &TaskbarLayout) -> (i32, i32, bool) {
    let (px, py, _pw, _ph) = layout.to_phys(layout.pill_log);
    if layout.is_vertical {
        let (tx, _ty, tw, _th) = layout.to_phys(layout.tray_log);
        (tx + tw / 2, py, true)
    } else {
        let (_tx, ty, _tw, th) = layout.to_phys(layout.tray_log);
        (px, ty + th / 2, false)
    }
}
