use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ELLIPSE,
};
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
const KM_PER_DEG_LAT: f64 = 111.132;
const KM_PER_DEG_LON_AT_49: f64 = 111.320 * COS_LAT;

pub const MIN_MAP_ZOOM: f64 = 0.65;
pub const MAX_MAP_ZOOM: f64 = 16.0;
pub const DEFAULT_SIMPLIFY_TOLERANCES: (f64, f64, f64) = (0.0010, 0.0010, 0.0006);

const COUNTRY_LABELS: &[(&str, &str, f64, f64)] = &[
    ("Польща", "Poland", 20.6, 51.4),
    ("Білорусь", "Belarus", 28.0, 53.3),
    ("РФ", "RF", 41.2, 50.8),
    ("Молдова", "Moldova", 28.3, 47.0),
    ("Румунія", "Romania", 25.0, 46.1),
    ("Угорщина", "Hungary", 20.4, 47.3),
    ("Словаччина", "Slovakia", 20.8, 48.9),
];

const WIDGET_TO_KATOTTG: &[(&str, &str)] = &[
    ("cherkasy", "UA71000000000010357"),
    ("chernihiv", "UA74000000000025378"),
    ("chernivtsi", "UA73000000000044923"),
    ("crimea", "UA01000000000013043"),
    ("dnipro", "UA12000000000090473"),
    ("donetsk", "UA14000000000091971"),
    ("ivano_frankivsk", "UA26000000000069363"),
    ("kharkiv", "UA63000000000041885"),
    ("kherson", "UA65000000000030969"),
    ("khmelnytskyi", "UA68000000000099709"),
    ("kirovohrad", "UA35000000000016081"),
    ("kyiv_city", "UA80000000000093317"),
    ("kyiv_oblast", "UA32000000000030281"),
    ("luhansk", "UA44000000000018893"),
    ("lviv", "UA46000000000026241"),
    ("mykolaiv", "UA48000000000039575"),
    ("odesa", "UA51000000000030770"),
    ("poltava", "UA53000000000028050"),
    ("rivne", "UA56000000000066151"),
    ("sevastopol", "UA85000000000065278"),
    ("sumy", "UA59000000000057109"),
    ("ternopil", "UA61000000000060328"),
    ("vinnytsia", "UA05000000000010236"),
    ("volyn", "UA07000000000024379"),
    ("zakarpattia", "UA21000000000011690"),
    ("zaporizhzhia", "UA23000000000064947"),
    ("zhytomyr", "UA18000000000041385"),
];

pub fn katottg_for_widget_id(wid: &str) -> Option<&'static str> {
    WIDGET_TO_KATOTTG
        .iter()
        .find(|&&(w, _)| w == wid)
        .map(|&(_, k)| k)
}

// ============================================================================
// Multi-level administrative types
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdminLevel {
    Oblast,
    District,
    Hromada,
}

impl AdminLevel {
    pub fn index(self) -> usize {
        match self {
            AdminLevel::Oblast => 0,
            AdminLevel::District => 1,
            AdminLevel::Hromada => 2,
        }
    }

    pub fn display_label(self, en: bool) -> &'static str {
        match (self, en) {
            (AdminLevel::Oblast, false) => "Області",
            (AdminLevel::Oblast, true) => "Oblasts",
            (AdminLevel::District, false) => "Райони",
            (AdminLevel::District, true) => "Districts",
            (AdminLevel::Hromada, false) => "Громади",
            (AdminLevel::Hromada, true) => "Hromadas",
        }
    }

    pub fn singular_label(self, en: bool) -> &'static str {
        match (self, en) {
            (AdminLevel::Oblast, false) => "Область",
            (AdminLevel::Oblast, true) => "Oblast",
            (AdminLevel::District, false) => "Район",
            (AdminLevel::District, true) => "District",
            (AdminLevel::Hromada, false) => "Громада",
            (AdminLevel::Hromada, true) => "Hromada",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LodThresholds {
    pub district_min_zoom: f64,
    pub hromada_min_zoom: f64,
}

impl Default for LodThresholds {
    fn default() -> Self {
        Self {
            district_min_zoom: 1.85,
            hromada_min_zoom: 4.20,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LodMode {
    Auto,
    Fixed(AdminLevel),
}

impl Default for LodMode {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerritoryStatus {
    Clear,
    Nearby,
    Warning,
    PartialAlert,
    Alert,
    Uncertain,
    NoData,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoBBox {
    pub min_lon: f64,
    pub min_lat: f64,
    pub max_lon: f64,
    pub max_lat: f64,
}

impl GeoBBox {
    pub const fn new(min_lon: f64, min_lat: f64, max_lon: f64, max_lat: f64) -> Self {
        Self {
            min_lon,
            min_lat,
            max_lon,
            max_lat,
        }
    }

    pub fn from_points(pts: &[(f32, f32)]) -> Option<Self> {
        let first = pts.first()?;
        let mut min_lon = first.0 as f64;
        let mut max_lon = first.0 as f64;
        let mut min_lat = first.1 as f64;
        let mut max_lat = first.1 as f64;
        for &(lon, lat) in &pts[1..] {
            let x = lon as f64;
            let y = lat as f64;
            if x < min_lon {
                min_lon = x;
            }
            if x > max_lon {
                max_lon = x;
            }
            if y < min_lat {
                min_lat = y;
            }
            if y > max_lat {
                max_lat = y;
            }
        }
        Some(Self {
            min_lon,
            min_lat,
            max_lon,
            max_lat,
        })
    }

    #[inline]
    pub fn contains(&self, lon: f64, lat: f64) -> bool {
        lon >= self.min_lon && lon <= self.max_lon && lat >= self.min_lat && lat <= self.max_lat
    }

    #[inline]
    pub fn intersects(&self, other: &Self) -> bool {
        self.min_lon <= other.max_lon
            && self.max_lon >= other.min_lon
            && self.min_lat <= other.max_lat
            && self.max_lat >= other.min_lat
    }

    #[inline]
    pub fn union(&self, other: &Self) -> Self {
        Self {
            min_lon: self.min_lon.min(other.min_lon),
            min_lat: self.min_lat.min(other.min_lat),
            max_lon: self.max_lon.max(other.max_lon),
            max_lat: self.max_lat.max(other.max_lat),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GeoPolygon {
    pub exterior: Vec<(f32, f32)>,
    pub holes: Vec<Vec<(f32, f32)>>,
    pub bbox: GeoBBox,
}

impl GeoPolygon {
    pub fn contains_point(&self, lon: f64, lat: f64) -> bool {
        if !self.bbox.contains(lon, lat) {
            return false;
        }
        if !point_in_lonlat_ring(lon, lat, &self.exterior) {
            return false;
        }
        !self.holes.iter().any(|h| point_in_lonlat_ring(lon, lat, h))
    }
}

#[derive(Debug, Clone)]
pub struct TerritoryFeature {
    pub id: String,
    pub level: AdminLevel,
    pub name_uk: String,
    pub full_name_uk: String,
    pub name_en: String,
    pub short_name_uk: String,
    pub short_name_en: String,
    pub parent_id: Option<String>,
    pub oblast_id: Option<String>,
    pub district_id: Option<String>,
    pub widget_id: Option<String>,
    pub category: Option<String>,
    pub centroid: (f64, f64),
    pub bbox: GeoBBox,
    pub area_km2: f64,
    pub polygons: Vec<GeoPolygon>,
}

impl TerritoryFeature {
    pub fn display_name(&self, en: bool) -> &str {
        if en && !self.name_en.is_empty() {
            &self.name_en
        } else if !self.full_name_uk.is_empty() {
            &self.full_name_uk
        } else if !self.name_uk.is_empty() {
            &self.name_uk
        } else {
            &self.id
        }
    }

    pub fn display_short(&self, en: bool) -> &str {
        if en && !self.short_name_en.is_empty() {
            &self.short_name_en
        } else if !self.short_name_uk.is_empty() {
            &self.short_name_uk
        } else {
            self.display_name(en)
        }
    }

    pub fn is_special_city(&self) -> bool {
        self.category.as_deref() == Some("K")
            || matches!(self.widget_id.as_deref(), Some("kyiv_city" | "sevastopol"))
    }
}

fn derive_short_name(raw: &str, en: bool) -> String {
    let mut s = raw.trim().to_string();
    if en {
        for suffix in [
            " Territorial Hromada",
            " Urban Hromada",
            " Settlement Hromada",
            " Rural Hromada",
            " Hromada",
            " Oblast",
            " Raion",
            " District",
            " City",
        ] {
            if let Some(trimmed) = s.strip_suffix(suffix) {
                s = trimmed.trim().to_string();
                break;
            }
        }
    } else {
        if let Some(rest) = s.strip_prefix("м. ") {
            return rest.trim().to_string();
        }
        if let Some(rest) = s.strip_prefix("місто ") {
            return rest.trim().to_string();
        }
        if s == "Автономна Республіка Крим" {
            return "АР Крим".to_string();
        }
        for suffix in [
            " територіальна громада",
            " міська громада",
            " селищна громада",
            " сільська громада",
            " громада",
            " область",
            " район",
            " обл.",
            " р-н",
        ] {
            if let Some(trimmed) = s.strip_suffix(suffix) {
                s = trimmed.trim().to_string();
                break;
            }
        }
    }
    s
}

// ============================================================================
// Palettes (Dark & Light)
// ============================================================================

#[derive(Clone, Copy)]
pub struct MapPalette {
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
    sel_calm: Rgba::hex(0x143226, 1.0),
    sel_calm_border: Rgba::hex(0x38a86f, 1.0),
    alert: Rgba::hex(0xb83932, 1.0),
    alert_border: Rgba::hex(0x6e221e, 1.0),
    alert_sel: Rgba::hex(0xd9443b, 1.0),
    alert_sel_border: Rgba::hex(0xffd6d3, 1.0),
    nearby_border: Rgba::hex(0xf29346, 1.0),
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
    sel_calm: Rgba::hex(0xb2dfc5, 1.0),
    sel_calm_border: Rgba::hex(0x137333, 1.0),
    alert: Rgba::hex(0xd93829, 1.0),
    alert_border: Rgba::hex(0x9e2419, 1.0),
    alert_sel: Rgba::hex(0xc42b1c, 1.0),
    alert_sel_border: Rgba::hex(0xffffff, 1.0),
    nearby_border: Rgba::hex(0xc25e1a, 1.0),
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

#[derive(Clone, Copy)]
pub struct MultiLevelPalette {
    pub bg: Rgba,
    pub clear_fill: Rgba,
    pub clear_border: Rgba,
    pub clear_sel_fill: Rgba,
    pub clear_sel_border: Rgba,
    pub nearby_fill: Rgba,
    pub nearby_border: Rgba,
    pub warning_fill: Rgba,
    pub warning_border: Rgba,
    pub partial_alert_fill: Rgba,
    pub partial_alert_border: Rgba,
    pub alert_fill: Rgba,
    pub alert_border: Rgba,
    pub alert_sel_fill: Rgba,
    pub alert_sel_border: Rgba,
    pub uncertain_fill: Rgba,
    pub uncertain_border: Rgba,
    pub no_data_fill: Rgba,
    pub no_data_border: Rgba,
    pub sel_district_fill: Rgba,
    pub sel_district_border: Rgba,
    pub hover_border: Rgba,
    pub oblast_overlay_border: Rgba,
    pub district_overlay_border: Rgba,
    pub label_calm: Rgba,
    pub label_sel: Rgba,
    pub label_alert: Rgba,
    pub label_shadow: Rgba,
    pub label_alert_shadow: Rgba,
    pub marker_calm: Rgba,
    pub ext: MapPalette,
}

pub const DARK_MULTILEVEL_PAL: MultiLevelPalette = MultiLevelPalette {
    bg: Rgba::hex(0x151517, 1.0),
    clear_fill: Rgba::hex(0x2a2a2d, 1.0),
    clear_border: Rgba::hex(0x424247, 1.0),
    clear_sel_fill: Rgba::hex(0x143226, 1.0),
    clear_sel_border: Rgba::hex(0x38a86f, 1.0),
    nearby_fill: Rgba::hex(0x215d46, 1.0),
    nearby_border: Rgba::hex(0xf29346, 1.0),
    warning_fill: Rgba::hex(0x6e5a1e, 1.0),
    warning_border: Rgba::hex(0xf2c14e, 1.0),
    partial_alert_fill: Rgba::hex(0x96472c, 1.0),
    partial_alert_border: Rgba::hex(0xd97745, 1.0),
    alert_fill: Rgba::hex(0xb83932, 1.0),
    alert_border: Rgba::hex(0x6e221e, 1.0),
    alert_sel_fill: Rgba::hex(0xd9443b, 1.0),
    alert_sel_border: Rgba::hex(0xffd6d3, 1.0),
    uncertain_fill: Rgba::hex(0x6e2c49, 1.0),
    uncertain_border: Rgba::hex(0xf472b6, 1.0),
    no_data_fill: Rgba::hex(0x1f2024, 1.0),
    no_data_border: Rgba::hex(0x34363d, 1.0),
    sel_district_fill: Rgba::u8(10, 38, 28, 108),
    sel_district_border: Rgba::hex(0x2dd4bf, 1.0),
    hover_border: Rgba::u8(243, 243, 243, 235),
    oblast_overlay_border: Rgba::u8(255, 255, 255, 118),
    district_overlay_border: Rgba::u8(255, 255, 255, 68),
    label_calm: Rgba::u8(220, 224, 230, 185),
    label_sel: Rgba::hex(0xffffff, 1.0),
    label_alert: Rgba::hex(0xfff1f0, 1.0),
    label_shadow: Rgba::u8(0, 0, 0, 195),
    label_alert_shadow: Rgba::u8(0, 0, 0, 185),
    marker_calm: Rgba::hex(0x6b7280, 1.0),
    ext: DARK_PAL,
};

pub const LIGHT_MULTILEVEL_PAL: MultiLevelPalette = MultiLevelPalette {
    bg: Rgba::hex(0xeceff4, 1.0),
    clear_fill: Rgba::hex(0xdce1e8, 1.0),
    clear_border: Rgba::hex(0xb4bcc8, 1.0),
    clear_sel_fill: Rgba::hex(0xb2dfc5, 1.0),
    clear_sel_border: Rgba::hex(0x137333, 1.0),
    nearby_fill: Rgba::hex(0xc2edd4, 1.0),
    nearby_border: Rgba::hex(0xc25e1a, 1.0),
    warning_fill: Rgba::hex(0xf5e2a8, 1.0),
    warning_border: Rgba::hex(0xb7791f, 1.0),
    partial_alert_fill: Rgba::hex(0xe07b42, 1.0),
    partial_alert_border: Rgba::hex(0xa64b1c, 1.0),
    alert_fill: Rgba::hex(0xd93829, 1.0),
    alert_border: Rgba::hex(0x9e2419, 1.0),
    alert_sel_fill: Rgba::hex(0xc42b1c, 1.0),
    alert_sel_border: Rgba::hex(0xffffff, 1.0),
    uncertain_fill: Rgba::hex(0xfce7f3, 1.0),
    uncertain_border: Rgba::hex(0xbe185d, 1.0),
    no_data_fill: Rgba::hex(0xcfd5de, 1.0),
    no_data_border: Rgba::hex(0xadb6c4, 1.0),
    sel_district_fill: Rgba::u8(19, 115, 51, 46),
    sel_district_border: Rgba::hex(0x0f766e, 1.0),
    hover_border: Rgba::hex(0x171717, 1.0),
    oblast_overlay_border: Rgba::u8(15, 23, 42, 118),
    district_overlay_border: Rgba::u8(15, 23, 42, 62),
    label_calm: Rgba::u8(38, 42, 49, 200),
    label_sel: Rgba::hex(0x111827, 1.0),
    label_alert: Rgba::hex(0xffffff, 1.0),
    label_shadow: Rgba::u8(255, 255, 255, 175),
    label_alert_shadow: Rgba::u8(0, 0, 0, 170),
    marker_calm: Rgba::hex(0x6b7280, 1.0),
    ext: LIGHT_PAL,
};

pub fn status_fill_color(pal: &MultiLevelPalette, status: TerritoryStatus, is_selected: bool) -> Rgba {
    match (status, is_selected) {
        (TerritoryStatus::Alert, true) => pal.alert_sel_fill,
        (TerritoryStatus::Alert, false) => pal.alert_fill,
        (TerritoryStatus::PartialAlert, _) => pal.partial_alert_fill,
        (TerritoryStatus::Uncertain, _) => pal.uncertain_fill,
        (TerritoryStatus::Warning, _) => pal.warning_fill,
        (TerritoryStatus::Nearby, _) => pal.nearby_fill,
        (TerritoryStatus::Clear, true) => pal.clear_sel_fill,
        (TerritoryStatus::Clear, false) => pal.clear_fill,
        (TerritoryStatus::NoData, _) => pal.no_data_fill,
    }
}

pub fn status_border_color(pal: &MultiLevelPalette, status: TerritoryStatus, is_selected: bool) -> Rgba {
    match (status, is_selected) {
        (TerritoryStatus::Alert, true) => pal.alert_sel_border,
        (TerritoryStatus::Alert, false) => pal.alert_border,
        (TerritoryStatus::PartialAlert, _) => pal.partial_alert_border,
        (TerritoryStatus::Uncertain, _) => pal.uncertain_border,
        (TerritoryStatus::Warning, _) => pal.warning_border,
        (TerritoryStatus::Nearby, _) => pal.nearby_border,
        (TerritoryStatus::Clear, true) => pal.clear_sel_border,
        (TerritoryStatus::Clear, false) => pal.clear_border,
        (TerritoryStatus::NoData, _) => pal.no_data_border,
    }
}

pub fn resolve_territory_status(
    feature: &TerritoryFeature,
    statuses: &HashMap<String, TerritoryStatus>,
) -> TerritoryStatus {
    if let Some(&s) = statuses.get(&feature.id) {
        if s == TerritoryStatus::Clear && feature.level != AdminLevel::Oblast {
            if let Some(ref oid) = feature.oblast_id {
                if statuses.get(oid) == Some(&TerritoryStatus::Nearby) {
                    return TerritoryStatus::Nearby;
                }
            }
        }
        return s;
    }
    if let Some(ref did) = feature.district_id {
        if let Some(&s) = statuses.get(did) {
            if s == TerritoryStatus::Clear && feature.level != AdminLevel::Oblast {
                if let Some(ref oid) = feature.oblast_id {
                    if statuses.get(oid) == Some(&TerritoryStatus::Nearby) {
                        return TerritoryStatus::Nearby;
                    }
                }
            }
            return s;
        }
    }
    if let Some(ref oid) = feature.oblast_id {
        if let Some(&s) = statuses.get(oid) {
            return s;
        }
    }
    TerritoryStatus::NoData
}

// ============================================================================
// Projection
// ============================================================================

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
    pub fn from_bounds(
        bounds: GeoBBox,
        rect: D2D_RECT_F,
        padding: f64,
        expand_for_neighbors: bool,
        zoom: f64,
        pan_x: f64,
        pan_y: f64,
    ) -> Self {
        let mut min_lon = bounds.min_lon;
        let mut min_lat = bounds.min_lat;
        let mut max_lon = bounds.max_lon;
        let mut max_lat = bounds.max_lat;
        if expand_for_neighbors {
            min_lon -= 3.1;
            max_lon += 3.6;
            min_lat -= 1.4;
            max_lat += 2.0;
        }
        let world_w = ((max_lon - min_lon) * COS_LAT).max(1e-6);
        let world_h = (max_lat - min_lat).max(1e-6);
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

    pub fn new(
        rect: D2D_RECT_F,
        padding: f64,
        include_neighbors: bool,
        zoom: f64,
        pan_x: f64,
        pan_y: f64,
    ) -> Self {
        let geom = load_map_geometry();
        let bounds = GeoBBox::new(geom.bounds.0, geom.bounds.1, geom.bounds.2, geom.bounds.3);
        Self::from_bounds(bounds, rect, padding, include_neighbors, zoom, pan_x, pan_y)
    }

    #[inline]
    pub fn project(&self, lon: f64, lat: f64) -> (f32, f32) {
        let x = self.offset_x + (lon - self.min_lon) * COS_LAT * self.scale;
        let y = self.offset_y + (self.max_lat - lat) * self.scale;
        (x as f32, y as f32)
    }

    #[inline]
    pub fn unproject(&self, x: f32, y: f32) -> (f64, f64) {
        let lon = self.min_lon + (x as f64 - self.offset_x) / (COS_LAT * self.scale);
        let lat = self.max_lat - (y as f64 - self.offset_y) / self.scale;
        (lon, lat)
    }

    pub fn visible_bounds(&self, rect: D2D_RECT_F) -> GeoBBox {
        let (min_lon, min_lat) = self.unproject(rect.left, rect.bottom);
        let (max_lon, max_lat) = self.unproject(rect.right, rect.top);
        GeoBBox::new(min_lon, min_lat, max_lon, max_lat)
    }
}

// ============================================================================
// Geometry helpers (ray casting, simplification, centroid, area)
// ============================================================================

fn point_in_lonlat_ring(lon: f64, lat: f64, ring: &[(f32, f32)]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (ring[i].0 as f64, ring[i].1 as f64);
        let (xj, yj) = (ring[j].0 as f64, ring[j].1 as f64);
        let denom = if (yj - yi).abs() < 1e-12 { 1e-12 } else { yj - yi };
        if ((yi > lat) != (yj > lat)) && (lon < (xj - xi) * (lat - yi) / denom + xi) {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn ring_signed_area_and_centroid(ring: &[(f32, f32)]) -> (f64, f64, f64) {
    let n = ring.len();
    if n < 3 {
        return (0.0, 0.0, 0.0);
    }
    let mut twice_area = 0.0f64;
    let mut cx = 0.0f64;
    let mut cy = 0.0f64;
    for i in 0..n {
        let j = (i + 1) % n;
        let x0 = ring[i].0 as f64;
        let y0 = ring[i].1 as f64;
        let x1 = ring[j].0 as f64;
        let y1 = ring[j].1 as f64;
        let cross = x0 * y1 - x1 * y0;
        twice_area += cross;
        cx += (x0 + x1) * cross;
        cy += (y0 + y1) * cross;
    }
    let area = twice_area * 0.5;
    if area.abs() < 1e-12 {
        let sx: f64 = ring.iter().map(|p| p.0 as f64).sum();
        let sy: f64 = ring.iter().map(|p| p.1 as f64).sum();
        return (0.0, sx / n as f64, sy / n as f64);
    }
    (area, cx / (3.0 * twice_area), cy / (3.0 * twice_area))
}

fn perp_dist_sq(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f64 {
    let px = p.0 as f64;
    let py = p.1 as f64;
    let ax = a.0 as f64;
    let ay = a.1 as f64;
    let bx = b.0 as f64;
    let by = b.1 as f64;
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    if len_sq < 1e-18 {
        return (px - ax).powi(2) + (py - ay).powi(2);
    }
    let t = (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0);
    let proj_x = ax + t * dx;
    let proj_y = ay + t * dy;
    (px - proj_x).powi(2) + (py - proj_y).powi(2)
}

#[inline]
fn quantize_pt(lon: f64, lat: f64) -> (i64, i64) {
    ((lon * 1_000_000.0).round() as i64, (lat * 1_000_000.0).round() as i64)
}

fn normalize_ring_winding(ring: &[(f32, f32)], want_ccw: bool) -> Vec<(f32, f32)> {
    let (area, _, _) = ring_signed_area_and_centroid(ring);
    let is_ccw = area > 0.0;
    let mut out = ring.to_vec();
    if out.len() >= 3 && is_ccw != want_ccw {
        out.reverse();
    }
    out
}

fn dissolve_raw_rings_to_polygons(
    raw_polys: &[(Vec<(f32, f32)>, Vec<Vec<(f32, f32)>>)],
    simplify_tol: f64,
) -> Vec<GeoPolygon> {
    let mut edge_counts: HashMap<((i64, i64), (i64, i64)), u32> = HashMap::new();
    let add_ring = |counts: &mut HashMap<((i64, i64), (i64, i64)), u32>, ring: &[(f32, f32)]| {
        let n = ring.len();
        if n < 3 {
            return;
        }
        for i in 0..n {
            let p0 = ring[i];
            let p1 = ring[(i + 1) % n];
            let a = quantize_pt(p0.0 as f64, p0.1 as f64);
            let b = quantize_pt(p1.0 as f64, p1.1 as f64);
            if a == b {
                continue;
            }
            if let Some(rev) = counts.get_mut(&(b, a)) {
                if *rev > 1 {
                    *rev -= 1;
                } else {
                    counts.remove(&(b, a));
                }
            } else {
                *counts.entry((a, b)).or_insert(0) += 1;
            }
        }
    };

    for (ext, holes) in raw_polys {
        let norm_ext = normalize_ring_winding(ext, true);
        add_ring(&mut edge_counts, &norm_ext);
        for h in holes {
            let norm_h = normalize_ring_winding(h, false);
            add_ring(&mut edge_counts, &norm_h);
        }
    }

    let mut adj: HashMap<(i64, i64), Vec<(i64, i64)>> = HashMap::new();
    for ((a, b), count) in edge_counts {
        let entry = adj.entry(a).or_default();
        for _ in 0..count {
            entry.push(b);
        }
    }

    let mut keys: Vec<(i64, i64)> = adj.keys().copied().collect();
    keys.sort_unstable();
    let mut exteriors: Vec<(Vec<(f32, f32)>, GeoBBox, f64)> = Vec::new();
    let mut holes: Vec<Vec<(f32, f32)>> = Vec::new();

    for start in keys {
        while adj.get(&start).map(|v| !v.is_empty()).unwrap_or(false) {
            let mut path: Vec<(i64, i64)> = vec![start];
            let mut pos: HashMap<(i64, i64), usize> = HashMap::new();
            pos.insert(start, 0);
            while let Some(&cur) = path.last() {
                let Some(nxt) = adj.get_mut(&cur).and_then(|v| v.pop()) else {
                    break;
                };
                if let Some(&idx) = pos.get(&nxt) {
                    let ring_pts: Vec<(f32, f32)> = path[idx..]
                        .iter()
                        .map(|&(qx, qy)| {
                            ((qx as f64 / 1_000_000.0) as f32, (qy as f64 / 1_000_000.0) as f32)
                        })
                        .collect();
                    if ring_pts.len() >= 3 {
                        let (area, _, _) = ring_signed_area_and_centroid(&ring_pts);
                        let simp = simplify_ring(&ring_pts, simplify_tol);
                        if simp.len() >= 3 {
                            if area > 0.0 {
                                if let Some(bbox) = GeoBBox::from_points(&simp) {
                                    exteriors.push((simp, bbox, area.abs()));
                                }
                            } else if area < 0.0 {
                                holes.push(simp);
                            }
                        }
                    }
                    for removed in path.drain(idx + 1..) {
                        pos.remove(&removed);
                    }
                } else {
                    pos.insert(nxt, path.len());
                    path.push(nxt);
                }
            }
        }
    }

    let mut out: Vec<GeoPolygon> = exteriors
        .iter()
        .map(|(ext, bbox, _)| GeoPolygon {
            exterior: ext.clone(),
            holes: Vec::new(),
            bbox: *bbox,
        })
        .collect();

    for hole in holes {
        let Some(&(hx, hy)) = hole.first() else {
            continue;
        };
        let (hx, hy) = (hx as f64, hy as f64);
        let mut best_idx: Option<usize> = None;
        let mut best_area = f64::INFINITY;
        for (i, (ext, bbox, area)) in exteriors.iter().enumerate() {
            if *area < best_area && bbox.contains(hx, hy) && point_in_lonlat_ring(hx, hy, ext) {
                best_area = *area;
                best_idx = Some(i);
            }
        }
        if let Some(i) = best_idx {
            out[i].holes.push(hole);
        }
    }

    out
}

/// Iterative Ramer-Douglas-Peucker simplification for open rings.
pub fn simplify_ring(ring: &[(f32, f32)], tol: f64) -> Vec<(f32, f32)> {
    if tol <= 0.0 || ring.len() <= 16 {
        return ring.to_vec();
    }
    let tol_sq = tol * tol;
    let n = ring.len();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;

    // Split ring at the farthest vertex from ring[0] so both halves simplify cleanly
    let mut far_idx = n / 2;
    let mut far_d = -1.0f64;
    let p0 = ring[0];
    for (i, &p) in ring.iter().enumerate().skip(1) {
        let d = (p.0 as f64 - p0.0 as f64).powi(2) + (p.1 as f64 - p0.1 as f64).powi(2);
        if d > far_d {
            far_d = d;
            far_idx = i;
        }
    }
    keep[far_idx] = true;

    let mut stack: Vec<(usize, usize)> = Vec::with_capacity(64);
    if far_idx > 1 {
        stack.push((0, far_idx));
    }
    if n - 1 > far_idx + 1 {
        stack.push((far_idx, n - 1));
    }

    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let a = ring[start];
        let b = ring[end];
        let mut max_d = -1.0f64;
        let mut max_i = start;
        for (i, &p) in ring.iter().enumerate().take(end).skip(start + 1) {
            let d = perp_dist_sq(p, a, b);
            if d > max_d {
                max_d = d;
                max_i = i;
            }
        }
        if max_d > tol_sq {
            keep[max_i] = true;
            stack.push((start, max_i));
            stack.push((max_i, end));
        }
    }

    let out: Vec<(f32, f32)> = ring
        .iter()
        .enumerate()
        .filter_map(|(i, &p)| if keep[i] { Some(p) } else { None })
        .collect();
    if out.len() >= 3 {
        out
    } else {
        ring.to_vec()
    }
}

fn project_ring_thinned(ring: &[(f32, f32)], proj: &MapProjection, min_step_px: f32) -> Vec<(f32, f32)> {
    let n = ring.len();
    if n < 3 {
        return Vec::new();
    }
    let min_sq = min_step_px * min_step_px;
    let mut out = Vec::with_capacity(n.min(256));
    let first = proj.project(ring[0].0 as f64, ring[0].1 as f64);
    out.push(first);
    let mut last = first;
    for p in &ring[1..] {
        let sp = proj.project(p.0 as f64, p.1 as f64);
        let dx = sp.0 - last.0;
        let dy = sp.1 - last.1;
        if dx * dx + dy * dy >= min_sq {
            out.push(sp);
            last = sp;
        }
    }
    if out.len() >= 3 {
        out
    } else {
        ring.iter().map(|p| proj.project(p.0 as f64, p.1 as f64)).collect()
    }
}

// ============================================================================
// Multi-level GeoJSON dataset (100% API-independent)
// ============================================================================

pub struct MultiLevelMapData {
    pub oblasts: Vec<TerritoryFeature>,
    pub districts: Vec<TerritoryFeature>,
    pub hromadas: Vec<TerritoryFeature>,
    pub bounds: GeoBBox,
    pub uses_embedded_oblasts: bool,
    by_id: HashMap<String, (AdminLevel, usize)>,
    widget_to_oblast: HashMap<String, String>,
    loaded_levels: [bool; 3],
}

impl Default for MultiLevelMapData {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiLevelMapData {
    pub fn new() -> Self {
        Self {
            oblasts: Vec::new(),
            districts: Vec::new(),
            hromadas: Vec::new(),
            bounds: GeoBBox::new(22.137, 44.386, 40.228, 52.379),
            uses_embedded_oblasts: false,
            by_id: HashMap::new(),
            widget_to_oblast: HashMap::new(),
            loaded_levels: [false; 3],
        }
    }

    pub fn is_level_loaded(&self, level: AdminLevel) -> bool {
        self.loaded_levels[level.index()]
    }

    pub fn contains_ukraine_point(&self, lon: f64, lat: f64) -> bool {
        self.oblasts.iter().any(|f| {
            f.bbox.contains(lon, lat) && f.polygons.iter().any(|p| p.contains_point(lon, lat))
        })
    }

    pub fn total_vertices(&self, level: AdminLevel) -> usize {
        self.features_for_level(level)
            .iter()
            .flat_map(|f| &f.polygons)
            .map(|p| p.exterior.len() + p.holes.iter().map(|h| h.len()).sum::<usize>())
            .sum()
    }

    fn rebuild_indexes(&mut self) {
        self.by_id.clear();
        self.widget_to_oblast.clear();
        let mut combined: Option<GeoBBox> = None;

        for (i, f) in self.oblasts.iter().enumerate() {
            self.by_id.insert(f.id.clone(), (AdminLevel::Oblast, i));
            if let Some(ref wid) = f.widget_id {
                self.widget_to_oblast.insert(wid.clone(), f.id.clone());
            }
            if !f.is_special_city() {
                combined = Some(match combined {
                    Some(b) => b.union(&f.bbox),
                    None => f.bbox,
                });
            }
        }
        if combined.is_none() {
            for f in &self.oblasts {
                combined = Some(match combined {
                    Some(b) => b.union(&f.bbox),
                    None => f.bbox,
                });
            }
        }
        for (i, f) in self.districts.iter().enumerate() {
            self.by_id.insert(f.id.clone(), (AdminLevel::District, i));
            if combined.is_none() || self.oblasts.is_empty() {
                combined = Some(match combined {
                    Some(b) => b.union(&f.bbox),
                    None => f.bbox,
                });
            }
        }
        for (i, f) in self.hromadas.iter().enumerate() {
            self.by_id.insert(f.id.clone(), (AdminLevel::Hromada, i));
            if combined.is_none() || (self.oblasts.is_empty() && self.districts.is_empty()) {
                combined = Some(match combined {
                    Some(b) => b.union(&f.bbox),
                    None => f.bbox,
                });
            }
        }
        if let Some(b) = combined {
            self.bounds = b;
        }
    }

    pub fn parse_geojson_level(
        raw_json: &str,
        level: AdminLevel,
        simplify_tol: Option<f64>,
    ) -> Result<Vec<TerritoryFeature>, String> {
        let root: Value =
            serde_json::from_str(raw_json).map_err(|e| format!("Invalid GeoJSON: {e}"))?;
        let features = root
            .get("features")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "GeoJSON missing 'features' array".to_string())?;
        let tol = simplify_tol.unwrap_or(0.0);
        let mut out = Vec::with_capacity(features.len());

        for (idx, feat) in features.iter().enumerate() {
            let props = feat.get("properties").and_then(|v| v.as_object());
            let geom = match feat.get("geometry").and_then(|v| v.as_object()) {
                Some(g) => g,
                None => continue,
            };
            let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let coords = match geom.get("coordinates") {
                Some(c) => c,
                None => continue,
            };

            let polygons = parse_geojson_polygons(gtype, coords, tol);
            if polygons.is_empty() {
                continue;
            }

            let mut bbox = polygons[0].bbox;
            let mut total_abs_area = 0.0f64;
            let mut best_area = -1.0f64;
            let mut fallback_centroid = (
                (bbox.min_lon + bbox.max_lon) * 0.5,
                (bbox.min_lat + bbox.max_lat) * 0.5,
            );
            for poly in &polygons {
                bbox = bbox.union(&poly.bbox);
                let (ea, ecx, ecy) = ring_signed_area_and_centroid(&poly.exterior);
                let mut net = ea.abs();
                for h in &poly.holes {
                    let (ha, _, _) = ring_signed_area_and_centroid(h);
                    net = (net - ha.abs()).max(0.0);
                }
                total_abs_area += net;
                if net > best_area {
                    best_area = net;
                    fallback_centroid = (ecx, ecy);
                }
            }

            let prop_str = |keys: &[&str]| -> Option<String> {
                let p = props?;
                for &k in keys {
                    if let Some(s) = p.get(k).and_then(|v| v.as_str()) {
                        let t = s.trim();
                        if !t.is_empty() {
                            return Some(t.to_string());
                        }
                    }
                }
                None
            };

            let id = prop_str(&["id", "katottg", "code"])
                .or_else(|| feat.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .unwrap_or_else(|| format!("{}_{}", level.singular_label(true).to_lowercase(), idx));

            let name_uk = prop_str(&["name_uk", "name", "full_name_uk", "title"]).unwrap_or_else(|| id.clone());
            let full_name_uk = prop_str(&["full_name_uk", "name_uk", "name"]).unwrap_or_else(|| name_uk.clone());
            let name_en = prop_str(&["name_en", "english_name"]).unwrap_or_else(|| name_uk.clone());
            let short_name_uk = prop_str(&["short_name_uk", "short_name"])
                .unwrap_or_else(|| derive_short_name(&full_name_uk, false));
            let short_name_en = prop_str(&["short_name_en", "short_en"])
                .unwrap_or_else(|| derive_short_name(&name_en, true));

            let parent_id = prop_str(&["parent_id"]);
            let oblast_id = prop_str(&["oblast_id"]).or_else(|| {
                if level == AdminLevel::Oblast {
                    Some(id.clone())
                } else if level == AdminLevel::District {
                    parent_id.clone()
                } else {
                    None
                }
            });
            let district_id = prop_str(&["district_id"]).or_else(|| {
                if level == AdminLevel::District {
                    Some(id.clone())
                } else if level == AdminLevel::Hromada {
                    parent_id.clone()
                } else {
                    None
                }
            });
            let widget_id = prop_str(&["widget_id"]);
            let category = prop_str(&["category"]);

            let centroid = props
                .and_then(|p| p.get("centroid"))
                .and_then(|v| v.as_array())
                .and_then(|a| {
                    if a.len() >= 2 {
                        Some((a[0].as_f64()?, a[1].as_f64()?))
                    } else {
                        None
                    }
                })
                .unwrap_or(fallback_centroid);

            let area_km2 = props
                .and_then(|p| p.get("area_km2"))
                .and_then(|v| v.as_f64())
                .unwrap_or_else(|| total_abs_area * KM_PER_DEG_LAT * KM_PER_DEG_LON_AT_49);

            out.push(TerritoryFeature {
                id,
                level,
                name_uk,
                full_name_uk,
                name_en,
                short_name_uk,
                short_name_en,
                parent_id,
                oblast_id,
                district_id,
                widget_id,
                category,
                centroid,
                bbox,
                area_km2,
                polygons,
            });
        }

        Ok(out)
    }

    pub fn load_level_from_str(
        &mut self,
        level: AdminLevel,
        raw_json: &str,
        simplify_tol: Option<f64>,
    ) -> Result<usize, String> {
        let parsed = Self::parse_geojson_level(raw_json, level, simplify_tol)?;
        let count = parsed.len();
        match level {
            AdminLevel::Oblast => {
                self.oblasts = parsed;
                self.uses_embedded_oblasts = false;
            }
            AdminLevel::District => self.districts = parsed,
            AdminLevel::Hromada => self.hromadas = parsed,
        }
        self.loaded_levels[level.index()] = true;
        self.rebuild_indexes();
        Ok(count)
    }

    pub fn load_level_from_file(
        &mut self,
        level: AdminLevel,
        path: &Path,
        simplify_tol: Option<f64>,
    ) -> Result<usize, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        self.load_level_from_str(level, &raw, simplify_tol)
    }

    pub fn from_geojson_strs(
        oblasts: Option<&str>,
        districts: Option<&str>,
        hromadas: Option<&str>,
        simplify_tol: Option<(f64, f64, f64)>,
    ) -> Result<Self, String> {
        let mut data = Self::new();
        let (t1, t2, t3) = simplify_tol.map(|(a, b, c)| (Some(a), Some(b), Some(c))).unwrap_or((None, None, None));
        if let Some(raw) = oblasts {
            data.load_level_from_str(AdminLevel::Oblast, raw, t1)?;
        }
        if let Some(raw) = districts {
            data.load_level_from_str(AdminLevel::District, raw, t2)?;
        }
        if let Some(raw) = hromadas {
            data.load_level_from_str(AdminLevel::Hromada, raw, t3)?;
        }
        Ok(data)
    }

    pub fn from_geojson_files(
        oblasts: Option<&Path>,
        districts: Option<&Path>,
        hromadas: Option<&Path>,
        simplify_tol: Option<(f64, f64, f64)>,
    ) -> Result<Self, String> {
        let mut data = Self::new();
        let (t1, t2, t3) = simplify_tol.map(|(a, b, c)| (Some(a), Some(b), Some(c))).unwrap_or((None, None, None));
        if let Some(p) = oblasts {
            data.load_level_from_file(AdminLevel::Oblast, p, t1)?;
        }
        if let Some(p) = districts {
            data.load_level_from_file(AdminLevel::District, p, t2)?;
        }
        if let Some(p) = hromadas {
            data.load_level_from_file(AdminLevel::Hromada, p, t3)?;
        }
        Ok(data)
    }

    pub fn load_unified_oblasts_and_districts(
        &mut self,
        oblasts_path: &Path,
        districts_path: &Path,
        simplify_tol: (f64, f64),
    ) -> Result<(usize, usize), String> {
        self.load_level_from_file(AdminLevel::Oblast, oblasts_path, Some(simplify_tol.0))?;
        let raw_districts = fs::read_to_string(districts_path)
            .map_err(|e| format!("Failed to read {}: {e}", districts_path.display()))?;
        let root: Value =
            serde_json::from_str(&raw_districts).map_err(|e| format!("Invalid GeoJSON: {e}"))?;
        let features = root
            .get("features")
            .and_then(|v| v.as_array())
            .ok_or_else(|| "GeoJSON missing 'features' array".to_string())?;

        let mut parsed_districts = Vec::with_capacity(features.len());
        let mut raw_by_oblast: HashMap<String, Vec<(Vec<(f32, f32)>, Vec<Vec<(f32, f32)>>)>> =
            HashMap::new();

        for (idx, feat) in features.iter().enumerate() {
            let props = feat.get("properties").and_then(|v| v.as_object());
            let geom = match feat.get("geometry").and_then(|v| v.as_object()) {
                Some(g) => g,
                None => continue,
            };
            let gtype = geom.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let coords = match geom.get("coordinates") {
                Some(c) => c,
                None => continue,
            };

            let polygons = parse_geojson_polygons(gtype, coords, simplify_tol.1);
            if polygons.is_empty() {
                continue;
            }

            let mut bbox = polygons[0].bbox;
            let mut total_abs_area = 0.0f64;
            let mut best_area = -1.0f64;
            let mut fallback_centroid = (
                (bbox.min_lon + bbox.max_lon) * 0.5,
                (bbox.min_lat + bbox.max_lat) * 0.5,
            );
            for poly in &polygons {
                bbox = bbox.union(&poly.bbox);
                let (ea, ecx, ecy) = ring_signed_area_and_centroid(&poly.exterior);
                let mut net = ea.abs();
                for h in &poly.holes {
                    let (ha, _, _) = ring_signed_area_and_centroid(h);
                    net = (net - ha.abs()).max(0.0);
                }
                total_abs_area += net;
                if net > best_area {
                    best_area = net;
                    fallback_centroid = (ecx, ecy);
                }
            }

            let prop_str = |keys: &[&str]| -> Option<String> {
                let p = props?;
                for &k in keys {
                    if let Some(s) = p.get(k).and_then(|v| v.as_str()) {
                        let t = s.trim();
                        if !t.is_empty() {
                            return Some(t.to_string());
                        }
                    }
                }
                None
            };

            let id = prop_str(&["id", "katottg", "code"])
                .or_else(|| feat.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
                .unwrap_or_else(|| format!("district_{idx}"));
            let name_uk = prop_str(&["name_uk", "name", "full_name_uk", "title"]).unwrap_or_else(|| id.clone());
            let full_name_uk = prop_str(&["full_name_uk", "name_uk", "name"]).unwrap_or_else(|| name_uk.clone());
            let name_en = prop_str(&["name_en", "english_name"]).unwrap_or_else(|| name_uk.clone());
            let short_name_uk = prop_str(&["short_name_uk", "short_name"])
                .unwrap_or_else(|| derive_short_name(&full_name_uk, false));
            let short_name_en = prop_str(&["short_name_en", "short_en"])
                .unwrap_or_else(|| derive_short_name(&name_en, true));
            let parent_id = prop_str(&["parent_id"]);
            let oblast_id = prop_str(&["oblast_id"]).or_else(|| parent_id.clone());
            let district_id = prop_str(&["district_id"]).or_else(|| Some(id.clone()));
            let widget_id = prop_str(&["widget_id"]);
            let category = prop_str(&["category"]);
            let centroid = props
                .and_then(|p| p.get("centroid"))
                .and_then(|v| v.as_array())
                .and_then(|a| {
                    if a.len() >= 2 {
                        Some((a[0].as_f64()?, a[1].as_f64()?))
                    } else {
                        None
                    }
                })
                .unwrap_or(fallback_centroid);
            let area_km2 = props
                .and_then(|p| p.get("area_km2"))
                .and_then(|v| v.as_f64())
                .unwrap_or_else(|| total_abs_area * KM_PER_DEG_LAT * KM_PER_DEG_LON_AT_49);

            if let Some(ref oid) = oblast_id {
                let raw_polys = parse_geojson_polygons(gtype, coords, 0.0);
                let skip_holes = oid == "UA01000000000013043";
                let bucket = raw_by_oblast.entry(oid.clone()).or_default();
                for rp in raw_polys {
                    bucket.push((rp.exterior, if skip_holes { Vec::new() } else { rp.holes }));
                }
            }

            parsed_districts.push(TerritoryFeature {
                id,
                level: AdminLevel::District,
                name_uk,
                full_name_uk,
                name_en,
                short_name_uk,
                short_name_en,
                parent_id,
                oblast_id,
                district_id,
                widget_id,
                category,
                centroid,
                bbox,
                area_km2,
                polygons,
            });
        }

        for oblast in &mut self.oblasts {
            if oblast.is_special_city() {
                continue;
            }
            if let Some(raw_polys) = raw_by_oblast.get(&oblast.id) {
                let dissolved = dissolve_raw_rings_to_polygons(raw_polys, simplify_tol.1);
                if !dissolved.is_empty() {
                    let mut bbox = dissolved[0].bbox;
                    let mut total_abs_area = 0.0f64;
                    for poly in &dissolved {
                        bbox = bbox.union(&poly.bbox);
                        let (ea, _, _) = ring_signed_area_and_centroid(&poly.exterior);
                        let mut net = ea.abs();
                        for h in &poly.holes {
                            let (ha, _, _) = ring_signed_area_and_centroid(h);
                            net = (net - ha.abs()).max(0.0);
                        }
                        total_abs_area += net;
                    }
                    oblast.polygons = dissolved;
                    oblast.bbox = bbox;
                    oblast.area_km2 = total_abs_area * KM_PER_DEG_LAT * KM_PER_DEG_LON_AT_49;
                }
            }
        }

        let ob_count = self.oblasts.len();
        let di_count = parsed_districts.len();
        self.districts = parsed_districts;
        self.loaded_levels[AdminLevel::District.index()] = true;
        self.uses_embedded_oblasts = false;
        self.rebuild_indexes();
        Ok((ob_count, di_count))
    }

    /// Land-only oblast dataset derived from embedded `ukraine_oblasts.json`
    /// with canonical KATOTTG IDs so `districts.geojson` and `hromadas.geojson` link 1:1.
    pub fn from_embedded_oblasts() -> Self {
        let geom = load_map_geometry();
        let mut by_rid: HashMap<&'static str, Vec<GeoPolygon>> = HashMap::new();
        for (rid, rings) in &geom.polygons {
            let polys = by_rid.entry(*rid).or_default();
            for ring in rings {
                if ring.len() < 3 {
                    continue;
                }
                if let Some(bbox) = GeoBBox::from_points(ring) {
                    polys.push(GeoPolygon {
                        exterior: ring.clone(),
                        holes: Vec::new(),
                        bbox,
                    });
                }
            }
        }
        let mut oblasts = Vec::with_capacity(REGIONS.len());
        for info in REGIONS {
            let polygons = by_rid.remove(info.id).unwrap_or_default();
            let (bbox, area) = if let Some(first) = polygons.first() {
                let mut b = first.bbox;
                let mut a = 0.0f64;
                for p in &polygons {
                    b = b.union(&p.bbox);
                    a += ring_signed_area_and_centroid(&p.exterior).0.abs();
                }
                (b, a)
            } else if info.is_city_marker {
                let pad = 0.08;
                (
                    GeoBBox::new(info.lon - pad, info.lat - pad, info.lon + pad, info.lat + pad),
                    0.0,
                )
            } else {
                continue;
            };
            let canonical_id = katottg_for_widget_id(info.id).unwrap_or(info.id).to_string();
            oblasts.push(TerritoryFeature {
                id: canonical_id.clone(),
                level: AdminLevel::Oblast,
                name_uk: info.name_uk.to_string(),
                full_name_uk: info.name_uk.to_string(),
                name_en: info.name_en.to_string(),
                short_name_uk: info.short_name.to_string(),
                short_name_en: info.short_en.to_string(),
                parent_id: Some("UA".to_string()),
                oblast_id: Some(canonical_id),
                district_id: None,
                widget_id: Some(info.id.to_string()),
                category: Some(if info.is_city_marker { "K" } else { "O" }.to_string()),
                centroid: (info.lon, info.lat),
                bbox,
                area_km2: area * KM_PER_DEG_LAT * KM_PER_DEG_LON_AT_49,
                polygons,
            });
        }
        let mut data = Self::new();
        data.oblasts = oblasts;
        data.uses_embedded_oblasts = true;
        data.loaded_levels[AdminLevel::Oblast.index()] = true;
        data.bounds = GeoBBox::new(geom.bounds.0, geom.bounds.1, geom.bounds.2, geom.bounds.3);
        data.rebuild_indexes();
        data
    }

    pub fn discover_geodata_dir() -> Option<PathBuf> {
        if let Some(env_dir) = std::env::var_os("TRYVOGA_GEODATA_DIR") {
            let p = PathBuf::from(env_dir);
            if p.join("oblasts.geojson").is_file() {
                return Some(p);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            let mut cur = exe.parent();
            for _ in 0..4 {
                if let Some(dir) = cur {
                    let cand = dir.join("geodata");
                    if cand.join("oblasts.geojson").is_file() {
                        return Some(cand);
                    }
                    cur = dir.parent();
                } else {
                    break;
                }
            }
        }
        for rel in ["geodata", "../geodata", "../../geodata"] {
            let p = PathBuf::from(rel);
            if p.join("oblasts.geojson").is_file() {
                return Some(p);
            }
        }
        None
    }

    pub fn features_for_level(&self, level: AdminLevel) -> &[TerritoryFeature] {
        match level {
            AdminLevel::Oblast => &self.oblasts,
            AdminLevel::District => &self.districts,
            AdminLevel::Hromada => &self.hromadas,
        }
    }

    pub fn feature_by_id(&self, id: &str) -> Option<&TerritoryFeature> {
        let &(level, idx) = self.by_id.get(id)?;
        self.features_for_level(level).get(idx)
    }

    pub fn oblast_id_for_widget_id(&self, wid: &str) -> Option<&str> {
        self.widget_to_oblast.get(wid).map(|s| s.as_str())
    }

    pub fn widget_id_for_territory(&self, id: &str) -> Option<&str> {
        let feat = self.feature_by_id(id)?;
        if let Some(ref w) = feat.widget_id {
            return Some(w.as_str());
        }
        let oid = feat.oblast_id.as_deref()?;
        self.feature_by_id(oid)?.widget_id.as_deref()
    }

    pub fn active_level_for_zoom(
        &self,
        zoom: f64,
        thresholds: LodThresholds,
        mode: LodMode,
    ) -> AdminLevel {
        match mode {
            LodMode::Fixed(AdminLevel::Hromada) if !self.hromadas.is_empty() => AdminLevel::Hromada,
            LodMode::Fixed(AdminLevel::District) if !self.districts.is_empty() => {
                AdminLevel::District
            }
            LodMode::Fixed(_) => AdminLevel::Oblast,
            LodMode::Auto => {
                if zoom >= thresholds.hromada_min_zoom && !self.hromadas.is_empty() {
                    AdminLevel::Hromada
                } else if zoom >= thresholds.district_min_zoom && !self.districts.is_empty() {
                    AdminLevel::District
                } else {
                    AdminLevel::Oblast
                }
            }
        }
    }
}

fn parse_ring_coords(val: &Value, tol: f64) -> Vec<(f32, f32)> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    let mut ring: Vec<(f32, f32)> = Vec::with_capacity(arr.len());
    for pt_val in arr {
        if let Some(pair) = pt_val.as_array() {
            if pair.len() >= 2 {
                if let (Some(lon), Some(lat)) = (pair[0].as_f64(), pair[1].as_f64()) {
                    if lon.is_finite() && lat.is_finite() {
                        ring.push((lon as f32, lat as f32));
                    }
                }
            }
        }
    }
    if ring.len() >= 2 && ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 3 {
        return Vec::new();
    }
    simplify_ring(&ring, tol)
}

fn parse_single_polygon(rings_val: &Value, tol: f64) -> Option<GeoPolygon> {
    let rings = rings_val.as_array()?;
    let ext_val = rings.first()?;
    let exterior = parse_ring_coords(ext_val, tol);
    if exterior.len() < 3 {
        return None;
    }
    let bbox = GeoBBox::from_points(&exterior)?;
    let mut holes = Vec::new();
    for hole_val in &rings[1..] {
        let hole = parse_ring_coords(hole_val, tol);
        if hole.len() >= 3 {
            holes.push(hole);
        }
    }
    Some(GeoPolygon {
        exterior,
        holes,
        bbox,
    })
}

fn parse_geojson_polygons(gtype: &str, coords: &Value, tol: f64) -> Vec<GeoPolygon> {
    match gtype {
        "Polygon" => parse_single_polygon(coords, tol).into_iter().collect(),
        "MultiPolygon" => coords
            .as_array()
            .map(|polys| {
                polys
                    .iter()
                    .filter_map(|p| parse_single_polygon(p, tol))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

// ============================================================================
// Interaction state & hit testing
// ============================================================================

#[derive(Debug, Clone, Default)]
pub struct MapInteractionState {
    pub hovered_id: Option<String>,
    pub hovered_level: Option<AdminLevel>,
    pub hovered_neighbor_id: Option<String>,
    pub selected_territory_id: Option<String>,
    pub selected_district_id: Option<String>,
    pub selected_oblast_id: Option<String>,
}

impl MapInteractionState {
    pub fn select_territory(&mut self, data: &MultiLevelMapData, territory_id: &str) -> bool {
        let Some(feat) = data.feature_by_id(territory_id) else {
            return false;
        };
        self.selected_territory_id = Some(feat.id.clone());
        match feat.level {
            AdminLevel::Oblast => {
                self.selected_oblast_id = Some(feat.id.clone());
                self.selected_district_id = None;
            }
            AdminLevel::District => {
                self.selected_district_id = Some(feat.id.clone());
                self.selected_oblast_id = feat.oblast_id.clone().or_else(|| feat.parent_id.clone());
            }
            AdminLevel::Hromada => {
                self.selected_district_id = feat.district_id.clone().or_else(|| feat.parent_id.clone());
                self.selected_oblast_id = feat.oblast_id.clone();
            }
        }
        true
    }

    pub fn select_oblast_by_widget_id(&mut self, data: &MultiLevelMapData, widget_id: &str) {
        if let Some(oid) = data.oblast_id_for_widget_id(widget_id) {
            self.selected_oblast_id = Some(oid.to_string());
            self.selected_district_id = None;
            self.selected_territory_id = Some(oid.to_string());
        }
    }

    pub fn clear_hover(&mut self) -> bool {
        let had = self.hovered_id.is_some() || self.hovered_neighbor_id.is_some();
        self.hovered_id = None;
        self.hovered_level = None;
        self.hovered_neighbor_id = None;
        had
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitTestResult {
    pub id: String,
    pub level: AdminLevel,
    pub name_uk: String,
    pub name_en: String,
    pub oblast_id: Option<String>,
    pub district_id: Option<String>,
    pub widget_id: Option<String>,
}

fn feature_to_hit(f: &TerritoryFeature) -> HitTestResult {
    HitTestResult {
        id: f.id.clone(),
        level: f.level,
        name_uk: f.display_name(false).to_string(),
        name_en: f.display_name(true).to_string(),
        oblast_id: f.oblast_id.clone(),
        district_id: f.district_id.clone(),
        widget_id: f.widget_id.clone(),
    }
}

fn hit_test_feature_slice<'a>(
    features: &'a [TerritoryFeature],
    lon: f64,
    lat: f64,
    px: f32,
    py: f32,
    proj: &MapProjection,
    special_first: bool,
) -> Option<&'a TerritoryFeature> {
    if special_first {
        for f in features {
            if f.is_special_city() && (proj.zoom < 1.6 || f.polygons.is_empty()) {
                let (cx, cy) = proj.project(f.centroid.0, f.centroid.1);
                let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                if d <= city_marker_radius(false, f.widget_id.as_deref().unwrap_or("")) + 4.0 {
                    return Some(f);
                }
            }
        }
        for f in features {
            if f.is_special_city()
                && f.bbox.contains(lon, lat)
                && f.polygons.iter().any(|p| p.contains_point(lon, lat))
            {
                return Some(f);
            }
        }
    }
    for f in features {
        if special_first && f.is_special_city() {
            continue;
        }
        if f.bbox.contains(lon, lat) && f.polygons.iter().any(|p| p.contains_point(lon, lat)) {
            return Some(f);
        }
    }
    None
}

pub fn hit_test_multilevel(
    data: &MultiLevelMapData,
    px: f32,
    py: f32,
    proj: &MapProjection,
    active_level: AdminLevel,
) -> Option<HitTestResult> {
    let (lon, lat) = proj.unproject(px, py);
    match active_level {
        AdminLevel::Hromada => {
            if let Some(f) = hit_test_feature_slice(&data.hromadas, lon, lat, px, py, proj, false) {
                return Some(feature_to_hit(f));
            }
            if let Some(f) = hit_test_feature_slice(&data.districts, lon, lat, px, py, proj, false) {
                return Some(feature_to_hit(f));
            }
            hit_test_feature_slice(&data.oblasts, lon, lat, px, py, proj, true).map(feature_to_hit)
        }
        AdminLevel::District => {
            if let Some(f) = hit_test_feature_slice(&data.districts, lon, lat, px, py, proj, false) {
                return Some(feature_to_hit(f));
            }
            hit_test_feature_slice(&data.oblasts, lon, lat, px, py, proj, true).map(feature_to_hit)
        }
        AdminLevel::Oblast => {
            hit_test_feature_slice(&data.oblasts, lon, lat, px, py, proj, true).map(feature_to_hit)
        }
    }
}

pub fn build_status_map_from_oblast_alerts(
    data: &MultiLevelMapData,
    alerts: &HashMap<&'static str, bool>,
    selected_widget_region_id: &str,
) -> HashMap<String, TerritoryStatus> {
    let sel_alert = *alerts.get(selected_widget_region_id).unwrap_or(&false);
    let sel_has_nb_alert = !sel_alert
        && neighbors_of(selected_widget_region_id)
            .iter()
            .any(|n| *alerts.get(n).unwrap_or(&false));

    let mut out = HashMap::with_capacity(data.oblasts.len());
    for feat in &data.oblasts {
        let Some(ref wid) = feat.widget_id else {
            out.insert(feat.id.clone(), TerritoryStatus::NoData);
            continue;
        };
        let Some(&is_alert) = alerts.get(wid.as_str()) else {
            out.insert(feat.id.clone(), TerritoryStatus::NoData);
            continue;
        };
        let st = if is_alert {
            TerritoryStatus::Alert
        } else if wid == selected_widget_region_id && sel_has_nb_alert {
            TerritoryStatus::Nearby
        } else {
            TerritoryStatus::Clear
        };
        out.insert(feat.id.clone(), st);
    }
    out
}

// ============================================================================
// Multi-level Direct2D Renderer
// ============================================================================

#[derive(Debug, Clone, Copy)]
pub struct MapRenderOptions {
    pub light_mode: bool,
    pub padding: f64,
    pub show_labels: bool,
    pub include_neighbors: bool,
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
    pub en: bool,
    pub lod_thresholds: LodThresholds,
    pub lod_mode: LodMode,
    pub show_district_overview: bool,
}

impl Default for MapRenderOptions {
    fn default() -> Self {
        Self {
            light_mode: false,
            padding: 4.0,
            show_labels: true,
            include_neighbors: false,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            en: false,
            lod_thresholds: LodThresholds::default(),
            lod_mode: LodMode::Auto,
            show_district_overview: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MapOverlayItem {
    pub territory_id: String,
    pub category: crate::threat_categories::ThreatCategoryId,
    pub unread_count: usize,
    pub age_label: String,
    pub intercepted_recent: bool,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ShelterPoint {
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub source: String,
}

fn non_empty_str_prop(props: &serde_json::Value, keys: &[&str]) -> String {
    for &k in keys {
        if let Some(s) = props.get(k).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    String::new()
}

pub fn load_local_shelters(path: &Path) -> Vec<ShelterPoint> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    if let Ok(pts) = serde_json::from_str::<Vec<ShelterPoint>>(&raw) {
        return pts
            .into_iter()
            .filter(|p| {
                p.lat.is_finite()
                    && p.lon.is_finite()
                    && (-90.0..=90.0).contains(&p.lat)
                    && (-180.0..=180.0).contains(&p.lon)
            })
            .collect();
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    if val.get("type").and_then(|v| v.as_str()) != Some("FeatureCollection") {
        return Vec::new();
    }
    let Some(features) = val.get("features").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(features.len());
    for feat in features {
        let Some(geom) = feat.get("geometry") else {
            continue;
        };
        if geom.get("type").and_then(|v| v.as_str()) != Some("Point") {
            continue;
        }
        let Some(coords) = geom.get("coordinates").and_then(|v| v.as_array()) else {
            continue;
        };
        if coords.len() < 2 {
            continue;
        }
        let (Some(lon), Some(lat)) = (coords[0].as_f64(), coords[1].as_f64()) else {
            continue;
        };
        if !lat.is_finite()
            || !lon.is_finite()
            || !(-90.0..=90.0).contains(&lat)
            || !(-180.0..=180.0).contains(&lon)
        {
            continue;
        }
        let props = feat.get("properties").unwrap_or(&serde_json::Value::Null);
        let name = non_empty_str_prop(props, &["name", "name:uk", "title", "Назва"]);
        let mut address = non_empty_str_prop(props, &["address", "addr:full", "Адреса"]);
        if address.is_empty() {
            let mut parts = Vec::new();
            let city = non_empty_str_prop(props, &["addr:city"]);
            let street = non_empty_str_prop(props, &["addr:street"]);
            let house = non_empty_str_prop(props, &["addr:housenumber"]);
            if !city.is_empty() {
                parts.push(city);
            }
            if !street.is_empty() {
                parts.push(street);
            }
            if !house.is_empty() {
                parts.push(house);
            }
            address = parts.join(", ");
        }
        out.push(ShelterPoint {
            lat,
            lon,
            name,
            address,
            source: String::new(),
        });
    }
    out
}

pub fn hit_test_shelter<'a>(
    shelters: &'a [ShelterPoint],
    px: f32,
    py: f32,
    proj: &MapProjection,
    radius_px: f32,
) -> Option<&'a ShelterPoint> {
    let mut best: Option<(f32, &'a ShelterPoint)> = None;
    let max_d2 = radius_px * radius_px;
    for sh in shelters {
        let (sx, sy) = proj.project(sh.lon, sh.lat);
        let dx = sx - px;
        let dy = sy - py;
        let d2 = dx * dx + dy * dy;
        if d2 <= max_d2 && best.map(|(bd2, _)| d2 < bd2).unwrap_or(true) {
            best = Some((d2, sh));
        }
    }
    best.map(|(_, sh)| sh)
}

/// Renders administrative territory overlays (Home marker, confirmed event badges, optional shelters).
/// Strictly anchors markers at administrative centroids — NEVER fabricates flight trajectories.
#[allow(clippy::too_many_arguments)]
pub fn draw_map_overlays(
    d2d: &D2dContext,
    rect: D2D_RECT_F,
    data: &MultiLevelMapData,
    proj: &MapProjection,
    selected_widget_region_id: &str,
    selected_territory_id: Option<&str>,
    items: &[MapOverlayItem],
    shelters: &[ShelterPoint],
    show_shelters: bool,
    light_mode: bool,
) {
    unsafe {
        d2d.dc_rt.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }
    let reg = crate::threat_categories::ThreatCategoryRegistry::global();
    let tf_pill = d2d.make_text_format(
        "Segoe UI",
        8.5,
        DWRITE_FONT_WEIGHT_DEMI_BOLD,
        DWRITE_TEXT_ALIGNMENT_CENTER,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    );

    // 1. Optional verified local shelters (screen-space thinned + scale-aware crisp icon)
    if show_shelters && !shelters.is_empty() {
        let fill_col = if light_mode {
            Rgba::hex(0x0284c7, 0.94)
        } else {
            Rgba::hex(0x38bdf8, 0.94)
        };
        let border_col = if light_mode {
            Rgba::hex(0xffffff, 0.95)
        } else {
            Rgba::hex(0x0f172a, 0.95)
        };
        let cell_px = if proj.zoom < 2.2 {
            6.0
        } else if proj.zoom < 4.5 {
            8.0
        } else {
            5.0
        };
        let detailed = proj.zoom >= 2.2;
        let sb = d2d.brush(fill_col);
        let ring = d2d.brush(border_col);
        let cross_b = d2d.brush(Rgba::hex(0xffffff, 0.96));
        let mut seen_cells: HashSet<(i32, i32)> = HashSet::new();
        for sh in shelters {
            let (sx, sy) = proj.project(sh.lon, sh.lat);
            if sx < rect.left - 6.0 || sx > rect.right + 6.0 || sy < rect.top - 6.0 || sy > rect.bottom + 6.0 {
                continue;
            }
            let key = ((sx / cell_px).floor() as i32, (sy / cell_px).floor() as i32);
            if !seen_cells.insert(key) {
                continue;
            }
            if detailed {
                let rr = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                    rect: rectf(sx - 4.0, sy - 4.0, 8.0, 8.0),
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                unsafe {
                    d2d.dc_rt.FillRoundedRectangle(&rr, &sb);
                    d2d.dc_rt.DrawRoundedRectangle(&rr, &ring, 1.0, None);
                    d2d.dc_rt.DrawLine(pt(sx - 1.2, sy), pt(sx + 1.2, sy), &cross_b, 1.1, Some(&d2d.round_stroke));
                    d2d.dc_rt.DrawLine(pt(sx, sy - 1.2), pt(sx, sy + 1.2), &cross_b, 1.1, Some(&d2d.round_stroke));
                }
            } else {
                let rr = windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT {
                    rect: rectf(sx - 2.25, sy - 2.25, 4.5, 4.5),
                    radiusX: 1.2,
                    radiusY: 1.2,
                };
                unsafe {
                    d2d.dc_rt.FillRoundedRectangle(&rr, &sb);
                    d2d.dc_rt.DrawRoundedRectangle(&rr, &ring, 0.7, None);
                }
            }
        }
    }

    // 2. Confirmed administrative territory event markers (offset up to 2 icons per territory)
    let mut by_tid_groups: HashMap<&str, Vec<&MapOverlayItem>> = HashMap::new();
    for item in items {
        by_tid_groups
            .entry(item.territory_id.as_str())
            .or_default()
            .push(item);
    }
    for (tid, group) in by_tid_groups {
        let Some(feat) = data.feature_by_id(tid) else {
            continue;
        };
        let (cx, cy) = proj.project(feat.centroid.0, feat.centroid.1);
        if cx < rect.left - 24.0 || cx > rect.right + 24.0 || cy < rect.top - 24.0 || cy > rect.bottom + 24.0 {
            continue;
        }
        let count = group.len().min(2);
        for (idx, item) in group.into_iter().take(2).enumerate() {
            let x_off = if count == 2 {
                if idx == 0 { -12.0 } else { 12.0 }
            } else {
                0.0
            };
            let mx = cx + x_off;
            let my = cy - 6.0;

            if item.intercepted_recent {
                let x_col = if light_mode { Rgba::hex(0x111827, 1.0) } else { Rgba::hex(0xffffff, 1.0) };
                let bg = if light_mode { Rgba::u8(255, 255, 255, 220) } else { Rgba::u8(20, 22, 26, 220) };
                let br = d2d.brush(bg);
                unsafe {
                    d2d.dc_rt.FillEllipse(&D2D1_ELLIPSE { point: pt(mx, my), radiusX: 8.5, radiusY: 8.5 }, &br);
                }
                d2d.draw_interception_cross(mx, my, 12.0, x_col, 2.0);
                continue;
            }

            if item.category.is_known() {
                let spec = reg.get(item.category);
                let col = if light_mode { Rgba::hex(0x111827, 1.0) } else { Rgba::hex(0xffffff, 1.0) };
                let bg = if light_mode { Rgba::u8(255, 255, 255, 210) } else { Rgba::u8(18, 20, 26, 210) };
                let bd = spec.colors.fg(light_mode);
                let br_bg = d2d.brush(bg);
                let br_bd = d2d.brush(bd);
                unsafe {
                    let el = D2D1_ELLIPSE { point: pt(mx, my), radiusX: 9.0, radiusY: 9.0 };
                    d2d.dc_rt.FillEllipse(&el, &br_bg);
                    d2d.dc_rt.DrawEllipse(&el, &br_bd, 1.2, Some(&d2d.round_stroke));
                }
                d2d.draw_threat_icon(spec.icon, mx, my, 12.5, col, 1.2);
            }

            if !item.age_label.is_empty() {
                let pw = (item.age_label.chars().count() as f32 * 5.0 + 8.0).max(26.0);
                let pr = rectf(mx - pw * 0.5, my + 8.0, pw, 12.0);
                d2d.fill_rr(pr, 3.0, if light_mode { Rgba::u8(255, 255, 255, 224) } else { Rgba::u8(15, 17, 22, 224) });
                d2d.draw_text(&item.age_label, &tf_pill, pr, if light_mode { Rgba::hex(0x111827, 1.0) } else { Rgba::hex(0xe5e7eb, 1.0) });
            }

            if item.unread_count > 1 {
                let badge = format!("+{}", item.unread_count.min(99));
                let bw = (badge.chars().count() as f32 * 5.0 + 6.0).max(16.0);
                let br = rectf(mx + 6.0, my - 13.0, bw, 12.0);
                d2d.fill_rr(br, 6.0, if light_mode { Rgba::hex(0x111827, 1.0) } else { Rgba::hex(0xffffff, 1.0) });
                d2d.draw_text(&badge, &tf_pill, br, if light_mode { Rgba::hex(0xffffff, 1.0) } else { Rgba::hex(0x111827, 1.0) });
            }
        }
    }

    // 3. Home / selected region dot (tracks selected hromada/district, falls back to parent oblast)
    let home_feat = selected_territory_id
        .and_then(|tid| data.feature_by_id(tid))
        .or_else(|| {
            data.oblast_id_for_widget_id(selected_widget_region_id)
                .and_then(|oid| data.feature_by_id(oid))
        });
    if let Some(feat) = home_feat {
        let (hx, hy) = proj.project(feat.centroid.0, feat.centroid.1);
        let mut my = hy;
        let cand_y = hy - 11.0;
        let (ulon, ulat) = proj.unproject(hx, cand_y);
        if feat.polygons.is_empty()
            || feat.polygons.iter().any(|p| p.contains_point(ulon, ulat))
        {
            my = cand_y;
        }
        if hx >= rect.left - 8.0
            && hx <= rect.right + 8.0
            && my >= rect.top - 8.0
            && my <= rect.bottom + 8.0
        {
            d2d.draw_home_marker(hx, my, 4.2, light_mode);
        }
    }

    unsafe {
        d2d.dc_rt.PopAxisAlignedClip();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderStats {
    pub active_level: AdminLevel,
    pub features_drawn: usize,
    pub labels_drawn: usize,
}

struct LabelCandidate<'a> {
    feature: &'a TerritoryFeature,
    sx: f32,
    sy: f32,
    priority: (u8, i64), // (tier, area_km2 * 100)
}

#[inline]
fn rects_overlap(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn draw_feature_fill_and_stroke(
    d2d: &D2dContext,
    feat: &TerritoryFeature,
    proj: &MapProjection,
    min_step_px: f32,
    fill_brush: &ID2D1SolidColorBrush,
    border_brush: &ID2D1SolidColorBrush,
    stroke_w: f32,
    draw_fill: bool,
    draw_stroke: bool,
) {
    for poly in &feat.polygons {
        let ext = project_ring_thinned(&poly.exterior, proj, min_step_px);
        if ext.len() < 3 {
            continue;
        }
        let holes: Vec<Vec<(f32, f32)>> = poly
            .holes
            .iter()
            .map(|h| project_ring_thinned(h, proj, min_step_px))
            .filter(|h| h.len() >= 3)
            .collect();
        if let Some(g) = d2d.build_polygon_with_holes(&ext, &holes) {
            unsafe {
                if draw_fill {
                    d2d.dc_rt.FillGeometry(&g, fill_brush, None);
                }
                if draw_stroke {
                    d2d.dc_rt.DrawGeometry(&g, border_brush, stroke_w, Some(&d2d.round_stroke));
                }
            }
        }
    }
}

fn draw_neighbor_backdrop(
    d2d: &D2dContext,
    rect: D2D_RECT_F,
    proj: &MapProjection,
    pal: &MapPalette,
    fill_brush: &ID2D1SolidColorBrush,
    border_brush: &ID2D1SolidColorBrush,
    hovered_neighbor_id: Option<&str>,
    en: bool,
) {
    let set_col = |b: &ID2D1SolidColorBrush, c: Rgba| unsafe {
        let cf: D2D1_COLOR_F = d2d_color(c);
        b.SetColor(&cf);
    };
    let nd = load_neighbor_data();
    set_col(border_brush, pal.ext_border);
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
        set_col(fill_brush, fill);
        for ring in &nb.rings {
            let pts = project_ring_thinned(ring, proj, 0.75);
            if let Some(g) = d2d.build_polygon(&pts, true) {
                unsafe {
                    d2d.dc_rt.FillGeometry(&g, fill_brush, None);
                    d2d.dc_rt.DrawGeometry(&g, border_brush, 0.65, Some(&d2d.round_stroke));
                }
            }
        }
    }
    set_col(border_brush, pal.ext_country_border);
    for ring in &nd.foreign_borders {
        let pts = project_ring_thinned(ring, proj, 0.75);
        if let Some(g) = d2d.build_polygon(&pts, true) {
            unsafe {
                d2d.dc_rt.DrawGeometry(&g, border_brush, 0.95, Some(&d2d.round_stroke));
            }
        }
    }
    let c_px = (10.0 * (0.8 + 0.14 * proj.zoom.min(3.5))).round().clamp(8.0, 12.0) as f32;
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
            d2d.draw_text(
                if en { cname_en } else { cname_uk },
                &c_tf,
                rectf(px - 44.0, py - 8.0, 88.0, 16.0),
                pal.ext_label,
            );
        }
    }
}

pub fn draw_multilevel_map(
    d2d: &D2dContext,
    rect: D2D_RECT_F,
    data: &MultiLevelMapData,
    statuses: &HashMap<String, TerritoryStatus>,
    interaction: &MapInteractionState,
    opts: &MapRenderOptions,
) -> RenderStats {
    let pal = if opts.light_mode {
        LIGHT_MULTILEVEL_PAL
    } else {
        DARK_MULTILEVEL_PAL
    };
    let proj = MapProjection::from_bounds(
        data.bounds,
        rect,
        opts.padding,
        opts.include_neighbors,
        opts.zoom,
        opts.pan_x,
        opts.pan_y,
    );
    let vis = proj.visible_bounds(rect);
    let active_level = data.active_level_for_zoom(opts.zoom, opts.lod_thresholds, opts.lod_mode);

    unsafe {
        d2d.dc_rt.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    let fill_brush = d2d.brush(pal.clear_fill);
    let border_brush = d2d.brush(pal.clear_border);
    let set_col = |b: &ID2D1SolidColorBrush, c: Rgba| unsafe {
        let cf: D2D1_COLOR_F = d2d_color(c);
        b.SetColor(&cf);
    };

    if opts.include_neighbors {
        draw_neighbor_backdrop(
            d2d,
            rect,
            &proj,
            &pal.ext,
            &fill_brush,
            &border_brush,
            interaction.hovered_neighbor_id.as_deref(),
            opts.en,
        );
    }

    let mut features_drawn = 0usize;
    let selected_id = interaction.selected_territory_id.as_deref();
    let selected_oblast_id = interaction.selected_oblast_id.as_deref();
    let selected_district_id = interaction.selected_district_id.as_deref();
    let hovered_id = interaction.hovered_id.as_deref();

    let sel_oblast_feat = selected_oblast_id.and_then(|oid| data.feature_by_id(oid));
    let sel_oblast_widget_id = sel_oblast_feat.and_then(|f| f.widget_id.as_deref());
    let sel_oblast_status = sel_oblast_feat
        .map(|f| resolve_territory_status(f, statuses))
        .unwrap_or(TerritoryStatus::NoData);
    let sel_oblast_is_calm = matches!(sel_oblast_status, TerritoryStatus::Clear | TerritoryStatus::Nearby);
    let sel_neighbors: HashSet<&'static str> = sel_oblast_widget_id
        .map(|wid| neighbors_of(wid).iter().copied().collect())
        .unwrap_or_default();
    let is_neighbor_oblast = |f: &TerritoryFeature| -> bool {
        if sel_neighbors.is_empty() {
            return false;
        }
        let wid = f
            .widget_id
            .as_deref()
            .or_else(|| {
                f.oblast_id
                    .as_deref()
                    .and_then(|oid| data.feature_by_id(oid))
                    .and_then(|o| o.widget_id.as_deref())
            });
        wid.map(|w| sel_neighbors.contains(w)).unwrap_or(false)
    };

    let style_for = |f: &TerritoryFeature| -> (Rgba, Rgba, f32, bool, bool) {
        let st = resolve_territory_status(f, statuses);
        let is_sel_direct = selected_id == Some(f.id.as_str())
            || (f.level == AdminLevel::Oblast
                && selected_id.is_none()
                && selected_oblast_id == Some(f.id.as_str()));
        let is_in_sel_oblast = selected_oblast_id.is_some()
            && ((f.level == AdminLevel::Oblast && selected_oblast_id == Some(f.id.as_str()))
                || f.oblast_id.as_deref() == selected_oblast_id);
        let use_sel_fill = is_sel_direct
            || (is_in_sel_oblast
                && match st {
                    TerritoryStatus::Clear => sel_oblast_status == TerritoryStatus::Clear,
                    TerritoryStatus::Alert => true,
                    _ => false,
                });
        let is_hov = hovered_id == Some(f.id.as_str());
        let mut fill = status_fill_color(&pal, st, use_sel_fill);
        if st == TerritoryStatus::Clear && !use_sel_fill && is_neighbor_oblast(f) {
            fill = pal.ext.nb_calm;
        }
        let mut border = status_border_color(&pal, st, is_sel_direct);
        let mut w: f32 = match f.level {
            AdminLevel::Oblast => {
                if is_sel_direct { 1.9 } else { 0.85 }
            }
            AdminLevel::District => {
                if is_sel_direct { 1.7 } else { 0.65 }
            }
            AdminLevel::Hromada => {
                if is_sel_direct { 1.6 } else { 0.55 }
            }
        };
        if is_hov {
            fill = if opts.light_mode {
                lighten(fill, 0.90)
            } else {
                lighten(fill, 1.24)
            };
            border = pal.hover_border;
            w = w.max(1.6);
        }
        (fill, border, w, is_sel_direct, is_hov)
    };

    let has_district_statuses = !data.districts.is_empty()
        && data.districts.iter().any(|d| statuses.contains_key(&d.id));
    let draw_non_bleeding_base_oblasts = |d2d: &D2dContext,
                                          step: f32,
                                          fill_brush: &ID2D1SolidColorBrush,
                                          border_brush: &ID2D1SolidColorBrush,
                                          check_partial_children: bool| {
        for f in &data.oblasts {
            if f.is_special_city() || !f.bbox.intersects(&vis) {
                continue;
            }
            let st = resolve_territory_status(f, statuses);
            let is_partial = st == TerritoryStatus::PartialAlert
                || (check_partial_children
                    && st == TerritoryStatus::Warning
                    && data.districts.iter().any(|d| {
                        d.oblast_id.as_deref() == Some(f.id.as_str())
                            && statuses.get(&d.id) == Some(&TerritoryStatus::Clear)
                    }));
            let base_fill = if is_partial {
                if is_neighbor_oblast(f) {
                    pal.ext.nb_calm
                } else {
                    pal.clear_fill
                }
            } else {
                style_for(f).0
            };
            set_col(fill_brush, base_fill);
            draw_feature_fill_and_stroke(d2d, f, &proj, step, fill_brush, border_brush, 0.0, true, false);
        }
    };

    // --- 1. Base & active geometry layers ---
    let mut deferred_sel: Vec<&TerritoryFeature> = Vec::new();
    let mut deferred_hov: Vec<&TerritoryFeature> = Vec::new();

    match active_level {
        AdminLevel::Oblast => {
            let use_district_overview = opts.show_district_overview && has_district_statuses;
            if use_district_overview {
                if !data.uses_embedded_oblasts {
                    draw_non_bleeding_base_oblasts(d2d, 0.75, &fill_brush, &border_brush, true);
                }
                for f in &data.districts {
                    if !f.bbox.intersects(&vis) {
                        continue;
                    }
                    let (fill, border, _w, is_sel, is_hov) = style_for(f);
                    set_col(&fill_brush, fill);
                    set_col(&border_brush, border);
                    draw_feature_fill_and_stroke(d2d, f, &proj, 0.75, &fill_brush, &border_brush, 0.50, true, true);
                    features_drawn += 1;
                    if is_sel {
                        deferred_sel.push(f);
                    }
                    if is_hov {
                        deferred_hov.push(f);
                    }
                }
                // Crisp oblast boundaries over sub-oblast districts
                if !data.uses_embedded_oblasts {
                    set_col(&border_brush, pal.oblast_overlay_border);
                    for f in &data.oblasts {
                        if f.is_special_city() || !f.bbox.intersects(&vis) {
                            continue;
                        }
                        draw_feature_fill_and_stroke(d2d, f, &proj, 0.75, &fill_brush, &border_brush, 1.1, false, true);
                    }
                }
            } else {
                // Non-special oblasts first
                for f in &data.oblasts {
                    if f.is_special_city() || !f.bbox.intersects(&vis) {
                        continue;
                    }
                    let (fill, border, w, is_sel, is_hov) = style_for(f);
                    set_col(&fill_brush, fill);
                    set_col(&border_brush, border);
                    draw_feature_fill_and_stroke(d2d, f, &proj, 0.75, &fill_brush, &border_brush, w, true, true);
                    features_drawn += 1;
                    if is_sel {
                        deferred_sel.push(f);
                    }
                    if is_hov {
                        deferred_hov.push(f);
                    }
                }
            }
            // Special-status cities on top so they are never hidden inside host oblast
            for f in &data.oblasts {
                if !f.is_special_city() || !f.bbox.intersects(&vis) {
                    continue;
                }
                let (fill, border, w, is_sel, is_hov) = style_for(f);
                set_col(&fill_brush, fill);
                set_col(&border_brush, border);
                draw_feature_fill_and_stroke(d2d, f, &proj, 0.65, &fill_brush, &border_brush, w, true, true);
                features_drawn += 1;
                if is_sel {
                    deferred_sel.push(f);
                }
                if is_hov {
                    deferred_hov.push(f);
                }
            }
        }
        AdminLevel::District => {
            // Non-bleeding base oblast fill (fills Crimea holes cleanly)
            if !data.uses_embedded_oblasts {
                draw_non_bleeding_base_oblasts(d2d, 0.85, &fill_brush, &border_brush, has_district_statuses);
            }
            // Visible districts
            for f in &data.districts {
                if !f.bbox.intersects(&vis) {
                    continue;
                }
                let (fill, border, w, is_sel, is_hov) = style_for(f);
                set_col(&fill_brush, fill);
                set_col(&border_brush, border);
                draw_feature_fill_and_stroke(d2d, f, &proj, 0.75, &fill_brush, &border_brush, w, true, true);
                features_drawn += 1;
                if is_sel {
                    deferred_sel.push(f);
                }
                if is_hov {
                    deferred_hov.push(f);
                }
            }
            // Crisp oblast boundary overlay & special cities on top
            if !data.uses_embedded_oblasts {
                set_col(&border_brush, pal.oblast_overlay_border);
                for f in &data.oblasts {
                    if f.is_special_city() || !f.bbox.intersects(&vis) {
                        continue;
                    }
                    draw_feature_fill_and_stroke(d2d, f, &proj, 0.85, &fill_brush, &border_brush, 1.2, false, true);
                }
            }
            for f in &data.oblasts {
                if !f.is_special_city() || !f.bbox.intersects(&vis) {
                    continue;
                }
                let (fill, border, w, is_sel, is_hov) = style_for(f);
                set_col(&fill_brush, fill);
                set_col(&border_brush, border);
                draw_feature_fill_and_stroke(d2d, f, &proj, 0.70, &fill_brush, &border_brush, w, true, true);
                features_drawn += 1;
                if is_sel {
                    deferred_sel.push(f);
                }
                if is_hov {
                    deferred_hov.push(f);
                }
            }
        }
        AdminLevel::Hromada => {
            // Non-bleeding base oblast fill (fills Crimea holes cleanly)
            if !data.uses_embedded_oblasts {
                draw_non_bleeding_base_oblasts(d2d, 0.90, &fill_brush, &border_brush, has_district_statuses);
            }
            // Fallback district layer (so AR Crimea's 10 districts stay visible without fabricated hromadas)
            for f in &data.districts {
                if !f.bbox.intersects(&vis) {
                    continue;
                }
                let (fill, border, w, is_sel, is_hov) = style_for(f);
                set_col(&fill_brush, fill);
                set_col(&border_brush, border);
                draw_feature_fill_and_stroke(d2d, f, &proj, 0.85, &fill_brush, &border_brush, w, true, true);
                if is_sel {
                    deferred_sel.push(f);
                }
                if is_hov {
                    deferred_hov.push(f);
                }
            }
            // Detailed hromadas
            for f in &data.hromadas {
                if !f.bbox.intersects(&vis) {
                    continue;
                }
                let (fill, border, w, is_sel, is_hov) = style_for(f);
                set_col(&fill_brush, fill);
                set_col(&border_brush, border);
                draw_feature_fill_and_stroke(d2d, f, &proj, 0.70, &fill_brush, &border_brush, w, true, true);
                features_drawn += 1;
                if is_sel {
                    deferred_sel.push(f);
                }
                if is_hov {
                    deferred_hov.push(f);
                }
            }
            // District and oblast contour overlays
            set_col(&border_brush, pal.district_overlay_border);
            for f in &data.districts {
                if !f.bbox.intersects(&vis) {
                    continue;
                }
                draw_feature_fill_and_stroke(d2d, f, &proj, 0.85, &fill_brush, &border_brush, 1.0, false, true);
            }
            if !data.uses_embedded_oblasts {
                set_col(&border_brush, pal.oblast_overlay_border);
                for f in &data.oblasts {
                    if f.is_special_city() || !f.bbox.intersects(&vis) {
                        continue;
                    }
                    draw_feature_fill_and_stroke(d2d, f, &proj, 0.90, &fill_brush, &border_brush, 1.35, false, true);
                }
            }
            for f in &data.oblasts {
                if !f.is_special_city() || !f.bbox.intersects(&vis) {
                    continue;
                }
                let (fill, border, w, is_sel, is_hov) = style_for(f);
                set_col(&fill_brush, fill);
                set_col(&border_brush, border);
                draw_feature_fill_and_stroke(d2d, f, &proj, 0.75, &fill_brush, &border_brush, w, true, true);
                if is_sel {
                    deferred_sel.push(f);
                }
                if is_hov {
                    deferred_hov.push(f);
                }
            }
        }
    }

    // Outer Ukraine border line only when showing neighbor backdrop with matching land-only oblasts
    if opts.include_neighbors && active_level == AdminLevel::Oblast && data.uses_embedded_oblasts {
        set_col(&border_brush, pal.ext.ua_outer);
        for ring in &load_neighbor_data().ukraine_borders {
            let pts = project_ring_thinned(ring, &proj, 0.75);
            if let Some(g) = d2d.build_polygon(&pts, true) {
                unsafe {
                    d2d.dc_rt.DrawGeometry(&g, &border_brush, 1.1, Some(&d2d.round_stroke));
                }
            }
        }
    }

    // --- 2. Translucent severity-adaptive gradient over brighter green for Nearby + priority borders ---
    let mut nearby_kind = crate::api::NearbyThreatKind::None;
    let mut nb_sum_lon = 0.0f64;
    let mut nb_sum_lat = 0.0f64;
    let mut nb_threat_cnt = 0usize;
    if sel_oblast_is_calm {
        for f in &data.oblasts {
            if f.is_special_city() || !is_neighbor_oblast(f) {
                continue;
            }
            let st = resolve_territory_status(f, statuses);
            match st {
                TerritoryStatus::Alert => {
                    nearby_kind = crate::api::NearbyThreatKind::Red;
                    nb_sum_lon += f.centroid.0;
                    nb_sum_lat += f.centroid.1;
                    nb_threat_cnt += 1;
                }
                TerritoryStatus::PartialAlert => {
                    if nearby_kind != crate::api::NearbyThreatKind::Red {
                        nearby_kind = crate::api::NearbyThreatKind::Orange;
                    }
                    nb_sum_lon += f.centroid.0;
                    nb_sum_lat += f.centroid.1;
                    nb_threat_cnt += 1;
                }
                TerritoryStatus::Warning => {
                    if nearby_kind == crate::api::NearbyThreatKind::None {
                        nearby_kind = crate::api::NearbyThreatKind::Yellow;
                    }
                    nb_sum_lon += f.centroid.0;
                    nb_sum_lat += f.centroid.1;
                    nb_threat_cnt += 1;
                }
                _ => {}
            }
        }
    }

    let mut nearby_grad_axis: Option<(windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F, windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F)> = None;
    if sel_oblast_status == TerritoryStatus::Nearby && nearby_kind != crate::api::NearbyThreatKind::None {
        if let Some(sel_obl) = sel_oblast_feat {
            if sel_obl.bbox.intersects(&vis) {
                let (x0, y1) = proj.project(sel_obl.bbox.min_lon, sel_obl.bbox.min_lat);
                let (x1, y0) = proj.project(sel_obl.bbox.max_lon, sel_obl.bbox.max_lat);
                let cx = (x0 + x1) * 0.5;
                let cy = (y0 + y1) * 0.5;
                let half_w = ((x1 - x0).abs() * 0.5).max(8.0);
                let half_h = ((y1 - y0).abs() * 0.5).max(8.0);
                let (mut dx, mut dy) = if nb_threat_cnt > 0 {
                    let (nx, ny) = proj.project(
                        nb_sum_lon / nb_threat_cnt as f64,
                        nb_sum_lat / nb_threat_cnt as f64,
                    );
                    (nx - cx, ny - cy)
                } else {
                    (1.0f32, -1.0f32)
                };
                let len = (dx * dx + dy * dy).sqrt();
                if len < 1e-3 {
                    dx = 0.7071;
                    dy = -0.7071;
                } else {
                    dx /= len;
                    dy /= len;
                }
                let span = (dx.abs() * half_w + dy.abs() * half_h).max(12.0);
                let start = pt(cx + dx * span, cy + dy * span);
                let end = pt(cx - dx * span * 0.45, cy - dy * span * 0.45);
                nearby_grad_axis = Some((start, end));
                let (hex, a0, a1) = match (nearby_kind, opts.light_mode) {
                    (crate::api::NearbyThreatKind::Yellow, false) => (0xf2c14e, 0.36, 0.0),
                    (crate::api::NearbyThreatKind::Yellow, true) => (0xd99b16, 0.31, 0.0),
                    (crate::api::NearbyThreatKind::Red, false) => (0xeb4840, 0.39, 0.0),
                    (crate::api::NearbyThreatKind::Red, true) => (0xd93829, 0.33, 0.0),
                    (_, false) => (0xf58634, 0.39, 0.0),
                    (_, true) => (0xe06c24, 0.33, 0.0),
                };
                if let Some(grad_brush) = d2d.linear_gradient_brush(
                    start,
                    end,
                    Rgba::hex(hex, a0),
                    Rgba::hex(hex, a1),
                ) {
                    for poly in &sel_obl.polygons {
                        let ext = project_ring_thinned(&poly.exterior, &proj, 0.75);
                        if ext.len() < 3 {
                            continue;
                        }
                        let holes: Vec<Vec<(f32, f32)>> = poly
                            .holes
                            .iter()
                            .map(|h| project_ring_thinned(h, &proj, 0.75))
                            .filter(|h| h.len() >= 3)
                            .collect();
                        if let Some(g) = d2d.build_polygon_with_holes(&ext, &holes) {
                            unsafe {
                                d2d.dc_rt.FillGeometry(&g, &grad_brush, None);
                            }
                        }
                    }
                }
            }
        }
    }

    if sel_oblast_is_calm {
        for f in &data.oblasts {
            if f.is_special_city() || !f.bbox.intersects(&vis) || !is_neighbor_oblast(f) {
                continue;
            }
            let st = resolve_territory_status(f, statuses);
            let nb_col = match st {
                TerritoryStatus::Alert => crate::api::NearbyThreatKind::Red.accent_color(opts.light_mode),
                TerritoryStatus::PartialAlert => crate::api::NearbyThreatKind::Orange.accent_color(opts.light_mode),
                TerritoryStatus::Warning => crate::api::NearbyThreatKind::Yellow.accent_color(opts.light_mode),
                _ => continue,
            };
            set_col(&border_brush, nb_col);
            draw_feature_fill_and_stroke(d2d, f, &proj, 0.75, &fill_brush, &border_brush, 1.6, false, true);
        }
    }
    if let Some(sel_obl) = sel_oblast_feat {
        if sel_obl.bbox.intersects(&vis) {
            if sel_oblast_status == TerritoryStatus::Nearby {
                if let Some((start, end)) = nearby_grad_axis {
                    if let Some(grad_b) = d2d.linear_gradient_brush(
                        start,
                        end,
                        nearby_kind.accent_color(opts.light_mode),
                        pal.clear_sel_border,
                    ) {
                        for poly in &sel_obl.polygons {
                            let ext = project_ring_thinned(&poly.exterior, &proj, 0.75);
                            if ext.len() < 3 {
                                continue;
                            }
                            let holes: Vec<Vec<(f32, f32)>> = poly
                                .holes
                                .iter()
                                .map(|h| project_ring_thinned(h, &proj, 0.75))
                                .filter(|h| h.len() >= 3)
                                .collect();
                            if let Some(g) = d2d.build_polygon_with_holes(&ext, &holes) {
                                unsafe {
                                    d2d.dc_rt.DrawGeometry(&g, &grad_b, 2.0, Some(&d2d.round_stroke));
                                }
                            }
                        }
                    } else {
                        set_col(&border_brush, pal.clear_sel_border);
                        draw_feature_fill_and_stroke(d2d, sel_obl, &proj, 0.75, &fill_brush, &border_brush, 2.0, false, true);
                    }
                } else {
                    set_col(&border_brush, pal.clear_sel_border);
                    draw_feature_fill_and_stroke(d2d, sel_obl, &proj, 0.75, &fill_brush, &border_brush, 2.0, false, true);
                }
            } else {
                let col = match sel_oblast_status {
                    TerritoryStatus::Alert | TerritoryStatus::PartialAlert => pal.alert_sel_border,
                    TerritoryStatus::Warning => pal.warning_border,
                    TerritoryStatus::Nearby => unreachable!(),
                    TerritoryStatus::Uncertain => pal.uncertain_border,
                    TerritoryStatus::Clear => pal.clear_sel_border,
                    TerritoryStatus::NoData => pal.no_data_border,
                };
                set_col(&border_brush, col);
                draw_feature_fill_and_stroke(d2d, sel_obl, &proj, 0.75, &fill_brush, &border_brush, 2.0, false, true);
            }
        }
    }

    // --- 3. Distinct Selected District Highlight pass ---
    if let Some(did) = selected_district_id {
        if let Some(dfeat) = data.feature_by_id(did) {
            if dfeat.level == AdminLevel::District && dfeat.bbox.intersects(&vis) {
                set_col(&fill_brush, pal.sel_district_fill);
                set_col(&border_brush, pal.sel_district_border);
                draw_feature_fill_and_stroke(
                    d2d,
                    dfeat,
                    &proj,
                    0.75,
                    &fill_brush,
                    &border_brush,
                    2.1,
                    true,
                    true,
                );
            }
        }
    }

    // --- 4. Deferred priority outlines (selected & hovered on top) ---
    for f in deferred_sel {
        if selected_oblast_id == Some(f.id.as_str()) {
            continue;
        }
        let st = resolve_territory_status(f, statuses);
        let col = if f.level == AdminLevel::District {
            pal.sel_district_border
        } else {
            status_border_color(&pal, st, true)
        };
        set_col(&border_brush, col);
        draw_feature_fill_and_stroke(d2d, f, &proj, 0.70, &fill_brush, &border_brush, 2.0, false, true);
    }
    for f in deferred_hov {
        set_col(&border_brush, pal.hover_border);
        draw_feature_fill_and_stroke(d2d, f, &proj, 0.70, &fill_brush, &border_brush, 1.8, false, true);
    }

    // --- 4. City marker dots for special-status cities ---
    for f in &data.oblasts {
        if !f.is_special_city() {
            continue;
        }
        let show_dot = (active_level == AdminLevel::Oblast && proj.zoom < 1.65) || f.polygons.is_empty();
        if !show_dot {
            continue;
        }
        let (cx, cy) = proj.project(f.centroid.0, f.centroid.1);
        if cx < rect.left - 12.0 || cx > rect.right + 12.0 || cy < rect.top - 12.0 || cy > rect.bottom + 12.0 {
            continue;
        }
        let rad = city_marker_radius(false, f.widget_id.as_deref().unwrap_or(""));
        let st = resolve_territory_status(f, statuses);
        let is_sel = selected_id == Some(f.id.as_str())
            || selected_oblast_id == Some(f.id.as_str());
        let is_hov = hovered_id == Some(f.id.as_str());
        let mut fill = match st {
            TerritoryStatus::Alert => pal.alert_sel_fill,
            TerritoryStatus::PartialAlert => pal.partial_alert_fill,
            TerritoryStatus::Uncertain => pal.uncertain_border,
            TerritoryStatus::Warning => pal.warning_border,
            TerritoryStatus::Nearby => pal.nearby_border,
            TerritoryStatus::Clear if is_sel => pal.clear_sel_border,
            TerritoryStatus::Clear => pal.marker_calm,
            TerritoryStatus::NoData => pal.no_data_fill,
        };
        if is_hov {
            fill = if opts.light_mode {
                lighten(fill, 0.90)
            } else {
                lighten(fill, 1.22)
            };
        }
        let stroke = if is_sel {
            if opts.light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xf3f3f3, 1.0) }
        } else {
            pal.bg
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
            d2d.dc_rt.DrawEllipse(&el, &border_brush, if is_sel { 2.0 } else { 1.5 }, Some(&d2d.round_stroke));
        }
    }

    // --- 5. Territory labels with priority & greedy collision avoidance ---
    let mut labels_drawn = 0usize;
    if opts.show_labels {
        let mut candidates: Vec<LabelCandidate<'_>> = Vec::new();
        let active_slice = data.features_for_level(active_level);
        for f in active_slice {
            if !f.bbox.intersects(&vis) {
                continue;
            }
            let (lon, lat) = if f.widget_id.as_deref() == Some("rivne") && active_level == AdminLevel::Oblast {
                (f.centroid.0 + 0.18, f.centroid.1)
            } else {
                f.centroid
            };
            let (sx, sy) = proj.project(lon, lat);
            if sx < rect.left - 24.0 || sx > rect.right + 24.0 || sy < rect.top - 12.0 || sy > rect.bottom + 12.0 {
                continue;
            }
            let (x0, y1) = proj.project(f.bbox.min_lon, f.bbox.min_lat);
            let (x1, y0) = proj.project(f.bbox.max_lon, f.bbox.max_lat);
            let bw = (x1 - x0).abs();
            let bh = (y1 - y0).abs();
            let is_sel = selected_id == Some(f.id.as_str())
                || (f.level == AdminLevel::District && selected_district_id == Some(f.id.as_str()));
            let is_hov = hovered_id == Some(f.id.as_str());
            let min_ok = match active_level {
                AdminLevel::Oblast => true,
                AdminLevel::District => bw >= 32.0 && bh >= 13.0,
                AdminLevel::Hromada => bw >= 36.0 && bh >= 13.0,
            };
            if !min_ok && !is_sel && !is_hov {
                continue;
            }
            let st = resolve_territory_status(f, statuses);
            let tier = if is_sel {
                4
            } else if is_hov {
                3
            } else if matches!(st, TerritoryStatus::Alert | TerritoryStatus::PartialAlert | TerritoryStatus::Warning | TerritoryStatus::Uncertain) {
                2
            } else {
                1
            };
            candidates.push(LabelCandidate {
                feature: f,
                sx,
                sy,
                priority: (tier, (f.area_km2 * 100.0) as i64),
            });
        }
        // Always allow special cities like Kyiv to display when visible at District/Hromada LOD
        if active_level != AdminLevel::Oblast {
            for f in &data.oblasts {
                if !f.is_special_city() || !f.bbox.intersects(&vis) {
                    continue;
                }
                let (sx, sy) = proj.project(f.centroid.0, f.centroid.1);
                if sx >= rect.left && sx <= rect.right && sy >= rect.top && sy <= rect.bottom {
                    candidates.push(LabelCandidate {
                        feature: f,
                        sx,
                        sy,
                        priority: (2, (f.area_km2 * 100.0) as i64),
                    });
                }
            }
        }
        candidates.sort_by(|a, b| b.priority.cmp(&a.priority));

        let px = match active_level {
            AdminLevel::Oblast => {
                let base = if opts.include_neighbors { 9.0 } else { 10.0 };
                (base * (0.78 + 0.22 * proj.zoom.min(2.2))).round().clamp(7.5, 13.0) as f32
            }
            AdminLevel::District => (9.5 + (proj.zoom - 1.85).max(0.0) * 0.45).round().clamp(9.0, 12.0) as f32,
            AdminLevel::Hromada => (9.5 + (proj.zoom - 4.20).max(0.0) * 0.20).round().clamp(9.0, 11.5) as f32,
        };
        let l_tf = d2d.make_text_format(
            "Segoe UI",
            px,
            DWRITE_FONT_WEIGHT_MEDIUM,
            DWRITE_TEXT_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );
        let k_tf = d2d.make_text_format(
            "Segoe UI",
            (px + 1.0).min(13.5),
            DWRITE_FONT_WEIGHT_DEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
        );

        let mut placed: Vec<D2D_RECT_F> = Vec::with_capacity(candidates.len());
        for cand in candidates {
            let f = cand.feature;
            if active_level == AdminLevel::Oblast && f.widget_id.as_deref() == Some("sevastopol") {
                continue;
            }
            let text = f.display_short(opts.en);
            let char_count = text.chars().count().max(3) as f32;
            let lw = (char_count * px * 0.60 + 10.0).clamp(38.0, 140.0);
            let lh = px + 5.0;
            let is_kyiv_dot = f.widget_id.as_deref() == Some("kyiv_city")
                && ((active_level == AdminLevel::Oblast && proj.zoom < 1.65) || f.polygons.is_empty());
            let lrect = if is_kyiv_dot {
                rectf(cand.sx + 9.0, cand.sy - lh / 2.0, lw.max(44.0), lh)
            } else {
                rectf(cand.sx - lw / 2.0, cand.sy - lh / 2.0, lw, lh)
            };

            let skip_collision = cand.priority.0 >= 3
                || (active_level == AdminLevel::Oblast && data.uses_embedded_oblasts);
            if !skip_collision && placed.iter().any(|r| rects_overlap(*r, lrect)) {
                continue;
            }
            let st = resolve_territory_status(f, statuses);
            let is_sel = selected_id == Some(f.id.as_str())
                || (f.level == AdminLevel::District && selected_district_id == Some(f.id.as_str()));
            let on_alert = matches!(st, TerritoryStatus::Alert | TerritoryStatus::PartialAlert);
            let (fg, sh) = if on_alert {
                (pal.label_alert, pal.label_alert_shadow)
            } else if is_sel {
                (pal.label_sel, pal.label_shadow)
            } else {
                (pal.label_calm, pal.label_shadow)
            };
            let sh_rect = rectf(lrect.left + 1.0, lrect.top + 1.0, lw, lh);
            let tf = if is_kyiv_dot { &k_tf } else { &l_tf };
            d2d.draw_text(text, tf, sh_rect, sh);
            d2d.draw_text(text, tf, lrect, fg);
            placed.push(lrect);
            labels_drawn += 1;
        }
    }

    unsafe {
        d2d.dc_rt.PopAxisAlignedClip();
    }

    RenderStats {
        active_level,
        features_drawn,
        labels_drawn,
    }
}

// ============================================================================
// Lightweight single-level taskbar mini-map API (preserved for ui_pill.rs)
// ============================================================================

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
            if ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
                <= city_marker_radius(false, cid) + 4.5
            {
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

pub fn hit_test_neighbor_with_proj(
    px: f32,
    py: f32,
    proj: &MapProjection,
) -> Option<&'static NeighborRegion> {
    for nb in load_neighbor_data().regions.iter().rev() {
        if nb.rings.iter().any(|r| point_in_proj_ring(px, py, r, proj)) {
            return Some(nb);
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
    hit_test_neighbor_with_proj(px, py, &proj)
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
    states: Option<&HashMap<&'static str, crate::provider::TerritoryAlertState>>,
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
            d2d.dc_rt.PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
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

    if show_ext {
        draw_neighbor_backdrop(
            d2d,
            rect,
            &proj,
            &pal,
            &fill_brush,
            &border_brush,
            hovered_neighbor_id,
            en,
        );
    }

    let nbs: HashSet<&'static str> = neighbors_of(selected_region_id).iter().copied().collect();
    let sel_alert = *alerts.get(selected_region_id).unwrap_or(&false);

    let mini_calm_fill = if light_mode { Rgba::u8(0, 0, 0, 44) } else { Rgba::u8(255, 255, 255, 44) };
    let mini_calm_stroke = if light_mode { Rgba::u8(0, 0, 0, 56) } else { Rgba::u8(255, 255, 255, 46) };
    let mini_alert_fill = if light_mode { Rgba::hex(0xd93829, 1.0) } else { Rgba::hex(0xb83932, 1.0) };
    let mini_warning_fill = if light_mode { Rgba::hex(0xb7791f, 1.0) } else { Rgba::hex(0xf2c14e, 1.0) };
    let mini_sel_calm_fill = if light_mode { Rgba::hex(0x137333, 1.0) } else { Rgba::hex(0x56c288, 1.0) };

    let mut deferred: Vec<(&'static str, Vec<(f32, f32)>)> = Vec::new();
    for (rid, rings) in &load_map_geometry().polygons {
        let is_warning = states
            .and_then(|st| st.get(rid))
            .map(|s| *s == crate::provider::TerritoryAlertState::Warning)
            .unwrap_or(false);
        let is_alert = *alerts.get(rid).unwrap_or(&false);
        let is_selected = *rid == selected_region_id;
        let is_neighbor = nbs.contains(rid);
        let is_hovered = hovered_region_id == Some(*rid);

        let (mut fill, mut border, mut width): (Rgba, Rgba, f32) = if is_mini {
            if is_selected && is_warning {
                (
                    mini_warning_fill,
                    if light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xffffff, 1.0) },
                    0.8,
                )
            } else if is_selected && is_alert {
                (
                    if light_mode { Rgba::hex(0xc42b1c, 1.0) } else { Rgba::hex(0xff5252, 1.0) },
                    if light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xffffff, 1.0) },
                    0.8,
                )
            } else if is_warning {
                (
                    mini_warning_fill,
                    if light_mode { Rgba::u8(0, 0, 0, 62) } else { Rgba::u8(0, 0, 0, 92) },
                    0.35,
                )
            } else if is_neighbor && is_alert && !sel_alert {
                (
                    mini_alert_fill,
                    if light_mode { Rgba::hex(0xc25e1a, 1.0) } else { Rgba::hex(0xf29346, 1.0) },
                    0.7,
                )
            } else if is_alert {
                (
                    mini_alert_fill,
                    if light_mode { Rgba::u8(0, 0, 0, 62) } else { Rgba::u8(0, 0, 0, 92) },
                    0.35,
                )
            } else if is_selected {
                (
                    mini_sel_calm_fill,
                    if light_mode { Rgba::hex(0x0d5023, 1.0) } else { Rgba::hex(0xffffff, 1.0) },
                    0.65,
                )
            } else {
                (mini_calm_fill, mini_calm_stroke, 0.3)
            }
        } else if is_warning {
            (mini_warning_fill, mini_warning_fill, if is_selected { 1.9 } else { 0.85 })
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
            (
                if light_mode { Rgba::hex(0x171717, 1.0) } else { Rgba::hex(0xf3f3f3, 1.0) },
                if is_mini { 0.9 } else { 2.0 },
            )
        } else if is_neighbor && is_alert && !sel_alert {
            (pal.nearby_border, if is_mini { 0.8 } else { 1.7 })
        } else {
            (
                if is_mini && light_mode { Rgba::hex(0xf3f3f3, 1.0) } else { pal.bg },
                if is_mini { 0.6 } else { 1.6 },
            )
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

// ============================================================================
// Tests (API-independent synthetic GeoJSON + real Direct2D offscreen + geodata)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d2d::{D2dContext, LayeredSurface};

    const TEST_OBLASTS_GEOJSON: &str = r#"{
        "type": "FeatureCollection",
        "features": [
            {
                "type": "Feature",
                "properties": {
                    "id": "UA01",
                    "name_uk": "Тестова область",
                    "full_name_uk": "Тестова область",
                    "name_en": "Test Oblast",
                    "widget_id": "kyiv_oblast",
                    "category": "O"
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [
                        [[28.0, 48.0], [32.0, 48.0], [32.0, 51.0], [28.0, 51.0], [28.0, 48.0]],
                        [[29.5, 49.0], [30.5, 49.0], [30.5, 50.0], [29.5, 50.0], [29.5, 49.0]]
                    ]
                }
            },
            {
                "type": "Feature",
                "properties": {
                    "id": "UA02",
                    "name_uk": "м. Анклав",
                    "full_name_uk": "м. Анклав",
                    "name_en": "Enclave City",
                    "widget_id": "kyiv_city",
                    "category": "K"
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [
                        [[29.5, 49.0], [30.5, 49.0], [30.5, 50.0], [29.5, 50.0], [29.5, 49.0]]
                    ]
                }
            },
            {
                "type": "Feature",
                "properties": {
                    "id": "UA03",
                    "name_uk": "Східна область",
                    "full_name_uk": "Східна область",
                    "name_en": "East Oblast",
                    "category": "O"
                },
                "geometry": {
                    "type": "MultiPolygon",
                    "coordinates": [
                        [[[32.0, 48.0], [35.0, 48.0], [35.0, 51.0], [32.0, 51.0], [32.0, 48.0]]],
                        [[[35.2, 48.2], [36.0, 48.2], [36.0, 49.0], [35.2, 49.0], [35.2, 48.2]]]
                    ]
                }
            }
        ]
    }"#;

    const TEST_DISTRICTS_GEOJSON: &str = r#"{
        "type": "FeatureCollection",
        "features": [
            {
                "type": "Feature",
                "properties": {
                    "id": "UA0101",
                    "name_uk": "Західний район",
                    "name_en": "West Raion",
                    "parent_id": "UA01",
                    "oblast_id": "UA01"
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[28.0, 48.0], [30.0, 48.0], [30.0, 51.0], [28.0, 51.0], [28.0, 48.0]]]
                }
            },
            {
                "type": "Feature",
                "properties": {
                    "id": "UA0102",
                    "name_uk": "Східний район",
                    "name_en": "East Raion",
                    "parent_id": "UA01",
                    "oblast_id": "UA01"
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[30.0, 48.0], [32.0, 48.0], [32.0, 51.0], [30.0, 51.0], [30.0, 48.0]]]
                }
            },
            {
                "type": "Feature",
                "properties": {
                    "id": "UA0301",
                    "name_uk": "Прикордонний район",
                    "name_en": "Border Raion",
                    "parent_id": "UA03",
                    "oblast_id": "UA03"
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[32.0, 48.0], [35.0, 48.0], [35.0, 51.0], [32.0, 51.0], [32.0, 48.0]]]
                }
            }
        ]
    }"#;

    const TEST_HROMADAS_GEOJSON: &str = r#"{
        "type": "FeatureCollection",
        "features": [
            {
                "type": "Feature",
                "properties": {
                    "id": "UA010101",
                    "name_uk": "Північна громада",
                    "name_en": "North Hromada",
                    "parent_id": "UA0101",
                    "district_id": "UA0101",
                    "oblast_id": "UA01"
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[28.0, 49.5], [30.0, 49.5], [30.0, 51.0], [28.0, 51.0], [28.0, 49.5]]]
                }
            },
            {
                "type": "Feature",
                "properties": {
                    "id": "UA010102",
                    "name_uk": "Південна громада",
                    "name_en": "South Hromada",
                    "parent_id": "UA0101",
                    "district_id": "UA0101",
                    "oblast_id": "UA01"
                },
                "geometry": {
                    "type": "Polygon",
                    "coordinates": [[[28.0, 48.0], [30.0, 48.0], [30.0, 49.5], [28.0, 49.5], [28.0, 48.0]]]
                }
            }
        ]
    }"#;

    fn rgb_key(c: Rgba) -> (u8, u8, u8) {
        (
            (c.r * 255.0).round() as u8,
            (c.g * 255.0).round() as u8,
            (c.b * 255.0).round() as u8,
        )
    }

    #[test]
    fn test_multilevel_synthetic_geojson_api_independent() {
        let data = MultiLevelMapData::from_geojson_strs(
            Some(TEST_OBLASTS_GEOJSON),
            Some(TEST_DISTRICTS_GEOJSON),
            Some(TEST_HROMADAS_GEOJSON),
            None,
        )
        .expect("synthetic geojson parse");

        assert_eq!(data.oblasts.len(), 3);
        assert_eq!(data.districts.len(), 3);
        assert_eq!(data.hromadas.len(), 2);
        assert_eq!(data.feature_by_id("UA01").unwrap().polygons[0].holes.len(), 1);
        assert_eq!(data.feature_by_id("UA03").unwrap().polygons.len(), 2);

        // Automatic LOD switching by zoom
        let th = LodThresholds::default();
        assert_eq!(data.active_level_for_zoom(1.0, th, LodMode::Auto), AdminLevel::Oblast);
        assert_eq!(data.active_level_for_zoom(2.2, th, LodMode::Auto), AdminLevel::District);
        assert_eq!(data.active_level_for_zoom(5.0, th, LodMode::Auto), AdminLevel::Hromada);
        assert_eq!(data.active_level_for_zoom(1.0, th, LodMode::Fixed(AdminLevel::Hromada)), AdminLevel::Hromada);

        // Projection pan/zoom round-trip
        let rect = rectf(0.0, 0.0, 640.0, 400.0);
        let proj = MapProjection::from_bounds(data.bounds, rect, 10.0, false, 2.3, 18.0, -14.0);
        let (sx, sy) = proj.project(30.25, 49.75);
        let (lon, lat) = proj.unproject(sx, sy);
        assert!((lon - 30.25).abs() < 1e-4);
        assert!((lat - 49.75).abs() < 1e-4);

        // Hole exclusion on UA01 and hit on enclave UA02
        let ua01 = data.feature_by_id("UA01").unwrap();
        assert!(!ua01.polygons[0].contains_point(30.0, 49.5));
        assert!(ua01.polygons[0].contains_point(28.5, 48.5));

        let proj1 = MapProjection::from_bounds(data.bounds, rect, 8.0, false, 1.0, 0.0, 0.0);
        let (ex, ey) = proj1.project(30.0, 49.5);
        assert_eq!(hit_test_multilevel(&data, ex, ey, &proj1, AdminLevel::Oblast).unwrap().id, "UA02");
        let (ix, iy) = proj1.project(35.6, 48.6);
        assert_eq!(hit_test_multilevel(&data, ix, iy, &proj1, AdminLevel::Oblast).unwrap().id, "UA03");

        // District hit test
        let (dx, dy) = proj1.project(28.5, 48.5);
        assert_eq!(hit_test_multilevel(&data, dx, dy, &proj1, AdminLevel::District).unwrap().id, "UA0101");

        // Hromada hit test + fallback to district where hromadas don't exist
        let (hx, hy) = proj1.project(28.5, 50.2);
        assert_eq!(hit_test_multilevel(&data, hx, hy, &proj1, AdminLevel::Hromada).unwrap().id, "UA010101");
        let (fx, fy) = proj1.project(33.5, 49.5);
        assert_eq!(hit_test_multilevel(&data, fx, fy, &proj1, AdminLevel::Hromada).unwrap().id, "UA0301");

        // Selection & distinct selected-district state
        let mut inter = MapInteractionState::default();
        assert!(inter.select_territory(&data, "UA010101"));
        assert_eq!(inter.selected_territory_id.as_deref(), Some("UA010101"));
        assert_eq!(inter.selected_district_id.as_deref(), Some("UA0101"));
        assert_eq!(inter.selected_oblast_id.as_deref(), Some("UA01"));
        assert!(inter.select_territory(&data, "UA01"));
        assert_eq!(inter.selected_district_id, None);
        assert!(inter.select_territory(&data, "UA0102"));
        assert_eq!(inter.selected_district_id.as_deref(), Some("UA0102"));

        // Distinct status colors in both Dark and Light palettes
        for pal in [DARK_MULTILEVEL_PAL, LIGHT_MULTILEVEL_PAL] {
            let mut cols = HashSet::new();
            for st in [
                TerritoryStatus::Clear,
                TerritoryStatus::Nearby,
                TerritoryStatus::Warning,
                TerritoryStatus::PartialAlert,
                TerritoryStatus::Alert,
                TerritoryStatus::Uncertain,
                TerritoryStatus::NoData,
            ] {
                assert!(cols.insert(rgb_key(status_fill_color(&pal, st, false))), "duplicate fill for {st:?}");
            }
            assert!(!cols.contains(&rgb_key(pal.sel_district_border)));
        }
    }

    #[test]
    fn test_offscreen_direct2d_renders_all_three_levels_dark_and_light() {
        let data = MultiLevelMapData::from_geojson_strs(
            Some(TEST_OBLASTS_GEOJSON),
            Some(TEST_DISTRICTS_GEOJSON),
            Some(TEST_HROMADAS_GEOJSON),
            None,
        )
        .expect("parse synthetic");

        let d2d = D2dContext::new().expect("D2D context");
        let mut surf = LayeredSurface::new();
        assert!(surf.ensure(420, 260));
        let rect = rectf(0.0, 0.0, 420.0, 260.0);

        let mut statuses = HashMap::new();
        statuses.insert("UA01".to_string(), TerritoryStatus::Nearby);
        statuses.insert("UA02".to_string(), TerritoryStatus::Alert);
        statuses.insert("UA03".to_string(), TerritoryStatus::NoData);
        statuses.insert("UA0101".to_string(), TerritoryStatus::PartialAlert);
        statuses.insert("UA0102".to_string(), TerritoryStatus::Clear);
        statuses.insert("UA010101".to_string(), TerritoryStatus::Alert);
        statuses.insert("UA010102".to_string(), TerritoryStatus::Clear);

        let mut inter = MapInteractionState::default();
        inter.select_territory(&data, "UA010101");
        inter.hovered_id = Some("UA010102".to_string());

        let render_one = |s: &mut LayeredSurface, opts: MapRenderOptions| -> (RenderStats, Vec<u8>) {
            assert!(s.begin_draw(&d2d, 1.0));
            let stats = draw_multilevel_map(&d2d, rect, &data, &statuses, &inter, &opts);
            unsafe {
                let _ = d2d.dc_rt.EndDraw(None, None);
            }
            let px = s.copy_bgra_pixels().expect("bgra pixels");
            (stats, px)
        };

        // Compute pan offsets that center UA0101 (lon 29.0, lat 49.5) at high zoom
        let base_p = MapProjection::from_bounds(data.bounds, rect, 4.0, false, 5.0, 0.0, 0.0);
        let (hx, hy) = base_p.project(29.0, 49.5);
        let pan_x_h = (210.0 - hx) as f64;
        let pan_y_h = (130.0 - hy) as f64;

        let (st_obl, px_obl_dark) = render_one(
            &mut surf,
            MapRenderOptions { zoom: 1.0, light_mode: false, ..Default::default() },
        );
        let (st_dist, px_dist_dark) = render_one(
            &mut surf,
            MapRenderOptions { zoom: 2.5, light_mode: false, pan_x: 20.0, pan_y: 8.0, ..Default::default() },
        );
        let (st_hrom, px_hrom_dark) = render_one(
            &mut surf,
            MapRenderOptions { zoom: 5.0, light_mode: false, pan_x: pan_x_h, pan_y: pan_y_h, ..Default::default() },
        );
        let (st_hrom_light, px_hrom_light) = render_one(
            &mut surf,
            MapRenderOptions { zoom: 5.0, light_mode: true, pan_x: pan_x_h, pan_y: pan_y_h, ..Default::default() },
        );

        assert_eq!(st_obl.active_level, AdminLevel::Oblast);
        assert_eq!(st_dist.active_level, AdminLevel::District);
        assert_eq!(st_hrom.active_level, AdminLevel::Hromada);
        assert_eq!(st_hrom_light.active_level, AdminLevel::Hromada);
        assert!(st_obl.features_drawn > 0 && st_obl.labels_drawn > 0);
        assert!(st_dist.features_drawn > 0 && st_dist.labels_drawn > 0);
        assert!(st_hrom.features_drawn > 0);
        assert_ne!(px_obl_dark, px_dist_dark);
        assert_ne!(px_dist_dark, px_hrom_dark);
        assert_ne!(px_hrom_dark, px_hrom_light);
        assert!(px_obl_dark.iter().any(|&b| b != 0));
    }

    #[test]
    fn test_real_geodata_loading_lod_and_hit_testing() {
        let Some(dir) = MultiLevelMapData::discover_geodata_dir() else {
            return;
        };
        let (t1, t2, t3) = DEFAULT_SIMPLIFY_TOLERANCES;
        let data = MultiLevelMapData::from_geojson_files(
            Some(&dir.join("oblasts.geojson")),
            Some(&dir.join("districts.geojson")),
            Some(&dir.join("hromadas.geojson")),
            Some((t1, t2, t3)),
        )
        .expect("load real geodata");

        assert_eq!(data.oblasts.len(), 27);
        assert_eq!(data.districts.len(), 136);
        assert_eq!(data.hromadas.len(), 1469);
        assert!(data.total_vertices(AdminLevel::Hromada) < 300_000);

        let rect = rectf(0.0, 0.0, 658.0, 398.0);
        let proj = MapProjection::from_bounds(data.bounds, rect, 2.0, true, 5.0, 0.0, 0.0);

        // Kyiv City hit
        let (kx, ky) = proj.project(30.5234, 50.4501);
        let kh = hit_test_multilevel(&data, kx, ky, &proj, AdminLevel::Oblast).unwrap();
        assert_eq!(kh.widget_id.as_deref(), Some("kyiv_city"));

        // Lviv hit across all 3 levels
        let (lx, ly) = proj.project(24.0297, 49.8397);
        assert_eq!(hit_test_multilevel(&data, lx, ly, &proj, AdminLevel::Oblast).unwrap().widget_id.as_deref(), Some("lviv"));
        assert_eq!(hit_test_multilevel(&data, lx, ly, &proj, AdminLevel::District).unwrap().level, AdminLevel::District);
        assert_eq!(hit_test_multilevel(&data, lx, ly, &proj, AdminLevel::Hromada).unwrap().level, AdminLevel::Hromada);

        // Crimea fallback at Hromada LOD (no fabricated Crimea hromadas -> returns District)
        let (cx, cy) = proj.project(34.45, 45.75);
        let ch = hit_test_multilevel(&data, cx, cy, &proj, AdminLevel::Hromada).unwrap();
        assert_eq!(ch.level, AdminLevel::District);
        assert_eq!(ch.oblast_id.as_deref(), Some("UA01000000000013043"));
        // Hole inside Simferopol district OSM polygon falls back cleanly to AR Crimea oblast
        let (sx, sy) = proj.project(34.1024, 44.9521);
        let sh = hit_test_multilevel(&data, sx, sy, &proj, AdminLevel::Hromada).unwrap();
        assert_eq!(sh.level, AdminLevel::Oblast);
        assert_eq!(sh.id, "UA01000000000013043");

        // Embedded land-only oblasts share canonical KATOTTG IDs with districts.geojson
        let mut emb = MultiLevelMapData::from_embedded_oblasts();
        assert_eq!(emb.oblasts.len(), 27);
        assert!(emb.uses_embedded_oblasts);
        emb.load_level_from_file(AdminLevel::District, &dir.join("districts.geojson"), Some(t2))
            .expect("load districts onto embedded oblasts");
        for d in &emb.districts {
            let oid = d.oblast_id.as_deref().expect("district oblast_id");
            assert!(emb.feature_by_id(oid).is_some(), "missing oblast KATOTTG {oid}");
        }
    }

    #[test]
    fn test_sub_oblast_district_overview_colors_only_alerted_raions() {
        let data = MultiLevelMapData::from_geojson_strs(
            Some(TEST_OBLASTS_GEOJSON),
            Some(TEST_DISTRICTS_GEOJSON),
            Some(TEST_HROMADAS_GEOJSON),
            None,
        )
        .expect("parse synthetic");

        let d2d = D2dContext::new().expect("D2D context");
        let mut surf = LayeredSurface::new();
        assert!(surf.ensure(360, 220));
        let rect = rectf(0.0, 0.0, 360.0, 220.0);

        // Partial oblast alert: UA0101 is Alert while sibling UA0102 stays Clear
        let mut statuses = HashMap::new();
        statuses.insert("UA01".to_string(), TerritoryStatus::PartialAlert);
        statuses.insert("UA0101".to_string(), TerritoryStatus::Alert);
        statuses.insert("UA0102".to_string(), TerritoryStatus::Clear);
        statuses.insert("UA0301".to_string(), TerritoryStatus::Clear);

        let inter = MapInteractionState::default();
        assert!(surf.begin_draw(&d2d, 1.0));
        let st_ov = draw_multilevel_map(
            &d2d,
            rect,
            &data,
            &statuses,
            &inter,
            &MapRenderOptions { zoom: 1.0, show_district_overview: true, ..Default::default() },
        );
        unsafe { let _ = d2d.dc_rt.EndDraw(None, None); }
        let px_ov = surf.copy_bgra_pixels().unwrap();

        assert!(surf.begin_draw(&d2d, 1.0));
        let _st_off = draw_multilevel_map(
            &d2d,
            rect,
            &data,
            &statuses,
            &inter,
            &MapRenderOptions { zoom: 1.0, show_district_overview: false, ..Default::default() },
        );
        unsafe { let _ = d2d.dc_rt.EndDraw(None, None); }
        let px_off = surf.copy_bgra_pixels().unwrap();

        assert_eq!(st_ov.active_level, AdminLevel::Oblast);
        assert!(st_ov.features_drawn >= 3);
        assert_ne!(px_ov, px_off, "district overview must render differently from whole-oblast fill");
    }

    #[test]
    fn test_offscreen_direct2d_renders_map_overlays_and_multidpi() {
        let data = MultiLevelMapData::from_geojson_strs(
            Some(TEST_OBLASTS_GEOJSON),
            Some(TEST_DISTRICTS_GEOJSON),
            None,
            None,
        )
        .expect("parse synthetic");

        let d2d = D2dContext::new().expect("D2D context");
        let mut surf = LayeredSurface::new();
        let rect = rectf(0.0, 0.0, 320.0, 200.0);
        let items = vec![
            MapOverlayItem {
                territory_id: "UA0101".to_string(),
                category: crate::threat_categories::ThreatCategoryId::Shahed,
                unread_count: 2,
                age_label: "2 хв".to_string(),
                intercepted_recent: false,
            },
            MapOverlayItem {
                territory_id: "UA0102".to_string(),
                category: crate::threat_categories::ThreatCategoryId::Ballistic,
                unread_count: 0,
                age_label: String::new(),
                intercepted_recent: true,
            },
        ];
        let shelters = vec![ShelterPoint { lat: 49.5, lon: 29.0, name: "Shelter".to_string(), address: String::new(), source: String::new() }];

        for dpr in [1.0f32, 1.25f32, 1.5f32] {
            let pw = (320.0 * dpr).round() as i32;
            let ph = (200.0 * dpr).round() as i32;
            assert!(surf.ensure(pw, ph));
            assert!(surf.begin_draw(&d2d, dpr));
            let proj = MapProjection::from_bounds(data.bounds, rect, 4.0, false, 1.0, 0.0, 0.0);
            draw_map_overlays(
                &d2d,
                rect,
                &data,
                &proj,
                "kyiv_oblast",
                Some("UA0101"),
                &items,
                &shelters,
                true,
                false,
            );
            unsafe { let _ = d2d.dc_rt.EndDraw(None, None); }
            let px = surf.copy_bgra_pixels().unwrap();
            assert!(px.iter().any(|&b| b != 0));
        }

        // Verify home marker moves with selected district/territory
        assert!(surf.ensure(320, 200));
        let proj = MapProjection::from_bounds(data.bounds, rect, 4.0, false, 1.0, 0.0, 0.0);
        assert!(surf.begin_draw(&d2d, 1.0));
        draw_map_overlays(&d2d, rect, &data, &proj, "kyiv_oblast", Some("UA0101"), &[], &[], false, false);
        unsafe { let _ = d2d.dc_rt.EndDraw(None, None); }
        let px_d1 = surf.copy_bgra_pixels().unwrap();

        assert!(surf.begin_draw(&d2d, 1.0));
        draw_map_overlays(&d2d, rect, &data, &proj, "kyiv_oblast", Some("UA0102"), &[], &[], false, false);
        unsafe { let _ = d2d.dc_rt.EndDraw(None, None); }
        let px_d2 = surf.copy_bgra_pixels().unwrap();
        assert_ne!(px_d1, px_d2, "home marker must track the selected district");
    }

    #[test]
    fn test_load_local_shelters_json_geojson_and_real_geodata() {
        let tmp = std::env::temp_dir();
        let p_arr = tmp.join("tryvoga_test_shelters_arr.json");
        let arr_json = r#"[
            {"lat": 50.45, "lon": 30.52, "name": "Test A", "address": "Kyiv, Main 1"},
            {"lat": 999.0, "lon": 30.52, "name": "Bad"}
        ]"#;
        fs::write(&p_arr, arr_json).unwrap();
        let loaded_arr = load_local_shelters(&p_arr);
        let _ = fs::remove_file(&p_arr);
        assert_eq!(loaded_arr.len(), 1);
        assert_eq!(loaded_arr[0].name, "Test A");
        assert_eq!(loaded_arr[0].address, "Kyiv, Main 1");

        let p_geo = tmp.join("tryvoga_test_shelters_geo.geojson");
        let geo_json = r#"{
            "type": "FeatureCollection",
            "features": [
                {
                    "type": "Feature",
                    "geometry": {"type": "Point", "coordinates": [26.25, 50.62]},
                    "properties": {"name": "Укриття №1", "addr:city": "Рівне", "addr:street": "Соборна", "addr:housenumber": "10"}
                },
                {
                    "type": "Feature",
                    "geometry": {"type": "Point", "coordinates": [200.0, 50.0]},
                    "properties": {"name": "Invalid"}
                }
            ]
        }"#;
        fs::write(&p_geo, geo_json).unwrap();
        let loaded_geo = load_local_shelters(&p_geo);
        let _ = fs::remove_file(&p_geo);
        assert_eq!(loaded_geo.len(), 1);
        assert_eq!(loaded_geo[0].name, "Укриття №1");
        assert_eq!(loaded_geo[0].address, "Рівне, Соборна, 10");

        let rect = rectf(0.0, 0.0, 640.0, 400.0);
        let proj = MapProjection::from_bounds(GeoBBox::new(22.0, 44.0, 40.5, 52.5), rect, 4.0, false, 1.0, 0.0, 0.0);
        let (sx, sy) = proj.project(26.25, 50.62);
        assert!(hit_test_shelter(&loaded_geo, sx + 3.0, sy - 2.0, &proj, 9.0).is_some());
        assert!(hit_test_shelter(&loaded_geo, sx + 40.0, sy + 40.0, &proj, 9.0).is_none());

        if let Some(dir) = MultiLevelMapData::discover_geodata_dir() {
            let p_real = dir.join("shelters.json");
            if p_real.is_file() {
                let real = load_local_shelters(&p_real);
                let (t1, t2, _t3) = DEFAULT_SIMPLIFY_TOLERANCES;
                let mut data = MultiLevelMapData::new();
                let _ = data.load_unified_oblasts_and_districts(
                    &dir.join("oblasts.geojson"),
                    &dir.join("districts.geojson"),
                    (t1, t2),
                );
                assert!(data.contains_ukraine_point(30.52, 50.45), "Kyiv must be inside Ukraine");
                assert!(!data.contains_ukraine_point(26.25, 47.65), "Suceava (Romania) must be outside Ukraine");
                let outside: Vec<&ShelterPoint> = real
                    .iter()
                    .filter(|sh| !data.contains_ukraine_point(sh.lon, sh.lat))
                    .collect();
                assert!(
                    outside.is_empty(),
                    "found {} shelters outside Ukraine borders (first: {:?})",
                    outside.len(),
                    outside.first()
                );
                assert!(
                    !real.iter().any(|sh| sh.name.contains("Гђ") || sh.address.contains("Гђ")),
                    "found UTF-8 mojibake in shelters.json"
                );
                assert!(real.len() >= 100, "expected >=100 verified Ukrainian shelters, got {}", real.len());
            }
        }
    }

    #[test]
    fn test_dissolved_oblasts_from_real_districts_are_land_only_and_aligned() {
        let Some(dir) = MultiLevelMapData::discover_geodata_dir() else {
            return;
        };
        let (t1, t2, _t3) = DEFAULT_SIMPLIFY_TOLERANCES;
        let mut data = MultiLevelMapData::new();
        let (ob_cnt, di_cnt) = data
            .load_unified_oblasts_and_districts(
                &dir.join("oblasts.geojson"),
                &dir.join("districts.geojson"),
                (t1, t2),
            )
            .expect("load unified oblasts and districts");

        assert!(!data.uses_embedded_oblasts);
        assert_eq!(ob_cnt, 27);
        assert_eq!(di_cnt, 136);
        assert_eq!(data.oblasts.len(), 27);
        assert_eq!(data.districts.len(), 136);

        let crimea = data
            .feature_by_id("UA01000000000013043")
            .expect("AR Crimea");
        assert!(
            crimea.polygons.iter().all(|p| p.holes.is_empty()),
            "dissolved AR Crimea must have no inner holes"
        );
        assert!(
            crimea.bbox.min_lat >= 44.38,
            "AR Crimea must be land-only, got min_lat={}",
            crimea.bbox.min_lat
        );

        let odesa = data.feature_by_id("UA51000000000030770").expect("Odesa");
        assert!(
            odesa.bbox.min_lat >= 45.19,
            "Odesa must be land-only, got min_lat={}",
            odesa.bbox.min_lat
        );

        let zaporizhzhia = data
            .feature_by_id("UA23000000000064947")
            .expect("Zaporizhzhia");
        assert!(
            zaporizhzhia.bbox.min_lat >= 46.25,
            "Zaporizhzhia must be land-only, got min_lat={}",
            zaporizhzhia.bbox.min_lat
        );

        let rect = rectf(0.0, 0.0, 658.0, 398.0);
        let proj = MapProjection::from_bounds(data.bounds, rect, 2.0, true, 5.0, 0.0, 0.0);
        let (sx, sy) = proj.project(34.1024, 44.9521);
        let sh = hit_test_multilevel(&data, sx, sy, &proj, AdminLevel::District).unwrap();
        assert_eq!(sh.level, AdminLevel::Oblast);
        assert_eq!(sh.id, "UA01000000000013043");
    }

    #[test]
    fn test_selected_oblast_clear_and_nearby_highlight_in_district_overview() {
        let data = MultiLevelMapData::from_geojson_strs(
            Some(TEST_OBLASTS_GEOJSON),
            Some(TEST_DISTRICTS_GEOJSON),
            Some(TEST_HROMADAS_GEOJSON),
            None,
        )
        .expect("parse synthetic");

        let d1 = data.feature_by_id("UA0101").expect("UA0101");
        let mut nearby_statuses = HashMap::new();
        nearby_statuses.insert("UA01".to_string(), TerritoryStatus::Nearby);
        nearby_statuses.insert("UA0101".to_string(), TerritoryStatus::Clear);
        nearby_statuses.insert("UA0102".to_string(), TerritoryStatus::Clear);
        nearby_statuses.insert("UA03".to_string(), TerritoryStatus::Alert);
        nearby_statuses.insert("UA0301".to_string(), TerritoryStatus::Alert);
        assert_eq!(
            resolve_territory_status(d1, &nearby_statuses),
            TerritoryStatus::Nearby
        );

        let d2d = D2dContext::new().expect("D2D context");
        let mut surf = LayeredSurface::new();
        assert!(surf.ensure(360, 220));
        let rect = rectf(0.0, 0.0, 360.0, 220.0);

        let mut clear_statuses = HashMap::new();
        clear_statuses.insert("UA01".to_string(), TerritoryStatus::Clear);
        clear_statuses.insert("UA0101".to_string(), TerritoryStatus::Clear);
        clear_statuses.insert("UA0102".to_string(), TerritoryStatus::Clear);
        clear_statuses.insert("UA03".to_string(), TerritoryStatus::Clear);
        clear_statuses.insert("UA0301".to_string(), TerritoryStatus::Clear);

        let render_px = |s: &mut LayeredSurface,
                         st: &HashMap<String, TerritoryStatus>,
                         inter: &MapInteractionState| {
            assert!(s.begin_draw(&d2d, 1.0));
            let _ = draw_multilevel_map(
                &d2d,
                rect,
                &data,
                st,
                inter,
                &MapRenderOptions {
                    zoom: 1.0,
                    show_district_overview: true,
                    ..Default::default()
                },
            );
            unsafe {
                let _ = d2d.dc_rt.EndDraw(None, None);
            }
            s.copy_bgra_pixels().unwrap()
        };

        let inter_none = MapInteractionState::default();
        let mut inter_sel = MapInteractionState::default();
        inter_sel.select_territory(&data, "UA01");

        let px_unselected = render_px(&mut surf, &clear_statuses, &inter_none);
        let px_clear_sel = render_px(&mut surf, &clear_statuses, &inter_sel);
        let px_nearby_sel = render_px(&mut surf, &nearby_statuses, &inter_sel);

        assert_ne!(
            px_unselected, px_clear_sel,
            "selecting a Clear oblast must highlight its fill and border"
        );
        assert_ne!(
            px_clear_sel, px_nearby_sel,
            "Nearby oblast highlight must render distinctly from Clear"
        );
    }
}
