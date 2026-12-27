"""Unit and offscreen visual rendering tests for TryvogaWidget."""

from __future__ import annotations

import os
import sys
from datetime import datetime
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

WIDGET_DIR = Path(__file__).resolve().parent.parent
if str(WIDGET_DIR) not in sys.path:
    sys.path.insert(0, str(WIDGET_DIR))

from PyQt6.QtCore import QPointF, QRect
from PyQt6.QtGui import QColor, QFontDatabase, QImage, QLinearGradient, QPainter, QRadialGradient
from PyQt6.QtWidgets import QApplication

from api import (
    AlertSnapshot,
    build_demo_snapshot,
    evaluate_region_status,
    format_duration_uk,
    parse_ubilling_payload,
)
from config import WidgetConfig
from regions import (
    NEIGHBORS,
    REGION_BY_ID,
    REGIONS,
    load_country_borders,
    load_map_geometry,
    load_neighbor_regions,
    normalize_region_name,
    resolve_region_by_coords,
)
from taskbar import TaskbarLayout, compute_popup_geometry
from theme_sync import (
    TaskbarAppearance,
    parse_translucent_tb_settings,
    relative_luminance,
)
from ui_pill import TaskbarAlertPill
from ui_popup import AlertMapPopup, resolve_popup_surface

# Representative ubilling.net.ua/aerialalerts/ payload containing all 26 upstream keys
SAMPLE_UBILLING_PAYLOAD = {
    "source": "Vadym Klymenko API (default)",
    "cachedat": "2026-12-27 19:22:46",
    "states": {
        "Севастополь": {"alertnow": True, "changed": "2022-12-11 00:22:00"},
        "Вінницька область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Волинська область": {"alertnow": True, "changed": "2026-12-27 19:21:43"},
        "Дніпропетровська область": {"alertnow": True, "changed": "2026-12-27 19:13:21"},
        "Донецька область": {"alertnow": True, "changed": "2026-12-27 08:34:13"},
        "Житомирська область": {"alertnow": True, "changed": "2026-12-27 17:57:10"},
        "Закарпатська область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Запорізька область": {"alertnow": True, "changed": "2026-12-27 13:30:23"},
        "Івано-Франківська область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Київська область": {"alertnow": True, "changed": "2026-12-27 18:03:38"},
        "Кіровоградська область": {"alertnow": True, "changed": "2026-12-27 19:12:13"},
        "Луганська область": {"alertnow": True, "changed": "2022-04-04 19:45:39"},
        "Львівська область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Миколаївська область": {"alertnow": True, "changed": "2026-12-27 19:07:05"},
        "Одеська область": {"alertnow": True, "changed": "2026-12-27 19:19:19"},
        "Полтавська область": {"alertnow": True, "changed": "2026-12-27 19:12:42"},
        "Рівненська область": {"alertnow": True, "changed": "2026-12-27 19:12:08"},
        "Сумська область": {"alertnow": True, "changed": "2026-12-27 19:03:13"},
        "Тернопільська область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Харківська область": {"alertnow": True, "changed": "2026-12-27 17:32:08"},
        "Херсонська область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Хмельницька область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Черкаська область": {"alertnow": True, "changed": "2026-12-27 18:58:41"},
        "Чернівецька область": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
        "Чернігівська область": {"alertnow": True, "changed": "2026-12-27 17:27:39"},
        "м. Київ": {"alertnow": False, "changed": "2026-12-27 19:22:46"},
    },
}

_QAPP = None


def _ensure_qapp() -> QApplication:
    global _QAPP
    app = QApplication.instance()
    if app is None:
        app = QApplication([])
        for fp in (
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\segoeuib.ttf",
            r"C:\Windows\Fonts\CascadiaMono.ttf",
        ):
            if os.path.exists(fp):
                QFontDatabase.addApplicationFont(fp)
    _QAPP = app
    return app  # type: ignore[return-value]


def test_all_27_regions_and_symmetric_neighbors() -> None:
    assert len(REGIONS) == 27
    assert len(REGION_BY_ID) == 27
    for rid, nbs in NEIGHBORS.items():
        assert rid in REGION_BY_ID
        assert len(nbs) >= 1
        assert rid not in nbs
        for nb in nbs:
            assert rid in NEIGHBORS[nb]


def test_map_geometry_loaded() -> None:
    geom = load_map_geometry()
    assert len(geom.polygons) == 25
    for rid, rings in geom.polygons.items():
        ring = rings[0]
        area = 0.5 * abs(
            sum(
                ring[i][0] * ring[(i + 1) % len(ring)][1]
                - ring[(i + 1) % len(ring)][0] * ring[i][1]
                for i in range(len(ring))
            )
        )
        assert area > 0.8, f"Polygon {rid} area too small: {area:.3f}"


def test_normalize_all_live_ubilling_keys() -> None:
    snap = parse_ubilling_payload(SAMPLE_UBILLING_PAYLOAD)
    assert snap.error is None
    assert snap.unmapped_keys == []
    assert len(snap.alerts) == 27
    status = evaluate_region_status("kyiv_city", snap)
    assert status.level == "nearby"

    assert normalize_region_name("АР Крим") == "crimea"
    assert normalize_region_name("Севастополь") == "sevastopol"
    assert normalize_region_name("м. Київ") == "kyiv_city"
    assert normalize_region_name("Kyiv Oblast") == "kyiv_oblast"


def test_evaluate_region_status_red_yellow_clear() -> None:
    now = datetime(2026, 12, 27, 19, 30, 0)
    base = {r.id: False for r in REGIONS}
    st_red = evaluate_region_status(
        "lviv",
        AlertSnapshot(alerts={**base, "lviv": True}, changed_at={"lviv": "2026-12-27 19:16:00"}, fetched_at=now),
        now=now,
    )
    assert st_red.level == "alert"
    assert st_red.duration_text == "14 хв"
    st_yellow = evaluate_region_status("lviv", AlertSnapshot(alerts={**base, "ternopil": True}, fetched_at=now), now=now)
    assert st_yellow.level == "nearby"
    st_clear = evaluate_region_status("lviv", AlertSnapshot(alerts={**base, "donetsk": True}, fetched_at=now), now=now)
    assert st_clear.level == "clear"


def test_duration_formatting_uk() -> None:
    now = datetime(2026, 12, 27, 20, 0, 0)
    assert format_duration_uk("2026-12-27 19:59:40", now=now) == "<1 хв"
    assert format_duration_uk("2026-12-27 19:45:00", now=now) == "15 хв"
    assert format_duration_uk("2026-12-27 18:00:00", now=now) == "2 год"
    assert format_duration_uk("2026-12-27 17:35:00", now=now) == "2 год 25 хв"
    assert format_duration_uk("2026-12-25 20:00:00", now=now) == "2 дн"


def test_resolve_region_by_coords() -> None:
    assert resolve_region_by_coords(50.4501, 30.5234) == "kyiv_city"
    assert resolve_region_by_coords(49.8397, 24.0297) == "lviv"
    assert resolve_region_by_coords(49.9935, 36.2304) == "kharkiv"
    assert resolve_region_by_coords(46.4825, 30.7233) == "odesa"
    assert resolve_region_by_coords(48.4647, 35.0462) == "dnipro"
    assert resolve_region_by_coords(44.9521, 34.1024) == "crimea"
    assert resolve_region_by_coords(44.6166, 33.5254) == "sevastopol"


def test_theme_sync_and_popup_surface_resolution() -> None:
    assert relative_luminance((0, 0, 0)) == 0.0
    assert abs(relative_luminance((255, 255, 255)) - 1.0) < 0.01
    assert parse_translucent_tb_settings({"desktop_appearance": {"accent": "clear"}}) == "clear"

    ttb = TaskbarAppearance(
        bg_rgb=(0, 0, 0),
        is_light=False,
        translucent_tb_installed=True,
        translucent_tb_running=True,
        translucent_tb_mode="clear",
        source_label="TranslucentTB · Прозора",
    )
    s_auto = resolve_popup_surface("auto", ttb)
    assert s_auto.mode == "transparent"
    assert s_auto.outer_bg.alpha() < 180

    s_dark = resolve_popup_surface("dark", ttb)
    assert s_dark.mode == "dark"
    assert s_dark.outer_bg.alpha() == 255

    s_light = resolve_popup_surface("light", ttb)
    assert s_light.mode == "light"
    assert s_light.is_light is True

    accent_app = TaskbarAppearance(
        bg_rgb=(23, 50, 77),
        is_light=False,
        windows_accent_rgb=(23, 95, 165),
        source_label="Windows 11 · Акцент",
    )
    s_acc = resolve_popup_surface("auto", accent_app)
    assert s_acc.mode == "accent"

    cfg = WidgetConfig()
    assert cfg.popup_theme == "auto"
    assert cfg.collapsed is False


def test_collapsed_line_mode_and_layout(tmp_path: Path) -> None:
    _ensure_qapp()
    from taskbar import PILL_COLLAPSED_HORIZ_W, compute_taskbar_layout

    layout = compute_taskbar_layout(collapsed=True)
    assert layout.pill_rect.width() == PILL_COLLAPSED_HORIZ_W

    pill = TaskbarAlertPill()
    app_dark = TaskbarAppearance(bg_rgb=(0, 0, 0), is_light=False, source_label="test")
    for mode in ("clear", "nearby", "alert"):
        snap = build_demo_snapshot(mode, "rivne")
        st = evaluate_region_status("rivne", snap)
        pill.set_layout_mode(False, 16, 36, collapsed=True)
        pill.update_state(st, snap.alerts, fetched_at=snap.fetched_at, appearance=app_dark, collapsed=True)
        pm = pill.grab()
        assert pm.width() == 16 and pm.height() == 36
        assert pm.save(str(tmp_path / f"collapsed_h_{mode}.png"))

        pill.set_layout_mode(True, 56, 16, collapsed=True)
        pm_v = pill.grab()
        assert pm_v.width() == 56 and pm_v.height() == 16
        assert pm_v.save(str(tmp_path / f"collapsed_v_{mode}.png"))


def test_render_transparent_popup_and_drawer_preview(tmp_path: Path) -> None:
    _ensure_qapp()

    snap = parse_ubilling_payload(SAMPLE_UBILLING_PAYLOAD)
    st = evaluate_region_status("rivne", snap)
    ttb_app = TaskbarAppearance(
        bg_rgb=(0, 0, 0),
        is_light=False,
        translucent_tb_installed=True,
        translucent_tb_running=True,
        translucent_tb_mode="clear",
        source_label="TranslucentTB · Прозора",
    )

    popup = AlertMapPopup()
    assert popup.combo_region.parent() is popup.drawer
    assert popup.btn_geo.parent() is popup.drawer
    assert popup.btn_refresh.parent() is popup.drawer
    assert popup.btn_settings.parent() is popup
    assert popup.drawer.isHidden()
    assert popup.grab().save(str(tmp_path / "popup_collapsed.png"))

    popup.set_drawer_open(True)
    assert not popup.drawer.isHidden()
    popup.update_state(
        st,
        snap.alerts,
        snap.changed_at,
        snap.fetched_at,
        auto_geo=True,
        detected_city="Varash",
        geo_note="",
        demo_mode="",
        offset_x=6,
        sound_enabled=False,
        autostart=False,
        appearance=ttb_app,
        popup_theme="auto",
    )

    canvas = QImage(750, 700, QImage.Format.Format_ARGB32_Premultiplied)
    cp = QPainter(canvas)
    bg = QLinearGradient(0, 0, 750, 700)
    bg.setColorAt(0.0, QColor("#143152"))
    bg.setColorAt(1.0, QColor("#3e2a5c"))
    cp.fillRect(0, 0, 750, 700, bg)
    rg = QRadialGradient(QPointF(210, 220), 340)
    rg.setColorAt(0.0, QColor(90, 190, 220, 120))
    rg.setColorAt(1.0, QColor(0, 0, 0, 0))
    cp.fillRect(0, 0, 750, 700, rg)
    cp.drawPixmap(30, 30, popup.grab())
    cp.end()
    assert canvas.save(str(tmp_path / "popup_drawer.png"))

    pill = TaskbarAlertPill()
    pill.set_layout_mode(False, 172, 36)
    pill.update_state(st, snap.alerts, fetched_at=snap.fetched_at, appearance=ttb_app, popup_theme="auto")
    assert pill.grab().save(str(tmp_path / "pill.png"))


def test_four_edge_popup_geometry() -> None:
    sg = QRect(0, 0, 1536, 864)
    pw, ph = 690, 548

    l_right = TaskbarLayout("right", True, QRect(1478, 560, 54, 68), QRect(1474, 0, 62, 864), sg)
    p_right = compute_popup_geometry(l_right, pw, ph)
    assert p_right.right() < l_right.tray_rect.left()
    assert sg.contains(p_right)

    l_left = TaskbarLayout("left", True, QRect(4, 560, 54, 68), QRect(0, 0, 62, 864), sg)
    p_left = compute_popup_geometry(l_left, pw, ph)
    assert p_left.left() > l_left.tray_rect.right()
    assert sg.contains(p_left)

    l_top = TaskbarLayout("top", False, QRect(1106, 6, 172, 36), QRect(0, 0, 1536, 48), sg)
    p_top = compute_popup_geometry(l_top, pw, ph)
    assert p_top.top() > l_top.tray_rect.bottom()
    assert sg.contains(p_top)

    l_bot = TaskbarLayout("bottom", False, QRect(1162, 834, 172, 28), QRect(0, 832, 1536, 32), sg)
    p_bot = compute_popup_geometry(l_bot, pw, ph)
    assert p_bot.bottom() < l_bot.tray_rect.top()
    assert sg.contains(p_bot)


def test_render_vertical_tile_and_compact_pill(tmp_path: Path) -> None:
    _ensure_qapp()
    pill = TaskbarAlertPill()

    for is_light in (False, True):
        app = TaskbarAppearance(bg_rgb=(243, 243, 243) if is_light else (0, 0, 0), is_light=is_light, source_label="test")
        for mode in ("clear", "nearby", "alert"):
            snap = build_demo_snapshot(mode, "rivne")
            st = evaluate_region_status("rivne", snap)
            pill.set_layout_mode(True, 56, 68)
            pill.update_state(st, snap.alerts, fetched_at=snap.fetched_at, appearance=app)
            pm = pill.grab()
            assert pm.width() == 56 and pm.height() == 68
            assert pm.save(str(tmp_path / f"vert_{is_light}_{mode}.png"))

    app_dark = TaskbarAppearance(bg_rgb=(0, 0, 0), is_light=False, source_label="test")
    pill.set_layout_mode(False, 172, 28)
    snap = build_demo_snapshot("nearby", "rivne")
    st = evaluate_region_status("rivne", snap)
    pill.update_state(st, snap.alerts, fetched_at=snap.fetched_at, appearance=app_dark)
    pm = pill.grab()
    assert pm.width() == 172 and pm.height() == 28
    assert pm.save(str(tmp_path / "compact_28.png"))


def test_neighbor_country_regions_loaded_and_no_crimea_overlap() -> None:
    nbs = load_neighbor_regions()
    assert len(nbs) >= 100
    countries = {n.country_iso for n in nbs}
    assert countries == {"POL", "SVK", "HUN", "ROU", "MDA", "BLR", "RUS"}
    depths = {n.depth for n in nbs}
    assert depths == {1, 2, 3}
    # Ensure Crimea / Sevastopol are never misattributed to any neighbor country
    for n in nbs:
        low = n.name.lower()
        assert "крим" not in low and "crimea" not in low
        assert "севастополь" not in low and "sevastopol" not in low
    foreign_b, ukr_b = load_country_borders()
    assert len(foreign_b) >= 7
    assert len(ukr_b) >= 1


def test_map_zoom_pan_and_hit_test(tmp_path: Path) -> None:
    from PyQt6.QtCore import QRectF
    from map_renderer import UkraineMapProjection, hit_test_region

    _ensure_qapp()
    rect = QRectF(1.0, 1.0, 656.0, 360.0)
    p_base = UkraineMapProjection(rect, padding=2.0, include_neighbors=True)
    p_out = UkraineMapProjection(rect, padding=2.0, include_neighbors=True, zoom=0.65)
    p_in = UkraineMapProjection(rect, padding=2.0, include_neighbors=True, zoom=2.2, pan_x=24.0, pan_y=-16.0)
    assert abs(p_out.scale - p_base.scale * 0.65) < 1e-6
    assert abs(p_in.scale - p_base.scale * 2.2) < 1e-6

    p_hit = UkraineMapProjection(rect, padding=2.0, include_neighbors=True, zoom=2.0, pan_x=35.0, pan_y=-20.0)
    rivne_pt = p_hit.project(REGION_BY_ID["rivne"].lon, REGION_BY_ID["rivne"].lat)
    kyiv_pt = p_hit.project(REGION_BY_ID["kyiv_city"].lon, REGION_BY_ID["kyiv_city"].lat)
    assert (
        hit_test_region(rivne_pt, rect, padding=2.0, include_neighbors=True, zoom=2.0, pan_x=35.0, pan_y=-20.0)
        == "rivne"
    )
    assert (
        hit_test_region(kyiv_pt, rect, padding=2.0, include_neighbors=True, zoom=2.0, pan_x=35.0, pan_y=-20.0)
        == "kyiv_city"
    )

    snap = parse_ubilling_payload(SAMPLE_UBILLING_PAYLOAD)
    st = evaluate_region_status("kyiv_city", snap)
    popup = AlertMapPopup()
    popup.update_state(
        st,
        snap.alerts,
        snap.changed_at,
        snap.fetched_at,
        auto_geo=True,
        detected_city="Varash",
        geo_note="",
        demo_mode="",
        offset_x=6,
        sound_enabled=False,
        autostart=False,
        appearance=TaskbarAppearance(bg_rgb=(0, 0, 0), is_light=False, source_label="test"),
        popup_theme="dark",
    )
    mw = popup.map_widget
    assert mw.btn_zoom_reset.isHidden()

    mw.zoom_in()
    assert mw._zoom > 1.0
    assert not mw.btn_zoom_reset.isHidden()
    assert popup.grab().save(str(tmp_path / "map_zoom_in.png"))

    mw.set_zoom(0.7)
    assert abs(mw._zoom - 0.7) < 1e-4
    assert not mw.btn_zoom_reset.isHidden()
    assert popup.grab().save(str(tmp_path / "map_zoom_out.png"))

    mw.zoom_out()
    assert mw._zoom >= 0.65

    mw.set_zoom(2.0)
    assert abs(mw._zoom - 2.0) < 1e-4

    mw.reset_view()
    assert abs(mw._zoom - 1.0) < 1e-4
    assert mw._pan_x == 0.0 and mw._pan_y == 0.0
    assert mw.btn_zoom_reset.isHidden()


def test_hidpi_vector_icon_engine() -> None:
    from PyQt6.QtCore import QSize
    from PyQt6.QtGui import QIcon
    from icons import draw_plus, draw_sliders, make_icon

    _ensure_qapp()
    for fn in (draw_sliders, draw_plus):
        icon = make_icon(fn, "#e5e7eb", 14)
        pm_125 = icon.pixmap(QSize(14, 14), 1.25, QIcon.Mode.Normal, QIcon.State.Off)
        pm_200 = icon.pixmap(QSize(14, 14), 2.0, QIcon.Mode.Normal, QIcon.State.Off)
        assert pm_125.width() == 18 and pm_125.height() == 18
        assert abs(pm_125.devicePixelRatio() - 1.25) < 1e-3
        assert pm_200.width() == 28 and pm_200.height() == 28
        assert abs(pm_200.devicePixelRatio() - 2.0) < 1e-3


def test_popup_textured_diagonal_wash() -> None:
    from ui_popup import _get_wash_pixmap

    _ensure_qapp()
    assert _get_wash_pixmap("error", 690, 524, False) is None
    w_nearby = _get_wash_pixmap("nearby", 690, 524, False)
    w_alert = _get_wash_pixmap("alert", 690, 524, False)
    assert w_nearby is not None and not w_nearby.isNull()
    assert w_alert is not None and not w_alert.isNull()

    img_n = w_nearby.toImage()
    img_a = w_alert.toImage()
    assert img_n != img_a

    # Lower-left sweep extending rightward along bottom; TL, TR, and BR completely clean
    bl_n = img_n.pixelColor(24, img_n.height() - 24)
    bc_n = img_n.pixelColor(int(img_n.width() * 0.42), img_n.height() - 24)
    tl_n = img_n.pixelColor(24, 24)
    tr_n = img_n.pixelColor(img_n.width() - 24, 24)
    br_n = img_n.pixelColor(img_n.width() - 24, img_n.height() - 24)
    assert bl_n.alpha() > 60
    assert bc_n.alpha() > 20
    assert tl_n.alpha() == 0
    assert tr_n.alpha() == 0
    assert br_n.alpha() == 0
    assert bl_n.red() > bl_n.blue() and bl_n.green() > bl_n.blue()  # warm yellow

    bl_a = img_a.pixelColor(24, img_a.height() - 24)
    bc_a = img_a.pixelColor(int(img_a.width() * 0.42), img_a.height() - 24)
    tl_a = img_a.pixelColor(24, 24)
    tr_a = img_a.pixelColor(img_a.width() - 24, 24)
    br_a = img_a.pixelColor(img_a.width() - 24, img_a.height() - 24)
    assert bl_a.alpha() > 60
    assert bc_a.alpha() > 20
    assert tl_a.alpha() == 0
    assert tr_a.alpha() == 0
    assert br_a.alpha() == 0
    assert bl_a.red() > bl_a.green() + 60 and bl_a.red() > bl_a.blue() + 60  # red


def test_english_language_switch(tmp_path: Path) -> None:
    from api import format_duration
    from regions import country_display_name, region_display_name

    _ensure_qapp()
    now = datetime(2026, 12, 27, 20, 0, 0)
    assert format_duration("2026-12-27 19:45:00", now=now, lang="en") == "15m"
    assert format_duration("2026-12-27 17:35:00", now=now, lang="en") == "2h 25m"
    assert region_display_name("kyiv_city", "en") == "Kyiv City"
    assert country_display_name("POL", "Польща", "en") == "Poland"

    snap = parse_ubilling_payload(SAMPLE_UBILLING_PAYLOAD)
    st = evaluate_region_status("kyiv_city", snap)
    popup = AlertMapPopup()
    popup.set_drawer_open(True)
    popup.update_state(
        st,
        snap.alerts,
        snap.changed_at,
        snap.fetched_at,
        auto_geo=True,
        detected_city="Rivne",
        geo_note="",
        demo_mode="",
        offset_x=6,
        sound_enabled=False,
        autostart=False,
        appearance=TaskbarAppearance(bg_rgb=(243, 243, 243), is_light=True, source_label="Windows 11 · Світла"),
        popup_theme="light",
        language="en",
    )
    assert popup.header.lbl_title.text() == "Alert Nearby"
    assert popup.btn_quit.text() == "Quit"
    assert popup.btn_geo.text() == "Auto-geo"
    assert popup._lang_btns["en"].isChecked()
    assert popup.grab().save(str(tmp_path / "popup_en_light.png"))
