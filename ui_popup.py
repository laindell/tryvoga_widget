"""Concept 1 (Windows 11 Seamless) map flyout that adapts directly to the taskbar/hotbar style."""

from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime
from typing import Dict, Optional

from PyQt6.QtCore import QEvent, QRectF, QSize, Qt, pyqtSignal
from PyQt6.QtGui import QColor, QCursor, QFont, QPainter, QPainterPath, QPen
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

from api import RegionStatus, format_duration_uk
from icons import (
    draw_close,
    draw_crosshair,
    draw_refresh,
    draw_sliders,
    make_icon,
)
from map_renderer import draw_ukraine_map, hit_test_region
from regions import NEIGHBORS, REGION_BY_ID, sorted_regions_for_ui
from theme_sync import TaskbarAppearance

POPUP_WIDTH = 690
POPUP_HEIGHT_BASE = 548
POPUP_HEIGHT_DRAWER = 640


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
            map_bg=QColor("#eceff4"),
            map_border=QColor(0, 0, 0, 20),
            drawer_bg=QColor("#ffffff"),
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
            map_bg=QColor("#151517"),
            map_border=QColor(255, 255, 255, 16),
            drawer_bg=QColor("#232326"),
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
    padding: 4px 10px; font-family: "Segoe UI"; font-size: 8.5pt; font-weight: 500;
}}
QPushButton:hover {{ background-color: {surf.ctrl_hover_css}; border-color: rgba(0,0,0,0.24); }}
QPushButton:checked {{ background-color: rgba(19,115,51,0.14); border-color: #137333; color: #0f5223; }}
QPushButton#segBtn {{ padding: 3px 9px; font-size: 8pt; border-radius: 6px; }}
QPushButton#segBtn:checked {{ background-color: #171717; border-color: #171717; color: #ffffff; }}
QPushButton#btnClose {{ background: transparent; border: none; border-radius: 6px; padding: 4px; }}
QPushButton#btnClose:hover {{ background-color: rgba(0,0,0,0.08); }}
QPushButton#btnQuit {{ background-color: rgba(196,43,28,0.12); border-color: rgba(196,43,28,0.34); color: #9e2419; }}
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
    padding: 4px 10px; font-family: "Segoe UI"; font-size: 8.5pt; font-weight: 500;
}}
QPushButton:hover {{ background-color: {surf.ctrl_hover_css}; border-color: rgba(255,255,255,0.24); }}
QPushButton:checked {{ background-color: rgba(33,54,46,0.88); border-color: #56c288; color: #eafaf1; }}
QPushButton#segBtn {{ padding: 3px 9px; font-size: 8pt; border-radius: 6px; }}
QPushButton#segBtn:checked {{ background-color: rgba(255,255,255,0.18); border-color: rgba(255,255,255,0.34); color: #ffffff; }}
QPushButton#btnClose {{ background: transparent; border: none; border-radius: 6px; padding: 4px; }}
QPushButton#btnClose:hover {{ background-color: rgba(255,255,255,0.12); }}
QPushButton#btnQuit {{ background-color: rgba(184,57,50,0.28); border-color: rgba(255,123,114,0.38); color: #ffbdb8; }}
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
        self._surface = resolve_popup_surface("dark", TaskbarAppearance())

    def update_data(
        self,
        alerts: Dict[str, bool],
        changed_at: Dict[str, str],
        selected_region_id: str,
        *,
        surface: PopupSurface,
    ) -> None:
        self._alerts = dict(alerts)
        self._changed_at = dict(changed_at)
        self._selected_region_id = selected_region_id
        self._surface = surface
        self.update()

    def _map_rect(self) -> QRectF:
        return QRectF(self.rect()).adjusted(8, 6, -8, -6)

    def mouseMoveEvent(self, event) -> None:  # type: ignore[override]
        rid = hit_test_region(event.position(), self._map_rect(), padding=8.0)
        if rid != self._hovered_region_id:
            self._hovered_region_id = rid
            self.setCursor(QCursor(Qt.CursorShape.PointingHandCursor) if rid else QCursor(Qt.CursorShape.ArrowCursor))
            self.update()
        if rid:
            info = REGION_BY_ID[rid]
            if self._alerts.get(rid, False):
                dur = format_duration_uk(self._changed_at.get(rid, ""))
                suffix = f" · {dur}" if dur else ""
                tip = f"{info.name_uk}\nТриває тривога{suffix}"
            else:
                nb_alert = [REGION_BY_ID[n].short_name for n in NEIGHBORS.get(rid, []) if self._alerts.get(n, False)]
                if nb_alert and rid == self._selected_region_id:
                    tip = f"{info.name_uk}\nПоруч тривога: {', '.join(nb_alert)}"
                else:
                    tip = f"{info.name_uk}\nТривоги немає"
            tip += "\nКлік — обрати як мій регіон"
            QToolTip.showText(event.globalPosition().toPoint(), tip, self)
        else:
            QToolTip.hideText()
        super().mouseMoveEvent(event)

    def leaveEvent(self, event) -> None:  # type: ignore[override]
        if self._hovered_region_id is not None:
            self._hovered_region_id = None
            self.update()
        QToolTip.hideText()
        super().leaveEvent(event)

    def mousePressEvent(self, event) -> None:  # type: ignore[override]
        if event.button() == Qt.MouseButton.LeftButton:
            rid = hit_test_region(event.position(), self._map_rect(), padding=8.0)
            if rid:
                self.region_clicked.emit(rid)
                event.accept()
                return
        super().mousePressEvent(event)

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
            padding=8.0,
            show_labels=True,
        )
        p.end()


class _HeaderCard(QWidget):
    close_requested = pyqtSignal()

    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.setFixedHeight(60)
        self._level = "error"
        self._surface = resolve_popup_surface("dark", TaskbarAppearance())

        layout = QHBoxLayout(self)
        layout.setContentsMargins(20, 8, 12, 8)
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
        self.btn_close.setIconSize(QSize(16, 16))
        self.btn_close.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_close.clicked.connect(self.close_requested.emit)
        layout.addWidget(self.btn_close, 0, Qt.AlignmentFlag.AlignVCenter)

    def set_state(self, status: RegionStatus, fetched_at: Optional[datetime], demo_mode: str, surface: PopupSurface) -> None:
        self._level = status.level
        self._surface = surface
        light = surface.is_light
        info = REGION_BY_ID.get(status.region_id)
        name = info.name_uk if info else status.region_id
        tag = " [тест]" if demo_mode else ""

        if status.level == "alert":
            dur = f"  ·  триває {status.duration_text}" if status.duration_text else ""
            self.lbl_title.setText(f"Повітряна тривога{tag}")
            self.lbl_subtitle.setText(f"{name}{dur}")
            accent = "#c42b1c" if light else "#ff7b72"
        elif status.level == "nearby":
            nb_list = ", ".join(REGION_BY_ID[n].short_name for n in status.nearby_regions[:4])
            if len(status.nearby_regions) > 4:
                nb_list += f" +{len(status.nearby_regions) - 4}"
            prefix = "тривога в сусідній області" if len(status.nearby_regions) == 1 else "тривога в сусідніх областях"
            self.lbl_title.setText(f"Тривога поруч{tag}")
            self.lbl_subtitle.setText(f"{name}  ·  {prefix}: {nb_list}")
            accent = "#8a5a00" if light else "#f2c14e"
        elif status.level == "clear":
            self.lbl_title.setText(f"Тривоги немає{tag}")
            self.lbl_subtitle.setText(f"{name}  ·  у вас і поруч спокійно")
            accent = "#137333" if light else "#56c288"
        else:
            self.lbl_title.setText("Немає зв'язку")
            self.lbl_subtitle.setText(status.error or "Не вдалося отримати дані")
            accent = "#6b7280"

        title_col = "#171717" if light else "#f3f3f3"
        sub_col = "#4b5563" if light else "#cbd5e1"
        upd_col = "#6b7280" if light else "#a1a1aa"
        self.lbl_title.setStyleSheet(f"color: {title_col};")
        self.lbl_subtitle.setStyleSheet(f"color: {sub_col};")
        self.lbl_count.setStyleSheet(f"color: {accent};")
        self.lbl_updated.setStyleSheet(f"color: {upd_col};")
        self.lbl_count.setText(f"{status.total_active} / 27 обл." if status.level != "error" else "")
        self.lbl_updated.setText(f"оновлено {fetched_at.strftime('%H:%M')}" if fetched_at else "")
        self.btn_close.setIcon(make_icon(draw_close, "#4b5563" if light else "#d4d4d8", 16))
        self.update()

    def paintEvent(self, event) -> None:  # type: ignore[override]
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        r = QRectF(self.rect()).adjusted(0.5, 0.5, -0.5, -0.5)
        path = QPainterPath()
        path.addRoundedRect(r, 8.0, 8.0)
        p.setBrush(self._surface.card_bg)
        p.setPen(QPen(self._surface.card_border, 1.0))
        p.drawPath(path)

        colors = {
            "alert": QColor("#c42b1c") if self._surface.is_light else QColor("#ff7b72"),
            "nearby": QColor("#8a5a00") if self._surface.is_light else QColor("#f2c14e"),
            "clear": QColor("#137333") if self._surface.is_light else QColor("#56c288"),
            "error": QColor("#6b7280"),
        }
        strip = QPainterPath()
        strip.addRoundedRect(QRectF(r.left() + 1.0, r.top() + 10.0, 3.5, r.height() - 20.0), 1.8, 1.8)
        p.setBrush(colors.get(self._level, colors["error"]))
        p.setPen(Qt.PenStyle.NoPen)
        p.drawPath(strip)
        p.end()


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
        self._suppress_combo = False
        self.setStyleSheet(_build_qss(self._surface))

        root = QVBoxLayout(self)
        root.setContentsMargins(16, 16, 16, 14)
        root.setSpacing(12)

        # Header card
        self.header = _HeaderCard(self)
        self.header.close_requested.connect(self.hide_popup)
        root.addWidget(self.header)

        # Main interactive Ukraine map
        self.map_widget = UkraineMapWidget(self)
        self.map_widget.region_clicked.connect(self.region_selected.emit)
        root.addWidget(self.map_widget, 1)

        # Clean 4-item toolbar (Region, Auto-geo, Refresh, Settings)
        bar = QHBoxLayout()
        bar.setSpacing(8)

        self.combo_region = QComboBox(self)
        self.combo_region.setMinimumWidth(240)
        for reg in sorted_regions_for_ui():
            self.combo_region.addItem(reg.name_uk, reg.id)
        self.combo_region.currentIndexChanged.connect(self._on_combo_changed)
        bar.addWidget(self.combo_region, 1)

        self.btn_geo = QPushButton("Авто-гео", self)
        self.btn_geo.setCheckable(True)
        self.btn_geo.setFixedHeight(34)
        self.btn_geo.setIconSize(QSize(14, 14))
        self.btn_geo.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_geo.clicked.connect(self.auto_geo_requested.emit)
        bar.addWidget(self.btn_geo)

        self.btn_refresh = QPushButton(self)
        self.btn_refresh.setFixedSize(34, 34)
        self.btn_refresh.setIconSize(QSize(15, 15))
        self.btn_refresh.setToolTip("Оновити дані")
        self.btn_refresh.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_refresh.clicked.connect(self.refresh_requested.emit)
        bar.addWidget(self.btn_refresh)

        self.btn_settings = QPushButton(self)
        self.btn_settings.setCheckable(True)
        self.btn_settings.setFixedSize(34, 34)
        self.btn_settings.setIconSize(QSize(15, 15))
        self.btn_settings.setToolTip("Налаштування")
        self.btn_settings.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.btn_settings.clicked.connect(self._toggle_drawer)
        bar.addWidget(self.btn_settings)
        root.addLayout(bar)

        # Quiet legend strip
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
            legend.addWidget(w)
        legend.addStretch(1)
        self.lbl_geo_note = QLabel("", self)
        gf = QFont("Segoe UI")
        gf.setPixelSize(11)
        self.lbl_geo_note.setFont(gf)
        legend.addWidget(self.lbl_geo_note)
        root.addLayout(legend)

        # Compact 2-row Settings Drawer
        self.drawer = _SettingsDrawer(self)
        self.drawer.setVisible(False)
        dlay = QVBoxLayout(self.drawer)
        dlay.setContentsMargins(12, 10, 12, 10)
        dlay.setSpacing(8)

        # Row 1: Window theme (Авто / Прозоре / Темне / Світле) + detected taskbar label + Offset
        r1 = QHBoxLayout()
        r1.setSpacing(6)
        lbl_th = QLabel("Вікно:", self.drawer)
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
        self._drawer_labels.append(lbl_pos)
        r1.addWidget(lbl_pos)
        btn_l = QPushButton("‹", self.drawer)
        btn_l.setObjectName("segBtn")
        btn_l.setFixedWidth(24)
        btn_l.clicked.connect(lambda: self.nudge_requested.emit(10))
        r1.addWidget(btn_l)
        self.lbl_offset = QLabel("6 px", self.drawer)
        self.lbl_offset.setFixedWidth(38)
        self.lbl_offset.setAlignment(Qt.AlignmentFlag.AlignCenter)
        r1.addWidget(self.lbl_offset)
        btn_r = QPushButton("›", self.drawer)
        btn_r.setObjectName("segBtn")
        btn_r.setFixedWidth(24)
        btn_r.clicked.connect(lambda: self.nudge_requested.emit(-10))
        r1.addWidget(btn_r)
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
        btn_quit = QPushButton("Вийти", self.drawer)
        btn_quit.setObjectName("btnQuit")
        btn_quit.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        btn_quit.clicked.connect(self.quit_requested.emit)
        r2.addWidget(btn_quit)
        dlay.addLayout(r2)

        root.addWidget(self.drawer)
        self._apply_icon_colors(self._surface)

    def _apply_icon_colors(self, surface: PopupSurface) -> None:
        light = surface.is_light
        ico_col = "#4b5563" if light else "#d4d4d8"
        geo_col = "#137333" if light else "#56c288"
        self.btn_geo.setIcon(make_icon(draw_crosshair, geo_col, 14))
        self.btn_refresh.setIcon(make_icon(draw_refresh, ico_col, 15))
        self.btn_settings.setIcon(make_icon(draw_sliders, ico_col, 15))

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
    ) -> None:
        app = appearance or TaskbarAppearance()
        new_surface = resolve_popup_surface(popup_theme, app)
        if new_surface != self._surface:
            self._surface = new_surface
            self.setStyleSheet(_build_qss(new_surface))
            self.drawer.set_surface(new_surface)
            self._apply_icon_colors(new_surface)

        self.header.set_state(status, fetched_at, demo_mode, self._surface)
        self.map_widget.update_data(alerts, changed_at, status.region_id, surface=self._surface)

        self._suppress_combo = True
        idx = self.combo_region.findData(status.region_id)
        if idx >= 0:
            self.combo_region.setCurrentIndex(idx)
        self._suppress_combo = False

        self.btn_geo.blockSignals(True)
        self.btn_geo.setChecked(auto_geo)
        self.btn_geo.blockSignals(False)

        self.lbl_detected.setText(app.source_label)

        if geo_note:
            self.lbl_geo_note.setText(geo_note)
        elif auto_geo and detected_city:
            self.lbl_geo_note.setText(f"Локація: {detected_city}")
        else:
            self.lbl_geo_note.setText("")

        for key, btn in self._theme_btns.items():
            btn.blockSignals(True)
            btn.setChecked(key == popup_theme)
            btn.blockSignals(False)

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
        if event.key() == Qt.Key.Key_Escape:
            self.hide_popup()
            return
        super().keyPressEvent(event)

    def paintEvent(self, event) -> None:  # type: ignore[override]
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
        r = QRectF(self.rect()).adjusted(0.8, 0.8, -0.8, -0.8)
        path = QPainterPath()
        path.addRoundedRect(r, 12.0, 12.0)
        p.setBrush(self._surface.outer_bg)
        p.setPen(QPen(self._surface.outer_border, 1.0))
        p.drawPath(path)
        p.end()
