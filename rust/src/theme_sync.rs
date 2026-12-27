use serde_json::Value;
use std::fs;
use std::path::PathBuf;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
};

use crate::config::to_wide_null;

const PERSONALIZE_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
const DWM_KEY: &str = "Software\\Microsoft\\Windows\\DWM";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskbarAppearance {
    pub bg_rgb: (u8, u8, u8),
    pub is_light: bool,
    pub sampled_live: bool,
    pub translucent_tb_installed: bool,
    pub translucent_tb_running: bool,
    pub translucent_tb_mode: String,
    pub windows_system_light: bool,
    pub windows_accent_rgb: Option<(u8, u8, u8)>,
    pub source_label: String,
}

impl Default for TaskbarAppearance {
    fn default() -> Self {
        Self {
            bg_rgb: (0, 0, 0),
            is_light: false,
            sampled_live: false,
            translucent_tb_installed: false,
            translucent_tb_running: false,
            translucent_tb_mode: String::new(),
            windows_system_light: false,
            windows_accent_rgb: None,
            source_label: "Windows 11 · Темна".to_string(),
        }
    }
}

impl TaskbarAppearance {
    pub fn localized_source_label(&self, en: bool) -> String {
        if !en {
            return self.source_label.clone();
        }
        let s = self.source_label.as_str();
        s.replace("Прозора", "Clear")
            .replace("Розмиття", "Blur")
            .replace("Акрил", "Acrylic")
            .replace("Суцільна", "Opaque")
            .replace("Звичайна", "Normal")
            .replace("знайдено", "found")
            .replace("Акцент", "Accent")
            .replace("Світла", "Light")
            .replace("Темна", "Dark")
    }
}

fn ttb_mode_label(mode: &str) -> &str {
    match mode {
        "clear" => "Прозора",
        "blur" => "Розмиття",
        "acrylic" => "Акрил",
        "opaque" => "Суцільна",
        "normal" => "Звичайна",
        _ => mode,
    }
}

pub fn relative_luminance(rgb: (u8, u8, u8)) -> f32 {
    fn ch(c: u8) -> f32 {
        let s = (c as f32 / 255.0).clamp(0.0, 1.0);
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * ch(rgb.0) + 0.7152 * ch(rgb.1) + 0.0722 * ch(rgb.2)
}

pub fn parse_translucent_tb_settings(raw: &str) -> String {
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return String::new();
    };
    for sec in ["desktop_appearance", "normal_appearance", "maximized_window_appearance"] {
        if let Some(acc) = val.get(sec).and_then(|n| n.get("accent")).and_then(|v| v.as_str()) {
            let low = acc.trim().to_lowercase();
            if ["clear", "blur", "acrylic", "opaque", "normal"].contains(&low.as_str()) {
                return low;
            }
        }
    }
    String::new()
}

fn reg_read_u32(subkey: &str, value_name: &str) -> Option<u32> {
    let sub = to_wide_null(subkey);
    let val = to_wide_null(value_name);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sub.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut data = 0u32;
        let mut sz = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val.as_ptr()),
            None,
            None,
            Some(&mut data as *mut u32 as *mut u8),
            Some(&mut sz),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok { Some(data) } else { None }
    }
}

fn is_process_running(target_lower: &str) -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                let end = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..end]).to_lowercase();
                if name == target_lower {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

fn find_translucent_tb_info() -> (bool, bool, String) {
    let mut installed = false;
    let mut mode = String::new();
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let pkgs = PathBuf::from(local).join("Packages");
        if let Ok(entries) = fs::read_dir(pkgs) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_lowercase();
                if name.contains("translucenttb") {
                    installed = true;
                    let p = e.path();
                    candidates.push(p.join("LocalState").join("settings.json"));
                    candidates.push(p.join("RoamingState").join("settings.json"));
                }
            }
        }
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        let p = PathBuf::from(roaming).join("TranslucentTB");
        if p.exists() {
            installed = true;
            candidates.push(p.join("settings.json"));
        }
    }
    for c in candidates {
        if let Ok(raw) = fs::read_to_string(&c) {
            let parsed = parse_translucent_tb_settings(&raw);
            if !parsed.is_empty() {
                mode = parsed;
                break;
            }
        }
    }
    let running = is_process_running("translucenttb.exe");
    if running {
        installed = true;
        if mode.is_empty() {
            mode = "clear".to_string();
        }
    }
    (installed, running, mode)
}

fn sample_taskbar_rgb(phys_x: i32, phys_y: i32, is_vertical: bool) -> Option<(u8, u8, u8)> {
    if phys_x < 0 || phys_y < 0 {
        return None;
    }
    if !is_vertical && phys_x < 32 {
        return None;
    }
    if is_vertical && phys_y < 32 {
        return None;
    }
    unsafe {
        let hdc = GetDC(HWND::default());
        if hdc.0.is_null() {
            return None;
        }
        let mut rs = 0u32;
        let mut gs = 0u32;
        let mut bs = 0u32;
        let mut cnt = 0u32;
        for delta in [10, 14, 18, 22, 26] {
            let sx = if is_vertical { phys_x } else { phys_x - delta };
            let sy = if is_vertical { phys_y - delta } else { phys_y };
            let cref = GetPixel(hdc, sx, sy);
            if cref.0 == 0xFFFFFFFF {
                continue;
            }
            rs += cref.0 & 0xFF;
            gs += (cref.0 >> 8) & 0xFF;
            bs += (cref.0 >> 16) & 0xFF;
            cnt += 1;
        }
        let _ = ReleaseDC(HWND::default(), hdc);
        if cnt == 0 {
            return None;
        }
        Some(((rs / cnt) as u8, (gs / cnt) as u8, (bs / cnt) as u8))
    }
}

pub fn detect_taskbar_appearance(sample_x: i32, sample_y: i32, is_vertical: bool) -> TaskbarAppearance {
    let sys_light = reg_read_u32(PERSONALIZE_KEY, "SystemUsesLightTheme") == Some(1);
    let color_prev = reg_read_u32(PERSONALIZE_KEY, "ColorPrevalence") == Some(1);
    let accent_rgb = reg_read_u32(DWM_KEY, "AccentColor").map(|abgr| {
        (
            (abgr & 0xFF) as u8,
            ((abgr >> 8) & 0xFF) as u8,
            ((abgr >> 16) & 0xFF) as u8,
        )
    });

    let (ttb_installed, ttb_running, ttb_mode) = find_translucent_tb_info();
    let sampled = sample_taskbar_rgb(sample_x, sample_y, is_vertical);

    let (bg_rgb, is_light, sampled_live) = if let Some(rgb) = sampled {
        (rgb, relative_luminance(rgb) > 0.36, true)
    } else if color_prev {
        if let Some(acc) = accent_rgb {
            (acc, relative_luminance(acc) > 0.36, false)
        } else {
            ((20, 20, 22), false, false)
        }
    } else if sys_light {
        ((243, 243, 243), true, false)
    } else {
        ((20, 20, 22), false, false)
    };

    let source_label = if (ttb_running || ttb_installed) && !ttb_mode.is_empty() {
        format!("TranslucentTB · {}", ttb_mode_label(&ttb_mode))
    } else if ttb_installed {
        "TranslucentTB · знайдено".to_string()
    } else if color_prev && accent_rgb.is_some() {
        "Windows 11 · Акцент".to_string()
    } else if sys_light {
        "Windows 11 · Світла".to_string()
    } else {
        "Windows 11 · Темна".to_string()
    };

    TaskbarAppearance {
        bg_rgb,
        is_light,
        sampled_live,
        translucent_tb_installed: ttb_installed,
        translucent_tb_running: ttb_running,
        translucent_tb_mode: ttb_mode,
        windows_system_light: sys_light,
        windows_accent_rgb: accent_rgb,
        source_label,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn u8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a: a as f32 / 255.0,
        }
    }
    pub const fn hex(rgb: u32, a: f32) -> Self {
        Self {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PopupSurface {
    pub is_light: bool,
    pub outer_bg: Rgba,
    pub outer_border: Rgba,
    pub map_bg: Rgba,
    pub map_border: Rgba,
    pub drawer_bg: Rgba,
    pub drawer_border: Rgba,
    pub ctrl_bg: Rgba,
    pub ctrl_hover: Rgba,
    pub ctrl_border: Rgba,
}

fn mix_rgb(base: (u8, u8, u8), tint: (u8, u8, u8), w: f32) -> (u8, u8, u8) {
    let k = w.clamp(0.0, 1.0);
    (
        (base.0 as f32 * (1.0 - k) + tint.0 as f32 * k).round() as u8,
        (base.1 as f32 * (1.0 - k) + tint.1 as f32 * k).round() as u8,
        (base.2 as f32 * (1.0 - k) + tint.2 as f32 * k).round() as u8,
    )
}

pub fn resolve_popup_surface(popup_theme: &str, app: &TaskbarAppearance) -> PopupSurface {
    if popup_theme == "transparent" {
        if app.is_light {
            return PopupSurface {
                is_light: true,
                outer_bg: Rgba::u8(244, 245, 248, 178),
                outer_border: Rgba::u8(0, 0, 0, 34),
                map_bg: Rgba::u8(232, 236, 242, 165),
                map_border: Rgba::u8(0, 0, 0, 22),
                drawer_bg: Rgba::u8(255, 255, 255, 192),
                drawer_border: Rgba::u8(0, 0, 0, 24),
                ctrl_bg: Rgba::u8(255, 255, 255, 186),
                ctrl_hover: Rgba::u8(255, 255, 255, 235),
                ctrl_border: Rgba::u8(0, 0, 0, 36),
            };
        }
        return PopupSurface {
            is_light: false,
            outer_bg: Rgba::u8(14, 16, 20, 152),
            outer_border: Rgba::u8(255, 255, 255, 42),
            map_bg: Rgba::u8(10, 12, 16, 148),
            map_border: Rgba::u8(255, 255, 255, 24),
            drawer_bg: Rgba::u8(24, 26, 32, 178),
            drawer_border: Rgba::u8(255, 255, 255, 28),
            ctrl_bg: Rgba::u8(28, 30, 36, 178),
            ctrl_hover: Rgba::u8(42, 45, 54, 216),
            ctrl_border: Rgba::u8(255, 255, 255, 36),
        };
    }
    if popup_theme == "light" {
        return PopupSurface {
            is_light: true,
            outer_bg: Rgba::hex(0xf5f5f7, 1.0),
            outer_border: Rgba::u8(0, 0, 0, 30),
            map_bg: Rgba::u8(236, 239, 244, 232),
            map_border: Rgba::u8(0, 0, 0, 20),
            drawer_bg: Rgba::u8(255, 255, 255, 232),
            drawer_border: Rgba::u8(0, 0, 0, 18),
            ctrl_bg: Rgba::hex(0xffffff, 1.0),
            ctrl_hover: Rgba::hex(0xf3f4f6, 1.0),
            ctrl_border: Rgba::u8(0, 0, 0, 34),
        };
    }
    if popup_theme == "dark" {
        return PopupSurface {
            is_light: false,
            outer_bg: Rgba::hex(0x1c1c1c, 1.0),
            outer_border: Rgba::u8(255, 255, 255, 26),
            map_bg: Rgba::u8(18, 19, 22, 226),
            map_border: Rgba::u8(255, 255, 255, 18),
            drawer_bg: Rgba::u8(30, 30, 34, 224),
            drawer_border: Rgba::u8(255, 255, 255, 18),
            ctrl_bg: Rgba::hex(0x242424, 1.0),
            ctrl_hover: Rgba::hex(0x2d2d30, 1.0),
            ctrl_border: Rgba::u8(255, 255, 255, 28),
        };
    }

    // auto
    if app.translucent_tb_running && ["clear", "blur", "acrylic"].contains(&app.translucent_tb_mode.as_str()) {
        let ao = if app.translucent_tb_mode == "clear" { 152u8 } else { 186u8 };
        let am = if app.translucent_tb_mode == "clear" { 138u8 } else { 166u8 };
        if app.is_light {
            return PopupSurface {
                is_light: true,
                outer_bg: Rgba::u8(244, 245, 248, ao.saturating_add(26).min(220)),
                outer_border: Rgba::u8(0, 0, 0, 34),
                map_bg: Rgba::u8(232, 236, 242, am.saturating_add(22).min(210)),
                map_border: Rgba::u8(0, 0, 0, 22),
                drawer_bg: Rgba::u8(255, 255, 255, 192),
                drawer_border: Rgba::u8(0, 0, 0, 24),
                ctrl_bg: Rgba::u8(255, 255, 255, 188),
                ctrl_hover: Rgba::u8(255, 255, 255, 235),
                ctrl_border: Rgba::u8(0, 0, 0, 36),
            };
        }
        return PopupSurface {
            is_light: false,
            outer_bg: Rgba::u8(14, 16, 20, ao),
            outer_border: Rgba::u8(255, 255, 255, 42),
            map_bg: Rgba::u8(10, 12, 16, am),
            map_border: Rgba::u8(255, 255, 255, 24),
            drawer_bg: Rgba::u8(24, 26, 32, ao.saturating_add(24).min(215)),
            drawer_border: Rgba::u8(255, 255, 255, 28),
            ctrl_bg: Rgba::u8(28, 30, 36, 176),
            ctrl_hover: Rgba::u8(42, 45, 54, 214),
            ctrl_border: Rgba::u8(255, 255, 255, 36),
        };
    }

    if app.source_label == "Windows 11 · Акцент" {
        if let Some(acc) = app.windows_accent_rgb {
            if app.is_light {
                let ob = mix_rgb((245, 245, 247), acc, 0.16);
                let mb = mix_rgb((236, 239, 244), acc, 0.12);
                return PopupSurface {
                    is_light: true,
                    outer_bg: Rgba::u8(ob.0, ob.1, ob.2, 246),
                    outer_border: Rgba::u8(0, 0, 0, 30),
                    map_bg: Rgba::u8(mb.0, mb.1, mb.2, 235),
                    map_border: Rgba::u8(0, 0, 0, 20),
                    drawer_bg: Rgba::u8(255, 255, 255, 236),
                    drawer_border: Rgba::u8(0, 0, 0, 20),
                    ctrl_bg: Rgba::u8(255, 255, 255, 220),
                    ctrl_hover: Rgba::u8(255, 255, 255, 248),
                    ctrl_border: Rgba::u8(0, 0, 0, 34),
                };
            }
            let ob = mix_rgb((22, 24, 28), acc, 0.30);
            let cb = mix_rgb((32, 34, 40), acc, 0.24);
            let mb = mix_rgb((16, 18, 22), acc, 0.22);
            return PopupSurface {
                is_light: false,
                outer_bg: Rgba::u8(ob.0, ob.1, ob.2, 244),
                outer_border: Rgba::u8(255, 255, 255, 32),
                map_bg: Rgba::u8(mb.0, mb.1, mb.2, 236),
                map_border: Rgba::u8(255, 255, 255, 20),
                drawer_bg: Rgba::u8(cb.0, cb.1, cb.2, 240),
                drawer_border: Rgba::u8(255, 255, 255, 22),
                ctrl_bg: Rgba::u8(cb.0, cb.1, cb.2, 235),
                ctrl_hover: Rgba::u8(cb.0.saturating_add(14), cb.1.saturating_add(14), cb.2.saturating_add(14), 245),
                ctrl_border: Rgba::u8(255, 255, 255, 36),
            };
        }
    }

    if app.is_light || app.windows_system_light {
        resolve_popup_surface("light", app)
    } else {
        resolve_popup_surface("dark", app)
    }
}
