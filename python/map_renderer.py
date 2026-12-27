"""Pure PyQt6 vector map renderer for Ukraine plus 2-3 depth neighboring country regions."""

from __future__ import annotations

import math
from typing import Dict, List, Optional, Set, Tuple

from PyQt6.QtCore import QPointF, QRectF, Qt
from PyQt6.QtGui import QColor, QFont, QPainter, QPainterPath, QPen, QPolygonF

from regions import (
    NEIGHBORS,
    REGION_BY_ID,
    NeighborRegion,
    load_country_borders,
    load_map_geometry,
    load_neighbor_regions,
    region_short_name,
)

# Latitude correction factor so Ukraine renders in realistic geographic proportions.
_COS_LAT = math.cos(math.radians(49.0))

MIN_MAP_ZOOM = 0.65
MAX_MAP_ZOOM = 4.0

# Subtle country reference labels placed in surrounding margins outside Ukraine.
_COUNTRY_LABELS: Tuple[Tuple[str, str, float, float], ...] = (
    ("Польща", "Poland", 20.6, 51.4),
    ("Білорусь", "Belarus", 28.0, 53.3),
    ("РФ", "RF", 41.2, 50.8),
    ("Молдова", "Moldova", 28.3, 47.0),
    ("Румунія", "Romania", 25.0, 46.1),
    ("Угорщина", "Hungary", 20.4, 47.3),
    ("Словаччина", "Slovakia", 20.8, 48.9),
)

DARK_MAP_PALETTE: Dict[str, QColor] = {
    "bg": QColor("#151517"),
    "calm": QColor("#2a2a2d"),
    "nb_calm": QColor("#303034"),
    "calm_border": QColor("#424247"),
    "sel_calm": QColor("#214135"),
    "sel_calm_border": QColor("#56c288"),
    "alert": QColor("#b83932"),
    "alert_border": QColor("#6e221e"),
    "alert_sel": QColor("#d9443b"),
    "alert_sel_border": QColor("#ffd6d3"),
    "nearby_border": QColor("#f2c14e"),
    "marker_calm": QColor("#6b7280"),
    "marker_ring": QColor("#f3f3f3"),
    "label_calm": QColor(220, 224, 230, 175),
    "label_sel": QColor("#ffffff"),
    "label_alert": QColor("#fff1f0"),
    "label_shadow": QColor(0, 0, 0, 190),
    # Surrounding foreign regions (noticeably darker than Ukraine)
    "ext_d1": QColor(18, 19, 23, 215),
    "ext_d2": QColor(14, 15, 19, 190),
    "ext_d3": QColor(11, 12, 16, 160),
    "ext_hover": QColor(32, 35, 42, 235),
    "ext_border": QColor(255, 255, 255, 12),
    "ext_country_border": QColor(255, 255, 255, 42),
    "ext_label": QColor(195, 200, 210, 68),
    "ua_outer": QColor(255, 255, 255, 72),
}

LIGHT_MAP_PALETTE: Dict[str, QColor] = {
    "bg": QColor("#eceff4"),
    "calm": QColor("#dce1e8"),
    "nb_calm": QColor("#cfd6df"),
    "calm_border": QColor("#b4bcc8"),
    "sel_calm": QColor("#ccead9"),
    "sel_calm_border": QColor("#137333"),
    "alert": QColor("#d93829"),
    "alert_border": QColor("#9e2419"),
    "alert_sel": QColor("#c42b1c"),
    "alert_sel_border": QColor("#ffffff"),
    "nearby_border": QColor("#8a5a00"),
    "marker_calm": QColor("#6b7280"),
    "marker_ring": QColor("#171717"),
    "label_calm": QColor(38, 42, 49, 195),
    "label_sel": QColor("#111827"),
    "label_alert": QColor("#ffffff"),
    "label_shadow": QColor(255, 255, 255, 165),
    "ext_d1": QColor(200, 206, 216, 215),
    "ext_d2": QColor(210, 215, 224, 190),
    "ext_d3": QColor(219, 224, 232, 165),
    "ext_hover": QColor(186, 194, 206, 235),
    "ext_border": QColor(0, 0, 0, 14),
    "ext_country_border": QColor(15, 23, 42, 40),
    "ext_label": QColor(48, 56, 70, 76),
    "ua_outer": QColor(15, 23, 42, 68),
}


class UkraineMapProjection:
    """Maps WGS84 (lon, lat) coordinates into a QRectF while preserving aspect ratio."""

    def __init__(
        self,
        target_rect: QRectF,
        padding: float = 6.0,
        include_neighbors: bool = False,
        zoom: float = 1.0,
        pan_x: float = 0.0,
        pan_y: float = 0.0,
    ) -> None:
        geom = load_map_geometry()
        min_lon, min_lat, max_lon, max_lat = geom.bounds
        if include_neighbors:
            min_lon -= 3.1
            max_lon += 3.6
            min_lat -= 1.4
            max_lat += 2.0
        self.min_lon = min_lon
        self.max_lat = max_lat
        world_w = (max_lon - min_lon) * _COS_LAT
        world_h = max_lat - min_lat
        avail_w = max(1.0, target_rect.width() - 2 * padding)
        avail_h = max(1.0, target_rect.height() - 2 * padding)
        base_scale = min(avail_w / world_w, avail_h / world_h)
        drawn_w = world_w * base_scale
        drawn_h = world_h * base_scale
        base_offset_x = target_rect.left() + (target_rect.width() - drawn_w) / 2.0
        base_offset_y = target_rect.top() + (target_rect.height() - drawn_h) / 2.0

        self.zoom = max(MIN_MAP_ZOOM, min(MAX_MAP_ZOOM, float(zoom)))
        self.pan_x = float(pan_x)
        self.pan_y = float(pan_y)
        cx = target_rect.center().x()
        cy = target_rect.center().y()
        self.scale = base_scale * self.zoom
        self.offset_x = cx + (base_offset_x - cx) * self.zoom + self.pan_x
        self.offset_y = cy + (base_offset_y - cy) * self.zoom + self.pan_y

    def project(self, lon: float, lat: float) -> QPointF:
        x = self.offset_x + (lon - self.min_lon) * _COS_LAT * self.scale
        y = self.offset_y + (self.max_lat - lat) * self.scale
        return QPointF(x, y)


def _build_polygons(proj: UkraineMapProjection) -> Dict[str, List[QPolygonF]]:
    geom = load_map_geometry()
    return {
        rid: [QPolygonF([proj.project(lon, lat) for lon, lat in ring]) for ring in rings]
        for rid, rings in geom.polygons.items()
    }


def _city_marker_radius(is_mini: bool, rid: str) -> float:
    if is_mini:
        return 2.0 if rid == "kyiv_city" else 1.25
    return 6.2 if rid == "kyiv_city" else 4.5


def hit_test_region(
    pos: QPointF,
    rect: QRectF,
    padding: float = 10.0,
    include_neighbors: bool = False,
    zoom: float = 1.0,
    pan_x: float = 0.0,
    pan_y: float = 0.0,
) -> Optional[str]:
    """Return the Ukrainian region ID at widget point `pos`, prioritizing city markers."""
    proj = UkraineMapProjection(
        rect,
        padding=padding,
        include_neighbors=include_neighbors,
        zoom=zoom,
        pan_x=pan_x,
        pan_y=pan_y,
    )
    for cid in ("kyiv_city", "sevastopol"):
        info = REGION_BY_ID[cid]
        center = proj.project(info.lon, info.lat)
        if math.hypot(pos.x() - center.x(), pos.y() - center.y()) <= _city_marker_radius(False, cid) + 4.5:
            return cid
    for rid, polys in _build_polygons(proj).items():
        if any(poly.containsPoint(pos, Qt.FillRule.OddEvenFill) for poly in polys):
            return rid
    return None


def hit_test_neighbor(
    pos: QPointF,
    rect: QRectF,
    padding: float = 2.0,
    zoom: float = 1.0,
    pan_x: float = 0.0,
    pan_y: float = 0.0,
) -> Optional[NeighborRegion]:
    """Return the neighboring-country region at widget point `pos`, if any."""
    proj = UkraineMapProjection(
        rect,
        padding=padding,
        include_neighbors=True,
        zoom=zoom,
        pan_x=pan_x,
        pan_y=pan_y,
    )
    for nb in load_neighbor_regions():
        for ring in nb.rings:
            poly = QPolygonF([proj.project(lon, lat) for lon, lat in ring])
            if poly.containsPoint(pos, Qt.FillRule.OddEvenFill):
                return nb
    return None


def draw_ukraine_map(
    painter: QPainter,
    rect: QRectF,
    alerts: Dict[str, bool],
    selected_region_id: str,
    hovered_region_id: Optional[str] = None,
    *,
    is_mini: bool = False,
    light_mode: bool = False,
    pulse_phase: float = 0.0,
    padding: float = 10.0,
    show_labels: bool = False,
    include_neighbors: bool = False,
    hovered_neighbor_id: Optional[str] = None,
    clip_radius: float = 0.0,
    zoom: float = 1.0,
    pan_x: float = 0.0,
    pan_y: float = 0.0,
    lang: str = "uk",
) -> None:
    """Render Ukraine map (and optional neighboring country context) onto `painter`."""
    painter.save()
    painter.setRenderHint(QPainter.RenderHint.Antialiasing, True)

    if clip_radius > 0.0 and not is_mini:
        clip_path = QPainterPath()
        clip_path.addRoundedRect(rect, clip_radius, clip_radius)
        painter.setClipPath(clip_path)

    pal = LIGHT_MAP_PALETTE if light_mode else DARK_MAP_PALETTE
    show_ext = include_neighbors and not is_mini
    proj = UkraineMapProjection(
        rect,
        padding=2.0 if is_mini else padding,
        include_neighbors=show_ext,
        zoom=1.0 if is_mini else zoom,
        pan_x=0.0 if is_mini else pan_x,
        pan_y=0.0 if is_mini else pan_y,
    )

    # 1. Surrounding foreign country ADM1 regions (2-3 regions deep) UNDER Ukraine
    if show_ext:
        ext_pen = QPen(pal["ext_border"], 0.65, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
        painter.setPen(ext_pen)
        neighbors_data = load_neighbor_regions()
        # Draw deeper layers first so depth-1 borders sit cleanly on top
        for nb in sorted(neighbors_data, key=lambda n: -n.depth):
            if nb.id == hovered_neighbor_id:
                fill = pal["ext_hover"]
            elif nb.depth == 1:
                fill = pal["ext_d1"]
            elif nb.depth == 2:
                fill = pal["ext_d2"]
            else:
                fill = pal["ext_d3"]
            painter.setBrush(fill)
            for ring in nb.rings:
                painter.drawPolygon(QPolygonF([proj.project(lon, lat) for lon, lat in ring]))

        # Crisp international borders for all 7 neighboring countries
        foreign_rings, _ = load_country_borders()
        if foreign_rings:
            painter.setBrush(Qt.BrushStyle.NoBrush)
            painter.setPen(
                QPen(pal["ext_country_border"], 0.95, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
            )
            for ring in foreign_rings:
                painter.drawPolygon(QPolygonF([proj.project(lon, lat) for lon, lat in ring]))

        # Subtle country labels outside Ukraine
        c_font = QFont("Segoe UI")
        c_font.setPixelSize(max(8, min(12, round(10 * (0.8 + 0.2 * proj.zoom)))))
        c_font.setWeight(QFont.Weight.DemiBold)
        painter.setFont(c_font)
        painter.setPen(pal["ext_label"])
        for cname_uk, cname_en, clon, clat in _COUNTRY_LABELS:
            pt = proj.project(clon, clat)
            if rect.contains(pt):
                painter.drawText(
                    QRectF(pt.x() - 44, pt.y() - 8, 88, 16),
                    Qt.AlignmentFlag.AlignCenter,
                    cname_en if lang == "en" else cname_uk,
                )

    # 2. Ukraine oblasts ON TOP
    polys_map = _build_polygons(proj)
    neighbors: Set[str] = set(NEIGHBORS.get(selected_region_id, []))
    sel_alert = bool(alerts.get(selected_region_id, False))
    pulse = 0.5 + 0.5 * math.sin(pulse_phase)

    mini_calm_fill = QColor(0, 0, 0, 44) if light_mode else QColor(255, 255, 255, 44)
    mini_calm_stroke = QColor(0, 0, 0, 56) if light_mode else QColor(255, 255, 255, 46)
    mini_alert_fill = QColor("#d93829") if light_mode else QColor("#b83932")
    mini_sel_calm_fill = QColor("#137333") if light_mode else QColor("#56c288")

    deferred: List[Tuple[str, QPolygonF]] = []

    for rid, polys in polys_map.items():
        is_alert = bool(alerts.get(rid, False))
        is_selected = rid == selected_region_id
        is_neighbor = rid in neighbors
        is_hovered = rid == hovered_region_id

        if is_mini:
            if is_selected and is_alert:
                fill = QColor("#c42b1c") if light_mode else QColor("#ff5252")
                border = QColor("#171717") if light_mode else QColor("#ffffff")
                width = 0.8
            elif is_neighbor and is_alert and not sel_alert:
                fill = mini_alert_fill
                border = QColor("#9a6700") if light_mode else QColor("#f2c14e")
                width = 0.7
            elif is_alert:
                fill = mini_alert_fill
                border = QColor(0, 0, 0, 62) if light_mode else QColor(0, 0, 0, 92)
                width = 0.35
            elif is_selected:
                fill = mini_sel_calm_fill
                border = QColor("#0d5023") if light_mode else QColor("#ffffff")
                width = 0.65
            else:
                fill = mini_calm_fill
                border = mini_calm_stroke
                width = 0.3
        else:
            if is_selected and is_alert:
                fill = pal["alert_sel"]
                border = pal["alert_sel_border"]
                width = 1.9
            elif is_neighbor and is_alert and not sel_alert:
                fill = pal["alert"]
                border = pal["nearby_border"]
                width = 1.5
            elif is_alert:
                fill = pal["alert"]
                border = pal["alert_border"]
                width = 0.85
            elif is_selected:
                fill = pal["sel_calm"]
                border = pal["sel_calm_border"]
                width = 1.9
            elif is_neighbor:
                fill = pal["nb_calm"]
                border = pal["calm_border"]
                width = 0.85
            else:
                fill = pal["calm"]
                border = pal["calm_border"]
                width = 0.85

            if is_hovered:
                fill = fill.darker(108) if light_mode else fill.lighter(120)
                border = QColor("#171717") if light_mode else QColor("#f3f3f3")
                width = max(width, 1.6)

        painter.setBrush(fill)
        painter.setPen(
            QPen(border, width, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
        )
        for poly in polys:
            painter.drawPolygon(poly)
            if not is_mini and (is_selected or is_hovered or (is_neighbor and is_alert and not sel_alert)):
                deferred.append((rid, poly))

    if not is_mini:
        # Ukraine outer state border drawn crisply above oblasts & foreign borders
        if show_ext:
            _, ukr_rings = load_country_borders()
            if ukr_rings:
                painter.setBrush(Qt.BrushStyle.NoBrush)
                painter.setPen(
                    QPen(pal["ua_outer"], 1.1, Qt.PenStyle.SolidLine, Qt.PenCapStyle.RoundCap, Qt.PenJoinStyle.RoundJoin)
                )
                for ring in ukr_rings:
                    painter.drawPolygon(QPolygonF([proj.project(lon, lat) for lon, lat in ring]))

        for rid, poly in deferred:
            is_alert = bool(alerts.get(rid, False))
            is_selected = rid == selected_region_id
            is_neighbor = rid in neighbors
            is_hovered = rid == hovered_region_id
            if is_selected and is_alert:
                c = QColor(pal["alert_sel_border"])
                c.setAlpha(int(215 + 40 * pulse))
                pen = QPen(c, 2.0)
            elif is_selected:
                own_nb_alert = any(alerts.get(n, False) for n in neighbors)
                pen = QPen(pal["nearby_border"] if own_nb_alert else pal["sel_calm_border"], 2.0)
            elif is_hovered:
                pen = QPen(QColor("#171717") if light_mode else QColor(243, 243, 243, 230), 1.7)
            elif is_neighbor and is_alert and not sel_alert:
                pen = QPen(pal["nearby_border"], 1.6)
            else:
                continue
            painter.setBrush(Qt.BrushStyle.NoBrush)
            painter.setPen(pen)
            painter.drawPolygon(poly)

    if show_labels and not is_mini:
        label_font = QFont("Segoe UI")
        base_px = 9 if show_ext else 10
        label_font.setPixelSize(max(7, min(13, round(base_px * (0.78 + 0.22 * proj.zoom)))))
        label_font.setWeight(QFont.Weight.Medium)
        painter.setFont(label_font)
        for rid, info in REGION_BY_ID.items():
            if info.is_city_marker:
                continue
            pt = proj.project(info.lon + (0.18 if rid == "rivne" else 0.0), info.lat)
            text = region_short_name(rid, lang)
            is_alert = bool(alerts.get(rid, False))
            is_selected = rid == selected_region_id
            if is_alert:
                text_col = pal["label_alert"]
                shadow_col = QColor(0, 0, 0, 175)
            elif is_selected:
                text_col = pal["label_sel"]
                shadow_col = pal["label_shadow"]
            else:
                text_col = pal["label_calm"]
                shadow_col = pal["label_shadow"]

            painter.setPen(shadow_col)
            painter.drawText(QRectF(pt.x() - 36 + 1, pt.y() - 7 + 1, 72, 14), Qt.AlignmentFlag.AlignCenter, text)
            painter.setPen(text_col)
            painter.drawText(QRectF(pt.x() - 36, pt.y() - 7, 72, 14), Qt.AlignmentFlag.AlignCenter, text)

    for cid in ("sevastopol", "kyiv_city"):
        info = REGION_BY_ID[cid]
        center = proj.project(info.lon, info.lat)
        rad = _city_marker_radius(is_mini, cid)
        is_alert = bool(alerts.get(cid, False))
        is_selected = cid == selected_region_id
        is_neighbor = cid in neighbors
        is_hovered = cid == hovered_region_id

        if is_alert:
            fill = QColor("#c42b1c") if (is_mini and light_mode) else pal["alert_sel"]
        elif is_selected:
            own_nb_alert = any(alerts.get(n, False) for n in neighbors)
            if is_mini and light_mode:
                fill = QColor("#8a5a00") if own_nb_alert else QColor("#137333")
            else:
                fill = pal["nearby_border"] if own_nb_alert else pal["sel_calm_border"]
        else:
            fill = QColor(0, 0, 0, 82) if (is_mini and light_mode) else pal["marker_calm"]

        if is_hovered and not is_mini:
            fill = fill.darker(110) if light_mode else fill.lighter(120)

        if is_selected:
            stroke = QColor("#171717") if light_mode else QColor("#f3f3f3")
            sw = 0.9 if is_mini else 2.0
        elif is_neighbor and is_alert and not sel_alert:
            stroke = pal["nearby_border"]
            sw = 0.8 if is_mini else 1.7
        else:
            stroke = QColor("#f3f3f3") if (is_mini and light_mode) else pal["bg"]
            sw = 0.6 if is_mini else 1.6

        painter.setBrush(fill)
        painter.setPen(QPen(stroke, sw))
        painter.drawEllipse(center, rad, rad)

        if not is_mini and cid == "kyiv_city":
            city_font = QFont("Segoe UI")
            base_city_px = 10 if show_ext else 11
            city_font.setPixelSize(max(8, min(14, round(base_city_px * (0.8 + 0.2 * proj.zoom)))))
            city_font.setWeight(QFont.Weight.DemiBold)
            painter.setFont(city_font)
            label_rect = QRectF(center.x() + 9, center.y() - 8, 44, 16)
            on_red = is_alert or bool(alerts.get("kyiv_oblast", False))
            fg = QColor("#ffffff") if on_red else (pal["label_sel"] if is_selected else pal["label_calm"])
            sh = QColor(0, 0, 0, 185) if on_red else pal["label_shadow"]
            kyiv_lbl = "Kyiv" if lang == "en" else "Київ"
            painter.setPen(sh)
            painter.drawText(label_rect.translated(1, 1), Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter, kyiv_lbl)
            painter.setPen(fg)
            painter.drawText(label_rect, Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter, kyiv_lbl)

    painter.restore()
