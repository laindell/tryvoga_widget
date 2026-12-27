"""Concept 1 (Windows 11 Seamless) map flyout that adapts directly to the taskbar/hotbar style."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
import math
from typing import Dict, Optional, Tuple

from PyQt6.QtCore import QEvent, QPointF, QRectF, QSize, Qt, pyqtSignal
from PyQt6.QtGui import QBrush, QColor, QCursor, QFont, QImage, QPainter, QPainterPath, QPen, QPixmap
from PyQt6.QtWidgets import (
    QCheckBox,
    QComboBox,
    QHBoxLayout,
    QLabel,
    QPushButton,
    QSizePolicy,
    QToolTip,
    QVBoxLayout,
    QWidget,
)

from api import RegionStatus, format_duration
from icons import (
    draw_chevron_left,
    draw_chevron_right,
    draw_close,
    draw_crosshair,
    draw_minus,
    draw_plus,
    draw_refresh,
    draw_sliders,
    make_icon,
)
from map_renderer import (
    MAX_MAP_ZOOM,
    MIN_MAP_ZOOM,
    draw_ukraine_map,
    hit_test_neighbor,
    hit_test_region,
)
from regions import (
    NEIGHBORS,
    REGION_BY_ID,
    country_display_name,
    region_display_name,
    region_short_name,
    sorted_regions_for_ui,
)
from theme_sync import TaskbarAppearance

POPUP_WIDTH = 690
POPUP_HEIGHT_BASE = 524
POPUP_HEIGHT_DRAWER = 652

_WASH_CACHE: Dict[Tuple[str, int, int, bool], QPixmap] = {}
_GRAIN_CACHE: Dict[str, QImage] = {}


def _smoothstep(edge0: float, edge1: float, x: float) -> float:
    if edge0 == edge1:
        return 0.0
    t = max(0.0, min(1.0, (x - edge0) / (edge1 - edge0)))
    return t * t * (3.0 - 2.0 * t)


def _hash2(ix: int, iy: int, seed: int) -> float:
    n = (ix * 374761393 + iy * 668265263 + seed * 2147483647) & 0xFFFFFFFF
    n = ((n ^ (n >> 13)) * 1274126177) & 0xFFFFFFFF
    n ^= n >> 16
    return n / 4294967295.0


def _value_noise(x: float, y: float, seed: int) -> float:
    ix = math.floor(x)
    iy = math.floor(y)
    fx = x - ix
    fy = y - iy
    ux = fx * fx * (3.0 - 2.0 * fx)
    uy = fy * fy * (3.0 - 2.0 * fy)
    a = _hash2(ix, iy, seed)
    b = _hash2(ix + 1, iy, seed)
    c = _hash2(ix, iy + 1, seed)
    d = _hash2(ix + 1, iy + 1, seed)
    ab = a + (b - a) * ux
    cd = c + (d - c) * ux
    return ab + (cd - ab) * uy


def _fbm(x: float, y: float, seed: int, octaves: int = 3) -> float:
    val = 0.0
    amp = 0.5
    norm = 0.0
    freq = 1.0
    for i in range(octaves):
        val += amp * _value_noise(x * freq, y * freq, seed + i * 31)
        norm += amp
        amp *= 0.5
        freq *= 2.03
    return val / norm


def _get_grain_tile(level: str) -> QImage:
    cached = _GRAIN_CACHE.get(level)
    if cached is not None:
        return cached
    size = 128
    buf = bytearray(size * size * 4)
    idx = 0
    if level == "nearby":
        # Soft pastel/chalk paper grain matching Photo 2 watercolor texture
        for y in range(size):
            for x in range(size):
                p = _value_noise(x * 0.28, y * 0.28, 17)
                fine = _hash2(x, y, 101)
                g = p * 0.65 + fine * 0.35
                # Subtle bright/dark chalk modulation
                if g >= 0.5:
                    buf[idx] = 255
                    buf[idx + 1] = 240
                    buf[idx + 2] = 175
                    buf[idx + 3] = int((g - 0.5) * 62)
                else:
                    buf[idx] = 58
                    buf[idx + 1] = 42
                    buf[idx + 2] = 8
                    buf[idx + 3] = int((0.5 - g) * 58)
                idx += 4
    elif level == "alert":
        # Distinct directional dry-brush / fibrous bristle texture along BL -> TR
        inv_s2 = 0.70710678
        for y in range(size):
            for x in range(size):
                s = (x - y) * inv_s2
                t = (x + y) * inv_s2
                fiber = _value_noise(s * 0.09, t * 0.85, 43)
                coarse = _value_noise(s * 0.05, t * 0.32, 79)
                speck = _hash2(x, y, 211)
                g = fiber * 0.52 + coarse * 0.28 + speck * 0.20
                if g >= 0.5:
                    buf[idx] = 255
                    buf[idx + 1] = 152
                    buf[idx + 2] = 142
                    buf[idx + 3] = int((g - 0.5) * 76)
                else:
                    buf[idx] = 48
                    buf[idx + 1] = 8
                    buf[idx + 2] = 8
                    buf[idx + 3] = int((0.5 - g) * 86)
                idx += 4
    else:
        # Quiet ultra-fine mist grain for clear state
        for y in range(size):
            for x in range(size):
                fine = _hash2(x, y, 307)
                buf[idx] = 255
                buf[idx + 1] = 255
                buf[idx + 2] = 255
                buf[idx + 3] = int(abs(fine - 0.5) * 20)
                idx += 4
    img = QImage(buf, size, size, size * 4, QImage.Format.Format_RGBA8888).copy()
    _GRAIN_CACHE[level] = img
    return img


def _get_wash_pixmap(level: str, width: int, height: int, is_light: bool) -> Optional[QPixmap]:
    """Generate and cache a textured diagonal gradient wash (bottom-left -> top-right)."""
    if level not in ("nearby", "alert", "clear") or width <= 0 or height <= 0:
        return None
    key = (level, width, height, is_light)
    cached = _WASH_CACHE.get(key)
    if cached is not None:
        return cached

    gw = max(72, width // 4)
    gh = max(56, height // 4)
    buf = bytearray(gw * gh * 4)
    idx = 0
    inv_w = 1.0 / max(1, gw - 1)
    inv_h = 1.0 / max(1, gh - 1)

    for y in range(gh):
        v = y * inv_h  # 0 top -> 1 bottom
        for x in range(gw):
            u = x * inv_w  # 0 left -> 1 right
            # Rotated brush frame anchored at bottom-left (u=0, v=1), angled ~38 deg up-right
            du = u
            dv = v - 1.0  # 0 at bottom edge -> -1 at top edge
            s = du * 0.788 - dv * 0.616  # progress along stroke BL -> TR
            t = du * 0.616 + dv * 0.788  # signed perp offset (- toward TL, + toward BR)

            if level == "nearby":
                # Soft watercolor/chalk brush stroke matching reference silhouette
                edge_n = _fbm(u * 5.2, v * 5.2, 11, octaves=3) - 0.5
                tip_n = _fbm(s * 4.5, t * 14.0, 23, octaves=3) - 0.5
                bloom = _fbm(u * 8.2 + 1.3, v * 8.2 - 0.7, 29, octaves=3)
                micro = _value_noise(u * 19.0, v * 19.0, 53)
                ul = _smoothstep(-0.44, -0.31, t + edge_n * 0.10)
                lr_limit = 0.37 - 0.16 * _smoothstep(0.50, 0.86, s)
                lr = _smoothstep(lr_limit + 0.09, lr_limit - 0.06, t + edge_n * 0.10)
                end = _smoothstep(0.86, 0.64, s + tip_n * 0.16)
                grad = 1.0 - 0.42 * _smoothstep(0.05, 0.82, s)
                mask = ul * lr * end * grad
                tex = 0.66 + 0.38 * bloom + 0.18 * (micro - 0.5)
                peak = 104.0 if is_light else 142.0
                alpha = max(0, min(255, int(mask * tex * peak)))
                if is_light:
                    r_col, g_col, b_col = 232, 174, 24
                else:
                    # Golden yellow shifting slightly warmer toward BL
                    r_col = int(238 + 14 * (1.0 - min(1.0, s)))
                    g_col = int(178 + 30 * (1.0 - min(1.0, s)))
                    b_col = int(34 + 28 * bloom * (1.0 - 0.35 * min(1.0, s)))
            elif level == "alert":
                # Distinct red directional dry-brush / fibrous bristle stroke in same lower silhouette
                streak = _fbm(s * 2.8, t * 14.0, 61, octaves=3)
                coarse = _fbm(u * 4.0, v * 4.0, 97, octaves=2) - 0.5
                bristle = _value_noise(s * 8.5, t * 30.0, 131)
                tip_n = (streak - 0.5) * 0.22 + coarse * 0.12
                ul = _smoothstep(-0.44, -0.30, t + coarse * 0.10 + (streak - 0.5) * 0.07)
                lr_limit = 0.38 - 0.16 * _smoothstep(0.50, 0.86, s)
                lr = _smoothstep(lr_limit + 0.09, lr_limit - 0.06, t + coarse * 0.10 + (streak - 0.5) * 0.07)
                end = _smoothstep(0.87, 0.62, s + tip_n)
                grad = 1.0 - 0.40 * _smoothstep(0.05, 0.84, s)
                mask = ul * lr * end * grad
                tex = 0.58 + 0.46 * streak + 0.22 * (bristle - 0.5)
                peak = 108.0 if is_light else 148.0
                alpha = max(0, min(255, int(mask * tex * peak)))
                if is_light:
                    r_col, g_col, b_col = 216, 46, 38
                else:
                    r_col = int(208 + 28 * (1.0 - min(1.0, s)))
                    g_col = int(36 + 24 * streak * (1.0 - 0.4 * min(1.0, s)))
                    b_col = int(36 + 18 * (1.0 - min(1.0, s)))
            else:
                # Calm emerald mist in the same lower-left sweep
                mist = _fbm(u * 3.4, v * 3.4, 163, octaves=2)
                ul = _smoothstep(-0.42, -0.24, t + (mist - 0.5) * 0.10)
                lr = _smoothstep(0.42, 0.22, t + (mist - 0.5) * 0.10)
                end = _smoothstep(0.82, 0.46, s + (mist - 0.5) * 0.12)
                grad = 1.0 - 0.45 * _smoothstep(0.05, 0.80, s)
                mask = ul * lr * end * grad
                tex = 0.72 + 0.36 * mist
                peak = 48.0 if is_light else 60.0
                alpha = max(0, min(255, int(mask * tex * peak)))
                if is_light:
                    r_col, g_col, b_col = 24, 148, 82
                else:
                    r_col, g_col, b_col = 72, 198, 132

            buf[idx] = r_col
            buf[idx + 1] = g_col
            buf[idx + 2] = b_col
            buf[idx + 3] = alpha
            idx += 4

    base_img = QImage(buf, gw, gh, gw * 4, QImage.Format.Format_RGBA8888).copy()
    pm = QPixmap(width, height)
    pm.fill(Qt.GlobalColor.transparent)
    p = QPainter(pm)
    p.setRenderHint(QPainter.RenderHint.SmoothPixmapTransform, True)
    p.drawImage(QRectF(0, 0, width, height), base_img)
    p.setCompositionMode(QPainter.CompositionMode.CompositionMode_SourceAtop)
    p.setOpacity(0.55 if level == "nearby" else (0.65 if level == "alert" else 0.35))
    p.fillRect(0, 0, width, height, QBrush(_get_grain_tile(level)))
    p.end()

    if len(_WASH_CACHE) > 24:
        _WASH_CACHE.clear()
    _WASH_CACHE[key] = pm
    return pm


@dataclass(frozen=True)
class PopupSurface:
    mode: str  # "transparent" | "dark" | "light" | "accent"
    is_light: bool
    outer_bg: QColor
    outer_border: QColor
    card_bg: QColor
    card_border: QColor
    map_bg: QColor
    map_border: QColor
    drawer_bg: QColor
    drawer_border: QColor
    ctrl_bg_css: str
    ctrl_hover_css: str
    ctrl_border_css: str


def _mix_rgb(base: tuple[int, int, int], tint: tuple[int, int, int], weight: float) -> tuple[int, int, int]:
    w = max(0.0, min(1.0, weight))
    return (
        round(base[0] * (1.0 - w) + tint[0] * w),
        round(base[1] * (1.0 - w) + tint[1] * w),
        round(base[2] * (1.0 - w) + tint[2] * w),
    )


def resolve_popup_surface(popup_theme: str, appearance: TaskbarAppearance) -> PopupSurface:
    """Derive popup window surface directly from popup_theme and detected hotbar style."""
    if popup_theme == "transparent":
        is_light = appearance.is_light
        if is_light:
            return PopupSurface(
                mode="transparent",
                is_light=True,
                outer_bg=QColor(244, 245, 248, 178),
                outer_border=QColor(0, 0, 0, 34),
                card_bg=QColor(255, 255, 255, 172),
                card_border=QColor(0, 0, 0, 24),
                map_bg=QColor(232, 236, 242, 138),
                map_border=QColor(0, 0, 0, 22),
                drawer_bg=QColor(255, 255, 255, 182),
                drawer_border=QColor(0, 0, 0, 24),
                ctrl_bg_css="rgba(255,255,255,0.72)",
                ctrl_hover_css="rgba(255,255,255,0.92)",
                ctrl_border_css="rgba(0,0,0,0.14)",
            )
        return PopupSurface(
            mode="transparent",
            is_light=False,
            outer_bg=QColor(14, 16, 20, 150),
            outer_border=QColor(255, 255, 255, 42),
            card_bg=QColor(24, 26, 32, 148),
            card_border=QColor(255, 255, 255, 26),
            map_bg=QColor(10, 12, 16, 114),
            map_border=QColor(255, 255, 255, 24),
            drawer_bg=QColor(24, 26, 32, 166),
            drawer_border=QColor(255, 255, 255, 28),
            ctrl_bg_css="rgba(28,30,36,0.68)",
            ctrl_hover_css="rgba(42,45,54,0.84)",
            ctrl_border_css="rgba(255,255,255,0.14)",
        )

    if popup_theme == "light":
        return PopupSurface(
            mode="light",
            is_light=True,
            outer_bg=QColor("#f5f5f7"),
            outer_border=QColor(0, 0, 0, 30),
            card_bg=QColor("#ffffff"),
            card_border=QColor(0, 0, 0, 18),
            map_bg=QColor(236, 239, 244, 232),
            map_border=QColor(0, 0, 0, 20),
            drawer_bg=QColor(255, 255, 255, 232),
            drawer_border=QColor(0, 0, 0, 18),
            ctrl_bg_css="#ffffff",
            ctrl_hover_css="#f3f4f6",
            ctrl_border_css="rgba(0,0,0,0.13)",
        )

    if popup_theme == "dark":
        return PopupSurface(
            mode="dark",
            is_light=False,
            outer_bg=QColor("#1c1c1c"),
            outer_border=QColor(255, 255, 255, 26),
            card_bg=QColor("#242424"),
            card_border=QColor(255, 255, 255, 16),
            map_bg=QColor(18, 19, 22, 226),
            map_border=QColor(255, 255, 255, 18),
            drawer_bg=QColor(30, 30, 34, 224),
            drawer_border=QColor(255, 255, 255, 18),
            ctrl_bg_css="#242424",
            ctrl_hover_css="#2d2d30",
            ctrl_border_css="rgba(255,255,255,0.11)",
        )

    # popup_theme == "auto": mirror the detected hotbar / TranslucentTB style!
    if appearance.translucent_tb_running and appearance.translucent_tb_mode in ("clear", "blur", "acrylic"):
        alpha_outer = 152 if appearance.translucent_tb_mode == "clear" else 186
        alpha_card = 150 if appearance.translucent_tb_mode == "clear" else 182
        alpha_map = 116 if appearance.translucent_tb_mode == "clear" else 150
        if appearance.is_light:
            return PopupSurface(
                mode="transparent",
                is_light=True,
                outer_bg=QColor(244, 245, 248, min(220, alpha_outer + 26)),
                outer_border=QColor(0, 0, 0, 34),
                card_bg=QColor(255, 255, 255, min(225, alpha_card + 22)),
                card_border=QColor(0, 0, 0, 24),
                map_bg=QColor(232, 236, 242, min(200, alpha_map + 22)),
                map_border=QColor(0, 0, 0, 22),
                drawer_bg=QColor(255, 255, 255, 192),
                drawer_border=QColor(0, 0, 0, 24),
                ctrl_bg_css="rgba(255,255,255,0.74)",
                ctrl_hover_css="rgba(255,255,255,0.92)",
                ctrl_border_css="rgba(0,0,0,0.14)",
            )
        return PopupSurface(
            mode="transparent",
            is_light=False,
            outer_bg=QColor(14, 16, 20, alpha_outer),
            outer_border=QColor(255, 255, 255, 42),
            card_bg=QColor(24, 26, 32, alpha_card),
            card_border=QColor(255, 255, 255, 26),
            map_bg=QColor(10, 12, 16, alpha_map),
            map_border=QColor(255, 255, 255, 24),
            drawer_bg=QColor(24, 26, 32, min(215, alpha_card + 18)),
            drawer_border=QColor(255, 255, 255, 28),
            ctrl_bg_css="rgba(28,30,36,0.68)",
            ctrl_hover_css="rgba(42,45,54,0.84)",
            ctrl_border_css="rgba(255,255,255,0.14)",
        )

    if appearance.source_label == "Windows 11 · Акцент" and appearance.windows_accent_rgb is not None:
        acc = appearance.windows_accent_rgb
        if appearance.is_light:
            ob = _mix_rgb((245, 245, 247), acc, 0.16)
            mb = _mix_rgb((236, 239, 244), acc, 0.12)
            return PopupSurface(
                mode="accent",
                is_light=True,
                outer_bg=QColor(*ob, 246),
                outer_border=QColor(0, 0, 0, 30),
                card_bg=QColor(255, 255, 255, 232),
                card_border=QColor(0, 0, 0, 20),
                map_bg=QColor(*mb, 235),
                map_border=QColor(0, 0, 0, 20),
                drawer_bg=QColor(255, 255, 255, 236),
                drawer_border=QColor(0, 0, 0, 20),
                ctrl_bg_css="rgba(255,255,255,0.86)",
                ctrl_hover_css="rgba(255,255,255,0.98)",
                ctrl_border_css="rgba(0,0,0,0.13)",
            )
        ob = _mix_rgb((22, 24, 28), acc, 0.30)
        cb = _mix_rgb((32, 34, 40), acc, 0.24)
        mb = _mix_rgb((16, 18, 22), acc, 0.22)
        return PopupSurface(
            mode="accent",
            is_light=False,
            outer_bg=QColor(*ob, 244),
            outer_border=QColor(255, 255, 255, 32),
            card_bg=QColor(*cb, 238),
            card_border=QColor(255, 255, 255, 22),
            map_bg=QColor(*mb, 236),
            map_border=QColor(255, 255, 255, 20),
            drawer_bg=QColor(*cb, 240),
            drawer_border=QColor(255, 255, 255, 22),
            ctrl_bg_css=f"rgba({cb[0]},{cb[1]},{cb[2]},0.92)",
            ctrl_hover_css=f"rgba({min(255, cb[0] + 14)},{min(255, cb[1] + 14)},{min(255, cb[2] + 14)},0.96)",
            ctrl_border_css="rgba(255,255,255,0.14)",
        )

    if appearance.is_light or appearance.windows_system_light:
        return resolve_popup_surface("light", appearance)

    return resolve_popup_surface("dark", appearance)


def _build_qss(surf: PopupSurface) -> str:
    if surf.is_light:
        return f"""
QLabel {{ color: #171717; font-family: "Segoe UI"; }}
QComboBox {{
    background-color: {surf.ctrl_bg_css}; color: #171717;
    border: 1px solid {surf.ctrl_border_css}; border-radius: 8px;
    padding: 4px 10px; font-family: "Segoe UI"; font-size: 9pt; min-height: 22px;
}}
QComboBox:hover {{ border-color: rgba(0,0,0,0.28); }}
QComboBox::drop-down {{ border: none; width: 22px; }}
QComboBox QAbstractItemView {{
    background-color: #ffffff; color: #171717;
    border: 1px solid rgba(0,0,0,0.16);
    selection-background-color: #e5e7eb; selection-color: #111827; outline: 0;
}}
QPushButton {{
    background-color: {surf.ctrl_bg_css}; color: #1f2937;
    border: 1px solid {surf.ctrl_border_css}; border-radius: 8px;
    padding: 0px 10px 1px 10px; font-family: "Segoe UI"; font-size: 8.5pt; font-weight: 500;
}}
QPushButton:hover {{ background-color: {surf.ctrl_hover_css}; border-color: rgba(0,0,0,0.24); }}
QPushButton:checked {{ background-color: rgba(19,115,51,0.14); border-color: #137333; color: #0f5223; }}
QPushButton#iconBtn {{ padding: 0px; border-radius: 8px; }}
QPushButton#nudgeBtn {{ padding: 0px; border-radius: 6px; }}
QPushButton#segBtn {{ padding: 0px 10px 1px 10px; font-size: 8pt; border-radius: 6px; }}
QPushButton#segBtn:checked {{ background-color: #171717; border-color: #171717; color: #ffffff; }}
QPushButton#langBtn {{ padding: 0px; font-size: 8pt; font-weight: 600; border-radius: 6px; }}
QPushButton#langBtn:checked {{ background-color: #171717; border-color: #171717; color: #ffffff; }}
QPushButton#mapZoomBtn {{
    background-color: rgba(255,255,255,0.82); color: #1f2937;
    border: 1px solid rgba(0,0,0,0.16); border-radius: 6px;
    padding: 0px;
}}
QPushButton#mapZoomBtn:hover {{ background-color: rgba(255,255,255,0.96); border-color: rgba(0,0,0,0.28); }}
QPushButton#mapZoomReset {{
    background-color: rgba(255,255,255,0.82); color: #1f2937;
    border: 1px solid rgba(0,0,0,0.16); border-radius: 6px;
    padding: 0px 6px 1px 6px; font-size: 8pt;
}}
QPushButton#mapZoomReset:hover {{ background-color: rgba(255,255,255,0.96); border-color: rgba(0,0,0,0.28); }}
QPushButton#btnClose {{ background: transparent; border: none; border-radius: 6px; padding: 0px; }}
QPushButton#btnClose:hover {{ background-color: rgba(0,0,0,0.08); }}
QPushButton#btnQuit {{ background-color: rgba(196,43,28,0.12); border-color: rgba(196,43,28,0.34); color: #9e2419; padding: 0px 12px 1px 12px; }}
QPushButton#btnQuit:hover {{ background-color: #c42b1c; color: #ffffff; }}
QCheckBox {{ color: #374151; font-family: "Segoe UI"; font-size: 8.2pt; spacing: 6px; }}
QCheckBox::indicator {{ width: 14px; height: 14px; border-radius: 3px; border: 1px solid rgba(0,0,0,0.26); background: {surf.ctrl_bg_css}; }}
QCheckBox::indicator:checked {{ background: #137333; border-color: #137333; }}
"""
    return f"""
QLabel {{ color: #f3f3f3; font-family: "Segoe UI"; }}
QComboBox {{
    background-color: {surf.ctrl_bg_css}; color: #f3f3f3;
    border: 1px solid {surf.ctrl_border_css}; border-radius: 8px;
    padding: 4px 10px; font-family: "Segoe UI"; font-size: 9pt; min-height: 22px;
}}
QComboBox:hover {{ border-color: rgba(255,255,255,0.24); }}
QComboBox::drop-down {{ border: none; width: 22px; }}
QComboBox QAbstractItemView {{
    background-color: #1c1c1c; color: #f3f3f3;
    border: 1px solid rgba(255,255,255,0.16);
    selection-background-color: #323236; selection-color: #ffffff; outline: 0;
}}
QPushButton {{
    background-color: {surf.ctrl_bg_css}; color: #e5e5e5;
    border: 1px solid {surf.ctrl_border_css}; border-radius: 8px;
    padding: 0px 10px 1px 10px; font-family: "Segoe UI"; font-size: 8.5pt; font-weight: 500;
}}
QPushButton:hover {{ background-color: {surf.ctrl_hover_css}; border-color: rgba(255,255,255,0.24); }}
QPushButton:checked {{ background-color: rgba(33,54,46,0.88); border-color: #56c288; color: #eafaf1; }}
QPushButton#iconBtn {{ padding: 0px; border-radius: 8px; }}
QPushButton#nudgeBtn {{ padding: 0px; border-radius: 6px; }}
QPushButton#segBtn {{ padding: 0px 10px 1px 10px; font-size: 8pt; border-radius: 6px; }}
QPushButton#segBtn:checked {{ background-color: rgba(255,255,255,0.18); border-color: rgba(255,255,255,0.34); color: #ffffff; }}
QPushButton#langBtn {{ padding: 0px; font-size: 8pt; font-weight: 600; border-radius: 6px; }}
QPushButton#langBtn:checked {{ background-color: rgba(255,255,255,0.18); border-color: rgba(255,255,255,0.34); color: #ffffff; }}
QPushButton#mapZoomBtn {{
    background-color: rgba(24,26,32,0.78); color: #e5e7eb;
    border: 1px solid rgba(255,255,255,0.16); border-radius: 6px;
    padding: 0px;
}}
QPushButton#mapZoomBtn:hover {{ background-color: rgba(42,45,54,0.92); border-color: rgba(255,255,255,0.30); }}
QPushButton#mapZoomReset {{
    background-color: rgba(24,26,32,0.78); color: #e5e7eb;
    border: 1px solid rgba(255,255,255,0.16); border-radius: 6px;
    padding: 0px 6px 1px 6px; font-size: 8pt;
}}
QPushButton#mapZoomReset:hover {{ background-color: rgba(42,45,54,0.92); border-color: rgba(255,255,255,0.30); }}
QPushButton#btnClose {{ background: transparent; border: none; border-radius: 6px; padding: 0px; }}
QPushButton#btnClose:hover {{ background-color: rgba(255,255,255,0.12); }}
QPushButton#btnQuit {{ background-color: rgba(184,57,50,0.28); border-color: rgba(255,123,114,0.38); color: #ffbdb8; padding: 0px 12px 1px 12px; }}
QPushButton#btnQuit:hover {{ background-color: #b83932; color: #ffffff; }}
QCheckBox {{ color: #e2e8f0; font-family: "Segoe UI"; font-size: 8.2pt; spacing: 6px; }}
QCheckBox::indicator {{ width: 14px; height: 14px; border-radius: 3px; border: 1px solid rgba(255,255,255,0.28); background: {surf.ctrl_bg_css}; }}
QCheckBox::indicator:checked {{ background: #56c288; border-color: #56c288; }}
"""


class UkraineMapWidget(QWidget):
    region_clicked = pyqtSignal(str)

    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.setMouseTracking(True)
        self.setSizePolicy(QSizePolicy.Policy.Expanding, QSizePolicy.Policy.Expanding)
        self.setMinimumHeight(360)

        self._alerts: Dict[str, bool] = {}
        self._changed_at: Dict[str, str] = {}
        self._selected_region_id: str = "kyiv_city"
        self._hovered_region_id: Optional[str] = None
        self._hovered_neighbor_id: Optional[str] = None
        self._surface = resolve_popup_surface("dark", TaskbarAppearance())
        self._lang: str = "uk"

        self._zoom: float = 1.0
        self._pan_x: float = 0.0
        self._pan_y: float = 0.0
        self._drag_active: bool = False
        self._drag_moved: bool = False
        self._drag_start = QPointF()
        self._drag_last = QPointF()

        self.btn_zoom_reset = QPushButton("100%", self)
        self.btn_zoom_reset.setObjectName("mapZoomReset")
        self.btn_zoom_reset.setFixedHeight(26)
        self.btn_zoom_reset.setToolTip("Скинути масштаб (100%)")
        self.btn_zoom_reset.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_zoom_reset.clicked.connect(self.reset_view)
        rf = QFont("Cascadia Mono")
        rf.setPixelSize(10)
        rf.setWeight(QFont.Weight.Medium)
        self.btn_zoom_reset.setFont(rf)
        self.btn_zoom_reset.setVisible(False)

        self.btn_zoom_out = QPushButton(self)
        self.btn_zoom_out.setObjectName("mapZoomBtn")
        self.btn_zoom_out.setFixedSize(26, 26)
        self.btn_zoom_out.setIconSize(QSize(14, 14))
        self.btn_zoom_out.setToolTip("Віддалити (−)")
        self.btn_zoom_out.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_zoom_out.clicked.connect(self.zoom_out)

        self.btn_zoom_in = QPushButton(self)
        self.btn_zoom_in.setObjectName("mapZoomBtn")
        self.btn_zoom_in.setFixedSize(26, 26)
        self.btn_zoom_in.setIconSize(QSize(14, 14))
        self.btn_zoom_in.setToolTip("Приблизити (+)")
        self.btn_zoom_in.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_zoom_in.clicked.connect(self.zoom_in)

        self.apply_icon_colors(self._surface.is_light)
        self._position_zoom_controls()

    def apply_icon_colors(self, is_light: bool) -> None:
        col = "#1f2937" if is_light else "#e5e7eb"
        self.btn_zoom_out.setIcon(make_icon(draw_minus, col, 14))
        self.btn_zoom_in.setIcon(make_icon(draw_plus, col, 14))

    def _position_zoom_controls(self) -> None:
        margin = 10
        gap = 4
        y = max(margin, self.height() - margin - 26)
        x = self.width() - margin - 26
        self.btn_zoom_in.move(x, y)
        x -= 26 + gap
        self.btn_zoom_out.move(x, y)
        if self.btn_zoom_reset.isVisible():
            rw = 44
            self.btn_zoom_reset.setFixedWidth(rw)
            x -= rw + gap
            self.btn_zoom_reset.move(x, y)
            self.btn_zoom_reset.raise_()
        self.btn_zoom_out.raise_()
        self.btn_zoom_in.raise_()

    def _sync_zoom_controls(self) -> None:
        modified = abs(self._zoom - 1.0) > 0.02 or abs(self._pan_x) > 2.0 or abs(self._pan_y) > 2.0
        self.btn_zoom_reset.setText(f"{round(self._zoom * 100)}%")
        self.btn_zoom_reset.setVisible(modified)
        self._position_zoom_controls()

    def _clamp_pan(self) -> None:
        mrect = self._map_rect()
        lim_x = mrect.width() * (0.28 + 0.42 * max(0.0, self._zoom - MIN_MAP_ZOOM))
        lim_y = mrect.height() * (0.28 + 0.42 * max(0.0, self._zoom - MIN_MAP_ZOOM))
        self._pan_x = max(-lim_x, min(lim_x, self._pan_x))
        self._pan_y = max(-lim_y, min(lim_y, self._pan_y))

    def set_zoom(self, new_zoom: float, anchor: Optional[QPointF] = None) -> None:
        clamped = max(MIN_MAP_ZOOM, min(MAX_MAP_ZOOM, float(new_zoom)))
        if abs(clamped - self._zoom) < 1e-4:
            return
        pt = anchor if anchor is not None else self._map_rect().center()
        c = self._map_rect().center()
        ratio = clamped / self._zoom
        self._pan_x = (pt.x() - c.x()) - (pt.x() - c.x() - self._pan_x) * ratio
        self._pan_y = (pt.y() - c.y()) - (pt.y() - c.y() - self._pan_y) * ratio
        self._zoom = clamped
        self._clamp_pan()
        self._sync_zoom_controls()
        self.update()

    def zoom_in(self) -> None:
        self.set_zoom(self._zoom * 1.25)

    def zoom_out(self) -> None:
        self.set_zoom(self._zoom / 1.25)

    def reset_view(self) -> None:
        self._zoom = 1.0
        self._pan_x = 0.0
        self._pan_y = 0.0
        self._sync_zoom_controls()
        self.update()

    def resizeEvent(self, event) -> None:  # type: ignore[override]
        super().resizeEvent(event)
        self._position_zoom_controls()

    def wheelEvent(self, event) -> None:  # type: ignore[override]
        dy = event.angleDelta().y()
        if dy == 0:
            event.ignore()
            return
        factor = 1.18 ** (dy / 120.0)
        self.set_zoom(self._zoom * factor, anchor=event.position())
        QToolTip.hideText()
        event.accept()

    def update_data(
        self,
        alerts: Dict[str, bool],
        changed_at: Dict[str, str],
        selected_region_id: str,
        *,
        surface: PopupSurface,
        lang: str = "uk",
    ) -> None:
        light_changed = surface.is_light != self._surface.is_light
        self._alerts = dict(alerts)
        self._changed_at = dict(changed_at)
        self._selected_region_id = selected_region_id
        self._surface = surface
        self._lang = lang if lang in ("uk", "en") else "uk"
        if light_changed:
            self.apply_icon_colors(surface.is_light)
        self.update()

    def _map_rect(self) -> QRectF:
        return QRectF(self.rect()).adjusted(1.0, 1.0, -1.0, -1.0)

    def mouseMoveEvent(self, event) -> None:  # type: ignore[override]
        pos = event.position()
        if self._drag_active and (event.buttons() & Qt.MouseButton.LeftButton):
            dist = ((pos.x() - self._drag_start.x()) ** 2 + (pos.y() - self._drag_start.y()) ** 2) ** 0.5
            if not self._drag_moved and dist >= 5.0:
                self._drag_moved = True
                self.setCursor(QCursor(Qt.CursorShape.ClosedHandCursor))
            if self._drag_moved:
                self._pan_x += pos.x() - self._drag_last.x()
                self._pan_y += pos.y() - self._drag_last.y()
                self._clamp_pan()
                self._sync_zoom_controls()
                QToolTip.hideText()
                self.update()
            self._drag_last = pos
            event.accept()
            return

        mrect = self._map_rect()
        rid = hit_test_region(
            pos,
            mrect,
            padding=2.0,
            include_neighbors=True,
            zoom=self._zoom,
            pan_x=self._pan_x,
            pan_y=self._pan_y,
            lang=self._lang,
        )
        nb = (
            None
            if rid
            else hit_test_neighbor(
                pos,
                mrect,
                padding=2.0,
                zoom=self._zoom,
                pan_x=self._pan_x,
                pan_y=self._pan_y,
            )
        )
        nb_id = nb.id if nb else None

        if rid != self._hovered_region_id or nb_id != self._hovered_neighbor_id:
            self._hovered_region_id = rid
            self._hovered_neighbor_id = nb_id
            self.setCursor(QCursor(Qt.CursorShape.PointingHandCursor) if rid else QCursor(Qt.CursorShape.ArrowCursor))
            self.update()

        if rid:
            en = self._lang == "en"
            rname = region_display_name(rid, self._lang)
            if self._alerts.get(rid, False):
                dur = format_duration(self._changed_at.get(rid, ""), lang=self._lang)
                suffix = f" · {dur}" if dur else ""
                tip = f"{rname}\n{'Alert active' if en else 'Триває тривога'}{suffix}"
            else:
                nb_alert = [region_short_name(n, self._lang) for n in NEIGHBORS.get(rid, []) if self._alerts.get(n, False)]
                if nb_alert and rid == self._selected_region_id:
                    tip = f"{rname}\n{'Alert nearby' if en else 'Поруч тривога'}: {', '.join(nb_alert)}"
                else:
                    tip = f"{rname}\n{'No alert' if en else 'Тривоги немає'}"
            tip += "\nClick — set as my region" if en else "\nКлік — обрати як мій регіон"
            QToolTip.showText(event.globalPosition().toPoint(), tip, self)
        elif nb:
            cname = country_display_name(nb.country_iso, nb.country_uk, self._lang)
            QToolTip.showText(event.globalPosition().toPoint(), f"{cname}\n{nb.name}", self)
        else:
            QToolTip.hideText()
        super().mouseMoveEvent(event)

    def leaveEvent(self, event) -> None:  # type: ignore[override]
        if self._hovered_region_id is not None or self._hovered_neighbor_id is not None:
            self._hovered_region_id = None
            self._hovered_neighbor_id = None
            self.update()
        QToolTip.hideText()
        super().leaveEvent(event)

    def mousePressEvent(self, event) -> None:  # type: ignore[override]
        if event.button() == Qt.MouseButton.LeftButton:
            self._drag_active = True
            self._drag_moved = False
            self._drag_start = event.position()
            self._drag_last = event.position()
            event.accept()
            return
        if event.button() == Qt.MouseButton.MiddleButton:
            self.reset_view()
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseReleaseEvent(self, event) -> None:  # type: ignore[override]
        if event.button() == Qt.MouseButton.LeftButton and self._drag_active:
            was_drag = self._drag_moved
            self._drag_active = False
            self._drag_moved = False
            rid = hit_test_region(
                event.position(),
                self._map_rect(),
                padding=2.0,
                include_neighbors=True,
                zoom=self._zoom,
                pan_x=self._pan_x,
                pan_y=self._pan_y,
            )
            self.setCursor(QCursor(Qt.CursorShape.PointingHandCursor) if rid else QCursor(Qt.CursorShape.ArrowCursor))
            if not was_drag and rid:
                self.region_clicked.emit(rid)
            event.accept()
            return
        super().mouseReleaseEvent(event)

    def paintEvent(self, event) -> None:  # type: ignore[override]
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        path = QPainterPath()
        path.addRoundedRect(QRectF(self.rect()).adjusted(0.5, 0.5, -0.5, -0.5), 8.0, 8.0)
        p.setBrush(self._surface.map_bg)
        p.setPen(QPen(self._surface.map_border, 1.0))
        p.drawPath(path)

        draw_ukraine_map(
            p,
            self._map_rect(),
            self._alerts,
            self._selected_region_id,
            hovered_region_id=self._hovered_region_id,
            is_mini=False,
            light_mode=self._surface.is_light,
            padding=2.0,
            show_labels=True,
            include_neighbors=True,
            hovered_neighbor_id=self._hovered_neighbor_id,
            clip_radius=7.5,
            zoom=self._zoom,
            pan_x=self._pan_x,
            pan_y=self._pan_y,
            lang=self._lang,
        )
        p.end()


class _HeaderCard(QWidget):
    close_requested = pyqtSignal()

    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.setFixedHeight(46)
        self._level = "error"
        self._surface = resolve_popup_surface("dark", TaskbarAppearance())

        layout = QHBoxLayout(self)
        layout.setContentsMargins(4, 0, 0, 2)
        layout.setSpacing(10)

        left = QVBoxLayout()
        left.setSpacing(1)
        self.lbl_title = QLabel("Завантаження даних", self)
        tf = QFont("Segoe UI")
        tf.setPixelSize(18)
        tf.setWeight(QFont.Weight.DemiBold)
        self.lbl_title.setFont(tf)
        self.lbl_subtitle = QLabel("Очікування відповіді API", self)
        sf = QFont("Segoe UI")
        sf.setPixelSize(12)
        self.lbl_subtitle.setFont(sf)
        left.addWidget(self.lbl_title)
        left.addWidget(self.lbl_subtitle)
        layout.addLayout(left, 1)

        right = QVBoxLayout()
        right.setSpacing(1)
        right.setAlignment(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
        self.lbl_count = QLabel("", self)
        self.lbl_count.setAlignment(Qt.AlignmentFlag.AlignRight)
        cf = QFont("Cascadia Mono")
        cf.setPixelSize(12)
        cf.setWeight(QFont.Weight.Medium)
        self.lbl_count.setFont(cf)
        self.lbl_updated = QLabel("", self)
        self.lbl_updated.setAlignment(Qt.AlignmentFlag.AlignRight)
        uf = QFont("Cascadia Mono")
        uf.setPixelSize(10)
        self.lbl_updated.setFont(uf)
        right.addWidget(self.lbl_count)
        right.addWidget(self.lbl_updated)
        layout.addLayout(right)

        self.btn_close = QPushButton(self)
        self.btn_close.setObjectName("btnClose")
        self.btn_close.setFixedSize(28, 28)
        self.btn_close.setIconSize(QSize(14, 14))
        self.btn_close.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_close.clicked.connect(self.close_requested.emit)
        layout.addWidget(self.btn_close, 0, Qt.AlignmentFlag.AlignVCenter)

    def set_state(
        self,
        status: RegionStatus,
        fetched_at: Optional[datetime],
        demo_mode: str,
        surface: PopupSurface,
        lang: str = "uk",
    ) -> None:
        self._level = status.level
        self._surface = surface
        light = surface.is_light
        en = lang == "en"
        name = region_display_name(status.region_id, lang)
        tag = (" [demo]" if en else " [тест]") if demo_mode else ""
        dur_txt = format_duration(status.changed_at, lang=lang)

        if status.level == "alert":
            dur = (f"  ·  active for {dur_txt}" if en else f"  ·  триває {dur_txt}") if dur_txt else ""
            self.lbl_title.setText(f"{'Air Raid Alert' if en else 'Повітряна тривога'}{tag}")
            self.lbl_subtitle.setText(f"{name}{dur}")
            accent = "#c42b1c" if light else "#ff7b72"
        elif status.level == "nearby":
            nb_list = ", ".join(region_short_name(n, lang) for n in status.nearby_regions[:4])
            if len(status.nearby_regions) > 4:
                nb_list += f" +{len(status.nearby_regions) - 4}"
            if en:
                prefix = "alert in neighboring region" if len(status.nearby_regions) == 1 else "alert in neighboring regions"
                self.lbl_title.setText(f"Alert Nearby{tag}")
            else:
                prefix = "тривога в сусідній області" if len(status.nearby_regions) == 1 else "тривога в сусідніх областях"
                self.lbl_title.setText(f"Тривога поруч{tag}")
            self.lbl_subtitle.setText(f"{name}  ·  {prefix}: {nb_list}")
            accent = "#8a5a00" if light else "#f2c14e"
        elif status.level == "clear":
            self.lbl_title.setText(f"{'All Clear' if en else 'Тривоги немає'}{tag}")
            self.lbl_subtitle.setText(f"{name}  ·  {'calm in your region and nearby' if en else 'у вас і поруч спокійно'}")
            accent = "#137333" if light else "#56c288"
        else:
            self.lbl_title.setText("No Connection" if en else "Немає зв'язку")
            self.lbl_subtitle.setText(status.error or ("Failed to fetch data" if en else "Не вдалося отримати дані"))
            accent = "#6b7280"

        title_col = "#111827" if light else "#ffffff"
        sub_col = "#374151" if light else "#e2e8f0"
        upd_col = "#4b5563" if light else "#cbd5e1"
        self.lbl_title.setStyleSheet(f"color: {title_col};")
        self.lbl_subtitle.setStyleSheet(f"color: {sub_col};")
        self.lbl_count.setStyleSheet(f"color: {accent};")
        self.lbl_updated.setStyleSheet(f"color: {upd_col};")
        unit = "reg." if en else "обл."
        self.lbl_count.setText(f"{status.total_active} / 27 {unit}" if status.level != "error" else "")
        upd_word = "updated" if en else "оновлено"
        self.lbl_updated.setText(f"{upd_word} {fetched_at.strftime('%H:%M')}" if fetched_at else "")
        self.btn_close.setIcon(make_icon(draw_close, "#4b5563" if light else "#e5e7eb", 14))
        self.update()


def _legend_dot(color_hex: str, label: str) -> tuple[QWidget, QLabel]:
    w = QWidget()
    h = QHBoxLayout(w)
    h.setContentsMargins(0, 0, 0, 0)
    h.setSpacing(6)
    dot = QLabel()
    dot.setFixedSize(8, 8)
    dot.setStyleSheet(f"background-color: {color_hex}; border-radius: 4px;")
    txt = QLabel(label)
    f = QFont("Segoe UI")
    f.setPixelSize(11)
    txt.setFont(f)
    h.addWidget(dot)
    h.addWidget(txt)
    return w, txt


class _SettingsDrawer(QWidget):
    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self._surface = resolve_popup_surface("dark", TaskbarAppearance())

    def set_surface(self, surface: PopupSurface) -> None:
        self._surface = surface
        self.update()

    def paintEvent(self, event) -> None:  # type: ignore[override]
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        r = QRectF(self.rect()).adjusted(0.5, 0.5, -0.5, -0.5)
        path = QPainterPath()
        path.addRoundedRect(r, 8.0, 8.0)
        p.setBrush(self._surface.drawer_bg)
        p.setPen(QPen(self._surface.drawer_border, 1.0))
        p.drawPath(path)
        p.end()


class AlertMapPopup(QWidget):
    region_selected = pyqtSignal(str)
    auto_geo_requested = pyqtSignal()
    refresh_requested = pyqtSignal()
    popup_theme_changed = pyqtSignal(str)
    language_changed = pyqtSignal(str)
    collapse_toggled = pyqtSignal(bool)
    nudge_requested = pyqtSignal(int)
    sound_toggled = pyqtSignal(bool)
    autostart_toggled = pyqtSignal(bool)
    quit_requested = pyqtSignal()
    drawer_toggled = pyqtSignal(bool)
    closed = pyqtSignal()

    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.setWindowFlags(
            Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint
            | Qt.WindowType.Tool
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setFixedSize(POPUP_WIDTH, POPUP_HEIGHT_BASE)

        self._surface = resolve_popup_surface("dark", TaskbarAppearance())
        self._status_level = "error"
        self._lang = "uk"
        self._suppress_combo = False
        self.setStyleSheet(_build_qss(self._surface))

        root = QVBoxLayout(self)
        root.setContentsMargins(16, 16, 16, 14)
        root.setSpacing(10)

        # Header card
        self.header = _HeaderCard(self)
        self.header.close_requested.connect(self.hide_popup)
        root.addWidget(self.header)

        # Main interactive Ukraine map
        self.map_widget = UkraineMapWidget(self)
        self.map_widget.region_clicked.connect(self.region_selected.emit)
        root.addWidget(self.map_widget, 1)

        # Quiet legend strip with settings/region drawer toggle on the right
        legend = QHBoxLayout()
        legend.setSpacing(16)
        self._legend_labels = []
        for col_hex, txt in (
            ("#d9443b", "Тривога"),
            ("#f2c14e", "Поруч"),
            ("#56c288", "Ваш регіон (тихо)"),
            ("#52525b", "Тихо"),
        ):
            w, lbl = _legend_dot(col_hex, txt)
            self._legend_labels.append(lbl)
            legend.addWidget(w, 0, Qt.AlignmentFlag.AlignVCenter)
        legend.addStretch(1)
        self.lbl_geo_note = QLabel("", self)
        gf = QFont("Segoe UI")
        gf.setPixelSize(11)
        self.lbl_geo_note.setFont(gf)
        legend.addWidget(self.lbl_geo_note, 0, Qt.AlignmentFlag.AlignVCenter)
        legend.addSpacing(4)

        self.btn_settings = QPushButton(self)
        self.btn_settings.setObjectName("iconBtn")
        self.btn_settings.setCheckable(True)
        self.btn_settings.setFixedSize(28, 28)
        self.btn_settings.setIconSize(QSize(14, 14))
        self.btn_settings.setToolTip("Налаштування та вибір регіону")
        self.btn_settings.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_settings.clicked.connect(self._toggle_drawer)
        legend.addWidget(self.btn_settings, 0, Qt.AlignmentFlag.AlignVCenter)
        root.addLayout(legend)

        # Compact 3-row Settings Drawer (region selector + theme/offset + toggles)
        self.drawer = _SettingsDrawer(self)
        self.drawer.setVisible(False)
        dlay = QVBoxLayout(self.drawer)
        dlay.setContentsMargins(12, 10, 12, 10)
        dlay.setSpacing(8)

        # Row 0: Region selector + Auto-geo + Refresh
        r0 = QHBoxLayout()
        r0.setSpacing(8)
        self.combo_region = QComboBox(self.drawer)
        self.combo_region.setMinimumWidth(220)
        for reg in sorted_regions_for_ui():
            self.combo_region.addItem(reg.name_uk, reg.id)
        self.combo_region.currentIndexChanged.connect(self._on_combo_changed)
        r0.addWidget(self.combo_region, 1)

        self.btn_geo = QPushButton("Авто-гео", self.drawer)
        self.btn_geo.setCheckable(True)
        self.btn_geo.setFixedHeight(30)
        self.btn_geo.setIconSize(QSize(14, 14))
        self.btn_geo.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_geo.clicked.connect(self.auto_geo_requested.emit)
        r0.addWidget(self.btn_geo)

        self.btn_refresh = QPushButton(self.drawer)
        self.btn_refresh.setObjectName("iconBtn")
        self.btn_refresh.setFixedSize(30, 30)
        self.btn_refresh.setIconSize(QSize(14, 14))
        self.btn_refresh.setToolTip("Оновити дані")
        self.btn_refresh.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_refresh.clicked.connect(self.refresh_requested.emit)
        r0.addWidget(self.btn_refresh)
        dlay.addLayout(r0)

        # Row 1: Window theme (Авто / Прозоре / Темне / Світле) + detected taskbar label + Offset
        r1 = QHBoxLayout()
        r1.setSpacing(6)
        lbl_th = QLabel("Вікно:", self.drawer)
        self._lbl_theme_title = lbl_th
        self._drawer_labels = [lbl_th]
        r1.addWidget(lbl_th)

        self._theme_btns: Dict[str, QPushButton] = {}
        for key, txt in (
            ("auto", "Авто"),
            ("transparent", "Прозоре"),
            ("dark", "Темне"),
            ("light", "Світле"),
        ):
            b = QPushButton(txt, self.drawer)
            b.setObjectName("segBtn")
            b.setCheckable(True)
            b.setFixedHeight(24)
            b.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
            b.clicked.connect(lambda checked=False, k=key: self.popup_theme_changed.emit(k))
            self._theme_btns[key] = b
            r1.addWidget(b)

        r1.addSpacing(6)
        self.lbl_detected = QLabel("", self.drawer)
        df = QFont("Cascadia Mono")
        df.setPixelSize(10)
        self.lbl_detected.setFont(df)
        r1.addWidget(self.lbl_detected)

        r1.addStretch(1)
        lbl_pos = QLabel("Зсув:", self.drawer)
        self._lbl_pos_title = lbl_pos
        self._drawer_labels.append(lbl_pos)
        r1.addWidget(lbl_pos)
        self.btn_nudge_l = QPushButton(self.drawer)
        self.btn_nudge_l.setObjectName("nudgeBtn")
        self.btn_nudge_l.setFixedSize(24, 24)
        self.btn_nudge_l.setIconSize(QSize(12, 12))
        self.btn_nudge_l.setToolTip("Зсунути лівіше")
        self.btn_nudge_l.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_nudge_l.clicked.connect(lambda: self.nudge_requested.emit(10))
        r1.addWidget(self.btn_nudge_l)
        self.lbl_offset = QLabel("6 px", self.drawer)
        self.lbl_offset.setFixedWidth(38)
        self.lbl_offset.setAlignment(Qt.AlignmentFlag.AlignCenter)
        r1.addWidget(self.lbl_offset)
        self.btn_nudge_r = QPushButton(self.drawer)
        self.btn_nudge_r.setObjectName("nudgeBtn")
        self.btn_nudge_r.setFixedSize(24, 24)
        self.btn_nudge_r.setIconSize(QSize(12, 12))
        self.btn_nudge_r.setToolTip("Зсунути правіше")
        self.btn_nudge_r.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_nudge_r.clicked.connect(lambda: self.nudge_requested.emit(-10))
        r1.addWidget(self.btn_nudge_r)
        dlay.addLayout(r1)

        # Row 2: Sound + Autostart + Quit
        r2 = QHBoxLayout()
        r2.setSpacing(14)
        self.chk_sound = QCheckBox("Звук тривоги", self.drawer)
        self.chk_sound.toggled.connect(self.sound_toggled.emit)
        r2.addWidget(self.chk_sound)

        self.chk_collapse = QCheckBox("Згорнути в лінію", self.drawer)
        self.chk_collapse.toggled.connect(self.collapse_toggled.emit)
        r2.addWidget(self.chk_collapse)

        self.chk_autostart = QCheckBox("Автозапуск з Windows", self.drawer)
        self.chk_autostart.toggled.connect(self.autostart_toggled.emit)
        r2.addWidget(self.chk_autostart)

        r2.addStretch(1)
        self._lang_btns: Dict[str, QPushButton] = {}
        for code, txt in (("uk", "UA"), ("en", "EN")):
            lb = QPushButton(txt, self.drawer)
            lb.setObjectName("langBtn")
            lb.setCheckable(True)
            lb.setFixedSize(34, 24)
            lb.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
            lb.clicked.connect(lambda checked=False, c=code: self.language_changed.emit(c))
            self._lang_btns[code] = lb
            r2.addWidget(lb)

        r2.addSpacing(2)
        self.btn_quit = QPushButton("Вийти", self.drawer)
        self.btn_quit.setObjectName("btnQuit")
        self.btn_quit.setFixedHeight(26)
        self.btn_quit.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_quit.clicked.connect(self.quit_requested.emit)
        r2.addWidget(self.btn_quit)
        dlay.addLayout(r2)

        root.addWidget(self.drawer)
        self._apply_icon_colors(self._surface)

    def _apply_icon_colors(self, surface: PopupSurface) -> None:
        light = surface.is_light
        ico_col = "#4b5563" if light else "#d4d4d8"
        geo_col = "#137333" if light else "#56c288"
        self.btn_geo.setIcon(make_icon(draw_crosshair, geo_col, 14))
        self.btn_refresh.setIcon(make_icon(draw_refresh, ico_col, 14))
        self.btn_settings.setIcon(make_icon(draw_sliders, ico_col, 14))
        self.btn_nudge_l.setIcon(make_icon(draw_chevron_left, ico_col, 12))
        self.btn_nudge_r.setIcon(make_icon(draw_chevron_right, ico_col, 12))
        self.map_widget.apply_icon_colors(light)

        leg_col = "#4b5563" if light else "#cbd5e1"
        for lbl in self._legend_labels:
            lbl.setStyleSheet(f"color: {leg_col};")
        for lbl in self._drawer_labels:
            lbl.setStyleSheet(f"color: {leg_col};")
        self.lbl_detected.setStyleSheet(f"color: {'#137333' if light else '#56c288'};")
        self.lbl_geo_note.setStyleSheet(f"color: {'#137333' if light else '#56c288'};")

    def _toggle_drawer(self) -> None:
        show = not self.drawer.isVisible()
        self.set_drawer_open(show)
        self.drawer_toggled.emit(show)

    def set_drawer_open(self, open_state: bool) -> None:
        self.drawer.setVisible(open_state)
        self.btn_settings.blockSignals(True)
        self.btn_settings.setChecked(open_state)
        self.btn_settings.blockSignals(False)
        target_h = POPUP_HEIGHT_DRAWER if open_state else POPUP_HEIGHT_BASE
        self.setFixedSize(POPUP_WIDTH, target_h)
        self.update()

    def update_state(
        self,
        status: RegionStatus,
        alerts: Dict[str, bool],
        changed_at: Dict[str, str],
        fetched_at: Optional[datetime],
        *,
        auto_geo: bool,
        detected_city: str,
        geo_note: str,
        demo_mode: str,
        offset_x: int,
        sound_enabled: bool,
        autostart: bool,
        appearance: Optional[TaskbarAppearance] = None,
        popup_theme: str = "auto",
        collapsed: bool = False,
        language: str = "uk",
    ) -> None:
        app = appearance or TaskbarAppearance()
        lang = language if language in ("uk", "en") else "uk"
        en = lang == "en"
        lang_changed = lang != self._lang
        self._lang = lang

        new_surface = resolve_popup_surface(popup_theme, app)
        if new_surface != self._surface:
            self._surface = new_surface
            self.setStyleSheet(_build_qss(new_surface))
            self.drawer.set_surface(new_surface)
            self._apply_icon_colors(new_surface)

        self._status_level = status.level
        self.header.set_state(status, fetched_at, demo_mode, self._surface, lang=lang)
        self.map_widget.update_data(alerts, changed_at, status.region_id, surface=self._surface, lang=lang)

        self._suppress_combo = True
        if lang_changed:
            self.combo_region.clear()
            for reg in sorted_regions_for_ui(lang):
                self.combo_region.addItem(region_display_name(reg.id, lang), reg.id)
        idx = self.combo_region.findData(status.region_id)
        if idx >= 0:
            self.combo_region.setCurrentIndex(idx)
        self._suppress_combo = False

        leg_texts = (
            ("Alert", "Nearby", "Your region (clear)", "Clear")
            if en
            else ("Тривога", "Поруч", "Ваш регіон (тихо)", "Тихо")
        )
        for lbl, txt in zip(self._legend_labels, leg_texts):
            lbl.setText(txt)

        self.btn_geo.setText("Auto-geo" if en else "Авто-гео")
        self.btn_refresh.setToolTip("Refresh data" if en else "Оновити дані")
        self.btn_settings.setToolTip("Settings & region" if en else "Налаштування та вибір регіону")
        self._lbl_theme_title.setText("Win:" if en else "Вікно:")
        theme_map = (
            {"auto": "Auto", "transparent": "Glass", "dark": "Dark", "light": "Light"}
            if en
            else {"auto": "Авто", "transparent": "Прозоре", "dark": "Темне", "light": "Світле"}
        )
        for key, btn in self._theme_btns.items():
            btn.setText(theme_map[key])
            btn.blockSignals(True)
            btn.setChecked(key == popup_theme)
            btn.blockSignals(False)

        self._lbl_pos_title.setText("Pos:" if en else "Зсув:")
        self.btn_nudge_l.setToolTip("Move left" if en else "Зсунути лівіше")
        self.btn_nudge_r.setToolTip("Move right" if en else "Зсунути правіше")
        self.chk_sound.setText("Alert sound" if en else "Звук тривоги")
        self.chk_collapse.setText("Collapse to line" if en else "Згорнути в лінію")
        self.chk_autostart.setText("Start with Windows" if en else "Автозапуск з Windows")
        self.btn_quit.setText("Quit" if en else "Вийти")

        for code, lbtn in self._lang_btns.items():
            lbtn.blockSignals(True)
            lbtn.setChecked(code == lang)
            lbtn.blockSignals(False)

        self.btn_geo.blockSignals(True)
        self.btn_geo.setChecked(auto_geo)
        self.btn_geo.blockSignals(False)

        src_lbl = app.source_label
        if en:
            src_lbl = (
                src_lbl.replace("Прозора", "Clear")
                .replace("Розмиття", "Blur")
                .replace("Акрил", "Acrylic")
                .replace("Суцільна", "Opaque")
                .replace("Звичайна", "Normal")
                .replace("знайдено", "found")
                .replace("Акцент", "Accent")
                .replace("Світла", "Light")
                .replace("Темна", "Dark")
            )
        self.lbl_detected.setText(src_lbl)

        if geo_note:
            self.lbl_geo_note.setText(geo_note)
        elif auto_geo and detected_city:
            self.lbl_geo_note.setText(f"{'Location' if en else 'Локація'}: {detected_city}")
        else:
            self.lbl_geo_note.setText("")

        self.lbl_offset.setText(f"{offset_x} px")

        self.chk_sound.blockSignals(True)
        self.chk_sound.setChecked(sound_enabled)
        self.chk_sound.blockSignals(False)

        self.chk_collapse.blockSignals(True)
        self.chk_collapse.setChecked(collapsed)
        self.chk_collapse.blockSignals(False)

        self.chk_autostart.blockSignals(True)
        self.chk_autostart.setChecked(autostart)
        self.chk_autostart.blockSignals(False)

        self.update()

    def _on_combo_changed(self, idx: int) -> None:
        if self._suppress_combo or idx < 0:
            return
        rid = self.combo_region.itemData(idx)
        if rid:
            self.region_selected.emit(str(rid))

    def show_popup(self) -> None:
        self.show()
        self.raise_()
        self.activateWindow()

    def hide_popup(self) -> None:
        self.hide()
        self.closed.emit()

    def changeEvent(self, event) -> None:  # type: ignore[override]
        if event.type() == QEvent.Type.ActivationChange and not self.isActiveWindow() and self.isVisible():
            self.hide_popup()
        super().changeEvent(event)

    def keyPressEvent(self, event) -> None:  # type: ignore[override]
        key = event.key()
        if key == Qt.Key.Key_Escape:
            self.hide_popup()
            return
        if key in (Qt.Key.Key_Plus, Qt.Key.Key_Equal):
            self.map_widget.zoom_in()
            event.accept()
            return
        if key == Qt.Key.Key_Minus:
            self.map_widget.zoom_out()
            event.accept()
            return
        if key == Qt.Key.Key_0:
            self.map_widget.reset_view()
            event.accept()
            return
        super().keyPressEvent(event)

    def paintEvent(self, event) -> None:  # type: ignore[override]
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        r = QRectF(self.rect()).adjusted(0.8, 0.8, -0.8, -0.8)
        path = QPainterPath()
        path.addRoundedRect(r, 12.0, 12.0)
        p.setBrush(self._surface.outer_bg)
        p.setPen(Qt.PenStyle.NoPen)
        p.drawPath(path)

        wash = _get_wash_pixmap(self._status_level, self.width(), self.height(), self._surface.is_light)
        if wash is not None:
            p.save()
            p.setClipPath(path)
            p.drawPixmap(0, 0, wash)
            p.restore()

        p.setBrush(Qt.BrushStyle.NoBrush)
        p.setPen(QPen(self._surface.outer_border, 1.0))
        p.drawPath(path)
        p.end()
