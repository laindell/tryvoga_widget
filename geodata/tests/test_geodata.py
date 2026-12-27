"""Automated validation suite for Ukraine administrative geodata package."""

from __future__ import annotations

import json
import math
import re
from pathlib import Path
from typing import Any, Dict, List, Tuple

import pytest

GEODATA_DIR = Path(__file__).resolve().parent.parent
KATOTTG_RE = re.compile(r"^UA\d{17}$")
UKRAINE_BBOX = (22.0, 44.0, 40.5, 52.6)
PARENT_BBOX_TOL = 0.05


def _load_json(name: str) -> Dict[str, Any]:
    path = GEODATA_DIR / name
    assert path.exists(), f"Missing required deliverable: {path}"
    return json.loads(path.read_text(encoding="utf-8"))


def _signed_area(ring: List[List[float]]) -> float:
    total = 0.0
    for i in range(len(ring) - 1):
        x1, y1 = ring[i]
        x2, y2 = ring[i + 1]
        total += x1 * y2 - x2 * y1
    return 0.5 * total


def _iter_polys(geom: Dict[str, Any]) -> List[List[List[List[float]]]]:
    if geom["type"] == "Polygon":
        return [geom["coordinates"]]
    if geom["type"] == "MultiPolygon":
        return geom["coordinates"]
    raise AssertionError(f"Unsupported geometry type: {geom['type']}")


@pytest.fixture(scope="module")
def oblasts_fc() -> Dict[str, Any]:
    return _load_json("oblasts.geojson")


@pytest.fixture(scope="module")
def districts_fc() -> Dict[str, Any]:
    return _load_json("districts.geojson")


@pytest.fixture(scope="module")
def hromadas_fc() -> Dict[str, Any]:
    return _load_json("hromadas.geojson")


@pytest.fixture(scope="module")
def region_mapping() -> Dict[str, Any]:
    return _load_json("region_mapping.json")


def test_deliverables_exist() -> None:
    for fname in (
        "oblasts.geojson",
        "districts.geojson",
        "hromadas.geojson",
        "region_mapping.json",
        "README.md",
    ):
        p = GEODATA_DIR / fname
        assert p.is_file() and p.stat().st_size > 0, f"Missing or empty: {p}"


def test_metadata_version_crs_license(
    oblasts_fc: Dict[str, Any],
    districts_fc: Dict[str, Any],
    hromadas_fc: Dict[str, Any],
    region_mapping: Dict[str, Any],
) -> None:
    for label, doc in (
        ("oblasts.geojson", oblasts_fc),
        ("districts.geojson", districts_fc),
        ("hromadas.geojson", hromadas_fc),
        ("region_mapping.json", region_mapping),
    ):
        meta = doc.get("metadata")
        assert isinstance(meta, dict), f"{label}: missing metadata"
        assert meta.get("dataset_version"), f"{label}: missing dataset_version"
        assert meta.get("crs") == "EPSG:4326", f"{label}: unexpected crs {meta.get('crs')}"
        assert meta.get("id_system"), f"{label}: missing id_system"
        assert meta.get("license"), f"{label}: missing license"
        assert isinstance(meta.get("sources"), list) and len(meta["sources"]) >= 4, (
            f"{label}: missing sources"
        )


def test_expected_feature_counts(
    oblasts_fc: Dict[str, Any],
    districts_fc: Dict[str, Any],
    hromadas_fc: Dict[str, Any],
    region_mapping: Dict[str, Any],
) -> None:
    assert len(oblasts_fc["features"]) == 27
    assert len(districts_fc["features"]) == 136
    assert len(hromadas_fc["features"]) == 1469
    assert oblasts_fc["metadata"]["feature_count"] == 27
    assert districts_fc["metadata"]["feature_count"] == 136
    assert hromadas_fc["metadata"]["feature_count"] == 1469
    assert len(region_mapping["missing_geometry_territories"]) == 303
    assert hromadas_fc["metadata"]["missing_geometry_count"] == 303


def test_unified_ids_unique_and_no_duplicates(
    oblasts_fc: Dict[str, Any],
    districts_fc: Dict[str, Any],
    hromadas_fc: Dict[str, Any],
    region_mapping: Dict[str, Any],
) -> None:
    global_ids = set()
    for label, fc in (
        ("oblasts", oblasts_fc),
        ("districts", districts_fc),
        ("hromadas", hromadas_fc),
    ):
        seen_osm = set()
        for feat in fc["features"]:
            fid = feat["id"]
            props = feat["properties"]
            assert KATOTTG_RE.match(fid), f"{label}: invalid KATOTTG id {fid}"
            assert props["id"] == fid and props["katottg"] == fid
            assert fid not in global_ids, f"Duplicate canonical id across layers: {fid}"
            global_ids.add(fid)

            osm_id = props.get("osm_id")
            if osm_id is not None:
                assert osm_id not in seen_osm, f"{label}: duplicate osm_id {osm_id}"
                seen_osm.add(osm_id)

    missing_ids = [m["id"] for m in region_mapping["missing_geometry_territories"]]
    assert len(set(missing_ids)) == len(missing_ids)
    for mid in missing_ids:
        assert KATOTTG_RE.match(mid)
        assert mid not in global_ids, f"Missing-geometry territory must NOT be fabricated in GeoJSON: {mid}"
        assert region_mapping["hromadas"][mid]["geometry_status"] == "missing_no_authoritative_source"
        assert region_mapping["hromadas"][mid]["oblast_id"] == "UA01000000000013043"


def test_parent_referential_integrity(
    oblasts_fc: Dict[str, Any],
    districts_fc: Dict[str, Any],
    hromadas_fc: Dict[str, Any],
) -> None:
    oblast_map = {f["id"]: f["properties"] for f in oblasts_fc["features"]}
    district_map = {f["id"]: f["properties"] for f in districts_fc["features"]}

    for feat in oblasts_fc["features"]:
        props = feat["properties"]
        assert props["parent_id"] == "UA"
        assert props["oblast_id"] == feat["id"]

    for feat in districts_fc["features"]:
        props = feat["properties"]
        assert props["parent_id"] == props["oblast_id"]
        assert props["oblast_id"] in oblast_map, f"Orphan district {feat['id']}"

    for feat in hromadas_fc["features"]:
        props = feat["properties"]
        d_id = props["district_id"]
        o_id = props["oblast_id"]
        assert props["parent_id"] == d_id
        assert d_id in district_map, f"Orphan hromada {feat['id']} -> {d_id}"
        assert o_id in oblast_map, f"Unknown oblast for hromada {feat['id']} -> {o_id}"
        assert district_map[d_id]["oblast_id"] == o_id, (
            f"Oblast mismatch for hromada {feat['id']}: {o_id} vs {district_map[d_id]['oblast_id']}"
        )


def test_polygon_and_wgs84_integrity(
    oblasts_fc: Dict[str, Any],
    districts_fc: Dict[str, Any],
    hromadas_fc: Dict[str, Any],
) -> None:
    min_lon, min_lat, max_lon, max_lat = UKRAINE_BBOX
    for label, fc in (
        ("oblasts", oblasts_fc),
        ("districts", districts_fc),
        ("hromadas", hromadas_fc),
    ):
        for feat in fc["features"]:
            fid = feat["id"]
            geom = feat["geometry"]
            assert geom and geom["type"] in ("Polygon", "MultiPolygon"), f"{label}/{fid}: invalid geometry"
            polys = _iter_polys(geom)
            assert len(polys) >= 1, f"{label}/{fid}: empty geometry"
            for poly in polys:
                assert len(poly) >= 1
                for r_idx, ring in enumerate(poly):
                    assert len(ring) >= 4, f"{label}/{fid}: ring has <4 vertices"
                    assert ring[0] == ring[-1], f"{label}/{fid}: ring not closed"
                    for i, pt in enumerate(ring):
                        lon, lat = pt
                        assert math.isfinite(lon) and math.isfinite(lat), f"{label}/{fid}: non-finite coord"
                        assert min_lon <= lon <= max_lon and min_lat <= lat <= max_lat, (
                            f"{label}/{fid}: out of WGS84 Ukraine bounds: {pt}"
                        )
                        if i > 0:
                            assert pt != ring[i - 1], f"{label}/{fid}: consecutive duplicate vertex"
                    area = _signed_area(ring)
                    assert abs(area) > 0.0, f"{label}/{fid}: zero-area ring"
                    if r_idx == 0:
                        assert area > 0.0, f"{label}/{fid}: exterior ring must be CCW (RFC 7946)"
                    else:
                        assert area < 0.0, f"{label}/{fid}: hole ring must be CW (RFC 7946)"


def test_spatial_parent_containment(
    oblasts_fc: Dict[str, Any],
    districts_fc: Dict[str, Any],
    hromadas_fc: Dict[str, Any],
) -> None:
    oblast_bbox = {f["id"]: f["properties"]["bbox"] for f in oblasts_fc["features"]}
    district_bbox = {f["id"]: f["properties"]["bbox"] for f in districts_fc["features"]}

    for feat in districts_fc["features"]:
        cx, cy = feat["properties"]["centroid"]
        b0, b1, b2, b3 = oblast_bbox[feat["properties"]["oblast_id"]]
        assert b0 - PARENT_BBOX_TOL <= cx <= b2 + PARENT_BBOX_TOL
        assert b1 - PARENT_BBOX_TOL <= cy <= b3 + PARENT_BBOX_TOL

    for feat in hromadas_fc["features"]:
        cx, cy = feat["properties"]["centroid"]
        b0, b1, b2, b3 = district_bbox[feat["properties"]["district_id"]]
        assert b0 - PARENT_BBOX_TOL <= cx <= b2 + PARENT_BBOX_TOL
        assert b1 - PARENT_BBOX_TOL <= cy <= b3 + PARENT_BBOX_TOL


def test_api_mappings_and_reverse_indexes(region_mapping: Dict[str, Any]) -> None:
    meta = region_mapping["metadata"]
    cov = meta["api_coverage_summary"]
    assert cov["oblasts_widget_id"] == 27
    assert cov["oblasts_alerts_in_ua_uid"] == 27
    assert cov["oblasts_ubilling_key"] == 26
    assert cov["oblasts_ukrainealarm_id"] == 25
    assert cov["districts_alerts_in_ua_uid"] == 126
    assert cov["districts_ukrainealarm_id"] == 122
    assert cov["api_communities_total_in_states_json"] == 1458
    assert cov["api_communities_matched"] == 1458
    assert cov["api_communities_unmatched"] == 0
    assert cov["hromadas_verified_with_api_id"] == 1458
    assert cov["hromadas_verified_without_api_id"] == 11

    oblasts = region_mapping["oblasts"]
    districts = region_mapping["districts"]
    hromadas = region_mapping["hromadas"]
    idx = region_mapping["indexes"]

    # Reverse index bijection checks
    for wid, code in idx["widget_id_to_katottg"].items():
        assert oblasts[code]["widget_id"] == wid
    for ukey, code in idx["ubilling_key_to_katottg"].items():
        assert oblasts[code]["ubilling_key"] == ukey

    all_records = {**oblasts, **districts, **hromadas}
    for uid_s, code in idx["alerts_in_ua_uid_to_katottg"].items():
        assert str(all_records[code]["alerts_in_ua_uid"]) == uid_s
    for aid_s, code in idx["ukrainealarm_id_to_katottg"].items():
        assert str(all_records[code]["ukrainealarm_id"]) == aid_s

    # All 11 verified mainland hromadas without API ID must belong to Luhansk occupied raions
    for item in region_mapping["api_discrepancies"]["hromadas_without_api_id_mainland"]:
        assert item["oblast_name_uk"] == "Луганська область"
