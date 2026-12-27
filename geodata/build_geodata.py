#!/usr/bin/env python3
"""Build and validate verified WGS84 Ukraine administrative geodata.

Outputs under d:\\tryvoga_widget\\geodata\\:
  - oblasts.geojson
  - districts.geojson
  - hromadas.geojson
  - region_mapping.json

Zero external dependencies (Python 3.12 stdlib only).
Never fabricates missing geometry or unverified API IDs.
"""

from __future__ import annotations

import ast
import csv
import gzip
import hashlib
import json
import math
import re
import sys
from collections import defaultdict
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
PROJECT_ROOT = SCRIPT_DIR.parent

DEFAULT_RAW_DIR = Path(
    r"C:\Users\Lauri\.gemini\antigravity\brain\0d63241e-dc6d-4176-ac9d-e10e7c54833e\scratch\geodata_raw"
)

DATASET_VERSION = "1.0.0"
KATOTTG_RE = re.compile(r"^UA\d{17}$")

# Strict WGS84 envelope covering internationally recognized borders of Ukraine
UKRAINE_BBOX = (22.0, 44.0, 40.5, 52.6)  # (min_lon, min_lat, max_lon, max_lat)
COORD_DECIMALS = 6
MIN_RING_AREA = 1e-12
PARENT_BBOX_TOL = 0.05

SPECIAL_STATUS_CITIES = ("UA80000000000093317", "UA85000000000065278")

# Canonical 27-oblast table synced with rust/src/regions.rs
WIDGET_REGIONS: Tuple[Dict[str, str], ...] = (
    {"widget_id": "kyiv_city", "name_uk": "м. Київ", "name_en": "Kyiv City"},
    {"widget_id": "kyiv_oblast", "name_uk": "Київська область", "name_en": "Kyiv Oblast"},
    {"widget_id": "vinnytsia", "name_uk": "Вінницька область", "name_en": "Vinnytsia Oblast"},
    {"widget_id": "volyn", "name_uk": "Волинська область", "name_en": "Volyn Oblast"},
    {"widget_id": "dnipro", "name_uk": "Дніпропетровська область", "name_en": "Dnipropetrovsk Oblast"},
    {"widget_id": "donetsk", "name_uk": "Донецька область", "name_en": "Donetsk Oblast"},
    {"widget_id": "zhytomyr", "name_uk": "Житомирська область", "name_en": "Zhytomyr Oblast"},
    {"widget_id": "zakarpattia", "name_uk": "Закарпатська область", "name_en": "Zakarpattia Oblast"},
    {"widget_id": "zaporizhzhia", "name_uk": "Запорізька область", "name_en": "Zaporizhzhia Oblast"},
    {"widget_id": "ivano_frankivsk", "name_uk": "Івано-Франківська область", "name_en": "Ivano-Frankivsk Oblast"},
    {"widget_id": "kirovohrad", "name_uk": "Кіровоградська область", "name_en": "Kirovohrad Oblast"},
    {"widget_id": "luhansk", "name_uk": "Луганська область", "name_en": "Luhansk Oblast"},
    {"widget_id": "lviv", "name_uk": "Львівська область", "name_en": "Lviv Oblast"},
    {"widget_id": "mykolaiv", "name_uk": "Миколаївська область", "name_en": "Mykolaiv Oblast"},
    {"widget_id": "odesa", "name_uk": "Одеська область", "name_en": "Odesa Oblast"},
    {"widget_id": "poltava", "name_uk": "Полтавська область", "name_en": "Poltava Oblast"},
    {"widget_id": "rivne", "name_uk": "Рівненська область", "name_en": "Rivne Oblast"},
    {"widget_id": "sumy", "name_uk": "Сумська область", "name_en": "Sumy Oblast"},
    {"widget_id": "ternopil", "name_uk": "Тернопільська область", "name_en": "Ternopil Oblast"},
    {"widget_id": "kharkiv", "name_uk": "Харківська область", "name_en": "Kharkiv Oblast"},
    {"widget_id": "kherson", "name_uk": "Херсонська область", "name_en": "Kherson Oblast"},
    {"widget_id": "khmelnytskyi", "name_uk": "Хмельницька область", "name_en": "Khmelnytskyi Oblast"},
    {"widget_id": "cherkasy", "name_uk": "Черкаська область", "name_en": "Cherkasy Oblast"},
    {"widget_id": "chernivtsi", "name_uk": "Чернівецька область", "name_en": "Chernivtsi Oblast"},
    {"widget_id": "chernihiv", "name_uk": "Чернігівська область", "name_en": "Chernihiv Oblast"},
    {"widget_id": "crimea", "name_uk": "Автономна Республіка Крим", "name_en": "AR Crimea"},
    {"widget_id": "sevastopol", "name_uk": "м. Севастополь", "name_en": "Sevastopol"},
)

# Official post-2024 / legacy Ukrainian raion name equivalents (Verkhovna Rada
# Resolutions #3984-IX, #2615-IX, etc.) mapping normalized old/alt -> normalized KATOTTG.
VERIFIED_RAION_ALIASES: Dict[str, str] = {
    "новомосковський": "самарівський",
    "червоноградський": "шептицький",
    "красноградський": "берестинський",
    "сєвєродонецький": "сіверськодонецький",
    "северодонецький": "сіверськодонецький",
    "новоград-волинський": "звягельський",
    "володимир-волинський": "володимирський",
}

# Verified post-2024 official Ukrainian renamings (Verkhovna Rada Resolutions
# #3984-IX, etc.) and exact spelling/typo variants in UkraineAlarm states.json,
# strictly scoped by (norm_raion, norm_api_hromada) -> norm_katottg_hromada.
VERIFIED_HROMADA_ALIASES: Dict[Tuple[str, str], str] = {
    ("хмільницький", "жданівська"): "війтівецька",
    ("володимирський", "володимир-волинська"): "володимирська",
    ("павлоградський", "юр'ївська"): "юріївська",
    ("синельниківський", "брагинівська"): "богинівська",
    ("синельниківський", "іларіонівська"): "яворницька",
    ("синельниківський", "першотравенська"): "шахтарська",
    ("самарівський", "новомосковська"): "самарівська",
    ("нікопольський", "першотравневська"): "мозолевська",
    ("маріупольський", "мангушська"): "мангуська",
    ("маріупольський", "нікольська"): "микільська",
    ("донецький", "харцизьк"): "харцизька",
    ("горлівський", "єнакієвська"): "єнакіївська",
    ("бердичівський", "райгородська"): "райгородоцька",
    ("звягельський", "новоград-волинська"): "звягельська",
    ("ужгородський", "дубриницько-малоберезня"): "дубриницька",
    ("бердянський", "коларівська"): "софіївська",
    ("пологівський", "більмацька"): "кам'янська",
    ("мелітопольський", "плодородненська"): "райхенфельдська",
    ("мелітопольський", "чкаловська"): "гаврилівська",
    ("фастівський", "глевахівська"): "глеваська",
    ("бучанський", "гостомелська"): "гостомельська",
    ("кропивницький", "новгородківська"): "кам'янецька",
    ("новоукраїнський", "мар'янівська"): "великовисківська",
    ("старобільський", "міловська"): "мілівська",
    ("старобільський", "новопсковська"): "айдарська",
    ("сіверськодонецький", "сєвєродонецька"): "сіверськодонецька",
    ("шептицький", "червоноградська"): "шептицька",
    ("яворівський", "новояворівськ"): "новояворівська",
    ("первомайський", "синюхинобрідська"): "синюшинобрідська",
    ("миколаївський", "первомайська"): "заводська",
    ("миколаївський", "радсадівська"): "радісносадівська",
    ("вознесенський", "южноукраїнська"): "південноукраїнська",
    ("одеський", "таїровська"): "таїрівська",
    ("одеський", "южненська"): "південнівська",
    ("березівський", "андрієво-іванівська"): "чернівська",
    ("березівський", "курісовська"): "курісівська",
    ("березівський", "новокальчевська"): "новокальчівська",
    ("болградський", "бородінська"): "буджацька",
    ("болградський", "криниченська"): "криничненська",
    ("болградський", "тарутинська"): "бессарабська",
    ("ізмаїльський", "суворовська"): "катлабузька",
    ("полтавський", "диканьська"): "диканська",
    ("шосткинський", "дружбівська"): "хутір-михайлівська",
    ("харківський", "південноміська"): "південна",
    ("лозівський", "первомайська"): "златопільська",
    ("чугуївський", "чкаловська"): "пролісненська",
    ("берестинський", "красноградська"): "берестинська",
    ("каховський", "асканія-нова"): "асканіє-нова",
    ("кам'янець-подільський", "слобідсько-кульчієвецьк"): "слобідсько-кульчієвецька",
    ("уманський", "монастрищенська"): "монастирищенська",
    ("черкаський", "русько-полянська"): "руськополянська",
    ("черкаський", "червонослобідська"): "слобідська",
    ("звенигородський", "ватутінська"): "багачевська",
    ("звенигородський", "катеринопільська"): "калинопільська",
    ("чернівецький", "веренчацька"): "веренчанська",
    ("чернівецький", "карапачівська"): "карапчівська",
}

# Exact disambiguation for the 3 same-name city-vs-rural/settlement pairs
# inside the same district (verified against KATOTTG category/kind).
VERIFIED_COMMUNITY_ID_OVERRIDES: Dict[int, str] = {
    354: "UA12080090000039979",   # м. Покров та Покровська ТГ -> Покровська міська громада
    353: "UA12080110000055958",   # Покровська ТГ -> Покровська сільська громада
    969: "UA51100370000040590",   # м. Чорноморськ та Чорноморська ТГ -> Чорноморська міська громада
    970: "UA51100390000087217",   # Чорноморська ТГ -> Чорноморська селищна громада
    1180: "UA59080150000013842",  # Миколаївська сільська ТГ -> Миколаївська сільська громада
    1181: "UA59080130000022249",  # Миколаївська селищна ТГ -> Миколаївська селищна громада
}

# Official Cabinet of Ministers of Ukraine Resolution #55 (27.01.2010) transliteration
_UK_START = {
    "А": "A", "Б": "B", "В": "V", "Г": "H", "Ґ": "G", "Д": "D", "Е": "E",
    "Є": "Ye", "Ж": "Zh", "З": "Z", "И": "Y", "І": "I", "Ї": "Yi", "Й": "Y",
    "К": "K", "Л": "L", "М": "M", "Н": "N", "О": "O", "П": "P", "Р": "R",
    "С": "S", "Т": "T", "У": "U", "Ф": "F", "Х": "Kh", "Ц": "Ts", "Ч": "Ch",
    "Ш": "Sh", "Щ": "Shch", "Ю": "Yu", "Я": "Ya",
    "а": "a", "б": "b", "в": "v", "г": "h", "ґ": "g", "д": "d", "е": "e",
    "є": "ye", "ж": "zh", "з": "z", "и": "y", "і": "i", "ї": "yi", "й": "y",
    "к": "k", "л": "l", "м": "m", "н": "n", "о": "o", "п": "p", "р": "r",
    "с": "s", "т": "t", "у": "u", "ф": "f", "х": "kh", "ц": "ts", "ч": "ch",
    "ш": "sh", "щ": "shch", "ю": "yu", "я": "ya",
}
_UK_MID = {
    **_UK_START,
    "Є": "Ie", "Ї": "I", "Й": "I", "Ю": "Iu", "Я": "Ia",
    "є": "ie", "ї": "i", "й": "i", "ю": "iu", "я": "ia",
    "Ь": "", "ь": "", "'": "", "’": "", "ʼ": "",
}


def transliterate_uk(text: str) -> str:
    """Transliterate Ukrainian text according to CMU Resolution #55 (2010)."""
    out: List[str] = []
    word_start = True
    prev_char = ""
    for ch in text:
        if ch.isalpha() or ch in "'’ʼ":
            # Special official rule: "зг" -> "zgh"
            if ch in ("г", "Г") and prev_char in ("з", "З"):
                out.append("gh" if ch == "г" else "Gh")
                word_start = False
                prev_char = ch
                continue
            table = _UK_START if word_start else _UK_MID
            out.append(table.get(ch, ch))
            word_start = False
            prev_char = ch
        else:
            out.append(ch)
            word_start = True
            prev_char = ch
    return "".join(out)


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def norm_text(raw: str) -> str:
    """Normalize Ukrainian administrative names for strict comparison."""
    s = raw.strip().lower()
    for ap in ("’", "ʼ", "`", "´", "ʹ"):
        s = s.replace(ap, "'")
    s = s.replace("–", "-").replace("—", "-").replace("−", "-")
    s = " ".join(s.split())
    return s


def norm_oblast(raw: str) -> str:
    s = norm_text(raw)
    s = s.replace("м. ", "").replace("місто ", "")
    s = s.replace("область", "").replace("обл.", "")
    s = s.replace("автономна республіка ", "ар ")
    return " ".join(s.split())


def norm_raion(raw: str) -> str:
    s = norm_text(raw)
    if s.endswith(" район"):
        s = s[: -len(" район")]
    s = " ".join(s.split())
    return VERIFIED_RAION_ALIASES.get(s, s)


def norm_hromada(raw: str) -> str:
    s = norm_text(raw)
    # Strip leading "м. Вінниця та " / "смт X та " / "с. X та " prefix used by UkraineAlarm
    if " та " in s:
        left, right = s.split(" та ", 1)
        if left.startswith(("м.", "м ", "смт", "с-ще", "с.", "с ")):
            s = right
    # Strip standard suffixes
    for suf in (
        " територіальна громада",
        " міська територіальна громада",
        " селищна територіальна громада",
        " сільська територіальна громада",
        " об'єднана територіальна громада",
        " міська громада",
        " селищна громада",
        " сільська громада",
        " громада",
        " отг",
        " тг",
    ):
        if s.endswith(suf):
            s = s[: -len(suf)]
            break
    # Strip parenthetical notes like "(м. X)" or "(колишня Y)"
    s = re.sub(r"\s*\([^)]*\)\s*", " ", s)
    s = " ".join(s.split())
    return s


# ---------------- Geometry validation & normalization ----------------

def signed_ring_area(ring: List[List[float]]) -> float:
    """Shoelace signed area (>0 CCW, <0 CW) in lon/lat degrees^2."""
    total = 0.0
    n = len(ring) - 1
    for i in range(n):
        x1, y1 = ring[i]
        x2, y2 = ring[i + 1]
        total += x1 * y2 - x2 * y1
    return 0.5 * total


def ring_centroid(ring: List[List[float]]) -> Tuple[float, float]:
    """Area-weighted centroid of a closed ring, falling back to vertex mean."""
    area2 = 0.0
    cx = 0.0
    cy = 0.0
    n = len(ring) - 1
    for i in range(n):
        x1, y1 = ring[i]
        x2, y2 = ring[i + 1]
        cross = x1 * y2 - x2 * y1
        area2 += cross
        cx += (x1 + x2) * cross
        cy += (y1 + y2) * cross
    if abs(area2) < 1e-14:
        sx = sum(p[0] for p in ring[:-1]) / max(1, n)
        sy = sum(p[1] for p in ring[:-1]) / max(1, n)
        return (sx, sy)
    return (cx / (3.0 * area2), cy / (3.0 * area2))


def clean_ring(
    raw_ring: List[Any],
    is_exterior: bool,
    stats: Dict[str, int],
) -> Optional[List[List[float]]]:
    """Round, deduplicate consecutive vertices, close, check area & RFC 7946 winding."""
    min_lon, min_lat, max_lon, max_lat = UKRAINE_BBOX
    pts: List[List[float]] = []
    for raw_pt in raw_ring:
        if not isinstance(raw_pt, (list, tuple)) or len(raw_pt) < 2:
            raise ValueError(f"Invalid coordinate point: {raw_pt!r}")
        lon = float(raw_pt[0])
        lat = float(raw_pt[1])
        if not (math.isfinite(lon) and math.isfinite(lat)):
            raise ValueError(f"Non-finite coordinate: {(lon, lat)}")
        if not (min_lon <= lon <= max_lon and min_lat <= lat <= max_lat):
            raise ValueError(f"Coordinate outside Ukraine WGS84 envelope: {(lon, lat)}")
        lon_r = round(lon, COORD_DECIMALS)
        lat_r = round(lat, COORD_DECIMALS)
        if not pts or pts[-1][0] != lon_r or pts[-1][1] != lat_r:
            pts.append([lon_r, lat_r])
        else:
            stats["consecutive_dups_removed"] += 1

    if len(pts) < 3:
        stats["degenerate_rings_removed"] += 1
        return None
    if pts[0] != pts[-1]:
        pts.append([pts[0][0], pts[0][1]])
        stats["rings_closed"] += 1
    if len(pts) < 4:
        stats["degenerate_rings_removed"] += 1
        return None

    area = signed_ring_area(pts)
    if abs(area) < MIN_RING_AREA:
        stats["degenerate_rings_removed"] += 1
        return None

    # RFC 7946 right-hand rule: exterior CCW (+), interior hole CW (-)
    if is_exterior and area < 0:
        pts.reverse()
        stats["rings_rewound"] += 1
    elif not is_exterior and area > 0:
        pts.reverse()
        stats["rings_rewound"] += 1

    return pts


def _orient(ax: float, ay: float, bx: float, by: float, cx: float, cy: float) -> float:
    return (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)


def _segments_strictly_cross(
    p1: List[float], p2: List[float], p3: List[float], p4: List[float]
) -> bool:
    ax, ay = p1
    bx, by = p2
    cx, cy = p3
    dx, dy = p4
    if max(ax, bx) < min(cx, dx) or max(cx, dx) < min(ax, bx):
        return False
    if max(ay, by) < min(cy, dy) or max(cy, dy) < min(ay, by):
        return False
    o1 = _orient(ax, ay, bx, by, cx, cy)
    o2 = _orient(ax, ay, bx, by, dx, dy)
    o3 = _orient(cx, cy, dx, dy, ax, ay)
    o4 = _orient(cx, cy, dx, dy, bx, by)
    return ((o1 > 0 and o2 < 0) or (o1 < 0 and o2 > 0)) and (
        (o3 > 0 and o4 < 0) or (o3 < 0 and o4 > 0)
    )


def count_ring_self_intersections(ring: List[List[float]], cell_size: float = 0.02) -> int:
    """Grid-indexed non-adjacent strict segment crossing detector."""
    n = len(ring) - 1
    if n < 4:
        return 0
    grid: Dict[Tuple[int, int], List[int]] = defaultdict(list)
    inv = 1.0 / cell_size
    hits = 0
    for i in range(n):
        p1 = ring[i]
        p2 = ring[i + 1]
        gx0 = math.floor(min(p1[0], p2[0]) * inv)
        gx1 = math.floor(max(p1[0], p2[0]) * inv)
        gy0 = math.floor(min(p1[1], p2[1]) * inv)
        gy1 = math.floor(max(p1[1], p2[1]) * inv)
        # Keep cell explosion bounded for very long single segments
        if (gx1 - gx0 + 1) * (gy1 - gy0 + 1) > 400:
            grid[(0, -999999)].append(i)
            continue
        for gx in range(gx0, gx1 + 1):
            for gy in range(gy0, gy1 + 1):
                grid[(gx, gy)].append(i)

    checked = set()
    for idxs in grid.values():
        m = len(idxs)
        if m < 2:
            continue
        for a in range(m):
            i = idxs[a]
            for b in range(a + 1, m):
                j = idxs[b]
                if i == j or abs(i - j) == 1 or (i == 0 and j == n - 1) or (j == 0 and i == n - 1):
                    continue
                pair = (i, j) if i < j else (j, i)
                if pair in checked:
                    continue
                checked.add(pair)
                if _segments_strictly_cross(ring[i], ring[i + 1], ring[j], ring[j + 1]):
                    hits += 1
    return hits


def clean_geometry(
    geom: Dict[str, Any],
    stats: Dict[str, int],
) -> Tuple[Optional[Dict[str, Any]], Optional[List[float]], Optional[List[float]], int, int]:
    """Normalize Polygon / MultiPolygon geometry, returning (geom, bbox, centroid, vertices, self_xings)."""
    gtype = geom.get("type")
    coords = geom.get("coordinates")
    if gtype not in ("Polygon", "MultiPolygon") or not isinstance(coords, list):
        raise ValueError(f"Unsupported geometry type: {gtype!r}")

    polys = [coords] if gtype == "Polygon" else coords
    cleaned_polys: List[List[List[List[float]]]] = []
    for raw_poly in polys:
        if not raw_poly:
            continue
        cleaned_rings: List[List[List[float]]] = []
        for idx, raw_ring in enumerate(raw_poly):
            cr = clean_ring(raw_ring, is_exterior=(idx == 0), stats=stats)
            if cr is None:
                if idx == 0:
                    # Exterior ring collapsed; drop entire degenerate polygon part
                    cleaned_rings = []
                    break
                continue
            cleaned_rings.append(cr)
        if cleaned_rings:
            cleaned_polys.append(cleaned_rings)

    if not cleaned_polys:
        return None, None, None, 0, 0

    min_lon = min_lat = float("inf")
    max_lon = max_lat = float("-inf")
    total_verts = 0
    feature_self_xings = 0
    best_area = -1.0
    best_centroid = (0.0, 0.0)
    weighted_cx = 0.0
    weighted_cy = 0.0
    weighted_area = 0.0

    for poly in cleaned_polys:
        for r_idx, ring in enumerate(poly):
            total_verts += len(ring)
            for lon, lat in ring:
                if lon < min_lon:
                    min_lon = lon
                if lon > max_lon:
                    max_lon = lon
                if lat < min_lat:
                    min_lat = lat
                if lat > max_lat:
                    max_lat = lat
            if r_idx == 0:
                a = abs(signed_ring_area(ring))
                cx, cy = ring_centroid(ring)
                weighted_cx += cx * a
                weighted_cy += cy * a
                weighted_area += a
                if a > best_area:
                    best_area = a
                    best_centroid = (cx, cy)
            xings = count_ring_self_intersections(ring)
            feature_self_xings += xings
            stats["self_intersections_found"] += xings

    centroid = (
        [round(weighted_cx / weighted_area, 6), round(weighted_cy / weighted_area, 6)]
        if weighted_area > 0
        else [round(best_centroid[0], 6), round(best_centroid[1], 6)]
    )
    bbox = [round(min_lon, 6), round(min_lat, 6), round(max_lon, 6), round(max_lat, 6)]

    if len(cleaned_polys) == 1:
        out_geom = {"type": "Polygon", "coordinates": cleaned_polys[0]}
    else:
        out_geom = {"type": "MultiPolygon", "coordinates": cleaned_polys}
    return out_geom, bbox, centroid, total_verts, feature_self_xings


# ---------------- Loaders for widget & external sources ----------------

def load_widget_regions() -> Dict[str, Dict[str, str]]:
    """Build normalized Ukrainian oblast name lookup from embedded WIDGET_REGIONS table."""
    return {norm_oblast(item["name_uk"]): dict(item) for item in WIDGET_REGIONS}


def load_alerts_in_ua_uids(path: Path) -> Dict[int, str]:
    """Extract uid_to_location dict from alerts-ua/alerts-in-ua-py location_uid_resolver.py."""
    tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    for node in ast.walk(tree):
        if isinstance(node, ast.Assign):
            for tgt in node.targets:
                if (
                    isinstance(tgt, ast.Attribute)
                    and tgt.attr == "uid_to_location"
                    and isinstance(node.value, ast.Dict)
                ):
                    raw = ast.literal_eval(node.value)
                    return {int(k): str(v) for k, v in raw.items()}
    raise RuntimeError(f"Could not find uid_to_location dict in {path}")


def load_katottg(path: Path) -> Tuple[Dict[str, Dict[str, str]], Dict[str, Dict[str, str]], Dict[str, Dict[str, str]]]:
    oblasts: Dict[str, Dict[str, str]] = {}
    districts: Dict[str, Dict[str, str]] = {}
    hromadas: Dict[str, Dict[str, str]] = {}
    with path.open("r", encoding="utf-8", newline="") as f:
        for row in csv.DictReader(f):
            lv = row["level"]
            if lv not in ("1", "2", "3"):
                continue
            code = row["code"].strip()
            if not KATOTTG_RE.match(code):
                raise ValueError(f"Invalid KATOTTG code: {code!r}")
            if lv == "1":
                if code in oblasts:
                    raise ValueError(f"Duplicate L1 KATOTTG code: {code}")
                oblasts[code] = row
            elif lv == "2":
                if code in districts:
                    raise ValueError(f"Duplicate L2 KATOTTG code: {code}")
                districts[code] = row
            elif lv == "3":
                if code in hromadas:
                    raise ValueError(f"Duplicate L3 KATOTTG code: {code}")
                hromadas[code] = row
    return oblasts, districts, hromadas


def stream_boundaries(
    gz_path: Path,
    target_codes: set[str],
) -> Tuple[Dict[str, Tuple[Dict[str, Any], int]], int]:
    """Stream boundaries.geojson.gz one feature per line for target KATOTTG codes."""
    found: Dict[str, Tuple[Dict[str, Any], int]] = {}
    duplicates_removed = 0
    with gzip.open(gz_path, "rt", encoding="utf-8") as f:
        for line in f:
            s = line.strip()
            if not s or s.startswith('{"type":"FeatureCollection"') or s in ("]}", "[", "]", "}"):
                continue
            if s.startswith(","):
                s = s[1:]
            if s.endswith(","):
                s = s[:-1]
            if not s.startswith("{"):
                continue
            feat = json.loads(s)
            props = feat.get("properties") or {}
            code = str(props.get("code") or "").strip()
            if code not in target_codes:
                continue
            if code in found:
                duplicates_removed += 1
                continue
            geom = feat.get("geometry")
            if not geom:
                continue
            osm_id = int(props.get("osm_id") or 0)
            found[code] = (geom, osm_id)
    return found, duplicates_removed


def main(raw_dir: Path = DEFAULT_RAW_DIR, out_dir: Path = SCRIPT_DIR) -> int:
    out_dir.mkdir(parents=True, exist_ok=True)
    generated_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    katottg_csv = raw_dir / "katottg.csv"
    boundaries_gz = raw_dir / "boundaries.geojson.gz"
    states_json = raw_dir / "states.json"
    uid_resolver_py = raw_dir / "location_uid_resolver.py"
    ubilling_default_json = raw_dir / "ubilling_default.json"
    ubilling_aiu_json = raw_dir / "ubilling_aiu.json"

    for p in (katottg_csv, boundaries_gz, states_json, uid_resolver_py, ubilling_default_json, ubilling_aiu_json):
        if not p.exists():
            raise FileNotFoundError(f"Missing required raw source: {p}")

    sources_meta = [
        {
            "name": "alexbabintsev/ua-geo (v0.1.0) — katottg.csv",
            "url": "https://github.com/alexbabintsev/ua-geo/releases/download/v0.1.0/katottg.csv",
            "license": "Open Data of Ukraine (Ministry of Communities and Territories Development)",
            "sha256": sha256_file(katottg_csv),
        },
        {
            "name": "alexbabintsev/ua-geo (v0.1.0) — boundaries.geojson.gz",
            "url": "https://github.com/alexbabintsev/ua-geo/releases/download/v0.1.0/boundaries.geojson.gz",
            "license": "ODbL-1.0 (OpenStreetMap contributors)",
            "sha256": sha256_file(boundaries_gz),
        },
        {
            "name": "Vadimkin/ukrainian-air-raid-sirens-dataset — states.json",
            "url": "https://raw.githubusercontent.com/Vadimkin/ukrainian-air-raid-sirens-dataset/main/server/utils/states.json",
            "license": "MIT",
            "sha256": sha256_file(states_json),
        },
        {
            "name": "alerts-ua/alerts-in-ua-py — location_uid_resolver.py",
            "url": "https://raw.githubusercontent.com/alerts-ua/alerts-in-ua-py/master/alerts_in_ua/location_uid_resolver.py",
            "license": "MIT",
            "sha256": sha256_file(uid_resolver_py),
        },
        {
            "name": "ubilling.net.ua/aerialalerts/ (default + ?source=aiu)",
            "url": "https://ubilling.net.ua/aerialalerts/",
            "license": "Public open API (attribution to ubilling.net.ua)",
            "sha256_default": sha256_file(ubilling_default_json),
            "sha256_aiu": sha256_file(ubilling_aiu_json),
        },
    ]

    print("[1/5] Loading KATOTTG L1/L2/L3 register...")
    k_oblasts, k_districts, k_hromadas = load_katottg(katottg_csv)
    print(f"      L1={len(k_oblasts)}, L2={len(k_districts)}, L3={len(k_hromadas)}")

    # Verify parent hierarchy in KATOTTG
    for dcode, drow in k_districts.items():
        if drow["region_code"] not in k_oblasts:
            raise ValueError(f"Orphan district {dcode}: unknown region_code {drow['region_code']}")
    for hcode, hrow in k_hromadas.items():
        if hrow["raion_code"] not in k_districts:
            raise ValueError(f"Orphan hromada {hcode}: unknown raion_code {hrow['raion_code']}")
        if hrow["region_code"] not in k_oblasts:
            raise ValueError(f"Orphan hromada {hcode}: unknown region_code {hrow['region_code']}")
        if k_districts[hrow["raion_code"]]["region_code"] != hrow["region_code"]:
            raise ValueError(f"Mismatched oblast for hromada {hcode}")

    print("[2/5] Streaming boundaries.geojson.gz...")
    target_codes = set(k_oblasts) | set(k_districts) | set(k_hromadas)
    raw_geoms, stream_dups = stream_boundaries(boundaries_gz, target_codes)
    print(f"      Loaded {len(raw_geoms)} boundary geometries (duplicates skipped: {stream_dups})")

    print("[3/5] Loading widget & alert API mappings...")
    widget_by_norm = load_widget_regions()
    ub_default = json.loads(ubilling_default_json.read_text(encoding="utf-8")).get("states", {})
    ub_aiu = json.loads(ubilling_aiu_json.read_text(encoding="utf-8")).get("states", {})
    ubilling_keys_all: Dict[str, str] = {}
    for k in list(ub_aiu.keys()) + list(ub_default.keys()):
        ubilling_keys_all[norm_oblast(k)] = k

    aiu_uid_to_name = load_alerts_in_ua_uids(uid_resolver_py)
    aiu_oblast_by_norm: Dict[str, int] = {}
    aiu_raion_by_norm: Dict[str, List[int]] = defaultdict(list)
    for uid, label in aiu_uid_to_name.items():
        if "область" in label or label in ("м. Київ", "м. Севастополь", "Автономна Республіка Крим"):
            aiu_oblast_by_norm[norm_oblast(label)] = uid
        elif label.endswith("район"):
            aiu_raion_by_norm[norm_raion(label)].append(uid)

    states_data = json.loads(states_json.read_text(encoding="utf-8"))["states"]
    ua_state_by_norm: Dict[str, Dict[str, Any]] = {}
    for s in states_data:
        ua_state_by_norm[norm_oblast(s["stateName"])] = s

    # ---------------- Build Oblasts ----------------
    print("[4/5] Cleaning, validating, and cross-referencing geometries...")
    def make_stats() -> Dict[str, int]:
        return {
            "consecutive_dups_removed": 0,
            "rings_closed": 0,
            "degenerate_rings_removed": 0,
            "rings_rewound": 0,
            "self_intersections_found": 0,
            "duplicates_removed": stream_dups,
        }

    oblast_stats = make_stats()
    oblast_self_xing_feats: List[str] = []
    oblast_features: List[Dict[str, Any]] = []
    oblast_bboxes: Dict[str, List[float]] = {}
    oblast_meta_map: Dict[str, Dict[str, Any]] = {}
    seen_osm_l1: set[int] = set()
    geom_fp_l1: set[str] = set()

    # Cross-match L1 -> API IDs
    oblast_state_node: Dict[str, Dict[str, Any]] = {}
    for code in sorted(k_oblasts):
        row = k_oblasts[code]
        nkey = norm_oblast(row["full_name"])
        raw_entry = raw_geoms.get(code)
        if raw_entry is None:
            raise ValueError(f"Missing required L1 oblast geometry for {code} ({row['full_name']})")
        geom_raw, osm_id = raw_entry
        if osm_id in seen_osm_l1:
            raise ValueError(f"Duplicate L1 osm_id {osm_id} for {code}")
        seen_osm_l1.add(osm_id)
        geom, bbox, centroid, verts, self_xings = clean_geometry(geom_raw, oblast_stats)
        if self_xings > 0:
            oblast_self_xing_feats.append(code)
        if geom is None or bbox is None or centroid is None:
            raise ValueError(f"Degenerate L1 geometry for {code}")
        fp = hashlib.sha1(json.dumps(geom, separators=(",", ":")).encode("utf-8")).hexdigest()
        if fp in geom_fp_l1:
            raise ValueError(f"Duplicate L1 geometry fingerprint for {code}")
        geom_fp_l1.add(fp)
        oblast_bboxes[code] = bbox

        widget_info = widget_by_norm.get(nkey)
        if widget_info is None:
            raise ValueError(f"Could not match widget_id for oblast {code} ({row['full_name']})")
        ub_key = ubilling_keys_all.get(nkey)
        aiu_uid = aiu_oblast_by_norm.get(nkey)
        ua_node = ua_state_by_norm.get(nkey)
        ua_id = int(ua_node["stateId"]) if ua_node is not None else None
        if ua_node is not None:
            oblast_state_node[code] = ua_node

        props = {
            "id": code,
            "katottg": code,
            "koatuu": row["koatuu"] or None,
            "level": "oblast",
            "category": row["category"],
            "category_name": row["category_name"],
            "name_uk": row["name"],
            "full_name_uk": widget_info["name_uk"],
            "name_en": widget_info["name_en"],
            "parent_id": "UA",
            "oblast_id": code,
            "widget_id": widget_info["widget_id"],
            "alerts_in_ua_uid": aiu_uid,
            "ukrainealarm_id": ua_id,
            "ubilling_key": ub_key,
            "centroid": centroid,
            "bbox": bbox,
            "area_km2": float(row["area_km2"]) if row["area_km2"] else None,
            "osm_id": osm_id or None,
            "vertex_count": verts,
            "geometry_match_rule": row["match"],
            "geometry_status": "verified",
        }
        oblast_features.append({"type": "Feature", "id": code, "properties": props, "geometry": geom})
        oblast_meta_map[code] = {
            "id": code,
            "katottg": code,
            "koatuu": row["koatuu"] or None,
            "name_uk": row["name"],
            "full_name_uk": widget_info["name_uk"],
            "name_en": widget_info["name_en"],
            "category": row["category"],
            "parent_id": "UA",
            "geometry_status": "verified",
            "widget_id": widget_info["widget_id"],
            "ubilling_key": ub_key,
            "alerts_in_ua_uid": aiu_uid,
            "ukrainealarm_id": ua_id,
            "district_count": 0,
            "hromada_count_verified": 0,
            "hromada_count_missing_geometry": 0,
        }

    # ---------------- Build Districts ----------------
    # Build per-oblast district lookups from states.json
    ua_district_by_oblast_norm: Dict[str, Dict[str, Dict[str, Any]]] = {}
    for ocode, snode in oblast_state_node.items():
        dmap: Dict[str, Dict[str, Any]] = {}
        for dnode in snode.get("districts", []):
            dmap[norm_raion(dnode["districtName"])] = dnode
        ua_district_by_oblast_norm[ocode] = dmap

    # Track exact oblast-scoped alerts.in.ua district UIDs from location_uid_resolver.py order
    # (Each oblast in location_uid_resolver.py lists its own districts immediately after it.)
    aiu_raion_scoped: Dict[Tuple[str, str], int] = {}
    current_ocode: Optional[str] = None
    norm_oblast_to_code = {norm_oblast(v["full_name_uk"]): k for k, v in oblast_meta_map.items()}
    for uid, label in aiu_uid_to_name.items():
        if "область" in label or label in ("м. Київ", "м. Севастополь", "Автономна Республіка Крим"):
            current_ocode = norm_oblast_to_code.get(norm_oblast(label))
        elif label.endswith("район") and current_ocode is not None:
            aiu_raion_scoped[(current_ocode, norm_raion(label))] = uid

    district_stats = make_stats()
    district_self_xing_feats: List[str] = []
    district_features: List[Dict[str, Any]] = []
    district_bboxes: Dict[str, List[float]] = {}
    district_meta_map: Dict[str, Dict[str, Any]] = {}
    district_ua_node: Dict[str, Dict[str, Any]] = {}
    seen_osm_l2: set[int] = set()
    geom_fp_l2: set[str] = set()
    spatial_warnings_l2: List[str] = []

    for code in sorted(k_districts):
        row = k_districts[code]
        ocode = row["region_code"]
        oblast_meta_map[ocode]["district_count"] += 1
        raw_entry = raw_geoms.get(code)
        if raw_entry is None:
            raise ValueError(f"Missing required L2 district geometry for {code} ({row['full_name']})")
        geom_raw, osm_id = raw_entry
        if osm_id in seen_osm_l2:
            raise ValueError(f"Duplicate L2 osm_id {osm_id} for {code}")
        seen_osm_l2.add(osm_id)
        geom, bbox, centroid, verts, self_xings = clean_geometry(geom_raw, district_stats)
        if self_xings > 0:
            district_self_xing_feats.append(code)
        if geom is None or bbox is None or centroid is None:
            raise ValueError(f"Degenerate L2 geometry for {code}")
        fp = hashlib.sha1(json.dumps(geom, separators=(",", ":")).encode("utf-8")).hexdigest()
        if fp in geom_fp_l2:
            raise ValueError(f"Duplicate L2 geometry fingerprint for {code}")
        geom_fp_l2.add(fp)
        district_bboxes[code] = bbox

        ob = oblast_bboxes[ocode]
        if not (
            ob[0] - PARENT_BBOX_TOL <= centroid[0] <= ob[2] + PARENT_BBOX_TOL
            and ob[1] - PARENT_BBOX_TOL <= centroid[1] <= ob[3] + PARENT_BBOX_TOL
        ):
            spatial_warnings_l2.append(f"{code} ({row['full_name']}) centroid {centroid} outside {ocode} bbox {ob}")

        nr = norm_raion(row["full_name"])
        dnode = ua_district_by_oblast_norm.get(ocode, {}).get(nr)
        ua_id = int(dnode["districtId"]) if dnode is not None else None
        if dnode is not None:
            district_ua_node[code] = dnode
        aiu_uid = aiu_raion_scoped.get((ocode, nr))
        if aiu_uid is None and ua_id is not None and ua_id in aiu_uid_to_name:
            aiu_uid = ua_id

        name_en = f"{transliterate_uk(row['name'])} Raion"
        props = {
            "id": code,
            "katottg": code,
            "koatuu": row["koatuu"] or None,
            "level": "district",
            "category": row["category"],
            "category_name": row["category_name"],
            "name_uk": row["name"],
            "full_name_uk": row["full_name"],
            "name_en": name_en,
            "parent_id": ocode,
            "oblast_id": ocode,
            "oblast_name_uk": oblast_meta_map[ocode]["full_name_uk"],
            "alerts_in_ua_uid": aiu_uid,
            "ukrainealarm_id": ua_id,
            "centroid": centroid,
            "bbox": bbox,
            "area_km2": float(row["area_km2"]) if row["area_km2"] else None,
            "osm_id": osm_id or None,
            "vertex_count": verts,
            "geometry_match_rule": row["match"],
            "geometry_status": "verified",
        }
        district_features.append({"type": "Feature", "id": code, "properties": props, "geometry": geom})
        district_meta_map[code] = {
            "id": code,
            "katottg": code,
            "koatuu": row["koatuu"] or None,
            "name_uk": row["name"],
            "full_name_uk": row["full_name"],
            "name_en": name_en,
            "parent_id": ocode,
            "oblast_id": ocode,
            "geometry_status": "verified",
            "alerts_in_ua_uid": aiu_uid,
            "ukrainealarm_id": ua_id,
            "hromada_count_verified": 0,
            "hromada_count_missing_geometry": 0,
        }

    # ---------------- Build Hromadas ----------------
    hromada_stats = make_stats()
    hromada_self_xing_feats: List[str] = []
    hromada_features: List[Dict[str, Any]] = []
    hromada_meta_map: Dict[str, Dict[str, Any]] = {}
    missing_geometry_territories: List[Dict[str, Any]] = []
    seen_osm_l3: set[int] = set()
    geom_fp_l3: set[str] = set()
    spatial_warnings_l3: List[str] = []

    # Prepare district-scoped community maps from states.json
    matched_ua_comm_ids: set[int] = set()
    matched_hromada_api: Dict[str, Dict[str, Any]] = {}
    district_comm_lookup: Dict[str, Dict[str, List[Dict[str, Any]]]] = {}
    for dcode, dnode in district_ua_node.items():
        n_raion = norm_raion(district_meta_map[dcode]["full_name_uk"])
        cmap: Dict[str, List[Dict[str, Any]]] = defaultdict(list)
        for cnode in dnode.get("communities", []):
            cid = int(cnode["communityId"])
            if cid in VERIFIED_COMMUNITY_ID_OVERRIDES:
                target_hcode = VERIFIED_COMMUNITY_ID_OVERRIDES[cid]
                if target_hcode not in k_hromadas or k_hromadas[target_hcode]["raion_code"] != dcode:
                    raise ValueError(
                        f"Invalid VERIFIED_COMMUNITY_ID_OVERRIDES entry {cid} -> {target_hcode} (district {dcode})"
                    )
                if target_hcode in matched_hromada_api:
                    raise ValueError(f"Duplicate override assignment for {target_hcode}")
                matched_hromada_api[target_hcode] = cnode
                matched_ua_comm_ids.add(cid)
                continue
            nh = norm_hromada(cnode["communityName"])
            nh = VERIFIED_HROMADA_ALIASES.get((n_raion, nh), nh)
            cmap[nh].append(cnode)
        district_comm_lookup[dcode] = cmap

    for code in sorted(k_hromadas):
        if code in matched_hromada_api:
            continue
        row = k_hromadas[code]
        dcode = row["raion_code"]
        nh = norm_hromada(row["full_name"])
        cands = district_comm_lookup.get(dcode, {}).get(nh, [])
        if len(cands) == 1:
            matched_hromada_api[code] = cands[0]
            matched_ua_comm_ids.add(int(cands[0]["communityId"]))

    for code in sorted(k_hromadas):
        row = k_hromadas[code]
        dcode = row["raion_code"]
        ocode = row["region_code"]
        cnode = matched_hromada_api.get(code)
        ua_id = int(cnode["communityId"]) if cnode is not None else None
        aiu_uid = ua_id  # UkraineAlarm & alerts.in.ua share numeric community IDs

        raw_entry = raw_geoms.get(code)
        h_name_en = f"{transliterate_uk(row['name'])} Hromada"
        if raw_entry is None:
            # STRICT RULE: Never fabricate missing geometry.
            oblast_meta_map[ocode]["hromada_count_missing_geometry"] += 1
            district_meta_map[dcode]["hromada_count_missing_geometry"] += 1
            missing_geometry_territories.append(
                {
                    "id": code,
                    "katottg": code,
                    "level": "hromada",
                    "name_uk": row["name"],
                    "full_name_uk": row["full_name"],
                    "name_en": h_name_en,
                    "district_id": dcode,
                    "oblast_id": ocode,
                    "geometry_status": "missing_no_authoritative_source",
                    "match_in_source": row["match"],
                    "reason": (
                        "No authoritative polygon boundary available in OpenStreetMap/KATOTTG "
                        "(AR Crimea under temporary occupation); geometry intentionally not fabricated."
                        if ocode == "UA01000000000013043"
                        else "No authoritative polygon boundary found in source dataset; geometry intentionally not fabricated."
                    ),
                }
            )
            hromada_meta_map[code] = {
                "id": code,
                "katottg": code,
                "koatuu": row["koatuu"] or None,
                "name_uk": row["name"],
                "full_name_uk": row["full_name"],
                "name_en": h_name_en,
                "parent_id": dcode,
                "district_id": dcode,
                "oblast_id": ocode,
                "geometry_status": "missing_no_authoritative_source",
                "ukrainealarm_id": ua_id,
                "alerts_in_ua_uid": aiu_uid,
            }
            continue

        geom_raw, osm_id = raw_entry
        if osm_id in seen_osm_l3:
            raise ValueError(f"Duplicate L3 osm_id {osm_id} for {code}")
        seen_osm_l3.add(osm_id)
        geom, bbox, centroid, verts, self_xings = clean_geometry(geom_raw, hromada_stats)
        if self_xings > 0:
            hromada_self_xing_feats.append(code)
        if geom is None or bbox is None or centroid is None:
            raise ValueError(f"Degenerate L3 geometry for {code}")
        fp = hashlib.sha1(json.dumps(geom, separators=(",", ":")).encode("utf-8")).hexdigest()
        if fp in geom_fp_l3:
            raise ValueError(f"Duplicate L3 geometry fingerprint for {code}")
        geom_fp_l3.add(fp)

        db = district_bboxes[dcode]
        if not (
            db[0] - PARENT_BBOX_TOL <= centroid[0] <= db[2] + PARENT_BBOX_TOL
            and db[1] - PARENT_BBOX_TOL <= centroid[1] <= db[3] + PARENT_BBOX_TOL
        ):
            spatial_warnings_l3.append(f"{code} ({row['full_name']}) centroid {centroid} outside {dcode} bbox {db}")

        oblast_meta_map[ocode]["hromada_count_verified"] += 1
        district_meta_map[dcode]["hromada_count_verified"] += 1

        props = {
            "id": code,
            "katottg": code,
            "koatuu": row["koatuu"] or None,
            "level": "hromada",
            "category": row["category"],
            "category_name": row["category_name"],
            "name_uk": row["name"],
            "full_name_uk": row["full_name"],
            "name_en": h_name_en,
            "parent_id": dcode,
            "district_id": dcode,
            "district_name_uk": district_meta_map[dcode]["full_name_uk"],
            "oblast_id": ocode,
            "oblast_name_uk": oblast_meta_map[ocode]["full_name_uk"],
            "ukrainealarm_id": ua_id,
            "alerts_in_ua_uid": aiu_uid,
            "centroid": centroid,
            "bbox": bbox,
            "area_km2": float(row["area_km2"]) if row["area_km2"] else None,
            "osm_id": osm_id or None,
            "vertex_count": verts,
            "geometry_match_rule": row["match"],
            "geometry_status": "verified",
        }
        hromada_features.append({"type": "Feature", "id": code, "properties": props, "geometry": geom})
        hromada_meta_map[code] = {
            "id": code,
            "katottg": code,
            "koatuu": row["koatuu"] or None,
            "name_uk": row["name"],
            "full_name_uk": row["full_name"],
            "name_en": h_name_en,
            "parent_id": dcode,
            "district_id": dcode,
            "oblast_id": ocode,
            "geometry_status": "verified",
            "ukrainealarm_id": ua_id,
            "alerts_in_ua_uid": aiu_uid,
        }

    # Global ID uniqueness assertion across all 3 layers
    all_ids = (
        [f["id"] for f in oblast_features]
        + [f["id"] for f in district_features]
        + [f["id"] for f in hromada_features]
        + [m["id"] for m in missing_geometry_territories]
    )
    if len(set(all_ids)) != len(all_ids):
        raise RuntimeError("Global canonical ID collision detected!")

    # API discrepancies
    oblasts_without_ua = [
        {"id": k, "name_uk": v["full_name_uk"]}
        for k, v in oblast_meta_map.items()
        if v["ukrainealarm_id"] is None
    ]
    oblasts_without_ubilling = [
        {"id": k, "name_uk": v["full_name_uk"]}
        for k, v in oblast_meta_map.items()
        if v["ubilling_key"] is None
    ]
    districts_without_api = [
        {"id": k, "name_uk": v["full_name_uk"], "oblast_id": v["oblast_id"], "missing_aiu": v["alerts_in_ua_uid"] is None, "missing_ua": v["ukrainealarm_id"] is None}
        for k, v in district_meta_map.items()
        if v["alerts_in_ua_uid"] is None or v["ukrainealarm_id"] is None
    ]
    hromadas_without_api_mainland = [
        {"id": k, "name_uk": v["full_name_uk"], "district_id": v["district_id"], "district_name_uk": district_meta_map[v["district_id"]]["full_name_uk"], "oblast_name_uk": oblast_meta_map[v["oblast_id"]]["full_name_uk"]}
        for k, v in hromada_meta_map.items()
        if v["geometry_status"] == "verified" and v["ukrainealarm_id"] is None
    ]
    unmatched_api_communities: List[Dict[str, Any]] = []
    for snode in states_data:
        for dnode in snode.get("districts", []):
            for cnode in dnode.get("communities", []):
                cid = int(cnode["communityId"])
                if cid not in matched_ua_comm_ids:
                    unmatched_api_communities.append(
                        {
                            "communityId": cid,
                            "communityName": cnode["communityName"],
                            "districtId": int(dnode["districtId"]),
                            "districtName": dnode["districtName"],
                            "stateId": int(snode["stateId"]),
                            "stateName": snode["stateName"],
                        }
                    )

    # Reverse indexes
    widget_id_to_katottg = {v["widget_id"]: k for k, v in oblast_meta_map.items()}
    ubilling_key_to_katottg = {
        v["ubilling_key"]: k for k, v in oblast_meta_map.items() if v["ubilling_key"] is not None
    }
    aiu_uid_to_katottg: Dict[str, str] = {}
    ua_id_to_katottg: Dict[str, str] = {}
    for layer_map in (oblast_meta_map, district_meta_map, hromada_meta_map):
        for code, info in layer_map.items():
            if info["alerts_in_ua_uid"] is not None:
                sk = str(info["alerts_in_ua_uid"])
                if sk in aiu_uid_to_katottg:
                    raise RuntimeError(f"Duplicate alerts_in_ua_uid {sk}: {aiu_uid_to_katottg[sk]} vs {code}")
                aiu_uid_to_katottg[sk] = code
            if info["ukrainealarm_id"] is not None:
                sk = str(info["ukrainealarm_id"])
                if sk in ua_id_to_katottg:
                    raise RuntimeError(f"Duplicate ukrainealarm_id {sk}: {ua_id_to_katottg[sk]} vs {code}")
                ua_id_to_katottg[sk] = code

    def write_fc(
        filename: str,
        name: str,
        layer: str,
        features: List[Dict[str, Any]],
        stats: Dict[str, int],
        missing_cnt: int,
        spatial_warns: List[str],
        self_xing_feats: List[str],
    ) -> int:
        fc = {
            "type": "FeatureCollection",
            "name": name,
            "metadata": {
                "dataset_name": "Ukraine Administrative Boundaries Geodata",
                "dataset_version": DATASET_VERSION,
                "layer": layer,
                "generated_at": generated_at,
                "crs": "EPSG:4326",
                "crs_urn": "urn:ogc:def:crs:OGC:1.3:CRS84",
                "id_system": "KATOTTG (UA + 17 digits)",
                "feature_count": len(features),
                "missing_geometry_count": missing_cnt,
                "license": "ODbL-1.0 (OpenStreetMap geometries) + Open Data of Ukraine (KATOTTG) + MIT (API mappings & scripts)",
                "sources": sources_meta,
                "integrity": {
                    "wgs84_verified": True,
                    "all_rings_closed": True,
                    "rfc7946_winding": True,
                    "parent_links_valid": True,
                    "spatial_parent_bbox_warnings": len(spatial_warns),
                    "self_intersection_features": self_xing_feats,
                    **stats,
                },
            },
            "features": features,
        }
        out_path = out_dir / filename
        data = json.dumps(fc, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        out_path.write_bytes(data)
        return len(data)

    print("[5/5] Writing outputs...")
    sz_ob = write_fc("oblasts.geojson", "ukraine_oblasts", "oblast", oblast_features, oblast_stats, 0, [], oblast_self_xing_feats)
    sz_di = write_fc("districts.geojson", "ukraine_districts", "district", district_features, district_stats, 0, spatial_warnings_l2, district_self_xing_feats)
    sz_hr = write_fc("hromadas.geojson", "ukraine_hromadas", "hromada", hromada_features, hromada_stats, len(missing_geometry_territories), spatial_warnings_l3, hromada_self_xing_feats)

    region_mapping = {
        "metadata": {
            "dataset_name": "Ukraine Administrative Boundaries & Alert API Mapping",
            "dataset_version": DATASET_VERSION,
            "generated_at": generated_at,
            "crs": "EPSG:4326",
            "id_system": "KATOTTG (UA + 17 digits)",
            "license": "ODbL-1.0 (OpenStreetMap geometries) + Open Data of Ukraine (KATOTTG) + MIT (API mappings & scripts)",
            "sources": sources_meta,
            "counts": {
                "oblasts_total": len(oblast_meta_map),
                "oblasts_with_geometry": len(oblast_features),
                "districts_total": len(district_meta_map),
                "districts_with_geometry": len(district_features),
                "hromadas_total_katottg": len(hromada_meta_map),
                "hromadas_with_geometry": len(hromada_features),
                "hromadas_missing_geometry": len(missing_geometry_territories),
            },
            "api_coverage_summary": {
                "oblasts_widget_id": sum(1 for v in oblast_meta_map.values() if v["widget_id"]),
                "oblasts_ubilling_key": sum(1 for v in oblast_meta_map.values() if v["ubilling_key"]),
                "oblasts_alerts_in_ua_uid": sum(1 for v in oblast_meta_map.values() if v["alerts_in_ua_uid"] is not None),
                "oblasts_ukrainealarm_id": sum(1 for v in oblast_meta_map.values() if v["ukrainealarm_id"] is not None),
                "districts_alerts_in_ua_uid": sum(1 for v in district_meta_map.values() if v["alerts_in_ua_uid"] is not None),
                "districts_ukrainealarm_id": sum(1 for v in district_meta_map.values() if v["ukrainealarm_id"] is not None),
                "hromadas_verified_with_api_id": sum(
                    1 for v in hromada_meta_map.values() if v["geometry_status"] == "verified" and v["ukrainealarm_id"] is not None
                ),
                "hromadas_verified_without_api_id": len(hromadas_without_api_mainland),
                "api_communities_total_in_states_json": sum(
                    len(d.get("communities", [])) for s in states_data for d in s.get("districts", [])
                ),
                "api_communities_matched": len(matched_ua_comm_ids),
                "api_communities_unmatched": len(unmatched_api_communities),
            },
            "integrity": {
                "oblasts": oblast_stats,
                "districts": district_stats,
                "hromadas": hromada_stats,
                "self_intersection_features": {
                    "oblasts": oblast_self_xing_feats,
                    "districts": district_self_xing_feats,
                    "hromadas": hromada_self_xing_feats,
                },
                "spatial_warnings_districts": len(spatial_warnings_l2),
                "spatial_warnings_hromadas": len(spatial_warnings_l3),
            },
        },
        "oblasts": oblast_meta_map,
        "districts": district_meta_map,
        "hromadas": hromada_meta_map,
        "indexes": {
            "widget_id_to_katottg": widget_id_to_katottg,
            "ubilling_key_to_katottg": ubilling_key_to_katottg,
            "alerts_in_ua_uid_to_katottg": aiu_uid_to_katottg,
            "ukrainealarm_id_to_katottg": ua_id_to_katottg,
        },
        "special_status_cities": [
            {
                "id": "UA80000000000093317",
                "name_uk": "м. Київ",
                "name_en": "Kyiv City",
                "note": "City with special status under Constitution of Ukraine (Art. 133). Has no Level-2 raions or Level-3 hromadas in KATOTTG; urban districts are Level-5 units.",
            },
            {
                "id": "UA85000000000065278",
                "name_uk": "м. Севастополь",
                "name_en": "Sevastopol",
                "note": "City with special status under Constitution of Ukraine (Art. 133). Has no Level-2 raions or Level-3 hromadas in KATOTTG; urban districts are Level-5 units.",
            },
        ],
        "missing_geometry_territories": missing_geometry_territories,
        "api_discrepancies": {
            "oblasts_without_ukrainealarm_id": oblasts_without_ua,
            "oblasts_without_ubilling_key": oblasts_without_ubilling,
            "districts_without_api_id": districts_without_api,
            "hromadas_without_api_id_mainland": hromadas_without_api_mainland,
            "api_communities_unmatched_in_katottg": unmatched_api_communities,
        },
    }
    rm_path = out_dir / "region_mapping.json"
    rm_bytes = json.dumps(region_mapping, ensure_ascii=False, indent=2).encode("utf-8")
    rm_path.write_bytes(rm_bytes)

    total_mb = (sz_ob + sz_di + sz_hr + len(rm_bytes)) / (1024 * 1024)
    print(f"      oblasts.geojson:     {len(oblast_features):>4} features | {sz_ob / (1024*1024):6.2f} MB | stats={oblast_stats}")
    print(f"      districts.geojson:   {len(district_features):>4} features | {sz_di / (1024*1024):6.2f} MB | stats={district_stats}")
    print(f"      hromadas.geojson:    {len(hromada_features):>4} features | {sz_hr / (1024*1024):6.2f} MB | stats={hromada_stats}")
    print(f"      region_mapping.json: {len(rm_bytes) / (1024*1024):6.2f} MB | total={total_mb:.2f} MB")
    print(f"      spatial warnings: L2={len(spatial_warnings_l2)}, L3={len(spatial_warnings_l3)}")
    print(f"      missing geometry territories: {len(missing_geometry_territories)}")
    print("      API coverage:", json.dumps(region_mapping["metadata"]["api_coverage_summary"], ensure_ascii=False))
    if spatial_warnings_l2:
        print("      L2 spatial warnings:", spatial_warnings_l2[:5])
    if spatial_warnings_l3:
        print("      L3 spatial warnings:", spatial_warnings_l3[:5])
    return 0


if __name__ == "__main__":
    sys.exit(main())
