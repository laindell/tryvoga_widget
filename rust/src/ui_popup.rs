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

use crate::api::{format_duration_lang, AlertLevel, NearbyThreatKind, RegionStatus, SimpleDateTime};
use crate::background_sync::ProviderProbeStatus;
use crate::config::{get_shelters_path, WidgetConfig};
use crate::d2d::{pt, rectf, D2dContext, LayeredSurface};
use crate::event_feed::{format_relative_time, EventFeed, EventFilter, EventStatus};
use crate::map_renderer::{
    build_status_map_from_oblast_alerts, draw_map_overlays, draw_multilevel_map,
    hit_test_multilevel, hit_test_neighbor_with_proj, hit_test_shelter, load_local_shelters,
    AdminLevel, LodMode,
    LodThresholds, MapInteractionState, MapOverlayItem, MapProjection, MapRenderOptions,
    MultiLevelMapData, ShelterPoint, TerritoryStatus, DEFAULT_SIMPLIFY_TOLERANCES, MAX_MAP_ZOOM,
    MIN_MAP_ZOOM,
};
use crate::provider::{ProviderResponse, TerritoryAlertState};
use crate::regions::{country_display, neighbors_of, region_by_id};
use crate::taskbar::LogRect;
use crate::theme_sync::{resolve_popup_surface, PopupSurface, Rgba, TaskbarAppearance};
use crate::threat_categories::{ThreatCategoryId, ThreatCategoryRegistry};
use crate::ubilling_provider::UbillingSource;
use crate::updater::{UpdateStatus, CURRENT_VERSION};
use crate::wash::{generate_wash_bgra_with_nearby, wash_grid_size};

pub const POPUP_WIDTH: i32 = 690;
pub const POPUP_HEIGHT: i32 = 524;
pub const POPUP_WIDTH_COMPACT: i32 = 560;
pub const POPUP_HEIGHT_COMPACT: i32 = 452;

pub const FEED_ROW_HEIGHT: f32 = 56.0;
pub const FEED_ROW_GAP: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupTab {
    Map,
    Feed,
    Legend,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Sources,
    Map,
    Notifications,
}

impl SettingsSection {
    pub const ALL: [Self; 4] = [
        Self::General,
        Self::Sources,
        Self::Map,
        Self::Notifications,
    ];

    pub fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::General, false) => "Загальні",
            (Self::General, true) => "General",
            (Self::Sources, false) => "Джерела",
            (Self::Sources, true) => "Sources",
            (Self::Map, false) => "Карта",
            (Self::Map, true) => "Map",
            (Self::Notifications, false) => "Сповіщення",
            (Self::Notifications, true) => "Alerts",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupHit {
    None,
    Close,
    Map,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    FeedToggle,
    LegendToggle,
    SettingsToggle,
    SettingsSection(SettingsSection),
    // Feed controls
    FeedFilterOblast,
    FeedFilterCategory,
    FeedMarkAllRead,
    FeedItem(usize),
    // Settings controls
    RegionCombo,
    SourceCombo,
    ModeToggle,
    FallbackCombo,
    PollDec,
    PollInc,
    TokenInput,
    TokenGet,
    TokenPaste,
    TokenClear,
    TestConnection,
    ThreatSourceCombo,
    AutoGeo,
    Refresh,
    ThemeAuto,
    ThemeTransparent,
    ThemeDark,
    ThemeLight,
    NudgeLeft,
    NudgeRight,
    ChkDistrictOverview,
    ChkShelters,
    ChkInfoFeed,
    ChkNotifyAlert,
    ChkNotifyStatus,
    ChkNotifyError,
    ChkSound,
    ChkCollapse,
    ChkAutostart,
    ChkAutoUpdate,
    UpdateAction,
    ChkCompact,
    LangUk,
    LangEn,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupDropdownKind {
    Region,
    Source,
    Fallback,
    FeedOblast,
    FeedCategory,
    ThreatSource,
}

#[derive(Debug, Clone)]
pub struct DropdownItem {
    pub label: String,
    pub checked: bool,
    pub action_id: usize,
}

#[derive(Debug, Clone)]
pub struct PopupDropdown {
    pub kind: PopupDropdownKind,
    pub anchor: D2D_RECT_F,
    pub items: Vec<DropdownItem>,
    pub scroll: usize,
    pub hovered_idx: Option<usize>,
}

impl PopupDropdown {
    pub const ROW_HEIGHT: f32 = 26.0;
    pub const PAD_Y: f32 = 6.0;
    pub const MAX_VISIBLE: usize = 10;

    /// Returns `(panel_rect, visible_rows, row_height)` clamped inside `[10.0, win_w - 10.0] x [10.0, win_h - 10.0]`.
    pub fn panel_rect(&self, win_w: f32, win_h: f32) -> (D2D_RECT_F, usize, f32) {
        let visible = self.items.len().min(Self::MAX_VISIBLE).max(1);
        let ph = visible as f32 * Self::ROW_HEIGHT + Self::PAD_Y * 2.0;
        let max_chars = self
            .items
            .iter()
            .map(|it| it.label.chars().count())
            .max()
            .unwrap_or(10);
        let min_w = (self.anchor.right - self.anchor.left).max(150.0);
        let pw = (max_chars as f32 * 6.8 + 44.0).max(min_w).min(win_w - 20.0);

        let mut x = self.anchor.left;
        if x + pw > win_w - 10.0 {
            x = (win_w - 10.0 - pw).max(10.0);
        }
        if x < 10.0 {
            x = 10.0;
        }

        let below_y = self.anchor.bottom + 4.0;
        let y = if below_y + ph <= win_h - 10.0 {
            below_y
        } else if self.anchor.top - 4.0 - ph >= 10.0 {
            self.anchor.top - 4.0 - ph
        } else {
            (win_h - 10.0 - ph).max(10.0)
        };

        (rectf(x, y, pw, ph), visible, Self::ROW_HEIGHT)
    }

    pub fn max_scroll(&self, win_w: f32, win_h: f32) -> usize {
        let (_, visible, _) = self.panel_rect(win_w, win_h);
        self.items.len().saturating_sub(visible)
    }

    pub fn contains_point(&self, x: f32, y: f32, win_w: f32, win_h: f32) -> bool {
        let (r, _, _) = self.panel_rect(win_w, win_h);
        contains(r, x, y)
    }

    pub fn hit_test_item(&self, x: f32, y: f32, win_w: f32, win_h: f32) -> Option<usize> {
        let (r, visible, row_h) = self.panel_rect(win_w, win_h);
        if !contains(r, x, y) {
            return None;
        }
        let rel_y = y - (r.top + Self::PAD_Y);
        if rel_y < 0.0 {
            return None;
        }
        let row = (rel_y / row_h) as usize;
        if row >= visible {
            return None;
        }
        let idx = self.scroll + row;
        if idx < self.items.len() {
            Some(idx)
        } else {
            None
        }
    }
}

#[inline]
fn contains(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

pub struct PopupLayout {
    pub w: f32,
    pub h: f32,
    pub compact: bool,
    pub close_btn: D2D_RECT_F,
    pub map_rect: D2D_RECT_F,
    pub zoom_in: D2D_RECT_F,
    pub zoom_out: D2D_RECT_F,
    pub zoom_reset: D2D_RECT_F,
    pub feed_btn: D2D_RECT_F,
    pub legend_btn: D2D_RECT_F,
    pub settings_btn: D2D_RECT_F,
    // Feed
    pub feed_filter_oblast: D2D_RECT_F,
    pub feed_filter_cat: D2D_RECT_F,
    pub feed_mark_all: D2D_RECT_F,
    pub feed_list_rect: D2D_RECT_F,
    pub feed_visible_rows: usize,
    // Settings
    pub settings_tab_bar: D2D_RECT_F,
    pub settings_tabs: [(SettingsSection, D2D_RECT_F); 4],
    pub card_gen_region: D2D_RECT_F,
    pub card_gen_appearance: D2D_RECT_F,
    pub card_gen_system: D2D_RECT_F,
    pub card_src_provider: D2D_RECT_F,
    pub card_src_token: D2D_RECT_F,
    pub card_src_threats: D2D_RECT_F,
    pub card_map_layers: D2D_RECT_F,
    pub card_notif_windows: D2D_RECT_F,
    pub card_notif_sound: D2D_RECT_F,
    pub region_combo: D2D_RECT_F,
    pub auto_geo: D2D_RECT_F,
    pub refresh: D2D_RECT_F,
    pub lang_uk: D2D_RECT_F,
    pub lang_en: D2D_RECT_F,
    pub chk_compact: D2D_RECT_F,
    pub quit_btn: D2D_RECT_F,
    pub theme_btns: [(PopupHit, &'static str, D2D_RECT_F); 4],
    pub nudge_l: D2D_RECT_F,
    pub offset_lbl: D2D_RECT_F,
    pub nudge_r: D2D_RECT_F,
    pub source_combo: D2D_RECT_F,
    pub mode_toggle: D2D_RECT_F,
    pub fallback_combo: D2D_RECT_F,
    pub poll_dec: D2D_RECT_F,
    pub poll_lbl: D2D_RECT_F,
    pub poll_inc: D2D_RECT_F,
    pub token_lbl: D2D_RECT_F,
    pub token_get: D2D_RECT_F,
    pub token_paste: D2D_RECT_F,
    pub token_clear: D2D_RECT_F,
    pub test_conn: D2D_RECT_F,
    pub probe_strip: D2D_RECT_F,
    pub chk_district_ov: D2D_RECT_F,
    pub chk_shelters: D2D_RECT_F,
    pub chk_info_feed: D2D_RECT_F,
    pub chk_collapse: D2D_RECT_F,
    pub chk_autostart: D2D_RECT_F,
    pub chk_auto_update: D2D_RECT_F,
    pub update_status_lbl: D2D_RECT_F,
    pub update_btn: D2D_RECT_F,
    pub chk_notify_alert: D2D_RECT_F,
    pub chk_notify_status: D2D_RECT_F,
    pub chk_notify_error: D2D_RECT_F,
    pub chk_sound: D2D_RECT_F,
    pub threat_source_combo: D2D_RECT_F,
}

impl PopupLayout {
    pub fn compute(compact_mode: bool, screen_log_w: i32, screen_log_h: i32, show_zoom_reset: bool) -> Self {
        let compact = compact_mode || screen_log_w < 740 || screen_log_h < 580;
        let w = if compact { POPUP_WIDTH_COMPACT as f32 } else { POPUP_WIDTH as f32 };
        let h = if compact { POPUP_HEIGHT_COMPACT as f32 } else { POPUP_HEIGHT as f32 };
        let pad = 16.0;
        let close_btn = rectf(w - pad - 28.0, 22.0, 28.0, 28.0);
        let map_y = 68.0;
        let footer_h = 28.0;
        let map_h = h - map_y - footer_h - 20.0;
        let map_rect = rectf(pad, map_y, w - pad * 2.0, map_h);

        let zoom_in = rectf(map_rect.right - 10.0 - 26.0, map_rect.bottom - 10.0 - 26.0, 26.0, 26.0);
        let zoom_out = rectf(zoom_in.left - 4.0 - 26.0, zoom_in.top, 26.0, 26.0);
        let zoom_reset = if show_zoom_reset {
            rectf(zoom_out.left - 4.0 - 44.0, zoom_in.top, 44.0, 26.0)
        } else {
            rectf(-100.0, -100.0, 0.0, 0.0)
        };

        let legend_y = map_rect.bottom + 10.0;
        let settings_btn = rectf(w - pad - 28.0, legend_y, 28.0, 28.0);
        let leg_w = if compact { 60.0 } else { 68.0 };
        let legend_btn = rectf(settings_btn.left - 6.0 - leg_w, legend_y, leg_w, 28.0);
        let feed_w = if compact { 78.0 } else { 88.0 };
        let feed_btn = rectf(legend_btn.left - 6.0 - feed_w, legend_y, feed_w, 28.0);

        // Feed panel inside map_rect
        let fy = map_rect.top + 10.0;
        let fw = map_rect.right - map_rect.left - 24.0;
        let f_dd_w = ((fw - 134.0 - 16.0) * 0.5).max(110.0);
        let feed_filter_oblast = rectf(map_rect.left + 12.0, fy, f_dd_w, 28.0);
        let feed_filter_cat = rectf(feed_filter_oblast.right + 8.0, fy, f_dd_w, 28.0);
        let feed_mark_all = rectf(map_rect.right - 12.0 - 126.0, fy, 126.0, 28.0);
        let feed_list_top = fy + 36.0;
        let feed_list_h = (map_rect.bottom - feed_list_top - 10.0).max(60.0);
        let feed_list_rect = rectf(map_rect.left + 10.0, feed_list_top, map_rect.right - map_rect.left - 20.0, feed_list_h);
        let feed_visible_rows = ((feed_list_h + FEED_ROW_GAP) / (FEED_ROW_HEIGHT + FEED_ROW_GAP)).floor().max(1.0) as usize;

        // Settings panel directly on popup surface (4 clean sections with grouped cards)
        let sx = map_rect.left;
        let sw = map_rect.right - map_rect.left;
        let tab_pad_top = 0.0;
        let tab_bar_h = if compact { 30.0 } else { 34.0 };
        let settings_tab_bar = rectf(sx, map_rect.top + tab_pad_top, sw, tab_bar_h);
        let tab_gap = 3.0;
        let tab_inset = 3.0;
        let tab_w = (sw - tab_inset * 2.0 - tab_gap * 3.0) / 4.0;
        let tab_h = tab_bar_h - tab_inset * 2.0;
        let tab_y = settings_tab_bar.top + tab_inset;
        let settings_tabs = [
            (SettingsSection::General, rectf(sx + tab_inset, tab_y, tab_w, tab_h)),
            (SettingsSection::Sources, rectf(sx + tab_inset + (tab_w + tab_gap), tab_y, tab_w, tab_h)),
            (SettingsSection::Map, rectf(sx + tab_inset + (tab_w + tab_gap) * 2.0, tab_y, tab_w, tab_h)),
            (SettingsSection::Notifications, rectf(sx + tab_inset + (tab_w + tab_gap) * 3.0, tab_y, tab_w, tab_h)),
        ];

        let cy0 = settings_tab_bar.bottom + if compact { 8.0 } else { 12.0 };
        let card_gap = if compact { 8.0 } else { 10.0 };
        let cp_x = if compact { 10.0 } else { 12.0 };
        let cp_top = if compact { 7.0 } else { 9.0 };
        let ch_h = if compact { 16.0 } else { 18.0 };
        let ch_gap = if compact { 4.0 } else { 6.0 };
        let bh = if compact { 25.0 } else { 28.0 };
        let rgap = if compact { 6.0 } else { 8.0 };
        let cp_bot = if compact { 8.0 } else { 10.0 };
        let cx = sx + cp_x;
        let cw = sw - cp_x * 2.0;
        let card_h_rows = |rows: usize| {
            cp_top
                + ch_h
                + ch_gap
                + rows as f32 * bh
                + rows.saturating_sub(1) as f32 * rgap
                + cp_bot
        };

        // --- Section 1: General ---
        let card_gen_region = rectf(sx, cy0, sw, card_h_rows(2));
        let gr_y1 = card_gen_region.top + cp_top + ch_h + ch_gap;
        let refresh = rectf(cx + cw - bh, gr_y1, bh, bh);
        let geo_w = if compact { 74.0 } else { 88.0 };
        let auto_geo = rectf(refresh.left - 6.0 - geo_w, gr_y1, geo_w, bh);
        let region_combo = rectf(cx, gr_y1, (auto_geo.left - 6.0 - cx).max(120.0), bh);

        let gr_y2 = gr_y1 + bh + rgap;
        let lang_lbl_w = if compact { 40.0 } else { 46.0 };
        let lang_bw = if compact { 34.0 } else { 38.0 };
        let lang_uk = rectf(cx + lang_lbl_w, gr_y2, lang_bw, bh);
        let lang_en = rectf(lang_uk.right + 4.0, gr_y2, lang_bw, bh);
        let cmp_w = if compact { 122.0 } else { 142.0 };
        let chk_compact = rectf(cx + cw - cmp_w, gr_y2, cmp_w, bh);

        let card_gen_appearance = rectf(sx, card_gen_region.bottom + card_gap, sw, card_h_rows(2));
        let ga_y1 = card_gen_appearance.top + cp_top + ch_h + ch_gap;
        let win_lbl_w = if compact { 44.0 } else { 52.0 };
        let bx = cx + win_lbl_w;
        let t_auto = rectf(bx, ga_y1, if compact { 52.0 } else { 62.0 }, bh);
        let t_trans = rectf(t_auto.right + 5.0, ga_y1, if compact { 66.0 } else { 78.0 }, bh);
        let t_dark = rectf(t_trans.right + 5.0, ga_y1, if compact { 58.0 } else { 68.0 }, bh);
        let t_light = rectf(t_dark.right + 5.0, ga_y1, if compact { 58.0 } else { 68.0 }, bh);

        let ga_y2 = ga_y1 + bh + rgap;
        let nudge_r = rectf(cx + cw - 24.0, ga_y2, 24.0, bh);
        let offset_lbl = rectf(nudge_r.left - 44.0, ga_y2, 44.0, bh);
        let nudge_l = rectf(offset_lbl.left - 24.0, ga_y2, 24.0, bh);
        let chk_collapse = rectf(cx, ga_y2, (nudge_l.left - 44.0 - cx).max(160.0), bh);

        let card_gen_system = rectf(sx, card_gen_appearance.bottom + card_gap, sw, card_h_rows(2));
        let gs_y1 = card_gen_system.top + cp_top + ch_h + ch_gap;
        let quit_w = if compact { 116.0 } else { 136.0 };
        let quit_btn = rectf(cx + cw - quit_w, gs_y1, quit_w, bh);
        let chk_autostart = rectf(cx, gs_y1, (quit_btn.left - 12.0 - cx).max(160.0), bh);

        let gs_y2 = gs_y1 + bh + rgap;
        let update_btn = rectf(cx + cw - quit_w, gs_y2, quit_w, bh);
        let auto_upd_w = if compact { 164.0 } else { 190.0 };
        let chk_auto_update = rectf(cx, gs_y2, auto_upd_w, bh);
        let update_status_lbl = rectf(
            chk_auto_update.right + 6.0,
            gs_y2,
            (update_btn.left - 8.0 - (chk_auto_update.right + 6.0)).max(60.0),
            bh,
        );

        // --- Section 2: Sources ---
        let card_src_provider = rectf(sx, cy0, sw, card_h_rows(2));
        let sp_y1 = card_src_provider.top + cp_top + ch_h + ch_gap;
        let mode_w = if compact { 104.0 } else { 126.0 };
        let mode_toggle = rectf(cx + cw - mode_w, sp_y1, mode_w, bh);
        let source_combo = rectf(cx, sp_y1, (mode_toggle.left - 8.0 - cx).max(140.0), bh);

        let sp_y2 = sp_y1 + bh + rgap;
        let poll_inc = rectf(cx + cw - 24.0, sp_y2, 24.0, bh);
        let poll_lbl = rectf(poll_inc.left - 38.0, sp_y2, 38.0, bh);
        let poll_dec = rectf(poll_lbl.left - 24.0, sp_y2, 24.0, bh);
        let poll_lbl_w = if compact { 58.0 } else { 68.0 };
        let fallback_combo = rectf(cx, sp_y2, (poll_dec.left - poll_lbl_w - 8.0 - cx).max(140.0), bh);

        let tok_note_h = if compact { 15.0 } else { 16.0 };
        let card_src_token = rectf(
            sx,
            card_src_provider.bottom + card_gap,
            sw,
            cp_top + ch_h + ch_gap + bh + 4.0 + tok_note_h + cp_bot,
        );
        let st_y1 = card_src_token.top + cp_top + ch_h + ch_gap;
        let clr_w = if compact { 60.0 } else { 74.0 };
        let token_clear = rectf(cx + cw - clr_w, st_y1, clr_w, bh);
        let pst_w = if compact { 68.0 } else { 82.0 };
        let token_paste = rectf(token_clear.left - 5.0 - pst_w, st_y1, pst_w, bh);
        let get_w = if compact { 68.0 } else { 82.0 };
        let token_get = rectf(token_paste.left - 5.0 - get_w, st_y1, get_w, bh);
        let token_lbl = rectf(cx, st_y1, (token_get.left - 8.0 - cx).max(110.0), bh);

        let probe_h = if compact { 26.0 } else { 32.0 };
        let card_src_threats = rectf(
            sx,
            card_src_token.bottom + card_gap,
            sw,
            cp_top + ch_h + ch_gap + bh + rgap + probe_h + cp_bot,
        );
        let sth_y1 = card_src_threats.top + cp_top + ch_h + ch_gap;
        let test_w = if compact { 104.0 } else { 126.0 };
        let test_conn = rectf(cx + cw - test_w, sth_y1, test_w, bh);
        let threat_source_combo = rectf(cx, sth_y1, (test_conn.left - 8.0 - cx).max(140.0), bh);
        let probe_strip = rectf(cx, sth_y1 + bh + rgap, cw, probe_h);

        // --- Section 3: Map ---
        let map_row_h = if compact { 46.0 } else { 54.0 };
        let card_map_layers = rectf(
            sx,
            cy0,
            sw,
            cp_top + ch_h + ch_gap + 3.0 * map_row_h + cp_bot,
        );
        let my = card_map_layers.top + cp_top + ch_h + ch_gap;
        let chk_district_ov = rectf(cx, my, cw, map_row_h);
        let chk_info_feed = rectf(cx, my + map_row_h, cw, map_row_h);
        let chk_shelters = rectf(cx, my + map_row_h * 2.0, cw, map_row_h);

        // --- Section 4: Notifications ---
        let notif_row_h = if compact { 40.0 } else { 48.0 };
        let card_notif_windows = rectf(
            sx,
            cy0,
            sw,
            cp_top + ch_h + ch_gap + 3.0 * notif_row_h + cp_bot,
        );
        let ny = card_notif_windows.top + cp_top + ch_h + ch_gap;
        let chk_notify_alert = rectf(cx, ny, cw, notif_row_h);
        let chk_notify_status = rectf(cx, ny + notif_row_h, cw, notif_row_h);
        let chk_notify_error = rectf(cx, ny + notif_row_h * 2.0, cw, notif_row_h);

        let card_notif_sound = rectf(
            sx,
            card_notif_windows.bottom + card_gap,
            sw,
            cp_top + ch_h + ch_gap + notif_row_h + cp_bot,
        );
        let sy_snd = card_notif_sound.top + cp_top + ch_h + ch_gap;
        let chk_sound = rectf(cx, sy_snd, cw, notif_row_h);

        Self {
            w,
            h,
            compact,
            close_btn,
            map_rect,
            zoom_in,
            zoom_out,
            zoom_reset,
            feed_btn,
            legend_btn,
            settings_btn,
            feed_filter_oblast,
            feed_filter_cat,
            feed_mark_all,
            feed_list_rect,
            feed_visible_rows,
            settings_tab_bar,
            settings_tabs,
            card_gen_region,
            card_gen_appearance,
            card_gen_system,
            card_src_provider,
            card_src_token,
            card_src_threats,
            card_map_layers,
            card_notif_windows,
            card_notif_sound,
            region_combo,
            auto_geo,
            refresh,
            lang_uk,
            lang_en,
            chk_compact,
            quit_btn,
            theme_btns: [
                (PopupHit::ThemeAuto, "Авто", t_auto),
                (PopupHit::ThemeTransparent, "Прозоре", t_trans),
                (PopupHit::ThemeDark, "Темне", t_dark),
                (PopupHit::ThemeLight, "Світле", t_light),
            ],
            nudge_l,
            offset_lbl,
            nudge_r,
            source_combo,
            mode_toggle,
            fallback_combo,
            poll_dec,
            poll_lbl,
            poll_inc,
            token_lbl,
            token_get,
            token_paste,
            token_clear,
            test_conn,
            probe_strip,
            chk_district_ov,
            chk_shelters,
            chk_info_feed,
            chk_collapse,
            chk_autostart,
            chk_auto_update,
            update_status_lbl,
            update_btn,
            chk_notify_alert,
            chk_notify_status,
            chk_notify_error,
            chk_sound,
            threat_source_combo,
        }
    }

    pub fn hit_test(
        &self,
        x: f32,
        y: f32,
        tab: PopupTab,
        settings_section: SettingsSection,
        show_zoom_reset: bool,
    ) -> PopupHit {
        if contains(self.close_btn, x, y) {
            return PopupHit::Close;
        }
        if contains(self.feed_btn, x, y) {
            return PopupHit::FeedToggle;
        }
        if contains(self.legend_btn, x, y) {
            return PopupHit::LegendToggle;
        }
        if contains(self.settings_btn, x, y) {
            return PopupHit::SettingsToggle;
        }
        match tab {
            PopupTab::Map => {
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
            }
            PopupTab::Feed => {
                if contains(self.feed_filter_oblast, x, y) {
                    return PopupHit::FeedFilterOblast;
                }
                if contains(self.feed_filter_cat, x, y) {
                    return PopupHit::FeedFilterCategory;
                }
                if contains(self.feed_mark_all, x, y) {
                    return PopupHit::FeedMarkAllRead;
                }
                if contains(self.feed_list_rect, x, y) {
                    let rel_y = y - self.feed_list_rect.top;
                    let stride = FEED_ROW_HEIGHT + FEED_ROW_GAP;
                    let idx = (rel_y / stride) as usize;
                    let offset_in_row = rel_y - idx as f32 * stride;
                    if idx < self.feed_visible_rows && offset_in_row <= FEED_ROW_HEIGHT {
                        return PopupHit::FeedItem(idx);
                    }
                }
            }
            PopupTab::Legend => {}
            PopupTab::Settings => {
                for (sec, r) in self.settings_tabs {
                    if contains(r, x, y) {
                        return PopupHit::SettingsSection(sec);
                    }
                }
                match settings_section {
                    SettingsSection::General => {
                        if contains(self.region_combo, x, y) { return PopupHit::RegionCombo; }
                        if contains(self.auto_geo, x, y) { return PopupHit::AutoGeo; }
                        if contains(self.refresh, x, y) { return PopupHit::Refresh; }
                        if contains(self.lang_uk, x, y) { return PopupHit::LangUk; }
                        if contains(self.lang_en, x, y) { return PopupHit::LangEn; }
                        if contains(self.chk_compact, x, y) { return PopupHit::ChkCompact; }
                        for (hit, _, r) in self.theme_btns {
                            if contains(r, x, y) { return hit; }
                        }
                        if contains(self.chk_collapse, x, y) { return PopupHit::ChkCollapse; }
                        if contains(self.nudge_l, x, y) { return PopupHit::NudgeLeft; }
                        if contains(self.nudge_r, x, y) { return PopupHit::NudgeRight; }
                        if contains(self.chk_autostart, x, y) { return PopupHit::ChkAutostart; }
                        if contains(self.quit_btn, x, y) { return PopupHit::Quit; }
                        if contains(self.chk_auto_update, x, y) { return PopupHit::ChkAutoUpdate; }
                        if contains(self.update_btn, x, y) { return PopupHit::UpdateAction; }
                    }
                    SettingsSection::Sources => {
                        if contains(self.source_combo, x, y) { return PopupHit::SourceCombo; }
                        if contains(self.mode_toggle, x, y) { return PopupHit::ModeToggle; }
                        if contains(self.fallback_combo, x, y) { return PopupHit::FallbackCombo; }
                        if contains(self.poll_dec, x, y) { return PopupHit::PollDec; }
                        if contains(self.poll_inc, x, y) { return PopupHit::PollInc; }
                        if contains(self.token_lbl, x, y) { return PopupHit::TokenInput; }
                        if contains(self.token_get, x, y) { return PopupHit::TokenGet; }
                        if contains(self.token_paste, x, y) { return PopupHit::TokenPaste; }
                        if contains(self.token_clear, x, y) { return PopupHit::TokenClear; }
                        if contains(self.threat_source_combo, x, y) { return PopupHit::ThreatSourceCombo; }
                        if contains(self.test_conn, x, y) { return PopupHit::TestConnection; }
                    }
                    SettingsSection::Map => {
                        if contains(self.chk_district_ov, x, y) { return PopupHit::ChkDistrictOverview; }
                        if contains(self.chk_info_feed, x, y) { return PopupHit::ChkInfoFeed; }
                        if contains(self.chk_shelters, x, y) { return PopupHit::ChkShelters; }
                    }
                    SettingsSection::Notifications => {
                        if contains(self.chk_notify_alert, x, y) { return PopupHit::ChkNotifyAlert; }
                        if contains(self.chk_notify_status, x, y) { return PopupHit::ChkNotifyStatus; }
                        if contains(self.chk_notify_error, x, y) { return PopupHit::ChkNotifyError; }
                        if contains(self.chk_sound, x, y) { return PopupHit::ChkSound; }
                    }
                }
            }
        }
        PopupHit::None
    }
}

pub struct PopupState {
    pub visible: bool,
    pub active_tab: PopupTab,
    pub settings_section: SettingsSection,
    pub dropdown: Option<PopupDropdown>,
    pub token_editing: bool,
    pub token_draft: String,
    pub feed_filter: EventFilter,
    pub feed_scroll: usize,
    pub visible_feed_ids: Vec<String>,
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
    pub shelters: Vec<ShelterPoint>,
    shelters_loaded: bool,
    pub surface: LayeredSurface,
    wash_key: Option<(AlertLevel, NearbyThreatKind, u32, u32, bool)>,
    wash_bgra: Option<Vec<u8>>,
    wash_grid: (u32, u32),
}

impl PopupState {
    pub fn new() -> Self {
        Self {
            visible: false,
            active_tab: PopupTab::Map,
            settings_section: SettingsSection::General,
            dropdown: None,
            token_editing: false,
            token_draft: String::new(),
            feed_filter: EventFilter::default(),
            feed_scroll: 0,
            visible_feed_ids: Vec::new(),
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
            shelters: Vec::new(),
            shelters_loaded: false,
            surface: LayeredSurface::new(),
            wash_key: None,
            wash_bgra: None,
            wash_grid: (0, 0),
        }
    }

    pub fn toggle_tab(&mut self, tab: PopupTab) {
        self.active_tab = if self.active_tab == tab { PopupTab::Map } else { tab };
        self.dropdown = None;
        self.token_editing = false;
        self.token_draft.clear();
        self.hover_hit = PopupHit::None;
    }

    pub fn set_settings_section(&mut self, sec: SettingsSection) {
        self.settings_section = sec;
        self.dropdown = None;
        self.token_editing = false;
        self.token_draft.clear();
        self.hover_hit = PopupHit::None;
    }

    pub fn ensure_map_levels_loaded(&mut self) {
        if !self.geodata_searched {
            self.geodata_dir = MultiLevelMapData::discover_geodata_dir();
            self.geodata_searched = true;
        }
        let (t1, t2, t3) = DEFAULT_SIMPLIFY_TOLERANCES;
        if !self.map_data.is_level_loaded(AdminLevel::Oblast) {
            let mut loaded_unified = false;
            if let Some(ref dir) = self.geodata_dir {
                let oblasts_p = dir.join("oblasts.geojson");
                let districts_p = dir.join("districts.geojson");
                if oblasts_p.is_file() && districts_p.is_file() {
                    if self
                        .map_data
                        .load_unified_oblasts_and_districts(&oblasts_p, &districts_p, (t1, t2))
                        .is_ok()
                    {
                        loaded_unified = true;
                    }
                }
            }
            if !loaded_unified {
                self.map_data = MultiLevelMapData::from_embedded_oblasts();
            }
        }
        // Fallback district load when embedded oblasts were used
        if !self.map_data.is_level_loaded(AdminLevel::District) {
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
        if !self.shelters_loaded {
            let mut loaded = load_local_shelters(&get_shelters_path());
            if loaded.is_empty() {
                if let Some(ref dir) = self.geodata_dir {
                    let fallback = dir.join("shelters.json");
                    if fallback.is_file() {
                        loaded = load_local_shelters(&fallback);
                    }
                }
            }
            if self.map_data.is_level_loaded(AdminLevel::Oblast) {
                loaded.retain(|sh| self.map_data.contains_ukraine_point(sh.lon, sh.lat));
            }
            self.shelters = loaded;
            self.shelters_loaded = true;
        }
    }

    pub fn release_heavy_buffers(&mut self) {
        self.surface.release();
        self.wash_key = None;
        self.wash_bgra = None;
        self.active_tab = PopupTab::Map;
        self.settings_section = SettingsSection::General;
        self.feed_scroll = 0;
        self.dropdown = None;
        self.token_editing = false;
        self.token_draft.clear();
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

    pub fn clamp_pan(&mut self, compact_mode: bool, screen_log_w: i32, screen_log_h: i32) {
        let lay = PopupLayout::compute(compact_mode, screen_log_w, screen_log_h, self.show_zoom_reset());
        let mw = (lay.map_rect.right - lay.map_rect.left) as f64;
        let mh = (lay.map_rect.bottom - lay.map_rect.top) as f64;
        let lx = mw * (0.30 + 0.52 * (self.zoom - MIN_MAP_ZOOM).max(0.0));
        let ly = mh * (0.30 + 0.52 * (self.zoom - MIN_MAP_ZOOM).max(0.0));
        self.pan_x = self.pan_x.clamp(-lx, lx);
        self.pan_y = self.pan_y.clamp(-ly, ly);
    }

    pub fn set_zoom(&mut self, new_zoom: f64, anchor: Option<(f32, f32)>, compact_mode: bool, screen_log_w: i32, screen_log_h: i32) {
        let clamped = new_zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM);
        if (clamped - self.zoom).abs() < 1e-4 {
            return;
        }
        let lay = PopupLayout::compute(compact_mode, screen_log_w, screen_log_h, self.show_zoom_reset());
        let cx = (lay.map_rect.left + lay.map_rect.right) as f64 / 2.0;
        let cy = (lay.map_rect.top + lay.map_rect.bottom) as f64 / 2.0;
        let (ax, ay) = anchor.map(|(x, y)| (x as f64, y as f64)).unwrap_or((cx, cy));
        let ratio = clamped / self.zoom;
        self.pan_x = (ax - cx) - (ax - cx - self.pan_x) * ratio;
        self.pan_y = (ay - cy) - (ay - cy - self.pan_y) * ratio;
        self.zoom = clamped;
        self.clamp_pan(compact_mode, screen_log_w, screen_log_h);
    }

    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    pub fn effective_hit_level(
        &self,
        district_overview: bool,
        has_district_statuses: bool,
    ) -> AdminLevel {
        let lod = self.map_data.active_level_for_zoom(self.zoom, LodThresholds::default(), LodMode::Auto);
        if district_overview
            && has_district_statuses
            && lod == AdminLevel::Oblast
            && !self.map_data.districts.is_empty()
        {
            AdminLevel::District
        } else {
            lod
        }
    }

    pub fn update_hover_map(
        &mut self,
        x: f32,
        y: f32,
        compact_mode: bool,
        screen_log_w: i32,
        screen_log_h: i32,
        district_overview: bool,
        has_district_statuses: bool,
    ) -> bool {
        self.ensure_map_levels_loaded();
        let lay = PopupLayout::compute(compact_mode, screen_log_w, screen_log_h, self.show_zoom_reset());
        let mrect = lay.map_rect;
        let inner = rectf(
            mrect.left + 1.0,
            mrect.top + 1.0,
            (mrect.right - mrect.left) - 2.0,
            (mrect.bottom - mrect.top) - 2.0,
        );
        let proj = MapProjection::from_bounds(self.map_data.bounds, inner, 2.0, true, self.zoom, self.pan_x, self.pan_y);
        let hit_level = self.effective_hit_level(district_overview, has_district_statuses);
        let hit = hit_test_multilevel(&self.map_data, x, y, &proj, hit_level);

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
            hit_test_neighbor_with_proj(x, y, &proj).map(|nb| nb.id.clone())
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

    fn ensure_wash_bitmap(&mut self, d2d: &D2dContext, level: AlertLevel, nearby_kind: NearbyThreatKind, w: u32, h: u32, is_light: bool) -> Option<ID2D1Bitmap> {
        if matches!(level, AlertLevel::Error | AlertLevel::NoData | AlertLevel::Uncertain) {
            return None;
        }
        let key = (level, nearby_kind, w, h, is_light);
        if self.wash_key != Some(key) {
            self.wash_bgra = generate_wash_bgra_with_nearby(level, nearby_kind, w, h, is_light);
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
        screen_log: LogRect,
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
        feed: &EventFeed,
        probe_results: &[ProviderProbeStatus],
        probe_busy: bool,
        update_status: &UpdateStatus,
    ) {
        let lay = PopupLayout::compute(cfg.compact_mode, screen_log.w, screen_log.h, self.show_zoom_reset());
        let px = mon_origin_phys.0 + (pop_log.x as f32 * dpr).round() as i32;
        let py = mon_origin_phys.1 + (pop_log.y as f32 * dpr).round() as i32;
        let pw = (lay.w * dpr).round() as i32;
        let ph = (lay.h * dpr).round() as i32;
        if !self.surface.ensure(pw, ph) {
            return;
        }
        let surf: PopupSurface = resolve_popup_surface(&cfg.popup_theme, appearance);
        let light = surf.is_light;
        let wash_bmp = self.ensure_wash_bitmap(d2d, status.level, status.nearby_threat, lay.w as u32, lay.h as u32, light);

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
                            &D2D1_ROUNDED_RECT { rect: outer, radiusX: 12.0, radiusY: 12.0 },
                            &wash_brush,
                        );
                    }
                }
            }
        }
        d2d.stroke_rr(outer, 12.0, surf.outer_border, 1.0);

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
                if en { format!("{reg_name}  ·  heightened threat level") } else { format!("{reg_name}  ·  підвищений рівень загрози") },
                if light { Rgba::hex(0x8a5a00, 1.0) } else { Rgba::hex(0xf2c14e, 1.0) },
            ),
            AlertLevel::Uncertain => (
                if en { "Source Conflict" } else { "Конфлікт джерел" },
                if en { format!("{reg_name}  ·  sources report conflicting statuses") } else { format!("{reg_name}  ·  джерела дають різні статуси") },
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
                    if status.nearby_regions.len() == 1 { "alert in neighboring region" } else { "alert in neighboring regions" }
                } else if status.nearby_regions.len() == 1 {
                    "тривога в сусідній області"
                } else {
                    "тривога в сусідніх областях"
                };
                (
                    if en { "Alert Nearby" } else { "Тривога поруч" },
                    format!("{reg_name}  ·  {prefix}: {joined}"),
                    status.nearby_threat.accent_color(light),
                )
            }
            AlertLevel::Clear => (
                if en { "All Clear" } else { "Тривоги немає" },
                if en { format!("{reg_name}  ·  calm in your region and nearby") } else { format!("{reg_name}  ·  у вас і поруч спокійно") },
                if light { Rgba::hex(0x137333, 1.0) } else { Rgba::hex(0x56c288, 1.0) },
            ),
            AlertLevel::NoData => (
                if en { "No Data" } else { "Немає даних" },
                if en { format!("{reg_name}  ·  no data from provider") } else { format!("{reg_name}  ·  дані від провайдера відсутні") },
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

        let hdr_right = lay.close_btn.left - 12.0;
        let hdr_meta_w = 172.0;
        let hdr_meta_x = hdr_right - hdr_meta_w;
        let hdr_left_w = (hdr_meta_x - 28.0).max(160.0);

        let tf_title = d2d.make_text_format("Segoe UI", if lay.compact { 16.0 } else { 18.0 }, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_sub = d2d.make_text_format("Segoe UI", if lay.compact { 11.0 } else { 12.0 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_cnt = d2d.make_text_format("Cascadia Mono", 11.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_upd = d2d.make_text_format("Cascadia Mono", 9.8, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_src = d2d.make_text_format("Cascadia Mono", 9.2, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let max_sub_chars = (hdr_left_w / if lay.compact { 6.0 } else { 6.6 }).floor().max(24.0) as usize;
        let sub_display = if subtitle.chars().count() > max_sub_chars {
            format!("{}…", subtitle.chars().take(max_sub_chars.saturating_sub(1)).collect::<String>())
        } else {
            subtitle.clone()
        };

        d2d.draw_text(title, &tf_title, rectf(20.0, 14.0, hdr_left_w, 24.0), title_col);
        d2d.draw_text(&sub_display, &tf_sub, rectf(20.0, 39.0, hdr_left_w, 18.0), sub_col);
        if status.level != AlertLevel::Error {
            let cnt_txt = if en { format!("{} / 27 reg.", status.total_active) } else { format!("{} / 27 обл.", status.total_active) };
            d2d.draw_text(&cnt_txt, &tf_cnt, rectf(hdr_meta_x, 14.0, hdr_meta_w, 16.0), accent);
        }
        if let Some(dt) = fetched_at {
            let upd_txt = if en { format!("updated {}", dt.format_hhmm()) } else { format!("оновлено {}", dt.format_hhmm()) };
            d2d.draw_text(&upd_txt, &tf_upd, rectf(hdr_meta_x, 30.0, hdr_meta_w, 14.0), upd_col);
        } else if let Some(dt) = last_success_at {
            let upd_txt = if en { format!("last ok {}", dt.format_hhmm()) } else { format!("ост. успіх {}", dt.format_hhmm()) };
            d2d.draw_text(&upd_txt, &tf_upd, rectf(hdr_meta_x, 30.0, hdr_meta_w, 14.0), upd_col);
        }
        let chosen_src = UbillingSource::from_key_or_default(&cfg.ubilling_source);
        let raw_src_lbl = if !active_source_label.is_empty() {
            if active_source_label.contains("Klymenko") || active_source_label.contains("Vadym") {
                format!("Ubilling ({})", chosen_src.key())
            } else {
                active_source_label.to_string()
            }
        } else if cfg.provider == "neptun" {
            "NEPTUN".to_string()
        } else if cfg.provider == "alerts_in_ua" {
            "Alerts.in.ua v2".to_string()
        } else {
            format!("Ubilling ({})", chosen_src.key())
        };
        let mut src_hdr_lbl = if used_fallback {
            if en { format!("{raw_src_lbl} · fb") } else { format!("{raw_src_lbl} · рез.") }
        } else {
            raw_src_lbl
        };
        if src_hdr_lbl.chars().count() > 26 {
            src_hdr_lbl = format!("{}…", src_hdr_lbl.chars().take(25).collect::<String>());
        }
        d2d.draw_text(&src_hdr_lbl, &tf_src, rectf(hdr_meta_x, 45.0, hdr_meta_w, 13.0), upd_col);
        if self.hover_hit == PopupHit::Close {
            d2d.fill_rr(lay.close_btn, 6.0, if light { Rgba::u8(0, 0, 0, 22) } else { Rgba::u8(255, 255, 255, 30) });
        }
        d2d.draw_close((lay.close_btn.left + lay.close_btn.right) / 2.0, (lay.close_btn.top + lay.close_btn.bottom) / 2.0, 13.0, ico_col, 1.5);

        // Main content container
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
        let has_district_statuses = self.map_data.districts.iter().any(|d| statuses.contains_key(&d.id));

        if self.active_tab != PopupTab::Settings {
            d2d.fill_rr(lay.map_rect, 8.0, surf.map_bg);
        }
        match self.active_tab {
            PopupTab::Map => {
                self.render_map_tab(
                    d2d, &lay, &statuses, provider_resp, cfg, light, en, active_source_label, used_fallback, source_error_note, feed,
                );
            }
            PopupTab::Feed => {
                self.render_feed_tab(d2d, &lay, &surf, light, en, title_col, sub_col, upd_col, ico_col, feed);
            }
            PopupTab::Legend => {
                self.render_legend_tab(d2d, &lay, &surf, light, en, title_col, sub_col, upd_col);
            }
            PopupTab::Settings => {
                self.render_settings_tab(
                    d2d, &lay, &surf, light, en, title_col, sub_col, upd_col, ico_col, green_col, reg_name, cfg, chosen_src, probe_results, probe_busy, update_status,
                );
            }
        }
        if self.active_tab != PopupTab::Settings {
            d2d.stroke_rr(lay.map_rect, 8.0, surf.map_border, 1.0);
        }

        // Unified footer bar
        let leg_cy = (lay.settings_btn.top + lay.settings_btn.bottom) / 2.0;
        if self.active_tab == PopupTab::Map {
            let tf_leg = d2d.make_text_format("Segoe UI", if lay.compact { 10.0 } else { 10.8 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let leg_col = if light { Rgba::hex(0x4b5563, 1.0) } else { Rgba::hex(0xcbd5e1, 1.0) };
            let mut lx = 18.0;
            let max_lx = lay.feed_btn.left - 8.0;
            let items: &[(u32, &str, f32)] = if en {
                &[(0xd9443b, "Alert", 36.0), (0xf2c14e, "Yellow", 40.0), (0xf29346, "Nearby", 44.0), (0x38a86f, "Yours", 38.0), (0x52525b, "Clear", 34.0)]
            } else {
                &[(0xd9443b, "Тривога", 48.0), (0xf2c14e, "Жовтий", 44.0), (0xf29346, "Поруч", 40.0), (0x38a86f, "Ваш", 28.0), (0x52525b, "Тихо", 34.0)]
            };
            for &(dot_hex, txt, tw) in items {
                if lx + 14.0 + tw > max_lx {
                    break;
                }
                let db = d2d.brush(Rgba::hex(dot_hex, 1.0));
                unsafe {
                    d2d.dc_rt.FillEllipse(&D2D1_ELLIPSE { point: pt(lx + 4.0, leg_cy), radiusX: 3.8, radiusY: 3.8 }, &db);
                }
                d2d.draw_text(txt, &tf_leg, rectf(lx + 12.0, leg_cy - 10.0, tw, 20.0), leg_col);
                lx += 12.0 + tw + 8.0;
            }
            if !lay.compact && !geo_note.is_empty() && max_lx - lx > 90.0 {
                let tf_loc = d2d.make_text_format("Segoe UI", 10.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                d2d.draw_text(geo_note, &tf_loc, rectf(lx, leg_cy - 10.0, max_lx - lx, 20.0), green_col);
            }
        } else {
            let tf_hint = d2d.make_text_format("Segoe UI", 10.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let hint = match (self.active_tab, en) {
                (PopupTab::Feed, false) => "Клік по події — прочитано / не прочитано",
                (PopupTab::Feed, true) => "Click an event to toggle read state",
                (PopupTab::Legend, false) => "Офіційні статуси та підтверджені іконки загроз",
                (PopupTab::Legend, true) => "Official statuses & confirmed threat icons",
                (PopupTab::Settings, false) => match self.settings_section {
                    SettingsSection::General => "Зміни зберігаються автоматично",
                    SettingsSection::Sources => "Секретні ключі захищено Windows DPAPI",
                    SettingsSection::Map => "Геодані: області, райони та громади",
                    SettingsSection::Notifications => "Сирена — лише для офіційних тривог",
                },
                (PopupTab::Settings, true) => match self.settings_section {
                    SettingsSection::General => "Changes are saved automatically",
                    SettingsSection::Sources => "Secrets protected with Windows DPAPI",
                    SettingsSection::Map => "Geodata: oblasts, districts & hromadas",
                    SettingsSection::Notifications => "Siren plays for official alerts only",
                },
                _ => "",
            };
            d2d.draw_text(hint, &tf_hint, rectf(18.0, leg_cy - 10.0, lay.feed_btn.left - 24.0, 20.0), upd_col);
        }

        // Unified tab buttons
        let unread_n = if cfg.show_info_feed { feed.unread_count() } else { 0 };
        let feed_lbl = if unread_n > 0 {
            if en { format!("Feed ({unread_n})") } else { format!("Стрічка ({unread_n})") }
        } else if en {
            "Feed".to_string()
        } else {
            "Стрічка".to_string()
        };
        let draw_tab_btn = |r: D2D_RECT_F, txt: &str, active: bool, hovered: bool| {
            let fill = if active {
                if light { Rgba::u8(19, 115, 51, 36) } else { Rgba::u8(33, 54, 46, 224) }
            } else if hovered {
                surf.ctrl_hover
            } else {
                surf.ctrl_bg
            };
            let bd = if active { green_col } else { surf.ctrl_border };
            d2d.fill_rr(r, 8.0, fill);
            d2d.stroke_rr(r, 8.0, bd, 1.0);
            let tf = d2d.make_text_format("Segoe UI", if lay.compact { 10.0 } else { 10.5 }, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(txt, &tf, r, if active { if light { Rgba::hex(0x0f5223, 1.0) } else { Rgba::hex(0xeafaf1, 1.0) } } else { title_col });
        };
        draw_tab_btn(lay.feed_btn, &feed_lbl, self.active_tab == PopupTab::Feed, self.hover_hit == PopupHit::FeedToggle);
        draw_tab_btn(lay.legend_btn, if en { "Legend" } else { "Легенда" }, self.active_tab == PopupTab::Legend, self.hover_hit == PopupHit::LegendToggle);

        let st_checked = self.active_tab == PopupTab::Settings;
        let st_fill = if st_checked {
            if light { Rgba::u8(19, 115, 51, 36) } else { Rgba::u8(33, 54, 46, 224) }
        } else if self.hover_hit == PopupHit::SettingsToggle {
            surf.ctrl_hover
        } else {
            surf.ctrl_bg
        };
        d2d.fill_rr(lay.settings_btn, 8.0, st_fill);
        d2d.stroke_rr(lay.settings_btn, 8.0, if st_checked { green_col } else { surf.ctrl_border }, 1.0);
        d2d.draw_sliders(
            (lay.settings_btn.left + lay.settings_btn.right) / 2.0,
            (lay.settings_btn.top + lay.settings_btn.bottom) / 2.0,
            13.0,
            ico_col,
            1.45,
        );
        if matches!(
            update_status,
            UpdateStatus::Available(_) | UpdateStatus::DeferredForAlert(_)
        ) {
            unsafe {
                let badge = D2D1_ELLIPSE {
                    point: pt(lay.settings_btn.right - 4.5, lay.settings_btn.top + 4.5),
                    radiusX: 3.0,
                    radiusY: 3.0,
                };
                let br = d2d.brush(green_col);
                d2d.dc_rt.FillEllipse(&badge, &br);
            }
        }

        // Hover tooltip over map (suppressed while dropdown menu is open)
        if self.dropdown.is_none()
            && self.active_tab == PopupTab::Map
            && !self.drag_moved
            && contains(lay.map_rect, self.hover_pos.0, self.hover_pos.1)
            && self.hover_hit == PopupHit::Map
        {
            self.render_map_tooltip(d2d, &lay, status, alerts, provider_resp, changed_at, cfg.show_shelters, light, en, title_col, sub_col, has_district_statuses);
        }

        // Theme-matched custom Direct2D dropdown overlay (always drawn on top)
        if let Some(ref dd) = self.dropdown {
            self.render_dropdown(d2d, dd, &lay, &surf, light, title_col, green_col);
        }

        self.surface.end_draw_and_present(d2d, hwnd, px, py);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_dropdown(
        &self,
        d2d: &D2dContext,
        dd: &PopupDropdown,
        lay: &PopupLayout,
        surf: &PopupSurface,
        light: bool,
        title_col: Rgba,
        green_col: Rgba,
    ) {
        let (pr, visible, row_h) = dd.panel_rect(lay.w, lay.h);
        // Subtle drop shadow
        let shadow = rectf(pr.left + 2.0, pr.top + 4.0, pr.right - pr.left, pr.bottom - pr.top);
        d2d.fill_rr(shadow, 9.0, Rgba::u8(0, 0, 0, if light { 48 } else { 115 }));

        let panel_bg = if light {
            Rgba::u8(248, 250, 252, 252)
        } else {
            Rgba::u8(24, 26, 32, 248)
        };
        let panel_bd = if light {
            Rgba::u8(15, 23, 42, 42)
        } else {
            Rgba::u8(255, 255, 255, 44)
        };
        d2d.fill_rr(pr, 8.0, panel_bg);
        d2d.stroke_rr(pr, 8.0, panel_bd, 1.0);

        let tf = d2d.make_text_format(
            "Segoe UI",
            11.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        let has_scroll = dd.items.len() > visible;
        let row_r_pad = if has_scroll { 12.0 } else { 6.0 };

        for row in 0..visible {
            let idx = dd.scroll + row;
            let Some(item) = dd.items.get(idx) else { break };
            let ry = pr.top + PopupDropdown::PAD_Y + row as f32 * row_h;
            let rr = rectf(pr.left + 5.0, ry, (pr.right - pr.left) - 5.0 - row_r_pad, row_h);
            let is_hov = dd.hovered_idx == Some(idx);
            if is_hov {
                d2d.fill_rr(rr, 5.0, surf.ctrl_hover);
            } else if item.checked {
                d2d.fill_rr(
                    rr,
                    5.0,
                    if light { Rgba::u8(19, 115, 51, 22) } else { Rgba::u8(33, 54, 46, 150) },
                );
            }
            if item.checked {
                d2d.draw_checkmark(rr.left + 11.0, ry + row_h * 0.5, 10.0, green_col, 1.7);
            }
            let text_col = if item.checked { green_col } else { title_col };
            d2d.draw_text(
                &item.label,
                &tf,
                rectf(rr.left + 24.0, ry, (rr.right - rr.left) - 28.0, row_h),
                text_col,
            );
        }

        if has_scroll {
            let track_top = pr.top + PopupDropdown::PAD_Y + 2.0;
            let track_h = (pr.bottom - pr.top) - PopupDropdown::PAD_Y * 2.0 - 4.0;
            let thumb_h = (track_h * visible as f32 / dd.items.len() as f32).max(20.0);
            let max_s = (dd.items.len() - visible).max(1) as f32;
            let thumb_y = track_top + (track_h - thumb_h) * (dd.scroll as f32 / max_s);
            let thumb = rectf(pr.right - 6.5, thumb_y, 3.0, thumb_h);
            d2d.fill_rr(
                thumb,
                1.5,
                if light { Rgba::u8(15, 23, 42, 72) } else { Rgba::u8(255, 255, 255, 76) },
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_map_tab(
        &mut self,
        d2d: &D2dContext,
        lay: &PopupLayout,
        statuses: &HashMap<String, TerritoryStatus>,
        provider_resp: Option<&ProviderResponse>,
        cfg: &WidgetConfig,
        light: bool,
        en: bool,
        active_source_label: &str,
        used_fallback: bool,
        source_error_note: Option<&str>,
        feed: &EventFeed,
    ) {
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
            statuses,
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
                show_district_overview: cfg.district_detail_overview,
            },
        );
        self.active_lod = stats.active_level;

        // Build overlays from EventFeed + Alerts.in.ua provider records (never fake trajectories)
        let proj = MapProjection::from_bounds(self.map_data.bounds, inner_map, 2.0, true, self.zoom, self.pan_x, self.pan_y);
        let mut overlay_items = Vec::new();
        let mut by_key: HashMap<(String, ThreatCategoryId), MapOverlayItem> = HashMap::new();
        let mut count_by_tid: HashMap<String, usize> = HashMap::new();

        if cfg.show_info_feed {
            let now = SimpleDateTime::now_local();
            let active_evs = feed.query(&EventFilter {
                include_ended: false,
                limit: Some(128),
                ..Default::default()
            });
            for ev in active_evs {
                if !crate::threat_feed::source_matches_config(&ev.source, &cfg.threat_source) {
                    continue;
                }
                let age_sec = (now.to_epoch_seconds() - ev.primary_timestamp().to_epoch_seconds()).max(0);
                let intercepted_recent = ev.status == EventStatus::Intercepted && age_sec <= 90;
                if !ev.category.is_known() && !intercepted_recent {
                    continue;
                }
                let st = statuses.get(&ev.territory_id).copied().unwrap_or(TerritoryStatus::NoData);
                let is_active_alert = matches!(
                    st,
                    TerritoryStatus::Alert | TerritoryStatus::PartialAlert | TerritoryStatus::Warning
                );
                let ttl_sec = if is_active_alert { 20 * 60 } else { 8 * 60 };
                if !intercepted_recent && age_sec > ttl_sec {
                    continue;
                }
                let key = (ev.territory_id.clone(), ev.category);
                if let Some(existing) = by_key.get_mut(&key) {
                    if !ev.is_read {
                        existing.unread_count += 1;
                    }
                    continue;
                }
                let tid_cnt = count_by_tid.entry(ev.territory_id.clone()).or_insert(0);
                if *tid_cnt >= 2 {
                    continue;
                }
                *tid_cnt += 1;
                by_key.insert(
                    key,
                    MapOverlayItem {
                        territory_id: ev.territory_id.clone(),
                        category: ev.category,
                        unread_count: if ev.is_read { 0 } else { 1 },
                        age_label: format_relative_time(ev.primary_timestamp(), now, en)
                            .replace(" тому", "")
                            .replace(" ago", ""),
                        intercepted_recent,
                    },
                );
            }
        }

        // Also surface structured threat categories directly from provider_resp (e.g. Alerts.in.ua)
        if let Some(pr) = provider_resp {
            for rec in pr.records.values() {
                if !rec.state.is_active_threat() {
                    continue;
                }
                let Some(cat) = rec.threat_category.filter(|c| c.is_known()) else {
                    continue;
                };
                let key = (rec.id.clone(), cat);
                if by_key.contains_key(&key) {
                    continue;
                }
                let tid_cnt = count_by_tid.entry(rec.id.clone()).or_insert(0);
                if *tid_cnt >= 2 {
                    continue;
                }
                *tid_cnt += 1;
                by_key.insert(
                    key,
                    MapOverlayItem {
                        territory_id: rec.id.clone(),
                        category: cat,
                        unread_count: 0,
                        age_label: String::new(),
                        intercepted_recent: false,
                    },
                );
            }
        }
        overlay_items.extend(by_key.into_values());
        draw_map_overlays(
            d2d,
            inner_map,
            &self.map_data,
            &proj,
            &cfg.region_id,
            self.map_interaction
                .selected_territory_id
                .as_deref()
                .or(self.map_interaction.selected_district_id.as_deref()),
            &overlay_items,
            &self.shelters,
            cfg.show_shelters,
            light,
        );

        // Floating badges & zoom controls
        let z_bg = if light { Rgba::u8(255, 255, 255, 212) } else { Rgba::u8(24, 26, 32, 200) };
        let z_hv = if light { Rgba::u8(255, 255, 255, 245) } else { Rgba::u8(42, 45, 54, 236) };
        let z_bd = if light { Rgba::u8(0, 0, 0, 42) } else { Rgba::u8(255, 255, 255, 42) };
        let z_fg = if light { Rgba::hex(0x1f2937, 1.0) } else { Rgba::hex(0xe5e7eb, 1.0) };

        let lod_txt = if cfg.district_detail_overview && self.active_lod == AdminLevel::Oblast && !self.map_data.districts.is_empty() {
            if en { "Districts" } else { "Райони" }
        } else {
            self.active_lod.display_label(en)
        };
        let lod_w = (lod_txt.chars().count() as f32 * 6.5 + 18.0).max(58.0);
        let lod_r = rectf(lay.map_rect.left + 10.0, lay.map_rect.bottom - 10.0 - 24.0, lod_w, 24.0);
        d2d.fill_rr(lod_r, 6.0, z_bg);
        d2d.stroke_rr(lod_r, 6.0, z_bd, 1.0);
        let tf_lod = d2d.make_text_format("Segoe UI", 10.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        d2d.draw_text(lod_txt, &tf_lod, lod_r, z_fg);

        let mut left_badge_right = lod_r.right;
        if cfg.provider == "neptun" || active_source_label.to_ascii_uppercase().contains("NEPTUN") {
            let attr_txt = crate::neptun_provider::NeptunProvider::attribution(en);
            let attr_w = (attr_txt.chars().count() as f32 * 5.8 + 16.0).max(158.0);
            let attr_r = rectf(left_badge_right + 6.0, lod_r.top, attr_w, 24.0);
            d2d.fill_rr(attr_r, 6.0, z_bg);
            d2d.stroke_rr(attr_r, 6.0, z_bd, 1.0);
            let tf_attr = d2d.make_text_format("Segoe UI", 9.2, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            d2d.draw_text(attr_txt, &tf_attr, attr_r, z_fg);
            left_badge_right = attr_r.right;
        }

        if used_fallback {
            if let Some(err_note) = source_error_note.filter(|s| !s.is_empty()) {
                let short_err: String = if err_note.chars().count() > 24 {
                    format!("{}…", err_note.chars().take(23).collect::<String>())
                } else {
                    err_note.to_string()
                };
                let badge_txt = if en { format!("Fallback: {short_err}") } else { format!("Резерв: {short_err}") };
                let bw = (badge_txt.chars().count() as f32 * 5.5 + 14.0).min(lay.zoom_out.left - left_badge_right - 12.0);
                if bw >= 68.0 {
                    let br = rectf(left_badge_right + 6.0, lod_r.top, bw, 24.0);
                    let err_bg = if light { Rgba::u8(254, 242, 242, 232) } else { Rgba::u8(62, 28, 34, 224) };
                    let err_bd = if light { Rgba::hex(0xbe185d, 0.7) } else { Rgba::hex(0xf472b6, 0.7) };
                    let err_fg = if light { Rgba::hex(0x9d174d, 1.0) } else { Rgba::hex(0xfbcfe8, 1.0) };
                    d2d.fill_rr(br, 6.0, err_bg);
                    d2d.stroke_rr(br, 6.0, err_bd, 1.0);
                    let tf_eb = d2d.make_text_format("Segoe UI", 9.2, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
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
    }

    #[allow(clippy::too_many_arguments)]
    fn render_feed_tab(
        &mut self,
        d2d: &D2dContext,
        lay: &PopupLayout,
        surf: &PopupSurface,
        light: bool,
        en: bool,
        title_col: Rgba,
        sub_col: Rgba,
        upd_col: Rgba,
        ico_col: Rgba,
        feed: &EventFeed,
    ) {
        let tf_ctrl = d2d.make_text_format("Segoe UI", 10.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_btn_c = d2d.make_text_format("Segoe UI", 10.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_row_t = d2d.make_text_format("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_row_s = d2d.make_text_format("Segoe UI", 10.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_row_r = d2d.make_text_format("Cascadia Mono", 9.5, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_badge = d2d.make_text_format("Segoe UI", 9.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        let obl_lbl = match self.feed_filter.oblast_widget_id.as_deref().and_then(region_by_id) {
            Some(r) => r.display_short(en).to_string(),
            None => if en { "All regions" } else { "Усі області" }.to_string(),
        };
        let cat_lbl = match self.feed_filter.category {
            Some(cat) => ThreatCategoryRegistry::global().get(cat).display_short(en).to_string(),
            None => if en { "All categories" } else { "Усі категорії" }.to_string(),
        };
        let draw_dd = |r: D2D_RECT_F, txt: &str, hovered: bool| {
            d2d.fill_rr(r, 6.0, if hovered { surf.ctrl_hover } else { surf.ctrl_bg });
            d2d.stroke_rr(r, 6.0, surf.ctrl_border, 1.0);
            d2d.draw_text(txt, &tf_ctrl, rectf(r.left + 10.0, r.top, (r.right - r.left) - 26.0, 28.0), title_col);
            d2d.draw_chevron_down(r.right - 13.0, r.top + 14.0, 10.0, ico_col, 1.4);
        };
        draw_dd(lay.feed_filter_oblast, &obl_lbl, self.hover_hit == PopupHit::FeedFilterOblast);
        draw_dd(lay.feed_filter_cat, &cat_lbl, self.hover_hit == PopupHit::FeedFilterCategory);

        d2d.fill_rr(lay.feed_mark_all, 6.0, if self.hover_hit == PopupHit::FeedMarkAllRead { surf.ctrl_hover } else { surf.ctrl_bg });
        d2d.stroke_rr(lay.feed_mark_all, 6.0, surf.ctrl_border, 1.0);
        d2d.draw_text(if en { "Mark all read" } else { "Прочитати все" }, &tf_btn_c, lay.feed_mark_all, title_col);

        let all_events = feed.query(&self.feed_filter);
        let max_scroll = all_events.len().saturating_sub(lay.feed_visible_rows);
        if self.feed_scroll > max_scroll {
            self.feed_scroll = max_scroll;
        }
        self.visible_feed_ids.clear();

        if all_events.is_empty() {
            d2d.draw_text(
                if en { "No events matching current filters" } else { "Подій за вибраними фільтрами немає" },
                &tf_btn_c,
                lay.feed_list_rect,
                upd_col,
            );
            return;
        }
        let now = SimpleDateTime::now_local();
        let reg = ThreatCategoryRegistry::global();
        let stride = FEED_ROW_HEIGHT + FEED_ROW_GAP;
        for (vis_idx, ev) in all_events.iter().skip(self.feed_scroll).take(lay.feed_visible_rows).enumerate() {
            self.visible_feed_ids.push(ev.event_id.clone());
            let ry = lay.feed_list_rect.top + vis_idx as f32 * stride;
            let rr = rectf(lay.feed_list_rect.left, ry, lay.feed_list_rect.right - lay.feed_list_rect.left, FEED_ROW_HEIGHT);
            let row_hov = self.hover_hit == PopupHit::FeedItem(vis_idx);
            let row_bg = if row_hov {
                surf.ctrl_hover
            } else if ev.is_read {
                if light { Rgba::u8(0, 0, 0, 10) } else { Rgba::u8(255, 255, 255, 10) }
            } else if light {
                Rgba::u8(255, 255, 255, 165)
            } else {
                Rgba::u8(255, 255, 255, 20)
            };
            d2d.fill_rr(rr, 7.0, row_bg);
            d2d.stroke_rr(rr, 7.0, surf.ctrl_border, 0.8);

            let spec = reg.get(ev.category);
            let cat_col = spec.colors.fg(light);
            if !ev.is_read {
                let dot_b = d2d.brush(cat_col);
                unsafe {
                    d2d.dc_rt.FillEllipse(&D2D1_ELLIPSE { point: pt(rr.left + 9.0, rr.top + FEED_ROW_HEIGHT * 0.5), radiusX: 3.2, radiusY: 3.2 }, &dot_b);
                }
            }
            d2d.draw_threat_icon(spec.icon, rr.left + 28.0, rr.top + FEED_ROW_HEIGHT * 0.5, 15.0, cat_col, 1.35);

            let tx = rr.left + 46.0;
            let top_txt = format!("{} · {}", spec.display_name(en), ev.territory_name(en));
            d2d.draw_text(&top_txt, &tf_row_t, rectf(tx, ry + 5.0, (rr.right - tx - 125.0).max(80.0), 16.0), title_col);
            d2d.draw_text(ev.summary(en), &tf_row_s, rectf(tx, ry + 21.0, (rr.right - tx - 180.0).max(80.0), 15.0), sub_col);

            let rep_part = ev.reported_at.map(|d| if en { format!("src {}", d.format_hhmm()) } else { format!("дж. {}", d.format_hhmm()) }).unwrap_or_default();
            let rec_part = if en { format!("rcvd {}", ev.received_at.format_hhmm()) } else { format!("отр. {}", ev.received_at.format_hhmm()) };
            let meta = if rep_part.is_empty() { format!("{} · {}", ev.source, rec_part) } else { format!("{} · {} · {}", ev.source, rec_part, rep_part) };
            d2d.draw_text(&meta, &tf_row_s, rectf(tx, ry + 37.0, (rr.right - tx - 12.0).max(80.0), 14.0), upd_col);

            let rel = format_relative_time(ev.primary_timestamp(), now, en);
            d2d.draw_text(&rel, &tf_row_r, rectf(rr.right - 132.0, ry + 6.0, 120.0, 14.0), upd_col);

            let rel_col = ev.reliability.color(light);
            let rel_lbl = ev.reliability.display_label(en);
            let rel_w = (rel_lbl.chars().count() as f32 * 5.6 + 14.0).clamp(58.0, 100.0);
            let rel_r = rectf(rr.right - 10.0 - rel_w, ry + 24.0, rel_w, 16.0);
            d2d.fill_rr(rel_r, 4.0, Rgba { r: rel_col.r, g: rel_col.g, b: rel_col.b, a: 0.16 });
            d2d.stroke_rr(rel_r, 4.0, Rgba { r: rel_col.r, g: rel_col.g, b: rel_col.b, a: 0.65 }, 0.8);
            d2d.draw_text(rel_lbl, &tf_badge, rel_r, rel_col);

            let st_col = match ev.status {
                EventStatus::Active => if light { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xff7b72, 1.0) },
                EventStatus::Ended => upd_col,
                EventStatus::Intercepted => if light { Rgba::hex(0x137333, 1.0) } else { Rgba::hex(0x56c288, 1.0) },
            };
            let st_lbl = ev.status.display_label(en);
            let st_w = (st_lbl.chars().count() as f32 * 5.6 + 14.0).clamp(50.0, 84.0);
            let st_r = rectf(rel_r.left - 5.0 - st_w, ry + 24.0, st_w, 16.0);
            d2d.fill_rr(st_r, 4.0, Rgba { r: st_col.r, g: st_col.g, b: st_col.b, a: 0.14 });
            d2d.stroke_rr(st_r, 4.0, Rgba { r: st_col.r, g: st_col.g, b: st_col.b, a: 0.55 }, 0.8);
            d2d.draw_text(st_lbl, &tf_badge, st_r, st_col);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_legend_tab(
        &self,
        d2d: &D2dContext,
        lay: &PopupLayout,
        surf: &PopupSurface,
        light: bool,
        en: bool,
        title_col: Rgba,
        sub_col: Rgba,
        upd_col: Rgba,
    ) {
        let x0 = lay.map_rect.left + 18.0;
        let w_in = lay.map_rect.right - lay.map_rect.left - 36.0;
        let mut y = lay.map_rect.top + if lay.compact { 10.0 } else { 14.0 };

        let tf_h = d2d.make_text_format("Segoe UI", if lay.compact { 15.0 } else { 18.0 }, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_sub = d2d.make_text_format("Segoe UI", if lay.compact { 10.0 } else { 11.0 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_item = d2d.make_text_format("Segoe UI", if lay.compact { 10.5 } else { 12.0 }, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_badge = d2d.make_text_format("Cascadia Mono", 9.5, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

        d2d.draw_text(if en { "Legend" } else { "Легенда" }, &tf_h, rectf(x0, y, w_in, 24.0), title_col);
        y += 24.0;
        d2d.draw_text(
            if en {
                "Confirmed aerial target icons and map status markers. Guided bomb (KAB) points down."
            } else {
                "Іконки підтверджених повітряних цілей та позначення карти. КАБ — носом донизу."
            },
            &tf_sub,
            rectf(x0, y, w_in, 16.0),
            upd_col,
        );
        y += if lay.compact { 22.0 } else { 26.0 };

        // 2-column grid of all 11 threat categories (Photo 2 style)
        let reg = ThreatCategoryRegistry::global();
        let col_w = w_in * 0.5;
        let row_h = if lay.compact { 24.0 } else { 28.0 };
        let ico_sz = if lay.compact { 14.0 } else { 17.0 };
        for (idx, spec) in reg.all().iter().enumerate() {
            let col = idx % 2;
            let row = idx / 2;
            let ix = x0 + col as f32 * col_w;
            let iy = y + row as f32 * row_h;
            d2d.draw_threat_icon(spec.icon, ix + 10.0, iy + row_h * 0.5, ico_sz, title_col, 1.35);
            d2d.draw_text(spec.display_name(en), &tf_item, rectf(ix + 28.0, iy, col_w - 32.0, row_h), title_col);
        }
        y += 6.0 * row_h + if lay.compact { 8.0 } else { 12.0 };

        // Divider
        let sep = d2d.brush(surf.ctrl_border);
        unsafe {
            d2d.dc_rt.DrawLine(pt(x0, y), pt(x0 + w_in, y), &sep, 1.0, None);
        }
        y += if lay.compact { 8.0 } else { 12.0 };

        // Map notation rows (Photo 2 style, strictly truthful — no fake route arrows)
        let nr = if lay.compact { 20.0 } else { 24.0 };
        let notes: [(&str, &str, &str); 4] = [
            ("age", if en { "Time since last report" } else { "Минуло від останньої згадки" }, if en { "2m" } else { "2 хв" }),
            ("new", if en { "New unread message arrived" } else { "Щойно прийшло нове повідомлення" }, "+1"),
            ("int", if en { "Intercepted (only when officially confirmed)" } else { "Збито (лише при явному підтвердженні джерелом)" }, "×"),
            ("home", if en { "Home — your selected region" } else { "Дім — ваш обраний регіон" }, ""),
        ];
        for (i, (kind, desc, glyph)) in notes.iter().enumerate() {
            let ry = y + i as f32 * nr;
            let gcx = x0 + 18.0;
            let gcy = ry + nr * 0.5;
            match *kind {
                "age" | "new" => {
                    d2d.draw_text(glyph, &tf_badge, rectf(x0, ry, 36.0, nr), title_col);
                }
                "int" => {
                    d2d.draw_interception_cross(gcx, gcy, 12.0, title_col, 2.1);
                }
                "home" => {
                    d2d.draw_home_marker(gcx, gcy, 5.2, light);
                }
                _ => {}
            }
            d2d.draw_text(desc, &tf_sub, rectf(x0 + 44.0, ry, w_in - 48.0, nr), sub_col);
        }

        // Bottom color status strip
        let sw_y = lay.map_rect.bottom - if lay.compact { 26.0 } else { 32.0 };
        let swatches: &[(u32, &str)] = if en {
            &[
                (0xb83932, "Alert"),
                (0x96472c, "Partial"),
                (0xf2c14e, "Yellow"),
                (0xf29346, "Nearby"),
                (0xf472b6, "Conflict"),
                (0x4b5563, "No data"),
                (0x2a2a2d, "Clear"),
            ]
        } else {
            &[
                (0xb83932, "Тривога"),
                (0x96472c, "Район/Част."),
                (0xf2c14e, "Жовтий"),
                (0xf29346, "Поруч"),
                (0xf472b6, "Конфлікт"),
                (0x4b5563, "Немає"),
                (0x2a2a2d, "Тихо"),
            ]
        };
        let slot = w_in / swatches.len() as f32;
        let tf_sw = d2d.make_text_format("Segoe UI", if lay.compact { 8.8 } else { 9.5 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        for (i, &(hex, lbl)) in swatches.iter().enumerate() {
            let sx = x0 + i as f32 * slot;
            d2d.fill_rr(rectf(sx, sw_y + 5.0, 10.0, 10.0), 2.5, Rgba::hex(hex, 1.0));
            d2d.stroke_rr(rectf(sx, sw_y + 5.0, 10.0, 10.0), 2.5, surf.ctrl_border, 0.7);
            d2d.draw_text(lbl, &tf_sw, rectf(sx + 14.0, sw_y, slot - 16.0, 20.0), sub_col);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_settings_tab(
        &self,
        d2d: &D2dContext,
        lay: &PopupLayout,
        surf: &PopupSurface,
        light: bool,
        en: bool,
        title_col: Rgba,
        sub_col: Rgba,
        upd_col: Rgba,
        ico_col: Rgba,
        green_col: Rgba,
        reg_name: &str,
        cfg: &WidgetConfig,
        chosen_src: UbillingSource,
        probe_results: &[ProviderProbeStatus],
        probe_busy: bool,
        update_status: &UpdateStatus,
    ) {
        let tf_btn = d2d.make_text_format("Segoe UI", if lay.compact { 9.5 } else { 10.5 }, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_tab = d2d.make_text_format("Segoe UI", if lay.compact { 10.0 } else { 11.0 }, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_tab_act = d2d.make_text_format("Segoe UI", if lay.compact { 10.0 } else { 11.0 }, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_card_h = d2d.make_text_format("Segoe UI", if lay.compact { 10.0 } else { 11.0 }, DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_lbl = d2d.make_text_format("Segoe UI", if lay.compact { 9.5 } else { 10.5 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_lbl_r = d2d.make_text_format("Segoe UI", if lay.compact { 9.5 } else { 10.5 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_cb = d2d.make_text_format("Segoe UI", if lay.compact { 10.0 } else { 11.0 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_rich_t = d2d.make_text_format("Segoe UI", if lay.compact { 10.5 } else { 11.5 }, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_rich_d = d2d.make_text_format("Segoe UI", if lay.compact { 9.0 } else { 9.5 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_note = d2d.make_text_format("Segoe UI", if lay.compact { 8.8 } else { 9.5 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let tf_mono = d2d.make_text_format("Cascadia Mono", if lay.compact { 9.0 } else { 9.8 }, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let fg = if light { Rgba::hex(0x1f2937, 1.0) } else { Rgba::hex(0xe5e7eb, 1.0) };
        let cp_x = if lay.compact { 10.0 } else { 12.0 };
        let cp_top = if lay.compact { 7.0 } else { 9.0 };
        let ch_h = if lay.compact { 16.0 } else { 18.0 };

        // Top segmented section tab bar
        d2d.fill_rr(
            lay.settings_tab_bar,
            8.0,
            if light { Rgba::u8(255, 255, 255, 150) } else { Rgba::u8(22, 24, 29, 175) },
        );
        d2d.stroke_rr(lay.settings_tab_bar, 8.0, surf.ctrl_border, 1.0);
        for (sec, r) in lay.settings_tabs {
            let active = self.settings_section == sec;
            let hovered = self.hover_hit == PopupHit::SettingsSection(sec);
            if active {
                d2d.fill_rr(
                    r,
                    6.0,
                    if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 42) },
                );
                d2d.stroke_rr(
                    r,
                    6.0,
                    if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 88) },
                    0.9,
                );
                d2d.draw_text(sec.label(en), &tf_tab_act, r, Rgba::hex(0xffffff, 1.0));
            } else {
                if hovered {
                    d2d.fill_rr(r, 6.0, surf.ctrl_hover);
                }
                d2d.draw_text(sec.label(en), &tf_tab, r, if hovered { title_col } else { sub_col });
            }
        }

        let draw_card = |r: D2D_RECT_F, title: &str| {
            d2d.fill_rr(
                r,
                8.0,
                if light { Rgba::u8(255, 255, 255, 180) } else { Rgba::u8(22, 24, 29, 175) },
            );
            d2d.stroke_rr(r, 8.0, surf.ctrl_border, 0.85);
            d2d.draw_text(
                title,
                &tf_card_h,
                rectf(r.left + cp_x, r.top + cp_top, (r.right - r.left) - cp_x * 2.0, ch_h),
                title_col,
            );
        };

        let draw_btn = |r: D2D_RECT_F, txt: &str, active: bool, hovered: bool| {
            let bg = if active {
                if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 48) }
            } else if hovered {
                surf.ctrl_hover
            } else {
                surf.ctrl_bg
            };
            let bd = if active {
                if light { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(255, 255, 255, 90) }
            } else {
                surf.ctrl_border
            };
            d2d.fill_rr(r, 6.0, bg);
            d2d.stroke_rr(r, 6.0, bd, 1.0);
            d2d.draw_text(txt, &tf_btn, r, if active { Rgba::hex(0xffffff, 1.0) } else { fg });
        };

        let draw_chk = |r: D2D_RECT_F, label: &str, checked: bool, hovered: bool| {
            let cy = (r.top + r.bottom) * 0.5;
            let box_r = rectf(r.left, cy - 6.5, 13.0, 13.0);
            if checked {
                d2d.fill_rr(box_r, 3.0, green_col);
                d2d.draw_checkmark(
                    box_r.left + 6.5,
                    box_r.top + 6.5,
                    9.5,
                    if light { Rgba::hex(0xffffff, 1.0) } else { Rgba::hex(0x0b1a12, 1.0) },
                    1.7,
                );
            } else {
                d2d.fill_rr(box_r, 3.0, if hovered { surf.ctrl_hover } else { surf.ctrl_bg });
                d2d.stroke_rr(box_r, 3.0, surf.ctrl_border, 1.0);
            }
            d2d.draw_text(
                label,
                &tf_lbl,
                rectf(r.left + 19.0, r.top, (r.right - r.left) - 19.0, r.bottom - r.top),
                fg,
            );
        };

        let draw_rich_chk = |r: D2D_RECT_F, title: &str, desc: &str, checked: bool, hovered: bool| {
            if hovered {
                d2d.fill_rr(
                    rectf(r.left - 4.0, r.top + 2.0, (r.right - r.left) + 8.0, (r.bottom - r.top) - 4.0),
                    6.0,
                    if light { Rgba::u8(0, 0, 0, 12) } else { Rgba::u8(255, 255, 255, 14) },
                );
            }
            let h = r.bottom - r.top;
            let title_y = r.top + (h - 32.0) * 0.5;
            let box_r = rectf(r.left + 2.0, title_y + 2.0, 14.0, 14.0);
            if checked {
                d2d.fill_rr(box_r, 3.5, green_col);
                d2d.draw_checkmark(
                    box_r.left + 7.0,
                    box_r.top + 7.0,
                    10.0,
                    if light { Rgba::hex(0xffffff, 1.0) } else { Rgba::hex(0x0b1a12, 1.0) },
                    1.8,
                );
            } else {
                d2d.fill_rr(box_r, 3.5, if hovered { surf.ctrl_hover } else { surf.ctrl_bg });
                d2d.stroke_rr(box_r, 3.5, surf.ctrl_border, 1.0);
            }
            let tx = r.left + 24.0;
            let tw = (r.right - tx - 4.0).max(80.0);
            d2d.draw_text(title, &tf_rich_t, rectf(tx, title_y, tw, 17.0), title_col);
            d2d.draw_text(desc, &tf_rich_d, rectf(tx, title_y + 17.0, tw, 15.0), upd_col);
        };

        let draw_row_sep = |x0: f32, x1: f32, y: f32| {
            let b = d2d.brush(if light { Rgba::u8(15, 23, 42, 22) } else { Rgba::u8(255, 255, 255, 18) });
            unsafe {
                d2d.dc_rt.DrawLine(pt(x0, y), pt(x1, y), &b, 0.8, None);
            }
        };

        match self.settings_section {
            SettingsSection::General => {
                // Card 1: Region & language
                draw_card(lay.card_gen_region, if en { "Region & language" } else { "Регіон та мова" });

                d2d.fill_rr(
                    lay.region_combo,
                    6.0,
                    if self.hover_hit == PopupHit::RegionCombo { surf.ctrl_hover } else { surf.ctrl_bg },
                );
                d2d.stroke_rr(lay.region_combo, 6.0, surf.ctrl_border, 1.0);
                d2d.draw_text(
                    reg_name,
                    &tf_cb,
                    rectf(
                        lay.region_combo.left + 8.0,
                        lay.region_combo.top,
                        (lay.region_combo.right - lay.region_combo.left) - 24.0,
                        lay.region_combo.bottom - lay.region_combo.top,
                    ),
                    title_col,
                );
                d2d.draw_chevron_down(
                    lay.region_combo.right - 12.0,
                    (lay.region_combo.top + lay.region_combo.bottom) * 0.5,
                    10.0,
                    ico_col,
                    1.4,
                );

                let geo_bg = if cfg.auto_geo {
                    if light { Rgba::u8(19, 115, 51, 36) } else { Rgba::u8(33, 54, 46, 224) }
                } else if self.hover_hit == PopupHit::AutoGeo {
                    surf.ctrl_hover
                } else {
                    surf.ctrl_bg
                };
                d2d.fill_rr(lay.auto_geo, 6.0, geo_bg);
                d2d.stroke_rr(lay.auto_geo, 6.0, if cfg.auto_geo { green_col } else { surf.ctrl_border }, 1.0);
                d2d.draw_text(
                    if en { "Auto-geo" } else { "Авто-гео" },
                    &tf_btn,
                    lay.auto_geo,
                    if cfg.auto_geo {
                        if light { Rgba::hex(0x0f5223, 1.0) } else { Rgba::hex(0xeafaf1, 1.0) }
                    } else {
                        fg
                    },
                );

                d2d.fill_rr(
                    lay.refresh,
                    6.0,
                    if self.hover_hit == PopupHit::Refresh { surf.ctrl_hover } else { surf.ctrl_bg },
                );
                d2d.stroke_rr(lay.refresh, 6.0, surf.ctrl_border, 1.0);
                d2d.draw_refresh(
                    (lay.refresh.left + lay.refresh.right) * 0.5,
                    (lay.refresh.top + lay.refresh.bottom) * 0.5,
                    12.0,
                    ico_col,
                    1.4,
                );

                let lang_x = lay.card_gen_region.left + cp_x;
                d2d.draw_text(
                    if en { "Lang:" } else { "Мова:" },
                    &tf_lbl,
                    rectf(lang_x, lay.lang_uk.top, lay.lang_uk.left - lang_x - 4.0, lay.lang_uk.bottom - lay.lang_uk.top),
                    sub_col,
                );
                draw_btn(lay.lang_uk, "UA", !en, self.hover_hit == PopupHit::LangUk);
                draw_btn(lay.lang_en, "EN", en, self.hover_hit == PopupHit::LangEn);
                draw_chk(
                    lay.chk_compact,
                    if en { "Compact window" } else { "Компактне вікно" },
                    cfg.compact_mode,
                    self.hover_hit == PopupHit::ChkCompact,
                );

                // Card 2: Appearance & taskbar
                draw_card(lay.card_gen_appearance, if en { "Appearance & taskbar" } else { "Вигляд і панель завдань" });
                let win_x = lay.card_gen_appearance.left + cp_x;
                d2d.draw_text(
                    if en { "Win:" } else { "Вікно:" },
                    &tf_lbl,
                    rectf(
                        win_x,
                        lay.theme_btns[0].2.top,
                        lay.theme_btns[0].2.left - win_x - 4.0,
                        lay.theme_btns[0].2.bottom - lay.theme_btns[0].2.top,
                    ),
                    sub_col,
                );
                for (hit, label_uk, r) in lay.theme_btns {
                    let (key, label) = match hit {
                        PopupHit::ThemeAuto => ("auto", if en { "Auto" } else { label_uk }),
                        PopupHit::ThemeTransparent => ("transparent", if en { "Glass" } else { label_uk }),
                        PopupHit::ThemeDark => ("dark", if en { "Dark" } else { label_uk }),
                        PopupHit::ThemeLight => ("light", if en { "Light" } else { label_uk }),
                        _ => ("auto", label_uk),
                    };
                    draw_btn(r, label, cfg.popup_theme == key, self.hover_hit == hit);
                }

                draw_chk(
                    lay.chk_collapse,
                    if en { "Collapse taskbar pill to line" } else { "Згорнути індикатор у лінію" },
                    cfg.collapsed,
                    self.hover_hit == PopupHit::ChkCollapse,
                );
                d2d.draw_text(
                    if en { "Pos:" } else { "Зсув:" },
                    &tf_lbl_r,
                    rectf(lay.nudge_l.left - 42.0, lay.nudge_l.top, 36.0, lay.nudge_l.bottom - lay.nudge_l.top),
                    sub_col,
                );
                draw_btn(lay.nudge_l, "<", false, self.hover_hit == PopupHit::NudgeLeft);
                d2d.draw_text(&format!("{}px", cfg.offset_x), &tf_btn, lay.offset_lbl, fg);
                draw_btn(lay.nudge_r, ">", false, self.hover_hit == PopupHit::NudgeRight);

                // Card 3: System
                draw_card(lay.card_gen_system, if en { "System" } else { "Система" });
                draw_chk(
                    lay.chk_autostart,
                    if en { "Start with Windows" } else { "Автозапуск з Windows" },
                    cfg.autostart,
                    self.hover_hit == PopupHit::ChkAutostart,
                );

                let q_hov = self.hover_hit == PopupHit::Quit;
                let q_bg = if q_hov {
                    if light { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xb83932, 1.0) }
                } else if light {
                    Rgba::u8(196, 43, 28, 30)
                } else {
                    Rgba::u8(184, 57, 50, 72)
                };
                let q_bd = if light { Rgba::u8(196, 43, 28, 86) } else { Rgba::u8(255, 123, 114, 96) };
                let q_fg = if q_hov {
                    Rgba::hex(0xffffff, 1.0)
                } else if light {
                    Rgba::hex(0x9e2419, 1.0)
                } else {
                    Rgba::hex(0xffbdb8, 1.0)
                };
                d2d.fill_rr(lay.quit_btn, 6.0, q_bg);
                d2d.stroke_rr(lay.quit_btn, 6.0, q_bd, 1.0);
                d2d.draw_text(if en { "Quit widget" } else { "Вийти з програми" }, &tf_btn, lay.quit_btn, q_fg);

                draw_chk(
                    lay.chk_auto_update,
                    if en { "Auto-update in background" } else { "Автооновлення у фоні" },
                    cfg.auto_update,
                    self.hover_hit == PopupHit::ChkAutoUpdate,
                );
                let (upd_txt, upd_status_col) = match update_status {
                    UpdateStatus::Idle => (format!("v{CURRENT_VERSION}"), upd_col),
                    UpdateStatus::Checking => (
                        if en { "Checking…" } else { "Перевірка…" }.to_string(),
                        sub_col,
                    ),
                    UpdateStatus::UpToDate => (
                        if en {
                            format!("v{CURRENT_VERSION} · latest")
                        } else {
                            format!("v{CURRENT_VERSION} · ок")
                        },
                        green_col,
                    ),
                    UpdateStatus::Available(r) => (
                        if en {
                            format!("v{} available", r.version)
                        } else {
                            format!("Доступна v{}", r.version)
                        },
                        green_col,
                    ),
                    UpdateStatus::DeferredForAlert(r) => (
                        if en {
                            format!("v{} after alert", r.version)
                        } else {
                            format!("v{} після відбою", r.version)
                        },
                        if light { Rgba::hex(0x8a5a00, 1.0) } else { Rgba::hex(0xd4a72c, 1.0) },
                    ),
                    UpdateStatus::Downloading { version } => (
                        if en {
                            format!("Downloading v{version}…")
                        } else {
                            format!("Завантаження v{version}…")
                        },
                        sub_col,
                    ),
                    UpdateStatus::Installing { version } => (
                        if en {
                            format!("Updating v{version}…")
                        } else {
                            format!("Оновлення v{version}…")
                        },
                        green_col,
                    ),
                    UpdateStatus::Error(_) => (
                        if en { "Update error" } else { "Помилка оновлення" }.to_string(),
                        if light { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xff7b72, 1.0) },
                    ),
                };
                d2d.draw_text(&upd_txt, &tf_lbl_r, lay.update_status_lbl, upd_status_col);

                let u_hov = self.hover_hit == PopupHit::UpdateAction;
                match update_status {
                    UpdateStatus::Available(r) | UpdateStatus::DeferredForAlert(r) => {
                        let u_bg = if u_hov {
                            if light { Rgba::hex(0x0f5f29, 1.0) } else { Rgba::u8(42, 122, 82, 240) }
                        } else if light {
                            Rgba::hex(0x137333, 1.0)
                        } else {
                            Rgba::u8(33, 96, 66, 236)
                        };
                        d2d.fill_rr(lay.update_btn, 6.0, u_bg);
                        d2d.stroke_rr(lay.update_btn, 6.0, green_col, 1.0);
                        let lbl = if en {
                            format!("Update v{}", r.version)
                        } else {
                            format!("Оновити v{}", r.version)
                        };
                        d2d.draw_text(&lbl, &tf_btn, lay.update_btn, Rgba::hex(0xffffff, 1.0));
                    }
                    UpdateStatus::Checking
                    | UpdateStatus::Downloading { .. }
                    | UpdateStatus::Installing { .. } => {
                        draw_btn(
                            lay.update_btn,
                            if en { "Updating…" } else { "Оновлення…" },
                            true,
                            u_hov,
                        );
                    }
                    _ => {
                        draw_btn(
                            lay.update_btn,
                            if en { "Check update" } else { "Перевірити" },
                            false,
                            u_hov,
                        );
                    }
                }
            }
            SettingsSection::Sources => {
                // Card 1: Alert provider
                draw_card(lay.card_src_provider, if en { "Alert provider" } else { "Провайдер тривог" });

                d2d.fill_rr(
                    lay.source_combo,
                    6.0,
                    if self.hover_hit == PopupHit::SourceCombo { surf.ctrl_hover } else { surf.ctrl_bg },
                );
                d2d.stroke_rr(lay.source_combo, 6.0, surf.ctrl_border, 1.0);
                let src_btn_txt = match cfg.provider.as_str() {
                    "neptun" => "API: NEPTUN".to_string(),
                    "alerts_in_ua" => "API: Alerts.in.ua".to_string(),
                    _ => format!("Ubilling: {}", chosen_src.key()),
                };
                d2d.draw_text(
                    &src_btn_txt,
                    &tf_cb,
                    rectf(
                        lay.source_combo.left + 8.0,
                        lay.source_combo.top,
                        (lay.source_combo.right - lay.source_combo.left) - 24.0,
                        lay.source_combo.bottom - lay.source_combo.top,
                    ),
                    title_col,
                );
                d2d.draw_chevron_down(
                    lay.source_combo.right - 12.0,
                    (lay.source_combo.top + lay.source_combo.bottom) * 0.5,
                    10.0,
                    ico_col,
                    1.4,
                );

                let is_auto = cfg.selection_mode != "manual";
                draw_btn(
                    lay.mode_toggle,
                    if is_auto {
                        if en { "Mode: Auto" } else { "Авто-режим" }
                    } else if en {
                        "Mode: Manual"
                    } else {
                        "Ручний режим"
                    },
                    is_auto,
                    self.hover_hit == PopupHit::ModeToggle,
                );

                d2d.fill_rr(
                    lay.fallback_combo,
                    6.0,
                    if self.hover_hit == PopupHit::FallbackCombo { surf.ctrl_hover } else { surf.ctrl_bg },
                );
                d2d.stroke_rr(lay.fallback_combo, 6.0, surf.ctrl_border, 1.0);
                let fb_lbl = match cfg.fallback_provider.as_str() {
                    "neptun" => if en { "Fallback: NEPTUN" } else { "Резерв: NEPTUN" },
                    "ubilling" => if en { "Fallback: Ubilling" } else { "Резерв: Ubilling" },
                    "alerts_in_ua" => if en { "Fallback: AIU v2" } else { "Резерв: AIU v2" },
                    _ => if en { "Fallback: Off" } else { "Резерв: Вимк." },
                };
                d2d.draw_text(
                    fb_lbl,
                    &tf_cb,
                    rectf(
                        lay.fallback_combo.left + 8.0,
                        lay.fallback_combo.top,
                        (lay.fallback_combo.right - lay.fallback_combo.left) - 24.0,
                        lay.fallback_combo.bottom - lay.fallback_combo.top,
                    ),
                    fg,
                );
                d2d.draw_chevron_down(
                    lay.fallback_combo.right - 12.0,
                    (lay.fallback_combo.top + lay.fallback_combo.bottom) * 0.5,
                    10.0,
                    ico_col,
                    1.4,
                );

                let poll_lbl_w = if lay.compact { 58.0 } else { 68.0 };
                d2d.draw_text(
                    if en { "Poll:" } else { "Інтервал:" },
                    &tf_lbl_r,
                    rectf(lay.poll_dec.left - poll_lbl_w, lay.poll_dec.top, poll_lbl_w - 6.0, lay.poll_dec.bottom - lay.poll_dec.top),
                    sub_col,
                );
                draw_btn(lay.poll_dec, "-", false, self.hover_hit == PopupHit::PollDec);
                d2d.draw_text(&format!("{}s", cfg.effective_poll_interval_sec()), &tf_btn, lay.poll_lbl, fg);
                draw_btn(lay.poll_inc, "+", false, self.hover_hit == PopupHit::PollInc);

                // Card 2: Alerts.in.ua token (DPAPI)
                draw_card(lay.card_src_token, if en { "Alerts.in.ua token (API v2)" } else { "Токен Alerts.in.ua (API v2)" });
                let in_bg = if self.token_editing {
                    if light { Rgba::u8(255, 255, 255, 245) } else { Rgba::u8(16, 18, 22, 238) }
                } else if self.hover_hit == PopupHit::TokenInput {
                    surf.ctrl_hover
                } else if light {
                    Rgba::u8(255, 255, 255, 196)
                } else {
                    Rgba::u8(18, 20, 25, 200)
                };
                let in_bd = if self.token_editing {
                    green_col
                } else if cfg.has_alerts_in_ua_token() {
                    if light { Rgba::u8(19, 115, 51, 130) } else { Rgba::u8(86, 194, 136, 130) }
                } else {
                    surf.ctrl_border
                };
                d2d.fill_rr(lay.token_lbl, 6.0, in_bg);
                d2d.stroke_rr(lay.token_lbl, 6.0, in_bd, if self.token_editing { 1.5 } else { 1.0 });

                let (tok_txt, tok_col) = if self.token_editing {
                    if self.token_draft.is_empty() {
                        (
                            if en { "Type or Ctrl+V |".to_string() } else { "Введіть або Ctrl+V |".to_string() },
                            upd_col,
                        )
                    } else {
                        let chars: Vec<char> = self.token_draft.chars().collect();
                        let show_tail = chars.len().min(4);
                        let dots = chars.len().saturating_sub(show_tail).min(8);
                        let tail: String = chars[chars.len() - show_tail..].iter().collect();
                        (format!("{}{}|", "•".repeat(dots), tail), title_col)
                    }
                } else if cfg.has_alerts_in_ua_token() {
                    ("•••••••••• (DPAPI)".to_string(), green_col)
                } else {
                    (
                        if en { "Click to enter token…".to_string() } else { "Клікніть, щоб ввести…".to_string() },
                        upd_col,
                    )
                };
                d2d.draw_text(
                    &tok_txt,
                    &tf_lbl,
                    rectf(
                        lay.token_lbl.left + 8.0,
                        lay.token_lbl.top,
                        (lay.token_lbl.right - lay.token_lbl.left) - 12.0,
                        lay.token_lbl.bottom - lay.token_lbl.top,
                    ),
                    tok_col,
                );

                draw_btn(lay.token_get, if en { "Get key" } else { "Отримати" }, false, self.hover_hit == PopupHit::TokenGet);
                let save_ready = self.token_editing && !self.token_draft.is_empty();
                if save_ready {
                    d2d.fill_rr(
                        lay.token_paste,
                        6.0,
                        if light { Rgba::hex(0x137333, 1.0) } else { Rgba::u8(33, 96, 66, 236) },
                    );
                    d2d.stroke_rr(lay.token_paste, 6.0, green_col, 1.0);
                    d2d.draw_text(
                        if en { "Save" } else { "Зберегти" },
                        &tf_btn,
                        lay.token_paste,
                        Rgba::hex(0xffffff, 1.0),
                    );
                } else {
                    draw_btn(lay.token_paste, if en { "Paste" } else { "Вставити" }, false, self.hover_hit == PopupHit::TokenPaste);
                }
                draw_btn(lay.token_clear, if en { "Clear" } else { "Очистити" }, false, self.hover_hit == PopupHit::TokenClear);

                let note_y = lay.token_lbl.bottom + 4.0;
                d2d.draw_text(
                    if en {
                        "Encrypted locally with Windows DPAPI · press Enter to save or Esc to cancel"
                    } else {
                        "Шифрується локально через Windows DPAPI · Enter — зберегти, Esc — скасувати"
                    },
                    &tf_note,
                    rectf(lay.token_lbl.left, note_y, lay.token_clear.right - lay.token_lbl.left, if lay.compact { 14.0 } else { 15.0 }),
                    upd_col,
                );

                // Card 3: Aerial targets & connection test
                draw_card(lay.card_src_threats, if en { "Aerial targets & connection test" } else { "Повітряні цілі та перевірка з'єднання" });
                d2d.fill_rr(
                    lay.threat_source_combo,
                    6.0,
                    if self.hover_hit == PopupHit::ThreatSourceCombo { surf.ctrl_hover } else { surf.ctrl_bg },
                );
                d2d.stroke_rr(lay.threat_source_combo, 6.0, surf.ctrl_border, 1.0);
                let t_src = crate::threat_feed::ThreatFeedSource::from_key(&cfg.threat_source);
                let t_lbl = if en {
                    format!("Targets: {}", t_src.short_label(true))
                } else {
                    format!("Цілі: {}", t_src.short_label(false))
                };
                d2d.draw_text(
                    &t_lbl,
                    &tf_cb,
                    rectf(
                        lay.threat_source_combo.left + 8.0,
                        lay.threat_source_combo.top,
                        (lay.threat_source_combo.right - lay.threat_source_combo.left) - 24.0,
                        lay.threat_source_combo.bottom - lay.threat_source_combo.top,
                    ),
                    title_col,
                );
                d2d.draw_chevron_down(
                    lay.threat_source_combo.right - 12.0,
                    (lay.threat_source_combo.top + lay.threat_source_combo.bottom) * 0.5,
                    10.0,
                    ico_col,
                    1.4,
                );

                draw_btn(
                    lay.test_conn,
                    if probe_busy {
                        if en { "Testing..." } else { "Тестуємо..." }
                    } else if en {
                        "Test connection"
                    } else {
                        "Тест з'єднання"
                    },
                    probe_busy,
                    self.hover_hit == PopupHit::TestConnection,
                );

                d2d.fill_rr(lay.probe_strip, 6.0, if light { Rgba::u8(0, 0, 0, 12) } else { Rgba::u8(255, 255, 255, 12) });
                d2d.stroke_rr(lay.probe_strip, 6.0, surf.ctrl_border, 0.8);
                if probe_results.is_empty() {
                    d2d.draw_text(
                        if en {
                            "Click 'Test connection' to check NEPTUN, Ubilling, Alerts.in.ua & Threats"
                        } else {
                            "Натисніть «Тест з'єднання» для перевірки NEPTUN, Ubilling, Alerts.in.ua та Цілей"
                        },
                        &tf_mono,
                        rectf(
                            lay.probe_strip.left + 10.0,
                            lay.probe_strip.top,
                            lay.probe_strip.right - lay.probe_strip.left - 20.0,
                            lay.probe_strip.bottom - lay.probe_strip.top,
                        ),
                        upd_col,
                    );
                } else {
                    let slot_w = (lay.probe_strip.right - lay.probe_strip.left - 16.0) / probe_results.len().max(1) as f32;
                    let max_chars = ((slot_w - 8.0) / if lay.compact { 5.3 } else { 5.9 }).floor().max(10.0) as usize;
                    for (i, p) in probe_results.iter().enumerate() {
                        let px = lay.probe_strip.left + 8.0 + i as f32 * slot_w;
                        let col = if p.ok {
                            green_col
                        } else if p.neutral {
                            if light { Rgba::hex(0x8a5a00, 1.0) } else { Rgba::hex(0xd4a72c, 1.0) }
                        } else if light {
                            Rgba::hex(0xc42b1c, 1.0)
                        } else {
                            Rgba::hex(0xff7b72, 1.0)
                        };
                        let mut s = format!("{}: {}", p.display_name, p.detail);
                        if s.chars().count() > max_chars {
                            s = format!("{}…", s.chars().take(max_chars.saturating_sub(1)).collect::<String>());
                        }
                        d2d.draw_text(
                            &s,
                            &tf_mono,
                            rectf(px, lay.probe_strip.top, slot_w - 6.0, lay.probe_strip.bottom - lay.probe_strip.top),
                            col,
                        );
                    }
                }
            }
            SettingsSection::Map => {
                draw_card(lay.card_map_layers, if en { "Map display & layers" } else { "Відображення та шари карти" });
                draw_rich_chk(
                    lay.chk_district_ov,
                    if en { "District-level alerts on map" } else { "Райони тривоги на карті" },
                    if en {
                        "Highlight individual alerted raions even on the full-country overview"
                    } else {
                        "Підсвічувати окремі райони тривоги навіть на загальному масштабі України"
                    },
                    cfg.district_detail_overview,
                    self.hover_hit == PopupHit::ChkDistrictOverview,
                );
                draw_row_sep(lay.chk_district_ov.left, lay.chk_district_ov.right, lay.chk_district_ov.bottom);
                draw_rich_chk(
                    lay.chk_info_feed,
                    if en { "Info event feed" } else { "Інформаційні повідомлення" },
                    if en {
                        "Show confirmed aerial target icons on the map and collect feed history"
                    } else {
                        "Показувати підтверджені іконки загроз на карті та зберігати історію у стрічці"
                    },
                    cfg.show_info_feed,
                    self.hover_hit == PopupHit::ChkInfoFeed,
                );
                draw_row_sep(lay.chk_info_feed.left, lay.chk_info_feed.right, lay.chk_info_feed.bottom);
                let sh_desc = if !self.shelters.is_empty() {
                    if en {
                        format!("Loaded {} shelter points (Ukraine · OSM / data.kyivcity.gov.ua)", self.shelters.len())
                    } else {
                        format!("Завантажено {} точок укриттів (Україна · OSM / data.kyivcity.gov.ua)", self.shelters.len())
                    }
                } else if en {
                    "No shelters.json found or file is empty".to_string()
                } else {
                    "Файл shelters.json порожній або не знайдено".to_string()
                };
                draw_rich_chk(
                    lay.chk_shelters,
                    if en { "Shelters layer (OSM / JSON)" } else { "Шар укриттів (OSM / JSON)" },
                    &sh_desc,
                    cfg.show_shelters,
                    self.hover_hit == PopupHit::ChkShelters,
                );
            }
            SettingsSection::Notifications => {
                draw_card(lay.card_notif_windows, if en { "Windows notifications" } else { "Сповіщення Windows" });
                draw_rich_chk(
                    lay.chk_notify_alert,
                    if en { "New official alert" } else { "Нова офіційна тривога" },
                    if en {
                        "Toast alert when an official air raid alarm starts in your region"
                    } else {
                        "Сповіщення на робочому столі при початку офіційної тривоги у вашому регіоні"
                    },
                    cfg.notify_official_alert,
                    self.hover_hit == PopupHit::ChkNotifyAlert,
                );
                draw_row_sep(lay.chk_notify_alert.left, lay.chk_notify_alert.right, lay.chk_notify_alert.bottom);
                draw_rich_chk(
                    lay.chk_notify_status,
                    if en { "Status change" } else { "Зміна статусу" },
                    if en {
                        "Notify when your region switches between clear, nearby, yellow, or all-clear"
                    } else {
                        "Повідомляти при відбої або переході між спокійно / поруч / жовтий рівень"
                    },
                    cfg.notify_status_change,
                    self.hover_hit == PopupHit::ChkNotifyStatus,
                );
                draw_row_sep(lay.chk_notify_status.left, lay.chk_notify_status.right, lay.chk_notify_status.bottom);
                draw_rich_chk(
                    lay.chk_notify_error,
                    if en { "Source errors" } else { "Помилки джерел" },
                    if en {
                        "Warn when the active provider fails, times out, or hits rate limits"
                    } else {
                        "Попереджати про збої API, тайм-аути або перевищення ліміту запитів"
                    },
                    cfg.notify_source_error,
                    self.hover_hit == PopupHit::ChkNotifyError,
                );

                draw_card(lay.card_notif_sound, if en { "Sound alert" } else { "Звуковий сигнал" });
                draw_rich_chk(
                    lay.chk_sound,
                    if en { "Siren sound (official only)" } else { "Звук сирени (лише офіційна)" },
                    if en {
                        "Play a siren strictly on official alarms — never on text feed messages"
                    } else {
                        "Вмикається тільки при офіційній тривозі; текстові канали не запускають сирену"
                    },
                    cfg.sound_enabled,
                    self.hover_hit == PopupHit::ChkSound,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_map_tooltip(
        &self,
        d2d: &D2dContext,
        lay: &PopupLayout,
        status: &RegionStatus,
        alerts: &HashMap<&'static str, bool>,
        provider_resp: Option<&ProviderResponse>,
        changed_at: &HashMap<&'static str, String>,
        show_shelters: bool,
        light: bool,
        en: bool,
        title_col: Rgba,
        sub_col: Rgba,
        _has_district_statuses: bool,
    ) {
        let mut tooltip_cat: Option<ThreatCategoryId> = None;
        let shelter_hit = if show_shelters && !self.shelters.is_empty() {
            let inner_map = rectf(
                lay.map_rect.left + 1.0,
                lay.map_rect.top + 1.0,
                (lay.map_rect.right - lay.map_rect.left) - 2.0,
                (lay.map_rect.bottom - lay.map_rect.top) - 2.0,
            );
            let proj = MapProjection::from_bounds(
                self.map_data.bounds,
                inner_map,
                2.0,
                true,
                self.zoom,
                self.pan_x,
                self.pan_y,
            );
            hit_test_shelter(&self.shelters, self.hover_pos.0, self.hover_pos.1, &proj, 9.0)
        } else {
            None
        };
        let lines: Vec<String> = if let Some(sh) = shelter_hit {
            let mut out = vec![if !sh.name.is_empty() {
                format!("{} · {}", if en { "Shelter" } else { "Укриття" }, sh.name)
            } else {
                if en { "Civil defense shelter" } else { "Укриття цивільного захисту" }.to_string()
            }];
            if !sh.address.is_empty() {
                out.push(sh.address.clone());
            }
            out.push(format!("{:.5}, {:.5}", sh.lat, sh.lon));
            out.push(if !sh.source.is_empty() {
                sh.source.clone()
            } else {
                "shelters.json".to_string()
            });
            out
        } else if let Some(ref hid) = self.map_interaction.hovered_id {
            if let Some(feat) = self.map_data.feature_by_id(hid) {
                let mut out = vec![feat.display_name(en).to_string()];
                let meta_line = match feat.level {
                    AdminLevel::Oblast => feat.level.singular_label(en).to_string(),
                    AdminLevel::District => {
                        let parent = feat.oblast_id.as_deref().and_then(|oid| self.map_data.feature_by_id(oid)).map(|p| p.display_name(en));
                        match parent {
                            Some(pn) => format!("{} · {}", feat.level.singular_label(en), pn),
                            None => feat.level.singular_label(en).to_string(),
                        }
                    }
                    AdminLevel::Hromada => {
                        let parent = feat.district_id.as_deref().and_then(|did| self.map_data.feature_by_id(did)).map(|p| p.display_name(en));
                        match parent {
                            Some(pn) => format!("{} · {}", feat.level.singular_label(en), pn),
                            None => feat.level.singular_label(en).to_string(),
                        }
                    }
                };
                out.push(meta_line);

                let wid_opt = feat.widget_id.as_deref().or_else(|| self.map_data.widget_id_for_territory(&feat.id));
                let direct_rec = provider_resp.and_then(|pr| pr.records.get(&feat.id));
                let cat_rec = direct_rec.or_else(|| wid_opt.and_then(|rid| provider_resp.and_then(|pr| pr.record_for_widget_id(rid))));
                if let Some(rec) = cat_rec {
                    if rec.state.is_active_threat() {
                        tooltip_cat = rec.threat_category;
                    }
                }
                if let Some(rec) = direct_rec.filter(|_| feat.level != AdminLevel::Oblast) {
                    let line_st = match rec.state {
                        TerritoryAlertState::Alert => {
                            let dur = rec.changed_at.as_deref().map(|s| format_duration_lang(s, None, en)).unwrap_or_default();
                            if dur.is_empty() { if en { "Alert active" } else { "Триває тривога" }.to_string() } else if en { format!("Alert active · {dur}") } else { format!("Триває тривога · {dur}") }
                        }
                        TerritoryAlertState::PartialAlert => if en { "Partial alert" } else { "Часткова тривога" }.to_string(),
                        TerritoryAlertState::Warning => if en { "Yellow alert level" } else { "Жовтий рівень загрози" }.to_string(),
                        TerritoryAlertState::Uncertain => if en { "Conflicting sources" } else { "Конфлікт джерел" }.to_string(),
                        TerritoryAlertState::Clear => if en { "No alert" } else { "Тривоги немає" }.to_string(),
                        TerritoryAlertState::NoData => if en { "No data" } else { "Немає даних" }.to_string(),
                    };
                    out.push(line_st);
                } else if let Some(rid) = wid_opt {
                    let line_st = if let Some(pr) = provider_resp {
                        match pr.state_for_widget_id(rid) {
                            TerritoryAlertState::Alert => {
                                let dur = changed_at.get(rid).map(|s| format_duration_lang(s, None, en)).unwrap_or_default();
                                if dur.is_empty() { if en { "Alert active" } else { "Триває тривога" }.to_string() } else if en { format!("Alert active · {dur}") } else { format!("Триває тривога · {dur}") }
                            }
                            TerritoryAlertState::PartialAlert => if en { "Partial alert" } else { "Часткова тривога" }.to_string(),
                            TerritoryAlertState::Warning => if en { "Yellow alert level" } else { "Жовтий рівень загрози" }.to_string(),
                            TerritoryAlertState::Uncertain => if en { "Conflicting sources" } else { "Конфлікт джерел" }.to_string(),
                            TerritoryAlertState::Clear if rid == status.region_id => {
                                let nb_a: Vec<&str> = neighbors_of(rid).iter().copied().filter(|n| pr.state_for_widget_id(n).is_active_threat()).map(|n| region_by_id(n).map(|i| i.display_short(en)).unwrap_or(n)).collect();
                                if nb_a.is_empty() { if en { "No alert" } else { "Тривоги немає" }.to_string() } else if en { format!("Alert nearby: {}", nb_a.join(", ")) } else { format!("Поруч тривога: {}", nb_a.join(", ")) }
                            }
                            TerritoryAlertState::Clear => if en { "No alert" } else { "Тривоги немає" }.to_string(),
                            TerritoryAlertState::NoData => if en { "No data" } else { "Немає даних" }.to_string(),
                        }
                    } else if !alerts.contains_key(rid) {
                        if en { "No data" } else { "Немає даних" }.to_string()
                    } else if *alerts.get(rid).unwrap_or(&false) {
                        if en { "Alert active" } else { "Триває тривога" }.to_string()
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
            let extra_cat_h = if tooltip_cat.is_some() { 18.0 } else { 0.0 };
            let tw = 224.0;
            let th = 14.0 + lines.len() as f32 * 16.0 + extra_cat_h;
            let mut tx = self.hover_pos.0 + 14.0;
            let mut ty = self.hover_pos.1 + 14.0;
            if tx + tw > lay.map_rect.right - 6.0 { tx = self.hover_pos.0 - tw - 10.0; }
            if ty + th > lay.map_rect.bottom - 6.0 { ty = self.hover_pos.1 - th - 10.0; }
            let tr = rectf(tx, ty, tw, th);
            d2d.fill_rr(tr, 6.0, if light { Rgba::u8(255, 255, 255, 240) } else { Rgba::u8(24, 24, 28, 238) });
            d2d.stroke_rr(tr, 6.0, if light { Rgba::u8(0, 0, 0, 42) } else { Rgba::u8(255, 255, 255, 42) }, 1.0);
            let tf_tt = d2d.make_text_format("Segoe UI", 11.0, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let hint_idx = lines.len().saturating_sub(1);
            let mut row_y = ty + 7.0;
            for (i, line) in lines.iter().enumerate() {
                if i == hint_idx {
                    if let Some(cat) = tooltip_cat {
                        let spec = ThreatCategoryRegistry::global().get(cat);
                        let fg = spec.colors.fg(light);
                        d2d.draw_threat_icon(spec.icon, tx + 16.0, row_y + 8.0, 12.0, fg, 1.3);
                        d2d.draw_text(spec.display_name(en), &tf_tt, rectf(tx + 28.0, row_y, tw - 37.0, 16.0), fg);
                        row_y += 18.0;
                    }
                }
                d2d.draw_text(line, &tf_tt, rectf(tx + 9.0, row_y, tw - 18.0, 16.0), if i == 0 { title_col } else { sub_col });
                row_y += 16.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(outer: D2D_RECT_F, inner: D2D_RECT_F) -> bool {
        inner.left >= outer.left - 0.5
            && inner.right <= outer.right + 0.5
            && inner.top >= outer.top - 0.5
            && inner.bottom <= outer.bottom + 0.5
    }

    fn overlaps(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
        a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
    }

    fn assert_settings_sections_valid(lay: &PopupLayout) {
        let win = rectf(0.0, 0.0, lay.w, lay.h);
        assert!(inside(win, lay.map_rect));
        assert!(inside(lay.map_rect, lay.settings_tab_bar));
        for i in 0..4 {
            assert!(inside(lay.settings_tab_bar, lay.settings_tabs[i].1));
            for j in (i + 1)..4 {
                assert!(!overlaps(lay.settings_tabs[i].1, lay.settings_tabs[j].1));
            }
        }

        // General cards
        for c in [lay.card_gen_region, lay.card_gen_appearance, lay.card_gen_system] {
            assert!(inside(lay.map_rect, c));
            assert!(c.top >= lay.settings_tab_bar.bottom);
        }
        assert!(!overlaps(lay.card_gen_region, lay.card_gen_appearance));
        assert!(!overlaps(lay.card_gen_appearance, lay.card_gen_system));
        assert!(inside(lay.card_gen_region, lay.region_combo));
        assert!(inside(lay.card_gen_region, lay.auto_geo));
        assert!(inside(lay.card_gen_region, lay.refresh));
        assert!(inside(lay.card_gen_region, lay.lang_uk));
        assert!(inside(lay.card_gen_region, lay.lang_en));
        assert!(inside(lay.card_gen_region, lay.chk_compact));
        assert!(!overlaps(lay.region_combo, lay.auto_geo));
        assert!(!overlaps(lay.lang_en, lay.chk_compact));
        assert!(inside(lay.card_gen_appearance, lay.theme_btns[0].2));
        assert!(inside(lay.card_gen_appearance, lay.theme_btns[3].2));
        assert!(inside(lay.card_gen_appearance, lay.chk_collapse));
        assert!(inside(lay.card_gen_appearance, lay.nudge_l));
        assert!(inside(lay.card_gen_appearance, lay.nudge_r));
        assert!(!overlaps(lay.theme_btns[3].2, lay.nudge_r));
        assert!(!overlaps(lay.chk_collapse, lay.nudge_l));
        assert!(inside(lay.card_gen_system, lay.chk_autostart));
        assert!(inside(lay.card_gen_system, lay.quit_btn));
        assert!(inside(lay.card_gen_system, lay.chk_auto_update));
        assert!(inside(lay.card_gen_system, lay.update_status_lbl));
        assert!(inside(lay.card_gen_system, lay.update_btn));
        assert!(!overlaps(lay.chk_autostart, lay.quit_btn));
        assert!(!overlaps(lay.chk_auto_update, lay.update_status_lbl));
        assert!(!overlaps(lay.update_status_lbl, lay.update_btn));
        assert!(!overlaps(lay.chk_autostart, lay.chk_auto_update));
        assert!(!overlaps(lay.quit_btn, lay.update_btn));

        // Sources cards
        for c in [lay.card_src_provider, lay.card_src_token, lay.card_src_threats] {
            assert!(inside(lay.map_rect, c));
            assert!(c.top >= lay.settings_tab_bar.bottom);
        }
        assert!(!overlaps(lay.card_src_provider, lay.card_src_token));
        assert!(!overlaps(lay.card_src_token, lay.card_src_threats));
        assert!(inside(lay.card_src_provider, lay.source_combo));
        assert!(inside(lay.card_src_provider, lay.mode_toggle));
        assert!(inside(lay.card_src_provider, lay.fallback_combo));
        assert!(inside(lay.card_src_provider, lay.poll_dec));
        assert!(inside(lay.card_src_provider, lay.poll_inc));
        assert!(!overlaps(lay.source_combo, lay.mode_toggle));
        assert!(!overlaps(lay.fallback_combo, lay.poll_dec));
        assert!(inside(lay.card_src_token, lay.token_lbl));
        assert!(inside(lay.card_src_token, lay.token_get));
        assert!(inside(lay.card_src_token, lay.token_paste));
        assert!(inside(lay.card_src_token, lay.token_clear));
        assert!(!overlaps(lay.token_lbl, lay.token_get));
        assert!(!overlaps(lay.token_get, lay.token_paste));
        assert!(!overlaps(lay.token_paste, lay.token_clear));
        assert!(inside(lay.card_src_threats, lay.threat_source_combo));
        assert!(inside(lay.card_src_threats, lay.test_conn));
        assert!(inside(lay.card_src_threats, lay.probe_strip));
        assert!(!overlaps(lay.threat_source_combo, lay.test_conn));

        // Map card
        assert!(inside(lay.map_rect, lay.card_map_layers));
        assert!(lay.card_map_layers.top >= lay.settings_tab_bar.bottom);
        assert!(inside(lay.card_map_layers, lay.chk_district_ov));
        assert!(inside(lay.card_map_layers, lay.chk_info_feed));
        assert!(inside(lay.card_map_layers, lay.chk_shelters));
        assert!(!overlaps(lay.chk_district_ov, lay.chk_info_feed));
        assert!(!overlaps(lay.chk_info_feed, lay.chk_shelters));

        // Notifications cards
        for c in [lay.card_notif_windows, lay.card_notif_sound] {
            assert!(inside(lay.map_rect, c));
            assert!(c.top >= lay.settings_tab_bar.bottom);
        }
        assert!(!overlaps(lay.card_notif_windows, lay.card_notif_sound));
        assert!(inside(lay.card_notif_windows, lay.chk_notify_alert));
        assert!(inside(lay.card_notif_windows, lay.chk_notify_status));
        assert!(inside(lay.card_notif_windows, lay.chk_notify_error));
        assert!(inside(lay.card_notif_sound, lay.chk_sound));
    }

    #[test]
    fn test_popup_layout_standard_bounds_and_no_overlap() {
        let lay = PopupLayout::compute(false, 1920, 1080, true);
        assert!(!lay.compact);
        let win = rectf(0.0, 0.0, lay.w, lay.h);
        assert!(inside(win, lay.close_btn));
        assert!(inside(win, lay.feed_btn));
        assert!(inside(win, lay.legend_btn));
        assert!(inside(win, lay.settings_btn));
        assert!(!overlaps(lay.feed_btn, lay.legend_btn));
        assert!(!overlaps(lay.legend_btn, lay.settings_btn));
        assert_settings_sections_valid(&lay);

        // Section-isolated hit testing
        assert_eq!(
            lay.hit_test(lay.settings_tabs[1].1.left + 8.0, lay.settings_tabs[1].1.top + 8.0, PopupTab::Settings, SettingsSection::General, false),
            PopupHit::SettingsSection(SettingsSection::Sources)
        );
        assert_eq!(
            lay.hit_test(lay.token_lbl.left + 8.0, lay.token_lbl.top + 8.0, PopupTab::Settings, SettingsSection::Sources, false),
            PopupHit::TokenInput
        );
        assert_ne!(
            lay.hit_test(lay.token_lbl.left + 8.0, lay.token_lbl.top + 8.0, PopupTab::Settings, SettingsSection::General, false),
            PopupHit::TokenInput
        );
        assert_eq!(
            lay.hit_test(lay.token_get.left + 8.0, lay.token_get.top + 8.0, PopupTab::Settings, SettingsSection::Sources, false),
            PopupHit::TokenGet
        );
        assert_eq!(
            lay.hit_test(lay.threat_source_combo.left + 8.0, lay.threat_source_combo.top + 8.0, PopupTab::Settings, SettingsSection::Sources, false),
            PopupHit::ThreatSourceCombo
        );
        assert_eq!(
            lay.hit_test(lay.chk_district_ov.left + 8.0, lay.chk_district_ov.top + 10.0, PopupTab::Settings, SettingsSection::Map, false),
            PopupHit::ChkDistrictOverview
        );
        assert_eq!(
            lay.hit_test(lay.chk_sound.left + 8.0, lay.chk_sound.top + 10.0, PopupTab::Settings, SettingsSection::Notifications, false),
            PopupHit::ChkSound
        );
        assert_eq!(
            lay.hit_test(lay.chk_auto_update.left + 8.0, lay.chk_auto_update.top + 10.0, PopupTab::Settings, SettingsSection::General, false),
            PopupHit::ChkAutoUpdate
        );
        assert_eq!(
            lay.hit_test(lay.update_btn.left + 8.0, lay.update_btn.top + 10.0, PopupTab::Settings, SettingsSection::General, false),
            PopupHit::UpdateAction
        );
        assert_ne!(
            lay.hit_test(lay.update_btn.left + 8.0, lay.update_btn.top + 10.0, PopupTab::Settings, SettingsSection::Sources, false),
            PopupHit::UpdateAction
        );
    }

    #[test]
    fn test_popup_layout_compact_mode_auto_and_forced() {
        let auto_cmp = PopupLayout::compute(false, 680, 520, false);
        assert!(auto_cmp.compact);
        let forced_cmp = PopupLayout::compute(true, 1920, 1080, false);
        assert!(forced_cmp.compact);
        let win = rectf(0.0, 0.0, forced_cmp.w, forced_cmp.h);
        assert!(inside(win, forced_cmp.feed_btn));
        assert!(inside(win, forced_cmp.legend_btn));
        assert!(inside(win, forced_cmp.settings_btn));
        assert!(!overlaps(forced_cmp.feed_btn, forced_cmp.legend_btn));
        assert!(!overlaps(forced_cmp.legend_btn, forced_cmp.settings_btn));
        assert_settings_sections_valid(&forced_cmp);
        assert!(forced_cmp.feed_visible_rows >= 3);
    }

    #[test]
    fn test_custom_dropdown_bounds_and_hit_testing() {
        let items: Vec<DropdownItem> = (0..18)
            .map(|i| DropdownItem {
                label: format!("Область #{i}"),
                checked: i == 5,
                action_id: 1000 + i,
            })
            .collect();
        let mut dd = PopupDropdown {
            kind: PopupDropdownKind::Region,
            anchor: rectf(28.0, 420.0, 180.0, 28.0),
            items,
            scroll: 0,
            hovered_idx: None,
        };
        let win = rectf(0.0, 0.0, POPUP_WIDTH as f32, POPUP_HEIGHT as f32);
        let (pr, visible, row_h) = dd.panel_rect(win.right, win.bottom);
        assert!(inside(win, pr));
        assert_eq!(visible, PopupDropdown::MAX_VISIBLE);
        assert_eq!(dd.hit_test_item(pr.left + 12.0, pr.top + PopupDropdown::PAD_Y + row_h * 0.5, win.right, win.bottom), Some(0));

        dd.scroll = 5;
        assert_eq!(dd.hit_test_item(pr.left + 12.0, pr.top + PopupDropdown::PAD_Y + row_h * 0.5, win.right, win.bottom), Some(5));
        assert!(!dd.contains_point(win.right - 2.0, 2.0, win.right, win.bottom));
    }

    #[test]
    fn test_popup_close_resets_tab_to_map() {
        let mut st = PopupState::new();

        // Closing from Settings / Sources resets to Map / General
        st.toggle_tab(PopupTab::Settings);
        st.set_settings_section(SettingsSection::Sources);
        st.feed_scroll = 3;
        st.release_heavy_buffers();
        assert_eq!(st.active_tab, PopupTab::Map);
        assert_eq!(st.settings_section, SettingsSection::General);
        assert_eq!(st.feed_scroll, 0);

        // Closing from Feed with scroll resets to Map with scroll 0
        st.toggle_tab(PopupTab::Feed);
        st.feed_scroll = 5;
        st.release_heavy_buffers();
        assert_eq!(st.active_tab, PopupTab::Map);
        assert_eq!(st.settings_section, SettingsSection::General);
        assert_eq!(st.feed_scroll, 0);

        // Closing from Legend resets to Map
        st.toggle_tab(PopupTab::Legend);
        st.release_heavy_buffers();
        assert_eq!(st.active_tab, PopupTab::Map);
        assert_eq!(st.settings_section, SettingsSection::General);
        assert_eq!(st.feed_scroll, 0);
    }
}
