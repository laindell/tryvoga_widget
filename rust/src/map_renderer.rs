use std::collections::{HashMap, HashSet};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{ID2D1SolidColorBrush, D2D1_ELLIPSE};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_DEMI_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};

use crate::d2d::{d2d_color, pt, rectf, D2dContext};
use crate::regions::{
    load_map_geometry, load_neighbor_data, neighbors_of, region_by_id, NeighborRegion, REGIONS,
};
use crate::theme_sync::Rgba;

const COS_LAT: f64 = 0.6560590289905073; // cos(49 deg)
pub const MIN_MAP_ZOOM: f64 = 0.65;
pub const MAX_MAP_ZOOM: f64 = 4.0;

const COUNTRY_LABELS: &[(&str, &str, f64, f64)] = &[
    ("Польща", "Poland", 20.6, 51.4),
    ("Білорусь", "Belarus", 28.0, 53.3),
    ("РФ", "RF", 41.2, 50.8),
    ("Молдова", "Moldova", 28.3, 47.0),
    ("Румунія", "Romania", 25.0, 46.1),
    ("Угорщина", "Hungary", 20.4, 47.3),
    ("Словаччина", "Slovakia", 20.8, 48.9),
];

#[derive(Clone, Copy)]
struct MapPalette {
    bg: Rgba,
    calm: Rgba,
    nb_calm: Rgba,
    calm_border: Rgba,
    sel_calm: Rgba,
    sel_calm_border: Rgba,
    alert: Rgba,
    alert_border: Rgba,
    alert_sel: Rgba,
    alert_sel_border: Rgba,
    nearby_border: Rgba,
    marker_calm: Rgba,
    label_calm: Rgba,
    label_sel: Rgba,
    label_alert: Rgba,
    label_shadow: Rgba,
    ext_d1: Rgba,
    ext_d2: Rgba,
    ext_d3: Rgba,
    ext_hover: Rgba,
    ext_border: Rgba,
    ext_country_border: Rgba,
    ext_label: Rgba,
    ua_outer: Rgba,
}

const DARK_PAL: MapPalette = MapPalette {
    bg: Rgba::hex(0x151517, 1.0),
    calm: Rgba::hex(0x2a2a2d, 1.0),
    nb_calm: Rgba::hex(0x303034, 1.0),
    calm_border: Rgba::hex(0x424247, 1.0),
    sel_calm: Rgba::hex(0x214135, 1.0),
    sel_calm_border: Rgba::hex(0x56c288, 1.0),
    alert: Rgba::hex(0xb83932, 1.0),
    alert_border: Rgba::hex(0x6e221e, 1.0),
    alert_sel: Rgba::hex(0xd9443b, 1.0),
    alert_sel_border: Rgba::hex(0xffd6d3, 1.0),
    nearby_border: Rgba::hex(0xf2c14e, 1.0),
    marker_calm: Rgba::hex(0x6b7280, 1.0),
    label_calm: Rgba::u8(220, 224, 230, 175),
    label_sel: Rgba::hex(0xffffff, 1.0),
    label_alert: Rgba::hex(0xfff1f0, 1.0),
    label_shadow: Rgba::u8(0, 0, 0, 190),
    ext_d1: Rgba::u8(18, 19, 23, 215),
    ext_d2: Rgba::u8(14, 15, 19, 190),
    ext_d3: Rgba::u8(11, 12, 16, 160),
    ext_hover: Rgba::u8(32, 35, 42, 235),
    ext_border: Rgba::u8(255, 255, 255, 12),
    ext_country_border: Rgba::u8(255, 255, 255, 42),
    ext_label: Rgba::u8(195, 200, 210, 68),
    ua_outer: Rgba::u8(255, 255, 255, 72),
};

const LIGHT_PAL: MapPalette = MapPalette {
    bg: Rgba::hex(0xeceff4, 1.0),
    calm: Rgba::hex(0xdce1e8, 1.0),
    nb_calm: Rgba::hex(0xcfd6df, 1.0),
    calm_border: Rgba::hex(0xb4bcc8, 1.0),
    sel_calm: Rgba::hex(0xccead9, 1.0),
    sel_calm_border: Rgba::hex(0x137333, 1.0),
    alert: Rgba::hex(0xd93829, 1.0),
    alert_border: Rgba::hex(0x9e2419, 1.0),
    alert_sel: Rgba::hex(0xc42b1c, 1.0),
    alert_sel_border: Rgba::hex(0xffffff, 1.0),
    nearby_border: Rgba::hex(0x8a5a00, 1.0),
    marker_calm: Rgba::hex(0x6b7280, 1.0),
    label_calm: Rgba::u8(38, 42, 49, 195),
    label_sel: Rgba::hex(0x111827, 1.0),
    label_alert: Rgba::hex(0xffffff, 1.0),
    label_shadow: Rgba::u8(255, 255, 255, 165),
    ext_d1: Rgba::u8(200, 206, 216, 215),
    ext_d2: Rgba::u8(210, 215, 224, 190),
    ext_d3: Rgba::u8(219, 224, 232, 165),
    ext_hover: Rgba::u8(186, 194, 206, 235),
    ext_border: Rgba::u8(0, 0, 0, 14),
    ext_country_border: Rgba::u8(15, 23, 42, 40),
    ext_label: Rgba::u8(48, 56, 70, 76),
    ua_outer: Rgba::u8(15, 23, 42, 68),
};

#[derive(Debug, Clone, Copy)]
pub struct MapProjection {
    pub min_lon: f64,
    pub max_lat: f64,
    pub scale: f64,
    pub offset_x: f64,
    pub offset_y: f64,
    pub zoom: f64,
}

impl MapProjection {
    pub fn new(rect: D2D_RECT_F, padding: f64, include_neighbors: bool, zoom: f64, pan_x: f64, pan_y: f64) -> Self {
        let geom = load_map_geometry();
        let (mut min_lon, mut min_lat, mut max_lon, mut max_lat) = geom.bounds;
        if include_neighbors {
            min_lon -= 3.1;
            max_lon += 3.6;
            min_lat -= 1.4;
            max_lat += 2.0;
        }
        let world_w = (max_lon - min_lon) * COS_LAT;
        let world_h = max_lat - min_lat;
        let rw = (rect.right - rect.left) as f64;
        let rh = (rect.bottom - rect.top) as f64;
        let avail_w = (rw - 2.0 * padding).max(1.0);
        let avail_h = (rh - 2.0 * padding).max(1.0);
        let base_scale = (avail_w / world_w).min(avail_h / world_h);
        let base_ox = rect.left as f64 + (rw - world_w * base_scale) / 2.0;
        let base_oy = rect.top as f64 + (rh - world_h * base_scale) / 2.0;

        let z = zoom.clamp(MIN_MAP_ZOOM, MAX_MAP_ZOOM);
        let cx = rect.left as f64 + rw / 2.0;
        let cy = rect.top as f64 + rh / 2.0;
        Self {
            min_lon,
            max_lat,
            scale: base_scale * z,
            offset_x: cx + (base_ox - cx) * z + pan_x,
            offset_y: cy + (base_oy - cy) * z + pan_y,
            zoom: z,
        }
    }

    #[inline]
    pub fn project(&self, lon: f64, lat: f64) -> (f32, f32) {
        let x = self.offset_x + (lon - self.min_lon) * COS_LAT * self.scale;
        let y = self.offset_y + (self.max_lat - lat) * self.scale;
        (x as f32, y as f32)
    }
}

fn city_marker_radius(is_mini: bool, rid: &str) -> f32 {
    if is_mini {
        if rid == "kyiv_city" { 2.0 } else { 1.25 }
    } else if rid == "kyiv_city" {
        6.2
    } else {
        4.5
    }
}

fn point_in_proj_ring(px: f32, py: f32, ring: &[(f32, f32)], proj: &MapProjection) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = proj.project(ring[i].0 as f64, ring[i].1 as f64);
        let (xj, yj) = proj.project(ring[j].0 as f64, ring[j].1 as f64);
        let denom = if (yj - yi).abs() < 1e-6 { 1e-6 } else { yj - yi };
        if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / denom + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub fn hit_test_region(
    px: f32,
    py: f32,
    rect: D2D_RECT_F,
    padding: f64,
    include_neighbors: bool,
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
) -> Option<&'static str> {
    let proj = MapProjection::new(rect, padding, include_neighbors, zoom, pan_x, pan_y);
    for cid in ["kyiv_city", "sevastopol"] {
        if let Some(info) = region_by_id(cid) {
            let (cx, cy) = proj.project(info.lon, info.lat);
            if ((px - cx).powi(2) + (py - cy).powi(2)).sqrt() <= city_marker_radius(false, cid) + 4.5 {
                return Some(info.id);
            }
        }
    }
    for (rid, rings) in &load_map_geometry().polygons {
        if rings.iter().any(|r| point_in_proj_ring(px, py, r, &proj)) {
            return Some(rid);
        }
    }
    None
}

pub fn hit_test_neighbor(
    px: f32,
    py: f32,
    rect: D2D_RECT_F,
    padding: f64,
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
) -> Option<&'static NeighborRegion> {
    let proj = MapProjection::new(rect, padding, true, zoom, pan_x, pan_y);
    // Search depth-1 first so overlapping edges match closest neighbor
    for nb in load_neighbor_data().regions.iter().rev() {
        if nb.rings.iter().any(|r| point_in_proj_ring(px, py, r, &proj)) {
            return Some(nb);
        }
    }
    None
}

fn lighten(c: Rgba, factor: f32) -> Rgba {
    Rgba {
        r: (c.r * factor).min(1.0),
        g: (c.g * factor).min(1.0),
        b: (c.b * factor).min(1.0),
        a: c.a,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_ukraine_map(
    d2d: &D2dContext,
    rect: D2D_RECT_F,
    alerts: &HashMap<&'static str, bool>,
    selected_region_id: &str,
    hovered_region_id: Option<&str>,
    hovered_neighbor_id: Option<&str>,
    is_mini: bool,
    light_mode: bool,
    padding: f64,
    show_labels: bool,
    include_neighbors: bool,
    zoom: f64,
    pan_x: f64,
    pan_y: f64,
    en: bool,
) {
    let pal = if light_mode { LIGHT_PAL } else { DARK_PAL };
    let show_ext = include_neighbors && !is_mini;
    let proj = MapProjection::new(
        rect,
        if is_mini { 2.0 } else { padding },
        show_ext,
        if is_mini { 1.0 } else { zoom },
        if is_mini { 0.0 } else { pan_x },
        if is_mini { 0.0 } else { pan_y },
    );

    let layer_pushed = if !is_mini {
        unsafe {
            d2d.dc_rt.PushAxisAlignedClip(&rect, windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        true
    } else {
        false
    };

    let fill_brush: ID2D1SolidColorBrush = d2d.brush(pal.calm);
    let border_brush: ID2D1SolidColorBrush = d2d.brush(pal.calm_border);
    let set_col = |b: &ID2D1SolidColorBrush, c: Rgba| unsafe {
        let cf: D2D1_COLOR_F = d2d_color(c);
        b.SetColor(&cf);
    };

    // 1. Foreign neighbor regions (depth 3 -> 1)
    if show_ext {
        let nd = load_neighbor_data();
        set_col(&border_brush, pal.ext_border);
        for nb in &nd.regions {
            let fill = if hovered_neighbor_id == Some(nb.id.as_str()) {
                pal.ext_hover
            } else if nb.depth == 1 {
                pal.ext_d1
            } else if nb.depth == 2 {
                pal.ext_d2
            } else {
                pal.ext_d3
            };
            set_col(&fill_brush, fill);
            for ring in &nb.rings {
                let pts: Vec<(f32, f32)> = ring.iter().map(|p| proj.project(p.0 as f64, p.1 as f64)).collect();
                if let Some(g) = d2d.build_polygon(&pts, true) {
                    unsafe {
                        d2d.dc_rt.FillGeometry(&g, &fill_brush, None);
                        d2d.dc_rt.DrawGeometry(&g, &border_brush, 0.65, Some(&d2d.round_stroke));
                    }
                }
            }
        }
        // Subtle international country borders
        set_col(&border_brush, pal.ext_country_border);
        for ring in &nd.foreign_borders {
            let pts: Vec<(f32, f32)> = ring.iter().map(|p| proj.project(p.0 as f64, p.1 as f64)).collect();
            if let Some(g) = d2d.build_polygon(&pts, true) {
                unsafe {
                    d2d.dc_rt.DrawGeometry(&g, &border_brush, 0.95, Some(&d2d.round_stroke));
                }
            }
        }
        // Subtle country labels
        let c_px = (10.0 * (0.8 + 0.2 * proj.zoom)).round().clamp(8.0, 12.0) as f32;
        let c_tf = d2d.make_text_format(
            "Segoe UI",
            c_px,
            DWRITE_FONT_WEIGHT_DEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        for &(cname_uk, cname_en, clon, clat) in COUNTRY_LABELS {
            let (px, py) = proj.project(clon, clat);
            if px >= rect.left && px <= rect.right && py >= rect.top && py <= rect.bottom {
                d2d.draw_text(if en { cname_en } else { cname_uk }, &c_tf, rectf(px - 44.0, py - 8.0, 88.0, 16.0), pal.ext_label);
            }
        }
    }

    // 2. Ukraine oblasts on top
    let nbs: HashSet<&'static str> = neighbors_of(selected_region_id).iter().copied().collect();
    let sel_alert = *alerts.get(selected_region_id).unwrap_or(&false);

    let mini_calm_fill = if light_mode { Rgba::u8(0, 0, 0, 44) } else { Rgba::u8(255, 255, 255, 44) };
    let mini_calm_stroke = if light_mode { Rgba::u8(0, 0, 0, 56) } else { Rgba::u8(255, 255, 255, 46) };
    let mini_alert_fill = if light_mode { Rgba::hex(0xd93829, 1.0) } else { Rgba::hex(0xb83932, 1.0) };
    let mini_sel_calm_fill = if light_mode { Rgba::hex(0x137333, 1.0) } else { Rgba::hex(0x56c288, 1.0) };

    let mut deferred: Vec<(&'static str, Vec<(f32, f32)>)> = Vec::new();
    for (rid, rings) in &load_map_geometry().polygons {
        let is_alert = *alerts.get(rid).unwrap_or(&false);
        let is_selected = *rid == selected_region_id;
        let is_neighbor = nbs.contains(rid);
        let is_hovered = hovered_region_id == Some(*rid);

        let (mut fill, mut border, mut width): (Rgba, Rgba, f32) = if is_mini {
            if is_selected && is_alert {
                (
                    if light_mode { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xff5252, 1.0) },
                    if light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xffffff, 1.0) },
                    0.8,
                )
            } else if is_neighbor && is_alert && !sel_alert {
                (
                    mini_alert_fill,
                    if light_mode { Rgba::hex(0x9a6700, 1.0) } else { Rgba::hex(0xf2c14e, 1.0) },
                    0.7,
                )
            } else if is_alert {
                (mini_alert_fill, if light_mode { Rgba::u8(0, 0, 0, 62) } else { Rgba::u8(0, 0, 0, 92) }, 0.35)
            } else if is_selected {
                (mini_sel_calm_fill, if light_mode { Rgba::hex(0x0d5023, 1.0) } else { Rgba::hex(0xffffff, 1.0) }, 0.65)
            } else {
                (mini_calm_fill, mini_calm_stroke, 0.3)
            }
        } else if is_selected && is_alert {
            (pal.alert_sel, pal.alert_sel_border, 1.9)
        } else if is_neighbor && is_alert && !sel_alert {
            (pal.alert, pal.nearby_border, 1.5)
        } else if is_alert {
            (pal.alert, pal.alert_border, 0.85)
        } else if is_selected {
            (pal.sel_calm, pal.sel_calm_border, 1.9)
        } else if is_neighbor {
            (pal.nb_calm, pal.calm_border, 0.85)
        } else {
            (pal.calm, pal.calm_border, 0.85)
        };

        if !is_mini && is_hovered {
            fill = if light_mode { lighten(fill, 0.90) } else { lighten(fill, 1.22) };
            border = if light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xf3f3f3, 1.0) };
            width = width.max(1.6);
        }

        set_col(&fill_brush, fill);
        set_col(&border_brush, border);
        for ring in rings {
            let pts: Vec<(f32, f32)> = ring.iter().map(|p| proj.project(p.0 as f64, p.1 as f64)).collect();
            if let Some(g) = d2d.build_polygon(&pts, true) {
                unsafe {
                    d2d.dc_rt.FillGeometry(&g, &fill_brush, None);
                    d2d.dc_rt.DrawGeometry(&g, &border_brush, width, Some(&d2d.round_stroke));
                }
            }
            if !is_mini && (is_selected || is_hovered || (is_neighbor && is_alert && !sel_alert)) {
                deferred.push((rid, pts));
            }
        }
    }

    if !is_mini {
        if show_ext {
            set_col(&border_brush, pal.ua_outer);
            for ring in &load_neighbor_data().ukraine_borders {
                let pts: Vec<(f32, f32)> = ring.iter().map(|p| proj.project(p.0 as f64, p.1 as f64)).collect();
                if let Some(g) = d2d.build_polygon(&pts, true) {
                    unsafe {
                        d2d.dc_rt.DrawGeometry(&g, &border_brush, 1.1, Some(&d2d.round_stroke));
                    }
                }
            }
        }
        for (rid, pts) in deferred {
            let is_alert = *alerts.get(rid).unwrap_or(&false);
            let is_selected = rid == selected_region_id;
            let is_neighbor = nbs.contains(rid);
            let is_hovered = hovered_region_id == Some(rid);
            let (col, w) = if is_selected && is_alert {
                (pal.alert_sel_border, 2.0)
            } else if is_selected {
                let own_nb_alert = nbs.iter().any(|n| *alerts.get(n).unwrap_or(&false));
                (if own_nb_alert { pal.nearby_border } else { pal.sel_calm_border }, 2.0)
            } else if is_hovered {
                (if light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::u8(243, 243, 243, 230) }, 1.7)
            } else if is_neighbor && is_alert && !sel_alert {
                (pal.nearby_border, 1.6)
            } else {
                continue;
            };
            set_col(&border_brush, col);
            if let Some(g) = d2d.build_polygon(&pts, true) {
                unsafe {
                    d2d.dc_rt.DrawGeometry(&g, &border_brush, w, Some(&d2d.round_stroke));
                }
            }
        }
    }

    // 3. Oblast labels
    if show_labels && !is_mini {
        let base_px = if show_ext { 9.0 } else { 10.0 };
        let px = (base_px * (0.78 + 0.22 * proj.zoom)).round().clamp(7.0, 13.0) as f32;
        let l_tf = d2d.make_text_format(
            "Segoe UI",
            px,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        for info in REGIONS {
            if info.is_city_marker {
                continue;
            }
            let lon_adj = if info.id == "rivne" { info.lon + 0.18 } else { info.lon };
            let (lx, ly) = proj.project(lon_adj, info.lat);
            let is_alert = *alerts.get(info.id).unwrap_or(&false);
            let is_selected = info.id == selected_region_id;
            let (fg, sh) = if is_alert {
                (pal.label_alert, Rgba::u8(0, 0, 0, 175))
            } else if is_selected {
                (pal.label_sel, pal.label_shadow)
            } else {
                (pal.label_calm, pal.label_shadow)
            };
            d2d.draw_text(info.display_short(en), &l_tf, rectf(lx - 35.0, ly - 6.0, 72.0, 14.0), sh);
            d2d.draw_text(info.display_short(en), &l_tf, rectf(lx - 36.0, ly - 7.0, 72.0, 14.0), fg);
        }
    }

    // 4. City markers (Sevastopol, Kyiv)
    for cid in ["sevastopol", "kyiv_city"] {
        let Some(info) = region_by_id(cid) else { continue };
        let (cx, cy) = proj.project(info.lon, info.lat);
        let rad = city_marker_radius(is_mini, cid);
        let is_alert = *alerts.get(cid).unwrap_or(&false);
        let is_selected = cid == selected_region_id;
        let is_neighbor = nbs.contains(cid);
        let is_hovered = hovered_region_id == Some(cid);

        let mut fill = if is_alert {
            if is_mini && light_mode { Rgba::hex(0xc42b1c, 1.0) } else { pal.alert_sel }
        } else if is_selected {
            let own_nb_alert = nbs.iter().any(|n| *alerts.get(n).unwrap_or(&false));
            if is_mini && light_mode {
                if own_nb_alert { Rgba::hex(0x8a5a00, 1.0) } else { Rgba::hex(0x137333, 1.0) }
            } else if own_nb_alert {
                pal.nearby_border
            } else {
                pal.sel_calm_border
            }
        } else if is_mini && light_mode {
            Rgba::u8(0, 0, 0, 82)
        } else {
            pal.marker_calm
        };
        if !is_mini && is_hovered {
            fill = if light_mode { lighten(fill, 0.9) } else { lighten(fill, 1.2) };
        }
        let (stroke, sw) = if is_selected {
            (if light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xf3f3f3, 1.0) }, if is_mini { 0.9 } else { 2.0 })
        } else if is_neighbor && is_alert && !sel_alert {
            (pal.nearby_border, if is_mini { 0.8 } else { 1.7 })
        } else {
            (if is_mini && light_mode { Rgba::hex(0xf3f3f3, 1.0) } else { pal.bg }, if is_mini { 0.6 } else { 1.6 })
        };

        set_col(&fill_brush, fill);
        set_col(&border_brush, stroke);
        unsafe {
            let el = D2D1_ELLIPSE {
                point: pt(cx, cy),
                radiusX: rad,
                radiusY: rad,
            };
            d2d.dc_rt.FillEllipse(&el, &fill_brush);
            d2d.dc_rt.DrawEllipse(&el, &border_brush, sw, Some(&d2d.round_stroke));
        }

        if !is_mini && cid == "kyiv_city" {
            let base_c = if show_ext { 10.0 } else { 11.0 };
            let cpx = (base_c * (0.8 + 0.2 * proj.zoom)).round().clamp(8.0, 14.0) as f32;
            let k_tf = d2d.make_text_format(
                "Segoe UI",
                cpx,
                DWRITE_FONT_WEIGHT_DEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            );
            let on_red = is_alert || *alerts.get("kyiv_oblast").unwrap_or(&false);
            let fg = if on_red {
                Rgba::hex(0xffffff, 1.0)
            } else if is_selected {
                pal.label_sel
            } else {
                pal.label_calm
            };
            let sh = if on_red { Rgba::u8(0, 0, 0, 185) } else { pal.label_shadow };
            let kyiv_lbl = if en { "Kyiv" } else { "Київ" };
            d2d.draw_text(kyiv_lbl, &k_tf, rectf(cx + 10.0, cy - 7.0, 44.0, 16.0), sh);
            d2d.draw_text(kyiv_lbl, &k_tf, rectf(cx + 9.0, cy - 8.0, 44.0, 16.0), fg);
        }
    }

    if layer_pushed {
        unsafe {
            d2d.dc_rt.PopAxisAlignedClip();
        }
    }
}
