use std::collections::HashMap;
use std::path::PathBuf;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_BRUSH_PROPERTIES, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::api::{format_duration_lang, AlertLevel, RegionStatus, SimpleDateTime};
use crate::config::WidgetConfig;
use crate::d2d::{pt, rectf, D2dContext, LayeredSurface};
use crate::map_renderer::{
    build_status_map_from_oblast_alerts, draw_multilevel_map, hit_test_multilevel,
    hit_test_neighbor, AdminLevel, LodMode, LodThresholds, MapInteractionState, MapProjection,
    MapRenderOptions, MultiLevelMapData, DEFAULT_SIMPLIFY_TOLERANCES, MAX_MAP_ZOOM, MIN_MAP_ZOOM,
};
use crate::provider::{ProviderResponse, TerritoryAlertState};
use crate::regions::{country_display, neighbors_of, region_by_id};
use crate::taskbar::LogRect;
use crate::theme_sync::{resolve_popup_surface, PopupSurface, Rgba, TaskbarAppearance};
use crate::ubilling_provider::UbillingSource;
use crate::wash::{generate_wash_bgra, wash_grid_size};

pub const POPUP_WIDTH: i32 = 690;
pub const POPUP_HEIGHT_BASE: i32 = 524;
pub const POPUP_HEIGHT_DRAWER: i32 = 652;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupHit {
    None,
    Close,
    Map,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SettingsToggle,
    RegionCombo,
    SourceCombo,
    AutoGeo,
    Refresh,
    ThemeAuto,
    ThemeTransparent,
    ThemeDark,
    ThemeLight,
    NudgeLeft,
    NudgeRight,
    ChkSound,
    ChkCollapse,
    ChkAutostart,
    LangUk,
    LangEn,
    Quit,
}

#[inline]
fn contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

pub struct PopupLayout {
    pub w: f32,
    pub h: f32,
    pub close_btn: D2D_RECT_F,
    pub map_rect: D2D_RECT_F,
    pub zoom_in: D2D_RECT_F,
    pub zoom_out: D2D_RECT_F,
    pub zoom_reset: D2D_RECT_F,
    pub settings_btn: D2D_RECT_F,
    pub drawer_rect: D2D_RECT_F,
    pub region_combo: D2D_RECT_F,
    pub source_combo: D2D_RECT_F,
    pub auto_geo: D2D_RECT_F,
    pub refresh: D2D_RECT_F,
    pub theme_btns: [(PopupHit, &'static str, D2D_RECT_F); 4],
    pub detected_rect: D2D_RECT_F,
    pub nudge_l: D2D_RECT_F,
    pub offset_lbl: D2D_RECT_F,
    pub nudge_r: D2D_RECT_F,
    pub chk_sound: D2D_RECT_F,
    pub chk_collapse: D2D_RECT_F,
    pub chk_autostart: D2D_RECT_F,
    pub lang_uk: D2D_RECT_F,
    pub lang_en: D2D_RECT_F,
    pub quit_btn: D2D_RECT_F,
}

impl PopupLayout {
    pub fn compute(drawer_open: bool, show_zoom_reset: bool) -> Self {
        let w = POPUP_WIDTH as f32;
        let h = if drawer_open { POPUP_HEIGHT_DRAWER as f32 } else { POPUP_HEIGHT_BASE as f32 };
        let close_btn = rectf(w - 16.0 - 28.0, 25.0, 28.0, 28.0);
        let map_y = 72.0;
        let map_h = 398.0;
        let map_rect = rectf(16.0, map_y, w - 32.0, map_h);

        let zoom_in = rectf(map_rect.right - 10.0 - 26.0, map_rect.bottom - 10.0 - 26.0, 26.0, 26.0);
        let zoom_out = rectf(zoom_in.left - 4.0 - 26.0, zoom_in.top, 26.0, 26.0);
        let zoom_reset = if show_zoom_reset {
            rectf(zoom_out.left - 4.0 - 44.0, zoom_in.top, 44.0, 26.0)
        } else {
            rectf(-100.0, -100.0, 0.0, 0.0)
        };

        let legend_y = map_rect.bottom + 10.0;
        let settings_btn = rectf(w - 16.0 - 28.0, legend_y, 28.0, 28.0);

        let drawer_y = legend_y + 38.0;
        let drawer_rect = rectf(16.0, drawer_y, w - 32.0, 118.0);
        let dx = drawer_rect.left + 12.0;
        let dw = drawer_rect.right - drawer_rect.left - 24.0;

        // Row 0: Region dropdown + Ubilling source dropdown + Auto-geo + Refresh
        let r0y = drawer_y + 10.0;
        let refresh = rectf(dx + dw - 30.0, r0y, 30.0, 30.0);
        let auto_geo = rectf(refresh.left - 8.0 - 92.0, r0y, 92.0, 30.0);
        let source_combo = rectf(auto_geo.left - 8.0 - 140.0, r0y, 140.0, 30.0);
        let region_combo = rectf(dx, r0y, source_combo.left - 8.0 - dx, 30.0);

        // Row 1: Вікно + 4 segmented buttons + detected + Зсув
        let r1y = r0y + 40.0;
        let mut bx = dx + 42.0;
        let t_auto = rectf(bx, r1y, 46.0, 24.0);
        bx += 50.0;
        let t_trans = rectf(bx, r1y, 64.0, 24.0);
        bx += 68.0;
        let t_dark = rectf(bx, r1y, 56.0, 24.0);
        bx += 60.0;
        let t_light = rectf(bx, r1y, 56.0, 24.0);
        bx += 62.0;
        let detected_rect = rectf(bx, r1y, 165.0, 24.0);

        let nudge_r = rectf(dx + dw - 24.0, r1y, 24.0, 24.0);
        let offset_lbl = rectf(nudge_r.left - 42.0, r1y, 42.0, 24.0);
        let nudge_l = rectf(offset_lbl.left - 24.0, r1y, 24.0, 24.0);

        // Row 2: Checkboxes + Language (UA/EN) + Quit
        let r2y = r1y + 34.0;
        let chk_sound = rectf(dx, r2y, 112.0, 24.0);
        let chk_collapse = rectf(dx + 118.0, r2y, 134.0, 24.0);
        let chk_autostart = rectf(dx + 258.0, r2y, 168.0, 24.0);
        let quit_btn = rectf(dx + dw - 62.0, r2y - 1.0, 62.0, 26.0);
        let lang_en = rectf(quit_btn.left - 8.0 - 28.0, r2y, 28.0, 24.0);
        let lang_uk = rectf(lang_en.left - 4.0 - 28.0, r2y, 28.0, 24.0);

        Self {
            w,
            h,
            close_btn,
            map_rect,
            zoom_in,
            zoom_out,
            zoom_reset,
            settings_btn,
            drawer_rect,
            region_combo,
            source_combo,
            auto_geo,
            refresh,
            theme_btns: [
                (PopupHit::ThemeAuto, "Авто", t_auto),
                (PopupHit::ThemeTransparent, "Прозоре", t_trans),
                (PopupHit::ThemeDark, "Темне", t_dark),
                (PopupHit::ThemeLight, "Світле", t_light),
            ],
            detected_rect,
            nudge_l,
            offset_lbl,
            nudge_r,
            chk_sound,
            chk_collapse,
            chk_autostart,
            lang_uk,
            lang_en,
            quit_btn,
        }
    }

    pub fn hit_test(&self, x: f32, y: f32, drawer_open: bool, show_zoom_reset: bool) -> PopupHit {
        if contains(self.close_btn, x, y) {
            return PopupHit::Close;
        }
        if contains(self.zoom_in, x, y) {
            return PopupHit::ZoomIn;
        }
        if contains(self.zoom_out, x, y) {
            return PopupHit::ZoomOut;
        }
        if show_zoom_reset && contains(self.zoom_reset, x, y) {
            return PopupHit::ZoomReset;
        }
        if contains(self.map_rect, x, y) {
            return PopupHit::Map;
        }
        if contains(self.settings_btn, x, y) {
            return PopupHit::SettingsToggle;
        }
        if drawer_open {
            if contains(self.region_combo, x, y) {
                return PopupHit::RegionCombo;
            }
            if contains(self.source_combo, x, y) {
                return PopupHit::SourceCombo;
            }
            if contains(self.auto_geo, x, y) {
                return PopupHit::AutoGeo;
            }
            if contains(self.refresh, x, y) {
                return PopupHit::Refresh;
            }
            for (hit, _, r) in self.theme_btns {
                if contains(r, x, y) {
                    return hit;
                }
            }
            if contains(self.nudge_l, x, y) {
                return PopupHit::NudgeLeft;
            }
            if contains(self.nudge_r, x, y) {
                return PopupHit::NudgeRight;
            }
            if contains(self.chk_sound, x, y) {
                return PopupHit::ChkSound;
            }
            if contains(self.chk_collapse, x, y) {
                return PopupHit::ChkCollapse;
            }
            if contains(self.chk_autostart, x, y) {
                return PopupHit::ChkAutostart;
            }
            if contains(self.lang_uk, x, y) {
                return PopupHit::LangUk;
            }
            if contains(self.lang_en, x, y) {
                return PopupHit::LangEn;
            }
            if contains(self.quit_btn, x, y) {
                return PopupHit::Quit;
            }
        }
        PopupHit::None
    }
}

pub struct PopupState {
    pub visible: bool,
    pub drawer_open: bool,
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub hover_hit: PopupHit,
    pub hover_region: Option<&'static str>,
    pub hover_neighbor: Option<String>,
    pub hover_pos: (f32, f32),
    pub drag_active: bool,
    pub drag_moved: bool,
    pub drag_start: (f32, f32),
    pub drag_last: (f32, f32),
    pub map_data: MultiLevelMapData,
    pub map_interaction: MapInteractionState,
    pub active_lod: AdminLevel,
    geodata_dir: Option<PathBuf>,
    geodata_searched: bool,
    pub surface: LayeredSurface,
    wash_key: Option<(AlertLevel, u32, u32, bool)>,
    wash_bgra: Option<Vec<u8>>,
    wash_grid: (u32, u32),
}

impl PopupState {
    pub fn new() -> Self {
        Self {
            visible: false,
            drawer_open: false,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            hover_hit: PopupHit::None,
            hover_region: None,
            hover_neighbor: None,
            hover_pos: (0.0, 0.0),
            drag_active: false,
            drag_moved: false,
            drag_start: (0.0, 0.0),
            drag_last: (0.0, 0.0),
            map_data: MultiLevelMapData::new(),
            map_interaction: MapInteractionState::default(),
            active_lod: AdminLevel::Oblast,
            geodata_dir: None,
            geodata_searched: false,
            surface: LayeredSurface::new(),
            wash_key: None,
            wash_bgra: None,
            wash_grid: (0, 0),
        }
    }

    pub fn ensure_map_levels_loaded(&mut self) {
        if !self.geodata_searched {
            self.geodata_dir = MultiLevelMapData::discover_geodata_dir();
            self.geodata_searched = true;
        }
        let (_t1, t2, t3) = DEFAULT_SIMPLIFY_TOLERANCES;
        if !self.map_data.is_level_loaded(AdminLevel::Oblast) {
            self.map_data = MultiLevelMapData::from_embedded_oblasts();
        }
        if self.zoom >= 1.5 && !self.map_data.is_level_loaded(AdminLevel::District) {
            if let Some(ref dir) = self.geodata_dir {
                let p = dir.join("districts.geojson");
                if p.is_file() {
                    let _ = self.map_data.load_level_from_file(AdminLevel::District, &p, Some(t2));
                }
            }
        }
        if self.zoom >= 3.5 && !self.map_data.is_level_loaded(AdminLevel::Hromada) {
            if let Some(ref dir) = self.geodata_dir {
                let p = dir.join("hromadas.geojson");
                if p.is_file() {
                    let _ = self.map_data.load_level_from_file(AdminLevel::Hromada, &p, Some(t3));
                }
            }
        }
    }

    pub fn release_heavy_buffers(&mut self) {
        self.surface.release();
        self.wash_key = None;
        self.wash_bgra = None;
        self.hover_hit = PopupHit::None;
        self.hover_region = None;
        self.hover_neighbor = None;
        self.map_interaction.clear_hover();
        self.drag_active = false;
        self.drag_moved = false;
    }

    pub fn show_zoom_reset(&self) -> bool {
        (self.zoom - 1.0).abs() > 0.02 || self.pan_x.abs() > 2.0 || self.pan_y.abs() > 2.0
    }

    pub fn clamp_pan(&mut self) {
        let lay = PopupLayout::compute(self.drawer_open, self.show_zoom_reset());
        let mw = (lay.map_rect.right - lay.map_rect.left) as f64;
        let mh = (lay.map_rect.bottom - lay.map_rect.top) as f64;
        let lx = mw * (0.30 + 0.52 * (self.zoom - MIN_MAP_ZOOM).max(0.0));
        let ly = mh * (0.30 + 0.52 * (self.zoom - MIN_MAP_ZOOM).max(0.0));
        self.pan_x = self.pan_x.clamp(-lx, lx);
        self.pan_y = self.pan_y.clamp(-ly, ly);
    }

    pub fn set_zoom(&mut self, new_zoom: f64, anchor: Option<(f32, f32)>) {
        let clamped = new_zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM);
        if (clamped - self.zoom).abs() < 1e-4 {
            return;
        }
        let lay = PopupLayout::compute(self.drawer_open, self.show_zoom_reset());
        let cx = (lay.map_rect.left + lay.map_rect.right) as f64 / 2.0;
        let cy = (lay.map_rect.top + lay.map_rect.bottom) as f64 / 2.0;
        let (ax, ay) = anchor.map(|(x, y)| (x as f64, y as f64)).unwrap_or((cx, cy));
        let ratio = clamped / self.zoom;
        self.pan_x = (ax - cx) - (ax - cx - self.pan_x) * ratio;
        self.pan_y = (ay - cy) - (ay - cy - self.pan_y) * ratio;
        self.zoom = clamped;
        self.clamp_pan();
    }

    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    pub fn update_hover_map(&mut self, x: f32, y: f32) -> bool {
        self.ensure_map_levels_loaded();
        let lay = PopupLayout::compute(self.drawer_open, self.show_zoom_reset());
        let mrect = lay.map_rect;
        let inner = rectf(
            mrect.left + 1.0,
            mrect.top + 1.0,
            (mrect.right - mrect.left) - 2.0,
            (mrect.bottom - mrect.top) - 2.0,
        );
        let proj = MapProjection::from_bounds(self.map_data.bounds, inner, 2.0, true, self.zoom, self.pan_x, self.pan_y);
        let active_level = self.map_data.active_level_for_zoom(self.zoom, LodThresholds::default(), LodMode::Auto);
        let hit = hit_test_multilevel(&self.map_data, x, y, &proj, active_level);

        let (new_id, new_level, new_r) = match hit {
            Some(ref h) => {
                let wid = h
                    .widget_id
                    .as_deref()
                    .or_else(|| self.map_data.widget_id_for_territory(&h.id))
                    .and_then(|w| region_by_id(w).map(|r| r.id));
                (Some(h.id.clone()), Some(h.level), wid)
            }
            None => (None, None, None),
        };
        let new_n = if new_id.is_none() {
            hit_test_neighbor(x, y, inner, 2.0, self.zoom, self.pan_x, self.pan_y).map(|nb| nb.id.clone())
        } else {
            None
        };
        let changed = new_id != self.map_interaction.hovered_id
            || new_level != self.map_interaction.hovered_level
            || new_n != self.map_interaction.hovered_neighbor_id;
        self.map_interaction.hovered_id = new_id;
        self.map_interaction.hovered_level = new_level;
        self.map_interaction.hovered_neighbor_id = new_n.clone();
        self.hover_region = new_r;
        self.hover_neighbor = new_n;
        self.hover_pos = (x, y);
        changed
    }

    fn ensure_wash_bitmap(&mut self, d2d: &D2dContext, level: AlertLevel, w: u32, h: u32, is_light: bool) -> Option<ID2D1Bitmap> {
        if matches!(level, AlertLevel::Error | AlertLevel::NoData | AlertLevel::Uncertain) {
            return None;
        }
        let key = (level, w, h, is_light);
        if self.wash_key != Some(key) {
            self.wash_bgra = generate_wash_bgra(level, w, h, is_light);
            self.wash_grid = wash_grid_size(w, h);
            self.wash_key = Some(key);
        }
        let data = self.wash_bgra.as_ref()?;
        let (gw, gh) = self.wash_grid;
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            d2d.dc_rt
                .CreateBitmap(D2D_SIZE_U { width: gw, height: gh }, Some(data.as_ptr() as *const _), gw * 4, &props)
                .ok()
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        d2d: &D2dContext,
        hwnd: HWND,
        pop_log: LogRect,
        dpr: f32,
        mon_origin_phys: (i32, i32),
        status: &RegionStatus,
        alerts: &HashMap<&'static str, bool>,
        provider_resp: Option<&ProviderResponse>,
        changed_at: &HashMap<&'static str, String>,
        fetched_at: Option<SimpleDateTime>,
        active_source_label: &str,
        used_fallback: bool,
        source_error_note: Option<&str>,
        last_success_at: Option<SimpleDateTime>,
        cfg: &WidgetConfig,
        appearance: &TaskbarAppearance,
        geo_note: &str,
    ) {
        let lay = PopupLayout::compute(self.drawer_open, self.show_zoom_reset());
        let px = mon_origin_phys.0 + (pop_log.x as f32 * dpr).round() as i32;
        let py = mon_origin_phys.1 + (pop_log.y as f32 * dpr).round() as i32;
        let pw = (lay.w * dpr).round() as i32;
        let ph = (lay.h * dpr).round() as i32;
        if !self.surface.ensure(pw, ph) {
            return;
        }
        let surf: PopupSurface = resolve_popup_surface(&cfg.popup_theme, appearance);
        let light = surf.is_light;
        let wash_bmp = self.ensure_wash_bitmap(d2d, status.level, lay.w as u32, lay.h as u32, light);

        if !self.surface.begin_draw(d2d, dpr) {
            return;
        }

        let outer = rectf(0.8, 0.8, lay.w - 1.6, lay.h - 1.6);
        d2d.fill_rr(outer, 12.0, surf.outer_bg);

        // Diagonal textured brush wash clipped cleanly to outer rounded corners
        if let Some(bmp) = wash_bmp {
            let (gw, gh) = self.wash_grid;
            if gw > 0 && gh > 0 {
                let bmp_props = D2D1_BITMAP_BRUSH_PROPERTIES {
                    extendModeX: D2D1_EXTEND_MODE_CLAMP,
                    extendModeY: D2D1_EXTEND_MODE_CLAMP,
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                };
                let brush_props = D2D1_BRUSH_PROPERTIES {
                    opacity: 1.0,
                    transform: Matrix3x2 {
                        M11: (outer.right - outer.left) / gw as f32,
                        M12: 0.0,
                        M21: 0.0,
                        M22: (outer.bottom - outer.top) / gh as f32,
                        M31: outer.left,
                        M32: outer.top,
                    },
                };
                unsafe {
                    if let Ok(wash_brush) = d2d
                        .dc_rt
                        .CreateBitmapBrush(&bmp, Some(&bmp_props), Some(&brush_props))
                    {
                        d2d.dc_rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: outer,
                                radiusX: 12.0,
                                radiusY: 12.0,
                            },
                            &wash_brush,
                        );
                    }
                }
            }
        }
        d2d.stroke_rr(outer, 12.0, surf.outer_border, 1.0);

        // Header directly on main window (no card box, no left line)
        let en = cfg.is_en();
        let info = region_by_id(status.region_id);
        let reg_name = info.map(|i| i.display_name(en)).unwrap_or(status.region_id);
        let dur_txt = format_duration_lang(&status.changed_at, None, en);
        let (title, subtitle, accent) = match status.level {
            AlertLevel::Alert => {
                let dur = if !dur_txt.is_empty() {
                    if en { format!("  ·  active for {dur_txt}") } else { format!("  ·  триває {dur_txt}") }
                } else {
                    String::new()
                };
                (
                    if en { "Air Raid Alert" } else { "Повітряна тривога" },
                    format!("{reg_name}{dur}"),
                    if light { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xff7b72, 1.0) },
                )
            }
            AlertLevel::Warning => (
                if en { "Yellow Alert Level" } else { "Жовтий рівень загрози" },
                if en {
                    format!("{reg_name}  ·  heightened threat level")
                } else {
                    format!("{reg_name}  ·  підвищений рівень загрози")
                },
                if light { Rgba::hex(0x8a5a00, 1.0) } else { Rgba::hex(0xf2c14e, 1.0) },
            ),
            AlertLevel::Uncertain => (
                if en { "Source Conflict" } else { "Конфлікт джерел" },
                if en {
                    format!("{reg_name}  ·  sources report conflicting statuses")
                } else {
                    format!("{reg_name}  ·  джерела дають різні статуси")
                },
                if light { Rgba::hex(0xbe185d, 1.0) } else { Rgba::hex(0xf472b6, 1.0) },
            ),
            AlertLevel::Nearby => {
                let nb_list: Vec<&str> = status
                    .nearby_regions
                    .iter()
                    .take(4)
                    .map(|n| region_by_id(n).map(|i| i.display_short(en)).unwrap_or(*n))
                    .collect();
                let mut joined = nb_list.join(", ");
                if status.nearby_regions.len() > 4 {
                    joined.push_str(&format!(" +{}", status.nearby_regions.len() - 4));
                }
                let prefix = if en {
                    if status.nearby_regions.len() == 1 {
                        "alert in neighboring region"
                    } else {
                        "alert in neighboring regions"
                    }
                } else if status.nearby_regions.len() == 1 {
                    "тривога в сусідній області"
                } else {
                    "тривога в сусідніх областях"
                };
                (
                    if en { "Alert Nearby" } else { "Тривога поруч" },
                    format!("{reg_name}  ·  {prefix}: {joined}"),
                    if light { Rgba::hex(0x7c3aed, 1.0) } else { Rgba::hex(0xc49bff, 1.0) },
                )
            }
            AlertLevel::Clear => (
                if en { "All Clear" } else { "Тривоги немає" },
                if en {
                    format!("{reg_name}  ·  calm in your region and nearby")
                } else {
                    format!("{reg_name}  ·  у вас і поруч спокійно")
                },
                if light { Rgba::hex(0x137333, 1.0) } else { Rgba::hex(0x56c288, 1.0) },
            ),
            AlertLevel::NoData => (
                if en { "No Data" } else { "Немає даних" },
                if en {
                    format!("{reg_name}  ·  no data from provider")
                } else {
                    format!("{reg_name}  ·  дані від провайдера відсутні")
                },
                Rgba::hex(0x6b7280, 1.0),
            ),
            AlertLevel::Error => (
                if en { "No Connection" } else { "Немає зв'язку" },
                status.error.clone().unwrap_or_else(|| if en { "Failed to fetch data" } else { "Не вдалося отримати дані" }.to_string()),
                Rgba::hex(0x6b7280, 1.0),
            ),
        };

        let title_col = if light { Rgba::hex(0x111827, 1.0) } else { Rgba::hex(0xffffff, 1.0) };
        let sub_col = if light { Rgba::hex(0x374151, 1.0) } else { Rgba::hex(0xe2e8f0, 1.0) };
        let upd_col = if light { Rgba::hex(0x4b5563, 1.0) } else { Rgba::hex(0xcbd5e1, 1.0) };
        let ico_col = if light { Rgba::hex(0x4b5563, 1.0) } else { Rgba::hex(0xd4d4d8, 1.0) };
        let green_col = if light { Rgba::hex(0x137333, 1.0) } else { Rgba::hex(0x56c288, 1.0) };

        let tf_title = d2d.make_text_format("Segoe UI", 18.0, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_sub = d2d.make_text_format("Segoe UI", 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_cnt = d2d.make_text_format("Cascadia Mono", 12.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_upd = d2d.make_text_format("Cascadia Mono", 10.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_src = d2d.make_text_format("Cascadia Mono", 9.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        d2d.draw_text(title, &tf_title, rectf(20.0, 16.0, 444.0, 24.0), title_col);
        d2d.draw_text(&subtitle, &tf_sub, rectf(20.0, 41.0, 444.0, 18.0), sub_col);
        if status.level != AlertLevel::Error {
            let cnt_txt = if en {
                format!("{} / 27 reg.", status.total_active)
            } else {
                format!("{} / 27 обл.", status.total_active)
            };
            d2d.draw_text(&cnt_txt, &tf_cnt, rectf(468.0, 15.0, 166.0, 16.0), accent);
        }
        if let Some(dt) = fetched_at {
            let upd_txt = if en {
                format!("updated {}", dt.format_hhmm())
            } else {
                format!("оновлено {}", dt.format_hhmm())
            };
            d2d.draw_text(&upd_txt, &tf_upd, rectf(468.0, 32.0, 166.0, 14.0), upd_col);
        } else if let Some(dt) = last_success_at {
            let upd_txt = if en {
                format!("last ok {}", dt.format_hhmm())
            } else {
                format!("ост. успіх {}", dt.format_hhmm())
            };
            d2d.draw_text(&upd_txt, &tf_upd, rectf(468.0, 32.0, 166.0, 14.0), upd_col);
        }
        let chosen_src = UbillingSource::from_key_or_default(&cfg.ubilling_source);
        let base_src_lbl = if !active_source_label.is_empty() {
            active_source_label.to_string()
        } else if cfg.provider == "neptun" {
            "NEPTUN · neptun.in.ua".to_string()
        } else if cfg.provider == "alerts_in_ua" {
            "Alerts.in.ua · v2".to_string()
        } else {
            chosen_src.display_label().to_string()
        };
        let src_hdr_lbl = if used_fallback {
            if en {
                format!("{base_src_lbl} · fallback")
            } else {
                format!("{base_src_lbl} · резерв")
            }
        } else {
            base_src_lbl
        };
        d2d.draw_text(&src_hdr_lbl, &tf_src, rectf(468.0, 47.0, 166.0, 13.0), upd_col);
        if self.hover_hit == PopupHit::Close {
            d2d.fill_rr(lay.close_btn, 6.0, if light { Rgba::u8(0, 0, 0, 22) } else { Rgba::u8(255, 255, 255, 30) });
        }
        d2d.draw_close((lay.close_btn.left + lay.close_btn.right) / 2.0, (lay.close_btn.top + lay.close_btn.bottom) / 2.0, 13.0, ico_col, 1.5);

        // Map container & multi-level vector map
        self.ensure_map_levels_loaded();
        let target_oid = self.map_data.oblast_id_for_widget_id(status.region_id).map(|s| s.to_string());
        if target_oid.is_some() && self.map_interaction.selected_oblast_id != target_oid {
            self.map_interaction.select_oblast_by_widget_id(&self.map_data, status.region_id);
        }
        let statuses = if let Some(pr) = provider_resp {
            pr.to_map_statuses(status.region_id)
        } else {
            build_status_map_from_oblast_alerts(&self.map_data, alerts, status.region_id)
        };

        d2d.fill_rr(lay.map_rect, 8.0, surf.map_bg);
        let inner_map = rectf(
            lay.map_rect.left + 1.0,
            lay.map_rect.top + 1.0,
            (lay.map_rect.right - lay.map_rect.left) - 2.0,
            (lay.map_rect.bottom - lay.map_rect.top) - 2.0,
        );
        let stats = draw_multilevel_map(
            d2d,
            inner_map,
            &self.map_data,
            &statuses,
            &self.map_interaction,
            &MapRenderOptions {
                light_mode: light,
                padding: 2.0,
                show_labels: true,
                include_neighbors: true,
                zoom: self.zoom,
                pan_x: self.pan_x,
                pan_y: self.pan_y,
                en,
                lod_thresholds: LodThresholds::default(),
                lod_mode: LodMode::Auto,
            },
        );
        self.active_lod = stats.active_level;
        d2d.stroke_rr(lay.map_rect, 8.0, surf.map_border, 1.0);

        // Floating zoom controls inside map bottom-right
        let z_bg = if light { Rgba::u8(255, 255, 255, 212) } else { Rgba::u8(24, 26, 32, 200) };
        let z_hv = if light { Rgba::u8(255, 255, 255, 245) } else { Rgba::u8(42, 45, 54, 236) };
        let z_bd = if light { Rgba::u8(0, 0, 0, 42) } else { Rgba::u8(255, 255, 255, 42) };
        let z_fg = if light { Rgba::hex(0x1f2937, 1.0) } else { Rgba::hex(0xe5e7eb, 1.0) };

        // Subtle LOD indicator badge inside map bottom-left
        let lod_txt = self.active_lod.display_label(en);
        let lod_w = (lod_txt.chars().count() as f32 * 6.5 + 18.0).max(62.0);
        let lod_r = rectf(lay.map_rect.left + 10.0, lay.map_rect.bottom - 10.0 - 24.0, lod_w, 24.0);
        d2d.fill_rr(lod_r, 6.0, z_bg);
        d2d.stroke_rr(lod_r, 6.0, z_bd, 1.0);
        let tf_lod = d2d.make_text_format("Segoe UI", 10.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        d2d.draw_text(lod_txt, &tf_lod, lod_r, z_fg);

        // Mandatory NEPTUN attribution badge when NEPTUN is active (directly or via fallback)
        let mut left_badge_right = lod_r.right;
        if cfg.provider == "neptun" || active_source_label.to_ascii_uppercase().contains("NEPTUN") {
            let attr_txt = crate::neptun_provider::NeptunProvider::attribution(en);
            let attr_w = (attr_txt.chars().count() as f32 * 5.8 + 18.0).max(168.0);
            let attr_r = rectf(left_badge_right + 6.0, lod_r.top, attr_w, 24.0);
            d2d.fill_rr(attr_r, 6.0, z_bg);
            d2d.stroke_rr(attr_r, 6.0, z_bd, 1.0);
            let tf_attr = d2d.make_text_format("Segoe UI", 9.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(attr_txt, &tf_attr, attr_r, z_fg);
            left_badge_right = attr_r.right;
        }

        // Compact primary-source error badge when failover is active
        if used_fallback {
            if let Some(err_note) = source_error_note.filter(|s| !s.is_empty()) {
                let short_err: String = if err_note.chars().count() > 28 {
                    format!("{}…", err_note.chars().take(27).collect::<String>())
                } else {
                    err_note.to_string()
                };
                let badge_txt = if en {
                    format!("Fallback: {short_err}")
                } else {
                    format!("Резерв: {short_err}")
                };
                let bw = (badge_txt.chars().count() as f32 * 5.6 + 16.0).min(lay.zoom_out.left - left_badge_right - 14.0);
                if bw >= 72.0 {
                    let br = rectf(left_badge_right + 6.0, lod_r.top, bw, 24.0);
                    let err_bg = if light { Rgba::u8(254, 242, 242, 232) } else { Rgba::u8(62, 28, 34, 224) };
                    let err_bd = if light { Rgba::hex(0xbe185d, 0.7) } else { Rgba::hex(0xf472b6, 0.7) };
                    let err_fg = if light { Rgba::hex(0x9d174d, 1.0) } else { Rgba::hex(0xfbcfe8, 1.0) };
                    d2d.fill_rr(br, 6.0, err_bg);
                    d2d.stroke_rr(br, 6.0, err_bd, 1.0);
                    let tf_eb = d2d.make_text_format("Segoe UI", 9.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    d2d.draw_text(&badge_txt, &tf_eb, br, err_fg);
                }
            }
        }

        let draw_zbtn = |r: D2D_RECT_F, hovered: bool| {
            d2d.fill_rr(r, 6.0, if hovered { z_hv } else { z_bg });
            d2d.stroke_rr(r, 6.0, z_bd, 1.0);
        };
        if self.show_zoom_reset() {
            draw_zbtn(lay.zoom_reset, self.hover_hit == PopupHit::ZoomReset);
            let tf_zr = d2d.make_text_format("Cascadia Mono", 10.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(&format!("{}%", (self.zoom * 100.0).round() as i32), &tf_zr, lay.zoom_reset, z_fg);
        }
        draw_zbtn(lay.zoom_out, self.hover_hit == PopupHit::ZoomOut);
        d2d.draw_minus((lay.zoom_out.left + lay.zoom_out.right) / 2.0, (lay.zoom_out.top + lay.zoom_out.bottom) / 2.0, 12.5, z_fg, 1.5);
        draw_zbtn(lay.zoom_in, self.hover_hit == PopupHit::ZoomIn);
        d2d.draw_plus((lay.zoom_in.left + lay.zoom_in.right) / 2.0, (lay.zoom_in.top + lay.zoom_in.bottom) / 2.0, 12.5, z_fg, 1.5);

        // Legend row + settings toggle button
        let leg_cy = (lay.settings_btn.top + lay.settings_btn.bottom) / 2.0;
        let tf_leg = d2d.make_text_format("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let leg_col = if light { Rgba::hex(0x4b5563, 1.0) } else { Rgba::hex(0xcbd5e1, 1.0) };
        let mut lx = 18.0;
        let legend_items = if en {
            [
                (0xd9443b, "Alert", 40.0),
                (0xf2c14e, "Yellow", 44.0),
                (0xb77cff, "Nearby", 48.0),
                (0x56c288, "Your region", 74.0),
                (0x52525b, "Clear", 38.0),
            ]
        } else {
            [
                (0xd9443b, "Тривога", 52.0),
                (0xf2c14e, "Жовтий", 48.0),
                (0xb77cff, "Поруч", 44.0),
                (0x56c288, "Ваш регіон", 68.0),
                (0x52525b, "Тихо", 36.0),
            ]
        };
        for (dot_hex, txt, tw) in legend_items {
            let db = d2d.brush(Rgba::hex(dot_hex, 1.0));
            unsafe {
                d2d.dc_rt.FillEllipse(&D2D1_ELLIPSE { point: pt(lx + 4.0, leg_cy), radiusX: 4.0, radiusY: 4.0 }, &db);
            }
            d2d.draw_text(txt, &tf_leg, rectf(lx + 14.0, leg_cy - 10.0, tw, 20.0), leg_col);
            lx += 14.0 + tw + 10.0;
        }
        let loc_txt = if !geo_note.is_empty() {
            geo_note.to_string()
        } else if cfg.auto_geo && !cfg.detected_city.is_empty() {
            if en {
                format!("Location: {}", cfg.detected_city)
            } else {
                format!("Локація: {}", cfg.detected_city)
            }
        } else {
            String::new()
        };
        if !loc_txt.is_empty() {
            let tf_loc = d2d.make_text_format("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(&loc_txt, &tf_loc, rectf(lay.settings_btn.left - 190.0, leg_cy - 10.0, 180.0, 20.0), green_col);
        }

        // Settings toggle icon button
        let st_checked = self.drawer_open;
        let st_fill = if st_checked {
            if light { Rgba::u8(19, 115, 51, 36) } else { Rgba::u8(33, 54, 46, 224) }
        } else if self.hover_hit == PopupHit::SettingsToggle {
            surf.ctrl_hover
        } else {
            surf.ctrl_bg
        };
        let st_bd = if st_checked { green_col } else { surf.ctrl_border };
        d2d.fill_rr(lay.settings_btn, 8.0, st_fill);
        d2d.stroke_rr(lay.settings_btn, 8.0, st_bd, 1.0);
        d2d.draw_sliders(
            (lay.settings_btn.left + lay.settings_btn.right) / 2.0,
            (lay.settings_btn.top + lay.settings_btn.bottom) / 2.0,
            13.0,
            ico_col,
            1.45,
        );

        // Collapsible 3-row Settings Drawer
        if self.drawer_open {
            d2d.fill_rr(lay.drawer_rect, 8.0, surf.drawer_bg);
            d2d.stroke_rr(lay.drawer_rect, 8.0, surf.drawer_border, 1.0);

            let tf_btn = d2d.make_text_format("Segoe UI", 11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let tf_seg = d2d.make_text_format("Segoe UI", 10.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let tf_lbl = d2d.make_text_format("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let fg = if light { Rgba::hex(0x1f2937, 1.0) } else { Rgba::hex(0xe5e7eb, 1.0) };

            // Region dropdown button
            d2d.fill_rr(lay.region_combo, 8.0, if self.hover_hit == PopupHit::RegionCombo { surf.ctrl_hover } else { surf.ctrl_bg });
            d2d.stroke_rr(lay.region_combo, 8.0, surf.ctrl_border, 1.0);
            let tf_cb = d2d.make_text_format("Segoe UI", 12.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(reg_name, &tf_cb, rectf(lay.region_combo.left + 12.0, lay.region_combo.top, (lay.region_combo.right - lay.region_combo.left) - 34.0, 30.0), title_col);
            d2d.draw_chevron_down(lay.region_combo.right - 16.0, lay.region_combo.top + 15.0, 11.0, ico_col, 1.5);

            // Ubilling source variant dropdown button
            d2d.fill_rr(lay.source_combo, 8.0, if self.hover_hit == PopupHit::SourceCombo { surf.ctrl_hover } else { surf.ctrl_bg });
            d2d.stroke_rr(lay.source_combo, 8.0, surf.ctrl_border, 1.0);
            let src_btn_txt = if cfg.provider == "neptun" {
                "NEPTUN".to_string()
            } else if cfg.provider == "alerts_in_ua" {
                "Alerts.in.ua v2".to_string()
            } else {
                format!("source: {}", chosen_src.key())
            };
            d2d.draw_text(&src_btn_txt, &tf_seg, rectf(lay.source_combo.left + 6.0, lay.source_combo.top, (lay.source_combo.right - lay.source_combo.left) - 24.0, 30.0), title_col);
            d2d.draw_chevron_down(lay.source_combo.right - 14.0, lay.source_combo.top + 15.0, 11.0, ico_col, 1.5);

            // Auto-geo button
            let geo_bg = if cfg.auto_geo {
                if light { Rgba::u8(19, 115, 51, 36) } else { Rgba::u8(33, 54, 46, 224) }
            } else if self.hover_hit == PopupHit::AutoGeo {
                surf.ctrl_hover
            } else {
                surf.ctrl_bg
            };
            let geo_bd = if cfg.auto_geo { green_col } else { surf.ctrl_border };
            d2d.fill_rr(lay.auto_geo, 8.0, geo_bg);
            d2d.stroke_rr(lay.auto_geo, 8.0, geo_bd, 1.0);
            d2d.draw_crosshair(lay.auto_geo.left + 17.0, lay.auto_geo.top + 15.0, 13.0, green_col, 1.45);
            d2d.draw_text(if en { "Auto-geo" } else { "Авто-гео" }, &tf_btn, rectf(lay.auto_geo.left + 26.0, lay.auto_geo.top, 60.0, 30.0), if cfg.auto_geo { if light { Rgba::hex(0x0f5223, 1.0) } else { Rgba::hex(0xeafaf1, 1.0) } } else { fg });

            // Refresh icon button
            d2d.fill_rr(lay.refresh, 8.0, if self.hover_hit == PopupHit::Refresh { surf.ctrl_hover } else { surf.ctrl_bg });
            d2d.stroke_rr(lay.refresh, 8.0, surf.ctrl_border, 1.0);
            d2d.draw_refresh((lay.refresh.left + lay.refresh.right) / 2.0, (lay.refresh.top + lay.refresh.bottom) / 2.0, 13.0, ico_col, 1.45);

            // Row 1: Window + segmented theme buttons + detected source + Offset
            d2d.draw_text(if en { "Win:" } else { "Вікно:" }, &tf_lbl, rectf(lay.drawer_rect.left + 12.0, lay.theme_btns[0].2.top, 42.0, 24.0), leg_col);
            for (hit, label_uk, r) in lay.theme_btns {
                let (key, label) = match hit {
                    PopupHit::ThemeAuto => ("auto", if en { "Auto" } else { label_uk }),
                    PopupHit::ThemeTransparent => ("transparent", if en { "Glass" } else { label_uk }),
                    PopupHit::ThemeDark => ("dark", if en { "Dark" } else { label_uk }),
                    PopupHit::ThemeLight => ("light", if en { "Light" } else { label_uk }),
                    _ => ("auto", label_uk),
                };
                let active = cfg.popup_theme == key;
                let bg = if active {
                    if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 46) }
                } else if self.hover_hit == hit {
                    surf.ctrl_hover
                } else {
                    surf.ctrl_bg
                };
                let bd = if active {
                    if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 86) }
                } else {
                    surf.ctrl_border
                };
                let txt_c = if active { Rgba::hex(0xffffff, 1.0) } else { fg };
                d2d.fill_rr(r, 6.0, bg);
                d2d.stroke_rr(r, 6.0, bd, 1.0);
                d2d.draw_text(label, &tf_seg, r, txt_c);
            }
            let tf_det = d2d.make_text_format("Cascadia Mono", 10.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(&appearance.localized_source_label(en), &tf_det, lay.detected_rect, green_col);

            d2d.draw_text(if en { "Pos:" } else { "Зсув:" }, &tf_lbl, rectf(lay.nudge_l.left - 34.0, lay.nudge_l.top, 34.0, 24.0), leg_col);
            d2d.fill_rr(lay.nudge_l, 6.0, if self.hover_hit == PopupHit::NudgeLeft { surf.ctrl_hover } else { surf.ctrl_bg });
            d2d.stroke_rr(lay.nudge_l, 6.0, surf.ctrl_border, 1.0);
            d2d.draw_chevron_left((lay.nudge_l.left + lay.nudge_l.right) / 2.0, (lay.nudge_l.top + lay.nudge_l.bottom) / 2.0, 11.0, ico_col, 1.5);
            d2d.draw_text(&format!("{} px", cfg.offset_x), &tf_seg, lay.offset_lbl, fg);
            d2d.fill_rr(lay.nudge_r, 6.0, if self.hover_hit == PopupHit::NudgeRight { surf.ctrl_hover } else { surf.ctrl_bg });
            d2d.stroke_rr(lay.nudge_r, 6.0, surf.ctrl_border, 1.0);
            d2d.draw_chevron_right((lay.nudge_r.left + lay.nudge_r.right) / 2.0, (lay.nudge_r.top + lay.nudge_r.bottom) / 2.0, 11.0, ico_col, 1.5);

            // Row 2: Checkboxes + Language (UA / EN) + Quit
            let draw_chk = |r: D2D_RECT_F, label: &str, checked: bool| {
                let box_r = rectf(r.left, r.top + 5.0, 14.0, 14.0);
                if checked {
                    d2d.fill_rr(box_r, 3.0, green_col);
                    d2d.draw_checkmark(box_r.left + 7.0, box_r.top + 7.0, 10.0, if light { Rgba::hex(0xffffff, 1.0) } else { Rgba::hex(0x0b1a12, 1.0) }, 1.8);
                } else {
                    d2d.fill_rr(box_r, 3.0, surf.ctrl_bg);
                    d2d.stroke_rr(box_r, 3.0, surf.ctrl_border, 1.0);
                }
                d2d.draw_text(label, &tf_lbl, rectf(r.left + 20.0, r.top, (r.right - r.left) - 20.0, 24.0), fg);
            };
            draw_chk(lay.chk_sound, if en { "Alert sound" } else { "Звук тривоги" }, cfg.sound_enabled);
            draw_chk(lay.chk_collapse, if en { "Collapse to line" } else { "Згорнути в лінію" }, cfg.collapsed);
            draw_chk(lay.chk_autostart, if en { "Start with Windows" } else { "Автозапуск з Windows" }, cfg.autostart);

            for (hit, label, r, active) in [
                (PopupHit::LangUk, "UA", lay.lang_uk, !en),
                (PopupHit::LangEn, "EN", lay.lang_en, en),
            ] {
                let bg = if active {
                    if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 46) }
                } else if self.hover_hit == hit {
                    surf.ctrl_hover
                } else {
                    surf.ctrl_bg
                };
                let bd = if active {
                    if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 86) }
                } else {
                    surf.ctrl_border
                };
                d2d.fill_rr(r, 6.0, bg);
                d2d.stroke_rr(r, 6.0, bd, 1.0);
                d2d.draw_text(label, &tf_seg, r, if active { Rgba::hex(0xffffff, 1.0) } else { fg });
            }

            let q_hov = self.hover_hit == PopupHit::Quit;
            let q_bg = if q_hov {
                if light { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xb83932, 1.0) }
            } else if light {
                Rgba::u8(196, 43, 28, 30)
            } else {
                Rgba::u8(184, 57, 50, 72)
            };
            let q_bd = if light { Rgba::u8(196, 43, 28, 86) } else { Rgba::u8(255, 123, 114, 96) };
            let q_fg = if q_hov { Rgba::hex(0xffffff, 1.0) } else if light { Rgba::hex(0x9e2419, 1.0) } else { Rgba::hex(0xffbdb8, 1.0) };
            d2d.fill_rr(lay.quit_btn, 8.0, q_bg);
            d2d.stroke_rr(lay.quit_btn, 8.0, q_bd, 1.0);
            d2d.draw_text(if en { "Quit" } else { "Вийти" }, &tf_btn, lay.quit_btn, q_fg);
        }

        // Hover tooltip over map (oblasts, districts, hromadas, or foreign neighbor regions)
        if !self.drag_moved && contains(lay.map_rect, self.hover_pos.0, self.hover_pos.1) && self.hover_hit == PopupHit::Map {
            let lines: Vec<String> = if let Some(ref hid) = self.map_interaction.hovered_id {
                if let Some(feat) = self.map_data.feature_by_id(hid) {
                    let mut out = vec![feat.display_name(en).to_string()];
                    let meta_line = match feat.level {
                        AdminLevel::Oblast => feat.level.singular_label(en).to_string(),
                        AdminLevel::District => {
                            let parent = feat
                                .oblast_id
                                .as_deref()
                                .and_then(|oid| self.map_data.feature_by_id(oid))
                                .map(|p| p.display_name(en));
                            match parent {
                                Some(pn) => format!("{} · {}", feat.level.singular_label(en), pn),
                                None => feat.level.singular_label(en).to_string(),
                            }
                        }
                        AdminLevel::Hromada => {
                            let parent = feat
                                .district_id
                                .as_deref()
                                .and_then(|did| self.map_data.feature_by_id(did))
                                .map(|p| p.display_name(en));
                            match parent {
                                Some(pn) => format!("{} · {}", feat.level.singular_label(en), pn),
                                None => feat.level.singular_label(en).to_string(),
                            }
                        }
                    };
                    out.push(meta_line);

                    let wid_opt = feat
                        .widget_id
                        .as_deref()
                        .or_else(|| self.map_data.widget_id_for_territory(&feat.id));
                    let direct_rec = provider_resp.and_then(|pr| pr.records.get(&feat.id));
                    if let Some(rec) = direct_rec.filter(|_| feat.level != AdminLevel::Oblast) {
                        let line_st = match rec.state {
                            TerritoryAlertState::Alert => {
                                let dur = rec
                                    .changed_at
                                    .as_deref()
                                    .map(|s| format_duration_lang(s, None, en))
                                    .unwrap_or_default();
                                if dur.is_empty() {
                                    if en { "Alert active" } else { "Триває тривога" }.to_string()
                                } else if en {
                                    format!("Alert active · {dur}")
                                } else {
                                    format!("Триває тривога · {dur}")
                                }
                            }
                            TerritoryAlertState::PartialAlert => {
                                if en { "Partial alert" } else { "Часткова тривога" }.to_string()
                            }
                            TerritoryAlertState::Warning => {
                                if en { "Yellow alert level" } else { "Жовтий рівень загрози" }.to_string()
                            }
                            TerritoryAlertState::Uncertain => {
                                if en { "Conflicting sources" } else { "Конфлікт джерел" }.to_string()
                            }
                            TerritoryAlertState::Clear => {
                                if en { "No alert" } else { "Тривоги немає" }.to_string()
                            }
                            TerritoryAlertState::NoData => {
                                if en { "No data" } else { "Немає даних" }.to_string()
                            }
                        };
                        out.push(line_st);
                    } else if let Some(rid) = wid_opt {
                        let line_st = if let Some(pr) = provider_resp {
                            match pr.state_for_widget_id(rid) {
                                TerritoryAlertState::Alert => {
                                    let dur = changed_at
                                        .get(rid)
                                        .map(|s| format_duration_lang(s, None, en))
                                        .unwrap_or_default();
                                    if dur.is_empty() {
                                        if en { "Alert active" } else { "Триває тривога" }.to_string()
                                    } else if en {
                                        format!("Alert active · {dur}")
                                    } else {
                                        format!("Триває тривога · {dur}")
                                    }
                                }
                                TerritoryAlertState::PartialAlert => {
                                    if en { "Partial alert" } else { "Часткова тривога" }.to_string()
                                }
                                TerritoryAlertState::Warning => {
                                    if en { "Yellow alert level" } else { "Жовтий рівень загрози" }.to_string()
                                }
                                TerritoryAlertState::Uncertain => {
                                    if en { "Conflicting sources" } else { "Конфлікт джерел" }.to_string()
                                }
                                TerritoryAlertState::Clear if rid == status.region_id => {
                                    let nb_a: Vec<&str> = neighbors_of(rid)
                                        .iter()
                                        .copied()
                                        .filter(|n| pr.state_for_widget_id(n).is_active_threat())
                                        .map(|n| region_by_id(n).map(|i| i.display_short(en)).unwrap_or(n))
                                        .collect();
                                    if nb_a.is_empty() {
                                        if en { "No alert" } else { "Тривоги немає" }.to_string()
                                    } else if en {
                                        format!("Alert nearby: {}", nb_a.join(", "))
                                    } else {
                                        format!("Поруч тривога: {}", nb_a.join(", "))
                                    }
                                }
                                TerritoryAlertState::Clear => {
                                    if en { "No alert" } else { "Тривоги немає" }.to_string()
                                }
                                TerritoryAlertState::NoData => {
                                    if en { "No data" } else { "Немає даних" }.to_string()
                                }
                            }
                        } else if !alerts.contains_key(rid) {
                            if en { "No data" } else { "Немає даних" }.to_string()
                        } else if *alerts.get(rid).unwrap_or(&false) {
                            let dur = changed_at
                                .get(rid)
                                .map(|s| format_duration_lang(s, None, en))
                                .unwrap_or_default();
                            if dur.is_empty() {
                                if en { "Alert active" } else { "Триває тривога" }.to_string()
                            } else if en {
                                format!("Alert active · {dur}")
                            } else {
                                format!("Триває тривога · {dur}")
                            }
                        } else if rid == status.region_id {
                            let nb_a: Vec<&str> = neighbors_of(rid)
                                .iter()
                                .copied()
                                .filter(|n| *alerts.get(n).unwrap_or(&false))
                                .map(|n| region_by_id(n).map(|i| i.display_short(en)).unwrap_or(n))
                                .collect();
                            if nb_a.is_empty() {
                                if en { "No alert" } else { "Тривоги немає" }.to_string()
                            } else if en {
                                format!("Alert nearby: {}", nb_a.join(", "))
                            } else {
                                format!("Поруч тривога: {}", nb_a.join(", "))
                            }
                        } else {
                            if en { "No alert" } else { "Тривоги немає" }.to_string()
                        };
                        out.push(line_st);
                    }
                    out.push(if en { "Click — select territory" } else { "Клік — обрати територію" }.to_string());
                    out
                } else {
                    vec![]
                }
            } else if let Some(ref nb_id) = self.hover_neighbor {
                crate::regions::load_neighbor_data()
                    .regions
                    .iter()
                    .find(|n| n.id == *nb_id)
                    .map(|n| vec![country_display(&n.country_iso, &n.country_uk, en).to_string(), n.name.clone()])
                    .unwrap_or_default()
            } else {
                vec![]
            };

            if !lines.is_empty() {
                let tw = 224.0;
                let th = 14.0 + lines.len() as f32 * 16.0;
                let mut tx = self.hover_pos.0 + 14.0;
                let mut ty = self.hover_pos.1 + 14.0;
                if tx + tw > lay.map_rect.right - 6.0 {
                    tx = self.hover_pos.0 - tw - 10.0;
                }
                if ty + th > lay.map_rect.bottom - 6.0 {
                    ty = self.hover_pos.1 - th - 10.0;
                }
                let tr = rectf(tx, ty, tw, th);
                let tt_bg = if light { Rgba::u8(255, 255, 255, 240) } else { Rgba::u8(24, 24, 28, 238) };
                let tt_bd = if light { Rgba::u8(0, 0, 0, 42) } else { Rgba::u8(255, 255, 255, 42) };
                d2d.fill_rr(tr, 6.0, tt_bg);
                d2d.stroke_rr(tr, 6.0, tt_bd, 1.0);
                let tf_tt = d2d.make_text_format("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                for (i, line) in lines.iter().enumerate() {
                    let col = if i == 0 { title_col } else { sub_col };
                    d2d.draw_text(line, &tf_tt, rectf(tx + 9.0, ty + 7.0 + i as f32 * 16.0, tw - 18.0, 16.0), col);
                }
            }
        }

        self.surface.end_draw_and_present(d2d, hwnd, px, py);
    }
}
