"""Ukrainian regions metadata, adjacency graph, map geometry, and geocoding lookup."""

from __future__ import annotations

import json
import math
from dataclasses import dataclass
from pathlib import Path
from typing import Dict, List, Optional, Tuple

DATA_PATH = Path(__file__).resolve().parent / "data" / "ukraine_oblasts.json"
NEIGHBOR_DATA_PATH = Path(__file__).resolve().parent / "data" / "neighbor_regions.json"


@dataclass(frozen=True)
class RegionInfo:
    id: str
    name_uk: str
    short_name: str
    lat: float
    lon: float
    is_city_marker: bool = False
    aliases: Tuple[str, ...] = ()


REGIONS: Tuple[RegionInfo, ...] = (
    RegionInfo(
        id="kyiv_city",
        name_uk="м. Київ",
        short_name="Київ",
        lat=50.4501,
        lon=30.5234,
        is_city_marker=True,
        aliases=("м. київ", "київ", "місто київ", "kyiv", "kyiv city", "kiev"),
    ),
    RegionInfo(
        id="kyiv_oblast",
        name_uk="Київська область",
        short_name="Київщина",
        lat=49.88,
        lon=30.22,
        aliases=("київська область", "київська", "kyiv oblast", "kyivska oblast", "kiev oblast"),
    ),
    RegionInfo(
        id="vinnytsia",
        name_uk="Вінницька область",
        short_name="Вінниця",
        lat=48.92,
        lon=28.48,
        aliases=("вінницька область", "вінницька", "vinnytsia oblast", "vinnytska oblast", "vinnytsia"),
    ),
    RegionInfo(
        id="volyn",
        name_uk="Волинська область",
        short_name="Волинь",
        lat=51.03,
        lon=25.00,
        aliases=("волинська область", "волинська", "volyn oblast", "volynska oblast", "volyn"),
    ),
    RegionInfo(
        id="dnipro",
        name_uk="Дніпропетровська область",
        short_name="Дніпро",
        lat=48.37,
        lon=34.90,
        aliases=(
            "дніпропетровська область",
            "дніпропетровська",
            "dnipropetrovsk oblast",
            "dnipropetrovska oblast",
            "dnipro",
        ),
    ),
    RegionInfo(
        id="donetsk",
        name_uk="Донецька область",
        short_name="Донецьк",
        lat=48.10,
        lon=37.65,
        aliases=("донецька область", "донецька", "donetsk oblast", "donetska oblast", "donetsk"),
    ),
    RegionInfo(
        id="zhytomyr",
        name_uk="Житомирська область",
        short_name="Житомир",
        lat=50.62,
        lon=28.40,
        aliases=("житомирська область", "житомирська", "zhytomyr oblast", "zhytomyrska oblast", "zhytomyr"),
    ),
    RegionInfo(
        id="zakarpattia",
        name_uk="Закарпатська область",
        short_name="Закарп.",
        lat=48.42,
        lon=23.15,
        aliases=("закарпатська область", "закарпатська", "zakarpattia oblast", "zakarpatska oblast", "zakarpattia"),
    ),
    RegionInfo(
        id="zaporizhzhia",
        name_uk="Запорізька область",
        short_name="Запоріж.",
        lat=47.30,
        lon=35.65,
        aliases=(
            "запорізька область",
            "запорізька",
            "zaporizhzhia oblast",
            "zaporizhia oblast",
            "zaporizka oblast",
            "zaporizhzhia",
        ),
    ),
    RegionInfo(
        id="ivano_frankivsk",
        name_uk="Івано-Франківська область",
        short_name="Ів.-Фр.",
        lat=48.72,
        lon=24.65,
        aliases=(
            "івано-франківська область",
            "івано-франківська",
            "ivano-frankivsk oblast",
            "ivano-frankivska oblast",
            "ivano-frankivsk",
        ),
    ),
    RegionInfo(
        id="kirovohrad",
        name_uk="Кіровоградська область",
        short_name="Кропивн.",
        lat=48.42,
        lon=32.00,
        aliases=("кіровоградська область", "кіровоградська", "kirovohrad oblast", "kirovohradska oblast", "kirovohrad"),
    ),
    RegionInfo(
        id="luhansk",
        name_uk="Луганська область",
        short_name="Луганськ",
        lat=48.95,
        lon=39.00,
        aliases=("луганська область", "луганська", "luhansk oblast", "luhanska oblast", "luhansk"),
    ),
    RegionInfo(
        id="lviv",
        name_uk="Львівська область",
        short_name="Львів",
        lat=49.72,
        lon=23.95,
        aliases=("львівська область", "львівська", "lviv oblast", "lvivska oblast", "lviv"),
    ),
    RegionInfo(
        id="mykolaiv",
        name_uk="Миколаївська область",
        short_name="Миколаїв",
        lat=47.42,
        lon=31.95,
        aliases=("миколаївська область", "миколаївська", "mykolaiv oblast", "mykolaivska oblast", "mykolaiv"),
    ),
    RegionInfo(
        id="odesa",
        name_uk="Одеська область",
        short_name="Одеса",
        lat=46.85,
        lon=30.05,
        aliases=("одеська область", "одеська", "odesa oblast", "odeska oblast", "odessa oblast", "odesa", "odessa"),
    ),
    RegionInfo(
        id="poltava",
        name_uk="Полтавська область",
        short_name="Полтава",
        lat=49.62,
        lon=34.05,
        aliases=("полтавська область", "полтавська", "poltava oblast", "poltavska oblast", "poltava"),
    ),
    RegionInfo(
        id="rivne",
        name_uk="Рівненська область",
        short_name="Рівне",
        lat=50.95,
        lon=26.35,
        aliases=("рівненська область", "рівненська", "rivne oblast", "rivnenska oblast", "rivne"),
    ),
    RegionInfo(
        id="sumy",
        name_uk="Сумська область",
        short_name="Суми",
        lat=51.15,
        lon=34.35,
        aliases=("сумська область", "сумська", "sumy oblast", "sumska oblast", "sumy"),
    ),
    RegionInfo(
        id="ternopil",
        name_uk="Тернопільська область",
        short_name="Терноп.",
        lat=49.40,
        lon=25.60,
        aliases=("тернопільська область", "тернопільська", "ternopil oblast", "ternopilska oblast", "ternopil"),
    ),
    RegionInfo(
        id="kharkiv",
        name_uk="Харківська область",
        short_name="Харків",
        lat=49.62,
        lon=36.35,
        aliases=("харківська область", "харківська", "kharkiv oblast", "kharkivska oblast", "kharkiv"),
    ),
    RegionInfo(
        id="kherson",
        name_uk="Херсонська область",
        short_name="Херсон",
        lat=46.65,
        lon=33.25,
        aliases=("херсонська область", "херсонська", "kherson oblast", "khersonska oblast", "kherson"),
    ),
    RegionInfo(
        id="khmelnytskyi",
        name_uk="Хмельницька область",
        short_name="Хмельн.",
        lat=49.55,
        lon=27.00,
        aliases=(
            "хмельницька область",
            "хмельницька",
            "khmelnytskyi oblast",
            "khmelnytska oblast",
            "khmelnytskyi",
        ),
    ),
    RegionInfo(
        id="cherkasy",
        name_uk="Черкаська область",
        short_name="Черкаси",
        lat=49.25,
        lon=31.40,
        aliases=("черкаська область", "черкаська", "cherkasy oblast", "cherkaska oblast", "cherkasy"),
    ),
    RegionInfo(
        id="chernivtsi",
        name_uk="Чернівецька область",
        short_name="Чернівці",
        lat=48.28,
        lon=25.95,
        aliases=("чернівецька область", "чернівецька", "chernivtsi oblast", "chernivetska oblast", "chernivtsi"),
    ),
    RegionInfo(
        id="chernihiv",
        name_uk="Чернігівська область",
        short_name="Чернігів",
        lat=51.48,
        lon=31.85,
        aliases=("чернігівська область", "чернігівська", "chernihiv oblast", "chernihivska oblast", "chernihiv"),
    ),
    RegionInfo(
        id="crimea",
        name_uk="Автономна Республіка Крим",
        short_name="АР Крим",
        lat=45.32,
        lon=34.35,
        aliases=(
            "автономна республіка крим",
            "ар крим",
            "крим",
            "crimea",
            "autonomous republic of crimea",
        ),
    ),
    RegionInfo(
        id="sevastopol",
        name_uk="м. Севастополь",
        short_name="Севаст.",
        lat=44.6166,
        lon=33.5254,
        is_city_marker=True,
        aliases=("севастополь", "м. севастополь", "місто севастополь", "sevastopol"),
    ),
)

REGION_BY_ID: Dict[str, RegionInfo] = {r.id: r for r in REGIONS}

# Symmetric adjacency graph of Ukrainian administrative units.
_RAW_NEIGHBORS: Dict[str, Tuple[str, ...]] = {
    "kyiv_city": ("kyiv_oblast",),
    "kyiv_oblast": ("kyiv_city", "chernihiv", "poltava", "cherkasy", "vinnytsia", "zhytomyr"),
    "vinnytsia": ("zhytomyr", "kyiv_oblast", "cherkasy", "kirovohrad", "odesa", "chernivtsi", "khmelnytskyi"),
    "volyn": ("rivne", "lviv"),
    "dnipro": ("poltava", "kharkiv", "donetsk", "zaporizhzhia", "kherson", "mykolaiv", "kirovohrad"),
    "donetsk": ("luhansk", "kharkiv", "dnipro", "zaporizhzhia"),
    "zhytomyr": ("rivne", "khmelnytskyi", "vinnytsia", "kyiv_oblast"),
    "zakarpattia": ("lviv", "ivano_frankivsk"),
    "zaporizhzhia": ("dnipro", "donetsk", "kherson"),
    "ivano_frankivsk": ("lviv", "zakarpattia", "chernivtsi", "ternopil"),
    "kirovohrad": ("cherkasy", "poltava", "dnipro", "mykolaiv", "odesa", "vinnytsia"),
    "luhansk": ("kharkiv", "donetsk"),
    "lviv": ("volyn", "rivne", "ternopil", "ivano_frankivsk", "zakarpattia"),
    "mykolaiv": ("odesa", "kirovohrad", "dnipro", "kherson"),
    "odesa": ("vinnytsia", "kirovohrad", "mykolaiv"),
    "poltava": ("chernihiv", "sumy", "kharkiv", "dnipro", "kirovohrad", "cherkasy", "kyiv_oblast"),
    "rivne": ("volyn", "lviv", "ternopil", "khmelnytskyi", "zhytomyr"),
    "sumy": ("chernihiv", "poltava", "kharkiv"),
    "ternopil": ("rivne", "khmelnytskyi", "chernivtsi", "ivano_frankivsk", "lviv"),
    "kharkiv": ("sumy", "poltava", "dnipro", "donetsk", "luhansk"),
    "kherson": ("mykolaiv", "dnipro", "zaporizhzhia", "crimea"),
    "khmelnytskyi": ("rivne", "zhytomyr", "vinnytsia", "chernivtsi", "ternopil"),
    "cherkasy": ("kyiv_oblast", "poltava", "kirovohrad", "vinnytsia"),
    "chernivtsi": ("ivano_frankivsk", "ternopil", "khmelnytskyi", "vinnytsia"),
    "chernihiv": ("kyiv_oblast", "poltava", "sumy"),
    "crimea": ("kherson", "sevastopol"),
    "sevastopol": ("crimea",),
}

# Guarantee strict symmetry at import time
_adj: Dict[str, set[str]] = {r.id: set() for r in REGIONS}
for _src, _dsts in _RAW_NEIGHBORS.items():
    for _dst in _dsts:
        _adj[_src].add(_dst)
        _adj[_dst].add(_src)
NEIGHBORS: Dict[str, List[str]] = {k: sorted(v) for k, v in _adj.items()}


def _clean_key(raw: str) -> str:
    return " ".join(raw.strip().lower().replace("’", "'").replace("ʼ", "'").split())


_ALIAS_MAP: Dict[str, str] = {}
for _r in REGIONS:
    _ALIAS_MAP[_clean_key(_r.id)] = _r.id
    _ALIAS_MAP[_clean_key(_r.name_uk)] = _r.id
    _ALIAS_MAP[_clean_key(_r.short_name)] = _r.id
    for _alias in _r.aliases:
        _ALIAS_MAP[_clean_key(_alias)] = _r.id


def normalize_region_name(raw_name: str) -> Optional[str]:
    """Map an API or geolocation region string to a canonical region ID."""
    if not raw_name:
        return None
    cleaned = _clean_key(raw_name)
    if cleaned in _ALIAS_MAP:
        return _ALIAS_MAP[cleaned]
    # Handle stripping common prefixes/suffixes
    stripped = (
        cleaned.replace("область", "")
        .replace("обл.", "")
        .replace("м.", "")
        .replace("місто", "")
        .replace("oblast", "")
        .replace("region", "")
        .strip()
    )
    if stripped in _ALIAS_MAP:
        return _ALIAS_MAP[stripped]
    # Exact substring match for longer Ukrainian oblast keys
    for alias, rid in _ALIAS_MAP.items():
        if len(alias) >= 5 and alias in cleaned:
            return rid
    return None


@dataclass(frozen=True)
class MapGeometry:
    bounds: Tuple[float, float, float, float]  # (min_lon, min_lat, max_lon, max_lat)
    polygons: Dict[str, List[List[Tuple[float, float]]]]  # region_id -> list of rings of (lon, lat)


@dataclass(frozen=True)
class NeighborRegion:
    id: str
    country_iso: str
    country_uk: str
    name: str
    depth: int
    lat: float
    lon: float
    rings: List[List[Tuple[float, float]]]


_CACHED_GEOMETRY: Optional[MapGeometry] = None
_CACHED_NEIGHBORS: Optional[List[NeighborRegion]] = None
_CACHED_COUNTRY_BORDERS: Optional[Tuple[List[List[Tuple[float, float]]], List[List[Tuple[float, float]]]]] = None


def load_neighbor_regions() -> List[NeighborRegion]:
    """Load and cache bundled neighboring-country ADM1 regions (2-3 regions deep)."""
    global _CACHED_NEIGHBORS
    if _CACHED_NEIGHBORS is not None:
        return _CACHED_NEIGHBORS
    if not NEIGHBOR_DATA_PATH.exists():
        _CACHED_NEIGHBORS = []
        return _CACHED_NEIGHBORS
    with NEIGHBOR_DATA_PATH.open("r", encoding="utf-8") as f:
        raw = json.load(f)
    out: List[NeighborRegion] = []
    for item in raw.get("regions", []):
        rings = [[(float(pt[0]), float(pt[1])) for pt in ring] for ring in item.get("rings", [])]
        if not rings:
            continue
        out.append(
            NeighborRegion(
                id=str(item["id"]),
                country_iso=str(item["country_iso"]),
                country_uk=str(item["country_uk"]),
                name=str(item["name"]),
                depth=int(item.get("depth", 1)),
                lat=float(item.get("lat", 0.0)),
                lon=float(item.get("lon", 0.0)),
                rings=rings,
            )
        )
    _CACHED_NEIGHBORS = out
    return _CACHED_NEIGHBORS


def load_country_borders() -> Tuple[List[List[Tuple[float, float]]], List[List[Tuple[float, float]]]]:
    """Return cached (foreign_country_rings, ukraine_country_rings) from neighbor_regions.json."""
    global _CACHED_COUNTRY_BORDERS
    if _CACHED_COUNTRY_BORDERS is not None:
        return _CACHED_COUNTRY_BORDERS
    if not NEIGHBOR_DATA_PATH.exists():
        _CACHED_COUNTRY_BORDERS = ([], [])
        return _CACHED_COUNTRY_BORDERS
    with NEIGHBOR_DATA_PATH.open("r", encoding="utf-8") as f:
        raw = json.load(f)
    cb = raw.get("country_borders") or {}
    foreign = [
        [(float(pt[0]), float(pt[1])) for pt in ring]
        for ring in cb.get("foreign", [])
        if isinstance(ring, list) and len(ring) >= 3
    ]
    ukraine = [
        [(float(pt[0]), float(pt[1])) for pt in ring]
        for ring in cb.get("ukraine", [])
        if isinstance(ring, list) and len(ring) >= 3
    ]
    _CACHED_COUNTRY_BORDERS = (foreign, ukraine)
    return _CACHED_COUNTRY_BORDERS


def load_map_geometry() -> MapGeometry:
    """Load and cache bundled simplified Ukraine oblast polygons."""
    global _CACHED_GEOMETRY
    if _CACHED_GEOMETRY is not None:
        return _CACHED_GEOMETRY
    with DATA_PATH.open("r", encoding="utf-8") as f:
        raw = json.load(f)
    bounds = tuple(float(v) for v in raw["bounds"])
    polygons: Dict[str, List[List[Tuple[float, float]]]] = {}
    for rid, rings in raw["polygons"].items():
        polygons[rid] = [[(float(pt[0]), float(pt[1])) for pt in ring] for ring in rings]
    _CACHED_GEOMETRY = MapGeometry(bounds=bounds, polygons=polygons)  # type: ignore[arg-type]
    return _CACHED_GEOMETRY


def _haversine_km(lat1: float, lon1: float, lat2: float, lon2: float) -> float:
    r = 6371.0
    p1 = math.radians(lat1)
    p2 = math.radians(lat2)
    dp = math.radians(lat2 - lat1)
    dl = math.radians(lon2 - lon1)
    a = math.sin(dp / 2) ** 2 + math.cos(p1) * math.cos(p2) * math.sin(dl / 2) ** 2
    return 2 * r * math.atan2(math.sqrt(a), math.sqrt(1 - a))


def _point_in_ring(lon: float, lat: float, ring: List[Tuple[float, float]]) -> bool:
    inside = False
    n = len(ring)
    if n < 3:
        return False
    j = n - 1
    for i in range(n):
        xi, yi = ring[i]
        xj, yj = ring[j]
        if ((yi > lat) != (yj > lat)) and (
            lon < (xj - xi) * (lat - yi) / ((yj - yi) or 1e-12) + xi
        ):
            inside = not inside
        j = i
    return inside


def resolve_region_by_coords(lat: float, lon: float) -> str:
    """Resolve WGS84 (lat, lon) to the best matching Ukrainian region ID."""
    # Check special city markers first
    if _haversine_km(lat, lon, REGION_BY_ID["kyiv_city"].lat, REGION_BY_ID["kyiv_city"].lon) <= 22.0:
        return "kyiv_city"
    if _haversine_km(lat, lon, REGION_BY_ID["sevastopol"].lat, REGION_BY_ID["sevastopol"].lon) <= 18.0:
        return "sevastopol"

    geom = load_map_geometry()
    for rid, rings in geom.polygons.items():
        if any(_point_in_ring(lon, lat, ring) for ring in rings):
            return rid

    # Fallback: nearest region centroid
    best_id = "kyiv_city"
    best_dist = float("inf")
    for r in REGIONS:
        d = _haversine_km(lat, lon, r.lat, r.lon)
        if d < best_dist:
            best_dist = d
            best_id = r.id
    return best_id


def is_in_ukraine_bbox(lat: float, lon: float) -> bool:
    geom = load_map_geometry()
    min_lon, min_lat, max_lon, max_lat = geom.bounds
    return (min_lat - 0.5) <= lat <= (max_lat + 0.5) and (min_lon - 0.5) <= lon <= (max_lon + 0.5)


_COUNTRY_NAMES_EN: Dict[str, str] = {
    "POL": "Poland",
    "SVK": "Slovakia",
    "HUN": "Hungary",
    "ROU": "Romania",
    "MDA": "Moldova",
    "BLR": "Belarus",
    "RUS": "RF",
}

_REGION_EN: Dict[str, Tuple[str, str]] = {
    "kyiv_city": ("Kyiv City", "Kyiv"),
    "kyiv_oblast": ("Kyiv Oblast", "Kyiv reg."),
    "vinnytsia": ("Vinnytsia Oblast", "Vinnytsia"),
    "volyn": ("Volyn Oblast", "Volyn"),
    "dnipro": ("Dnipropetrovsk Oblast", "Dnipro"),
    "donetsk": ("Donetsk Oblast", "Donetsk"),
    "zhytomyr": ("Zhytomyr Oblast", "Zhytomyr"),
    "zakarpattia": ("Zakarpattia Oblast", "Zakarp."),
    "zaporizhzhia": ("Zaporizhzhia Oblast", "Zaporizh."),
    "ivano_frankivsk": ("Ivano-Frankivsk Oblast", "Iv.-Fr."),
    "kirovohrad": ("Kirovohrad Oblast", "Kropyvn."),
    "luhansk": ("Luhansk Oblast", "Luhansk"),
    "lviv": ("Lviv Oblast", "Lviv"),
    "mykolaiv": ("Mykolaiv Oblast", "Mykolaiv"),
    "odesa": ("Odesa Oblast", "Odesa"),
    "poltava": ("Poltava Oblast", "Poltava"),
    "rivne": ("Rivne Oblast", "Rivne"),
    "sumy": ("Sumy Oblast", "Sumy"),
    "ternopil": ("Ternopil Oblast", "Ternopil"),
    "kharkiv": ("Kharkiv Oblast", "Kharkiv"),
    "kherson": ("Kherson Oblast", "Kherson"),
    "khmelnytskyi": ("Khmelnytskyi Oblast", "Khmel."),
    "cherkasy": ("Cherkasy Oblast", "Cherkasy"),
    "chernivtsi": ("Chernivtsi Oblast", "Chernivtsi"),
    "chernihiv": ("Chernihiv Oblast", "Chernihiv"),
    "crimea": ("AR Crimea", "Crimea"),
    "sevastopol": ("Sevastopol", "Sevast."),
}


def region_display_name(region_id: str, lang: str = "uk") -> str:
    info = REGION_BY_ID.get(region_id)
    if info is None:
        return region_id
    if lang == "en":
        return _REGION_EN.get(region_id, (info.name_uk, info.short_name))[0]
    return info.name_uk


def region_short_name(region_id: str, lang: str = "uk") -> str:
    info = REGION_BY_ID.get(region_id)
    if info is None:
        return region_id
    if lang == "en":
        return _REGION_EN.get(region_id, (info.name_uk, info.short_name))[1]
    return info.short_name


def country_display_name(country_iso: str, fallback_uk: str, lang: str = "uk") -> str:
    if lang == "en":
        return _COUNTRY_NAMES_EN.get(country_iso, fallback_uk)
    return fallback_uk


def sorted_regions_for_ui(lang: str = "uk") -> List[RegionInfo]:
    """Return all 27 regions with Kyiv first, then alphabetical order in active language."""
    kyiv = [REGION_BY_ID["kyiv_city"], REGION_BY_ID["kyiv_oblast"]]
    rest = sorted(
        (r for r in REGIONS if r.id not in ("kyiv_city", "kyiv_oblast")),
        key=lambda r: region_display_name(r.id, lang).lower(),
    )
    return kyiv + rest
