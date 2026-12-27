use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const OBLASTS_JSON: &str = include_str!("../data/ukraine_oblasts.json");
const NEIGHBORS_JSON: &str = include_str!("../data/neighbor_regions.json");

#[derive(Debug, Clone)]
pub struct RegionInfo {
    pub id: &'static str,
    pub name_uk: &'static str,
    pub short_name: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub is_city_marker: bool,
    pub aliases: &'static [&'static str],
}

pub const REGIONS: &[RegionInfo] = &[
    RegionInfo {
        id: "kyiv_city",
        name_uk: "м. Київ",
        short_name: "Київ",
        lat: 50.4501,
        lon: 30.5234,
        is_city_marker: true,
        aliases: &["м. київ", "київ", "місто київ", "kyiv", "kyiv city", "kiev"],
    },
    RegionInfo {
        id: "kyiv_oblast",
        name_uk: "Київська область",
        short_name: "Київщина",
        lat: 49.88,
        lon: 30.22,
        is_city_marker: false,
        aliases: &["київська область", "київська", "kyiv oblast", "kyivska oblast", "kiev oblast"],
    },
    RegionInfo {
        id: "vinnytsia",
        name_uk: "Вінницька область",
        short_name: "Вінниця",
        lat: 48.92,
        lon: 28.48,
        is_city_marker: false,
        aliases: &["вінницька область", "вінницька", "vinnytsia oblast", "vinnytska oblast", "vinnytsia"],
    },
    RegionInfo {
        id: "volyn",
        name_uk: "Волинська область",
        short_name: "Волинь",
        lat: 51.03,
        lon: 25.00,
        is_city_marker: false,
        aliases: &["волинська область", "волинська", "volyn oblast", "volynska oblast", "volyn"],
    },
    RegionInfo {
        id: "dnipro",
        name_uk: "Дніпропетровська область",
        short_name: "Дніпро",
        lat: 48.37,
        lon: 34.90,
        is_city_marker: false,
        aliases: &["дніпропетровська область", "дніпропетровська", "dnipropetrovsk oblast", "dnipropetrovska oblast", "dnipro"],
    },
    RegionInfo {
        id: "donetsk",
        name_uk: "Донецька область",
        short_name: "Донецьк",
        lat: 48.10,
        lon: 37.65,
        is_city_marker: false,
        aliases: &["донецька область", "донецька", "donetsk oblast", "donetska oblast", "donetsk"],
    },
    RegionInfo {
        id: "zhytomyr",
        name_uk: "Житомирська область",
        short_name: "Житомир",
        lat: 50.62,
        lon: 28.40,
        is_city_marker: false,
        aliases: &["житомирська область", "житомирська", "zhytomyr oblast", "zhytomyrska oblast", "zhytomyr"],
    },
    RegionInfo {
        id: "zakarpattia",
        name_uk: "Закарпатська область",
        short_name: "Закарп.",
        lat: 48.42,
        lon: 23.15,
        is_city_marker: false,
        aliases: &["закарпатська область", "закарпатська", "zakarpattia oblast", "zakarpatska oblast", "zakarpattia"],
    },
    RegionInfo {
        id: "zaporizhzhia",
        name_uk: "Запорізька область",
        short_name: "Запоріж.",
        lat: 47.30,
        lon: 35.65,
        is_city_marker: false,
        aliases: &["запорізька область", "запорізька", "zaporizhzhia oblast", "zaporizhia oblast", "zaporizka oblast", "zaporizhzhia"],
    },
    RegionInfo {
        id: "ivano_frankivsk",
        name_uk: "Івано-Франківська область",
        short_name: "Ів.-Фр.",
        lat: 48.72,
        lon: 24.65,
        is_city_marker: false,
        aliases: &["івано-франківська область", "івано-франківська", "ivano-frankivsk oblast", "ivano-frankivska oblast", "ivano-frankivsk"],
    },
    RegionInfo {
        id: "kirovohrad",
        name_uk: "Кіровоградська область",
        short_name: "Кропивн.",
        lat: 48.42,
        lon: 32.00,
        is_city_marker: false,
        aliases: &["кіровоградська область", "кіровоградська", "kirovohrad oblast", "kirovohradska oblast", "kirovohrad"],
    },
    RegionInfo {
        id: "luhansk",
        name_uk: "Луганська область",
        short_name: "Луганськ",
        lat: 48.95,
        lon: 39.00,
        is_city_marker: false,
        aliases: &["луганська область", "луганська", "luhansk oblast", "luhanska oblast", "luhansk"],
    },
    RegionInfo {
        id: "lviv",
        name_uk: "Львівська область",
        short_name: "Львів",
        lat: 49.72,
        lon: 23.95,
        is_city_marker: false,
        aliases: &["львівська область", "львівська", "lviv oblast", "lvivska oblast", "lviv"],
    },
    RegionInfo {
        id: "mykolaiv",
        name_uk: "Миколаївська область",
        short_name: "Миколаїв",
        lat: 47.42,
        lon: 31.95,
        is_city_marker: false,
        aliases: &["миколаївська область", "миколаївська", "mykolaiv oblast", "mykolaivska oblast", "mykolaiv"],
    },
    RegionInfo {
        id: "odesa",
        name_uk: "Одеська область",
        short_name: "Одеса",
        lat: 46.85,
        lon: 30.05,
        is_city_marker: false,
        aliases: &["одеська область", "одеська", "odesa oblast", "odeska oblast", "odessa oblast", "odesa", "odessa"],
    },
    RegionInfo {
        id: "poltava",
        name_uk: "Полтавська область",
        short_name: "Полтава",
        lat: 49.62,
        lon: 34.05,
        is_city_marker: false,
        aliases: &["полтавська область", "полтавська", "poltava oblast", "poltavska oblast", "poltava"],
    },
    RegionInfo {
        id: "rivne",
        name_uk: "Рівненська область",
        short_name: "Рівне",
        lat: 50.95,
        lon: 26.35,
        is_city_marker: false,
        aliases: &["рівненська область", "рівненська", "rivne oblast", "rivnenska oblast", "rivne"],
    },
    RegionInfo {
        id: "sumy",
        name_uk: "Сумська область",
        short_name: "Суми",
        lat: 51.15,
        lon: 34.35,
        is_city_marker: false,
        aliases: &["сумська область", "сумська", "sumy oblast", "sumska oblast", "sumy"],
    },
    RegionInfo {
        id: "ternopil",
        name_uk: "Тернопільська область",
        short_name: "Терноп.",
        lat: 49.40,
        lon: 25.60,
        is_city_marker: false,
        aliases: &["тернопільська область", "тернопільська", "ternopil oblast", "ternopilska oblast", "ternopil"],
    },
    RegionInfo {
        id: "kharkiv",
        name_uk: "Харківська область",
        short_name: "Харків",
        lat: 49.62,
        lon: 36.35,
        is_city_marker: false,
        aliases: &["харківська область", "харківська", "kharkiv oblast", "kharkivska oblast", "kharkiv"],
    },
    RegionInfo {
        id: "kherson",
        name_uk: "Херсонська область",
        short_name: "Херсон",
        lat: 46.65,
        lon: 33.25,
        is_city_marker: false,
        aliases: &["херсонська область", "херсонська", "kherson oblast", "khersonska oblast", "kherson"],
    },
    RegionInfo {
        id: "khmelnytskyi",
        name_uk: "Хмельницька область",
        short_name: "Хмельн.",
        lat: 49.55,
        lon: 27.00,
        is_city_marker: false,
        aliases: &["хмельницька область", "хмельницька", "khmelnytskyi oblast", "khmelnytska oblast", "khmelnytskyi"],
    },
    RegionInfo {
        id: "cherkasy",
        name_uk: "Черкаська область",
        short_name: "Черкаси",
        lat: 49.25,
        lon: 31.40,
        is_city_marker: false,
        aliases: &["черкаська область", "черкаська", "cherkasy oblast", "cherkaska oblast", "cherkasy"],
    },
    RegionInfo {
        id: "chernivtsi",
        name_uk: "Чернівецька область",
        short_name: "Чернівці",
        lat: 48.28,
        lon: 25.95,
        is_city_marker: false,
        aliases: &["чернівецька область", "чернівецька", "chernivtsi oblast", "chernivetska oblast", "chernivtsi"],
    },
    RegionInfo {
        id: "chernihiv",
        name_uk: "Чернігівська область",
        short_name: "Чернігів",
        lat: 51.48,
        lon: 31.85,
        is_city_marker: false,
        aliases: &["чернігівська область", "чернігівська", "chernihiv oblast", "chernihivska oblast", "chernihiv"],
    },
    RegionInfo {
        id: "crimea",
        name_uk: "Автономна Республіка Крим",
        short_name: "АР Крим",
        lat: 45.32,
        lon: 34.35,
        is_city_marker: false,
        aliases: &["автономна республіка крим", "ар крим", "крим", "crimea", "autonomous republic of crimea"],
    },
    RegionInfo {
        id: "sevastopol",
        name_uk: "м. Севастополь",
        short_name: "Севаст.",
        lat: 44.6166,
        lon: 33.5254,
        is_city_marker: true,
        aliases: &["севастополь", "м. севастополь", "місто севастополь", "sevastopol"],
    },
];

const RAW_NEIGHBORS: &[(&str, &[&str])] = &[
    ("kyiv_city", &["kyiv_oblast"]),
    ("kyiv_oblast", &["kyiv_city", "chernihiv", "poltava", "cherkasy", "vinnytsia", "zhytomyr"]),
    ("vinnytsia", &["zhytomyr", "kyiv_oblast", "cherkasy", "kirovohrad", "odesa", "chernivtsi", "khmelnytskyi"]),
    ("volyn", &["rivne", "lviv"]),
    ("dnipro", &["poltava", "kharkiv", "donetsk", "zaporizhzhia", "kherson", "mykolaiv", "kirovohrad"]),
    ("donetsk", &["luhansk", "kharkiv", "dnipro", "zaporizhzhia"]),
    ("zhytomyr", &["rivne", "khmelnytskyi", "vinnytsia", "kyiv_oblast"]),
    ("zakarpattia", &["lviv", "ivano_frankivsk"]),
    ("zaporizhzhia", &["dnipro", "donetsk", "kherson"]),
    ("ivano_frankivsk", &["lviv", "zakarpattia", "chernivtsi", "ternopil"]),
    ("kirovohrad", &["cherkasy", "poltava", "dnipro", "mykolaiv", "odesa", "vinnytsia"]),
    ("luhansk", &["kharkiv", "donetsk"]),
    ("lviv", &["volyn", "rivne", "ternopil", "ivano_frankivsk", "zakarpattia"]),
    ("mykolaiv", &["odesa", "kirovohrad", "dnipro", "kherson"]),
    ("odesa", &["vinnytsia", "kirovohrad", "mykolaiv"]),
    ("poltava", &["chernihiv", "sumy", "kharkiv", "dnipro", "kirovohrad", "cherkasy", "kyiv_oblast"]),
    ("rivne", &["volyn", "lviv", "ternopil", "khmelnytskyi", "zhytomyr"]),
    ("sumy", &["chernihiv", "poltava", "kharkiv"]),
    ("ternopil", &["rivne", "khmelnytskyi", "chernivtsi", "ivano_frankivsk", "lviv"]),
    ("kharkiv", &["sumy", "poltava", "dnipro", "donetsk", "luhansk"]),
    ("kherson", &["mykolaiv", "dnipro", "zaporizhzhia", "crimea"]),
    ("khmelnytskyi", &["rivne", "zhytomyr", "vinnytsia", "chernivtsi", "ternopil"]),
    ("cherkasy", &["kyiv_oblast", "poltava", "kirovohrad", "vinnytsia"]),
    ("chernivtsi", &["ivano_frankivsk", "ternopil", "khmelnytskyi", "vinnytsia"]),
    ("chernihiv", &["kyiv_oblast", "poltava", "sumy"]),
    ("crimea", &["kherson", "sevastopol"]),
    ("sevastopol", &["crimea"]),
];

static NEIGHBORS_MAP: OnceLock<HashMap<&'static str, Vec<&'static str>>> = OnceLock::new();
static ALIAS_MAP: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
static GEOMETRY: OnceLock<MapGeometry> = OnceLock::new();
static NEIGHBOR_DATA: OnceLock<NeighborData> = OnceLock::new();

pub fn region_by_id(id: &str) -> Option<&'static RegionInfo> {
    REGIONS.iter().find(|r| r.id == id)
}

pub fn neighbors_of(id: &str) -> &'static [&'static str] {
    let map = NEIGHBORS_MAP.get_or_init(|| {
        let mut adj: HashMap<&'static str, HashSet<&'static str>> = HashMap::new();
        for r in REGIONS {
            adj.entry(r.id).or_default();
        }
        for (src, dsts) in RAW_NEIGHBORS {
            for dst in *dsts {
                if let (Some(sr), Some(dr)) = (region_by_id(src), region_by_id(dst)) {
                    adj.entry(sr.id).or_default().insert(dr.id);
                    adj.entry(dr.id).or_default().insert(sr.id);
                }
            }
        }
        adj.into_iter()
            .map(|(k, s)| {
                let mut v: Vec<&'static str> = s.into_iter().collect();
                v.sort_unstable();
                (k, v)
            })
            .collect()
    });
    map.get(id).map(|v| v.as_slice()).unwrap_or(&[])
}

fn clean_key(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .replace('’', "'")
        .replace('ʼ', "'")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn normalize_region_name(raw_name: &str) -> Option<&'static str> {
    if raw_name.is_empty() {
        return None;
    }
    let map = ALIAS_MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for r in REGIONS {
            m.insert(clean_key(r.id), r.id);
            m.insert(clean_key(r.name_uk), r.id);
            m.insert(clean_key(r.short_name), r.id);
            for a in r.aliases {
                m.insert(clean_key(a), r.id);
            }
        }
        m
    });
    let cleaned = clean_key(raw_name);
    if let Some(&rid) = map.get(&cleaned) {
        return Some(rid);
    }
    let stripped = cleaned
        .replace("область", "")
        .replace("обл.", "")
        .replace("м.", "")
        .replace("місто", "")
        .replace("oblast", "")
        .replace("region", "")
        .trim()
        .to_string();
    if let Some(&rid) = map.get(&stripped) {
        return Some(rid);
    }
    for (alias, &rid) in map {
        if alias.chars().count() >= 5 && cleaned.contains(alias.as_str()) {
            return Some(rid);
        }
    }
    None
}

pub fn sorted_regions_for_ui() -> Vec<&'static RegionInfo> {
    let mut out = Vec::with_capacity(REGIONS.len());
    if let Some(kc) = region_by_id("kyiv_city") {
        out.push(kc);
    }
    if let Some(ko) = region_by_id("kyiv_oblast") {
        out.push(ko);
    }
    let mut rest: Vec<&'static RegionInfo> = REGIONS
        .iter()
        .filter(|r| r.id != "kyiv_city" && r.id != "kyiv_oblast")
        .collect();
    rest.sort_by(|a, b| a.name_uk.to_lowercase().cmp(&b.name_uk.to_lowercase()));
    out.extend(rest);
    out
}

#[derive(Debug, Clone)]
pub struct MapGeometry {
    pub bounds: (f64, f64, f64, f64), // (min_lon, min_lat, max_lon, max_lat)
    pub polygons: Vec<(&'static str, Vec<Vec<(f32, f32)>>)>,
}

#[derive(Debug, Clone)]
pub struct NeighborRegion {
    pub id: String,
    pub country_iso: String,
    pub country_uk: String,
    pub name: String,
    pub depth: u8,
    pub rings: Vec<Vec<(f32, f32)>>,
}

#[derive(Debug, Clone)]
pub struct NeighborData {
    pub regions: Vec<NeighborRegion>,
    pub foreign_borders: Vec<Vec<(f32, f32)>>,
    pub ukraine_borders: Vec<Vec<(f32, f32)>>,
}

#[derive(Deserialize)]
struct RawGeometry {
    bounds: [f64; 4],
    polygons: HashMap<String, Vec<Vec<[f64; 2]>>>,
}

#[derive(Deserialize)]
struct RawNeighborFile {
    #[serde(default)]
    regions: Vec<RawNeighborItem>,
    #[serde(default)]
    country_borders: RawCountryBorders,
}

#[derive(Deserialize)]
struct RawNeighborItem {
    id: String,
    country_iso: String,
    country_uk: String,
    name: String,
    #[serde(default = "default_depth")]
    depth: u8,
    #[serde(default)]
    rings: Vec<Vec<[f64; 2]>>,
}
fn default_depth() -> u8 {
    1
}

#[derive(Deserialize, Default)]
struct RawCountryBorders {
    #[serde(default)]
    foreign: Vec<Vec<[f64; 2]>>,
    #[serde(default)]
    ukraine: Vec<Vec<[f64; 2]>>,
}

pub fn load_map_geometry() -> &'static MapGeometry {
    GEOMETRY.get_or_init(|| {
        let raw: RawGeometry = serde_json::from_str(OBLASTS_JSON).expect("invalid ukraine_oblasts.json");
        let mut polygons = Vec::with_capacity(raw.polygons.len());
        for (k, rings) in raw.polygons {
            if let Some(info) = region_by_id(&k) {
                let converted: Vec<Vec<(f32, f32)>> = rings
                    .into_iter()
                    .map(|r| r.into_iter().map(|pt| (pt[0] as f32, pt[1] as f32)).collect())
                    .collect();
                polygons.push((info.id, converted));
            }
        }
        MapGeometry {
            bounds: (raw.bounds[0], raw.bounds[1], raw.bounds[2], raw.bounds[3]),
            polygons,
        }
    })
}

/// Lazily parse neighboring-country ADM1 regions only when the map popup is first opened.
pub fn load_neighbor_data() -> &'static NeighborData {
    NEIGHBOR_DATA.get_or_init(|| {
        let raw: RawNeighborFile = serde_json::from_str(NEIGHBORS_JSON).expect("invalid neighbor_regions.json");
        let mut regions: Vec<NeighborRegion> = raw
            .regions
            .into_iter()
            .filter_map(|item| {
                let rings: Vec<Vec<(f32, f32)>> = item
                    .rings
                    .into_iter()
                    .map(|r| r.into_iter().map(|pt| (pt[0] as f32, pt[1] as f32)).collect())
                    .collect();
                if rings.is_empty() {
                    return None;
                }
                Some(NeighborRegion {
                    id: item.id,
                    country_iso: item.country_iso,
                    country_uk: item.country_uk,
                    name: item.name,
                    depth: item.depth,
                    rings,
                })
            })
            .collect();
        // Draw deeper layers first so depth-1 borders sit cleanly on top
        regions.sort_by(|a, b| b.depth.cmp(&a.depth));
        let foreign_borders = raw
            .country_borders
            .foreign
            .into_iter()
            .filter(|r| r.len() >= 3)
            .map(|r| r.into_iter().map(|pt| (pt[0] as f32, pt[1] as f32)).collect())
            .collect();
        let ukraine_borders = raw
            .country_borders
            .ukraine
            .into_iter()
            .filter(|r| r.len() >= 3)
            .map(|r| r.into_iter().map(|pt| (pt[0] as f32, pt[1] as f32)).collect())
            .collect();
        NeighborData {
            regions,
            foreign_borders,
            ukraine_borders,
        }
    })
}

fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let r = 6371.0;
    let p1 = lat1.to_radians();
    let p2 = lat2.to_radians();
    let dp = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    2.0 * r * a.sqrt().atan2((1.0 - a).sqrt())
}

fn point_in_ring(lon: f64, lat: f64, ring: &[(f32, f32)]) -> bool {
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

pub fn resolve_region_by_coords(lat: f64, lon: f64) -> &'static str {
    let kc = region_by_id("kyiv_city").unwrap();
    if haversine_km(lat, lon, kc.lat, kc.lon) <= 22.0 {
        return "kyiv_city";
    }
    let sv = region_by_id("sevastopol").unwrap();
    if haversine_km(lat, lon, sv.lat, sv.lon) <= 18.0 {
        return "sevastopol";
    }
    let geom = load_map_geometry();
    for (rid, rings) in &geom.polygons {
        if rings.iter().any(|ring| point_in_ring(lon, lat, ring)) {
            return rid;
        }
    }
    let mut best_id = "kyiv_city";
    let mut best_dist = f64::INFINITY;
    for r in REGIONS {
        let d = haversine_km(lat, lon, r.lat, r.lon);
        if d < best_dist {
            best_dist = d;
            best_id = r.id;
        }
    }
    best_id
}
