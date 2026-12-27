"""Windows 11 Seamless taskbar widget: borderless indicator with color-changing line & collapse-to-line mode."""

from __future__ import annotations

import math
from datetime import datetime
from typing import Dict, Optional

from PyQt6.QtCore import QPoint, QRectF, Qt, QTimer, pyqtSignal
from PyQt6.QtGui import QColor, QCursor, QFont, QFontMetrics, QPainter, QPainterPath, QPen
from PyQt6.QtWidgets import QMenu, QWidget

from api import RegionStatus, format_duration
from map_renderer import draw_ukraine_map
from regions import REGION_BY_ID, region_display_name, region_short_name
from taskbar import PILL_HORIZ_H, PILL_HORIZ_W, apply_no_activate_style, ensure_topmost
from theme_sync import TaskbarAppearance

PILL_WIDTH = PILL_HORIZ_W
PILL_HEIGHT = PILL_HORIZ_H

DARK_MENU_STYLE = """
QMenu {
    background-color: #1c1c1c;
    color: #f3f3f3;
    border: 1px solid rgba(255, 255, 255, 0.14);
    border-radius: 8px;
    padding: 5px;
    font-family: "Segoe UI";
    font-size: 9pt;
}
QMenu::item {
    padding: 6px 22px 6px 12px;
    border-radius: 5px;
}
QMenu::item:selected {
    background-color: rgba(255, 255, 255, 0.10);
    color: #ffffff;
}
QMenu::separator {
    height: 1px;
    background: rgba(255, 255, 255, 0.10);
    margin: 4px 8px;
}
"""

LIGHT_MENU_STYLE = """
QMenu {
    background-color: #ffffff;
    color: #171717;
    border: 1px solid rgba(0, 0, 0, 0.14);
    border-radius: 8px;
    padding: 5px;
    font-family: "Segoe UI";
    font-size: 9pt;
}
QMenu::item {
    padding: 6px 22px 6px 12px;
    border-radius: 5px;
}
QMenu::item:selected {
    background-color: rgba(0, 0, 0, 0.07);
    color: #000000;
}
QMenu::separator {
    height: 1px;
    background: rgba(0, 0, 0, 0.10);
    margin: 4px 8px;
}
"""


def _font(family: str, px: float, weight: QFont.Weight = QFont.Weight.Normal) -> QFont:
    f = QFont(family)
    f.setPixelSize(int(round(px)))
    f.setWeight(weight)
    return f


def _rr(p: QPainter, rect: QRectF, r: float, fill: Optional[QColor], border: Optional[QColor] = None, bw: float = 1.0) -> None:
    path = QPainterPath()
    path.addRoundedRect(rect, r, r)
    p.setBrush(fill if fill is not None else Qt.BrushStyle.NoBrush)
    p.setPen(QPen(border, bw) if (border is not None and bw > 0) else Qt.PenStyle.NoPen)
    p.drawPath(path)


class TaskbarAlertPill(QWidget):
    clicked = pyqtSignal()
    refresh_requested = pyqtSignal()
    auto_geo_requested = pyqtSignal()
    popup_theme_requested = pyqtSignal(str)
    language_changed = pyqtSignal(str)
    collapse_toggled = pyqtSignal(bool)
    offset_changed = pyqtSignal(int)
    nudge_requested = pyqtSignal(int)
    autostart_toggled = pyqtSignal(bool)
    quit_requested = pyqtSignal()

    def __init__(self, parent: Optional[QWidget] = None) -> None:
        super().__init__(parent)
        self.setWindowFlags(
            Qt.WindowType.FramelessWindowHint
            | Qt.WindowType.WindowStaysOnTopHint
            | Qt.WindowType.Tool
            | Qt.WindowType.WindowDoesNotAcceptFocus
        )
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground, True)
        self.setAttribute(Qt.WidgetAttribute.WA_ShowWithoutActivating, True)
        self.setCursor(QCursor(Qt.CursorShape.PointingHandCursor))
        self.resize(PILL_WIDTH, PILL_HEIGHT)

        self._status = RegionStatus(region_id="kyiv_city", level="error", error="Завантаження...")
        self._alerts: Dict[str, bool] = {}
        self._fetched_at: Optional[datetime] = None
        self._demo_mode: str = ""
        self._autostart: bool = False
        self._offset_x: int = 6

        self._appearance = TaskbarAppearance()
        self._popup_theme: str = "auto"
        self._language: str = "uk"
        self._is_vertical: bool = False
        self._collapsed: bool = False

        self._hovered = False
        self._pulse_phase = 0.0
        self._dragging = False
        self._drag_start_pos = 0
        self._drag_start_offset = 0
        self._drag_moved = False

        self._anim_timer = QTimer(self)
        self._anim_timer.setInterval(55)
        self._anim_timer.timeout.connect(self._on_tick)

        self.setToolTip("Карта тривог — натисніть для відкриття")

    def showEvent(self, event) -> None:  # type: ignore[override]
        super().showEvent(event)
        apply_no_activate_style(int(self.winId()))

    def set_layout_mode(self, is_vertical: bool, width: int, height: int, collapsed: bool = False) -> None:
        changed = (
            (is_vertical != self._is_vertical)
            or (collapsed != self._collapsed)
            or (self.width() != width)
            or (self.height() != height)
        )
        self._is_vertical = is_vertical
        self._collapsed = collapsed
        if self.width() != width or self.height() != height:
            self.setMinimumSize(width, height)
            self.setMaximumSize(width, height)
            self.resize(width, height)
        if changed:
            self.update()

    def update_state(
        self,
        status: RegionStatus,
        alerts: Dict[str, bool],
        *,
        fetched_at: Optional[datetime] = None,
        demo_mode: str = "",
        autostart: bool = False,
        offset_x: int = 6,
        appearance: Optional[TaskbarAppearance] = None,
        popup_theme: str = "auto",
        collapsed: Optional[bool] = None,
        language: str = "uk",
    ) -> None:
        self._status = status
        self._alerts = dict(alerts)
        self._fetched_at = fetched_at
        self._demo_mode = demo_mode
        self._autostart = autostart
        self._offset_x = offset_x
        if appearance is not None:
            self._appearance = appearance
        self._popup_theme = popup_theme
        self._language = language if language in ("uk", "en") else "uk"
        if collapsed is not None:
            self._collapsed = collapsed

        should_animate = status.level in ("alert", "nearby")
        if should_animate and not self._anim_timer.isActive():
            self._anim_timer.start()
        elif not should_animate and self._anim_timer.isActive():
            self._anim_timer.stop()
            self._pulse_phase = 0.0

        self._update_tooltip()
        self.update()

    def _update_tooltip(self) -> None:
        en = self._language == "en"
        name = region_display_name(self._status.region_id, self._language)
        lvl = self._status.level
        dur_txt = format_duration(self._status.changed_at, lang=self._language)
        if lvl == "alert":
            dur = f" ({dur_txt})" if dur_txt else ""
            tip = (
                f"Air Raid Alert: {name}{dur}\nActive regions: {self._status.total_active}"
                if en
                else f"Повітряна тривога: {name}{dur}\nАктивних регіонів: {self._status.total_active}"
            )
        elif lvl == "nearby":
            nb_names = ", ".join(region_short_name(n, self._language) for n in self._status.nearby_regions[:4])
            tip = (
                f"Alert nearby: {name}\nNeighbors: {nb_names}\nActive regions: {self._status.total_active}"
                if en
                else f"Тривога поруч: {name}\nСусіди: {nb_names}\nАктивних регіонів: {self._status.total_active}"
            )
        elif lvl == "clear":
            tip = (
                f"{name}: all clear\nActive in Ukraine: {self._status.total_active}"
                if en
                else f"{name}: тривоги немає\nАктивних по Україні: {self._status.total_active}"
            )
        else:
            tip = (
                f"No data ({self._status.error or 'loading'})"
                if en
                else f"Немає даних ({self._status.error or 'очікування'})"
            )
        if self._demo_mode:
            tip += "\n[Demo mode]" if en else "\n[Тестовий режим]"
        tip += f"\n{'Taskbar' if en else 'Панель'}: {self._appearance.source_label}"
        tip += (
            "\nLMB — map · MMB — collapse/expand · Shift+drag — move"
            if en
            else "\nЛКМ — карта · СКМ — згорнути/розгорнути · Shift+тягнути — зсув"
        )
        self.setToolTip(tip)

    def _on_tick(self) -> None:
        speed = 0.16 if self._status.level == "alert" else 0.10
        self._pulse_phase = (self._pulse_phase + speed) % (2.0 * math.pi)
        self.update()

    def enterEvent(self, event) -> None:  # type: ignore[override]
        self._hovered = True
        self.update()
        super().enterEvent(event)

    def leaveEvent(self, event) -> None:  # type: ignore[override]
        self._hovered = False
        self.update()
        super().leaveEvent(event)

    def mousePressEvent(self, event) -> None:  # type: ignore[override]
        if event.button() == Qt.MouseButton.MiddleButton:
            self.collapse_toggled.emit(not self._collapsed)
            event.accept()
            return
        if event.button() == Qt.MouseButton.LeftButton:
            if event.modifiers() & Qt.KeyboardModifier.ShiftModifier:
                self._dragging = True
                self._drag_moved = False
                self._drag_start_pos = int(event.globalPosition().y() if self._is_vertical else event.globalPosition().x())
                self._drag_start_offset = self._offset_x
                event.accept()
                return
            self.clicked.emit()
            event.accept()
            return
        if event.button() == Qt.MouseButton.RightButton:
            self._open_context_menu(event.globalPosition().toPoint())
            event.accept()
            return
        super().mousePressEvent(event)

    def mouseMoveEvent(self, event) -> None:  # type: ignore[override]
        if self._dragging:
            cur = int(event.globalPosition().y() if self._is_vertical else event.globalPosition().x())
            delta = cur - self._drag_start_pos
            if abs(delta) > 2:
                self._drag_moved = True
            new_offset = max(-400, min(1200, self._drag_start_offset - delta))
            self.offset_changed.emit(new_offset)
            event.accept()
            return
        super().mouseMoveEvent(event)

    def mouseReleaseEvent(self, event) -> None:  # type: ignore[override]
        if self._dragging:
            self._dragging = False
            if not self._drag_moved:
                self.clicked.emit()
            event.accept()
            return
        super().mouseReleaseEvent(event)

    def _open_context_menu(self, global_pos: QPoint) -> None:
        menu = QMenu(self)
        style = LIGHT_MENU_STYLE if self._appearance.is_light else DARK_MENU_STYLE
        menu.setStyleSheet(style)
        en = self._language == "en"

        menu.addAction("Open alert map" if en else "Відкрити карту тривог").triggered.connect(self.clicked.emit)
        toggle_lbl = ("Expand widget" if self._collapsed else "Collapse to line") if en else ("Розгорнути віджет" if self._collapsed else "Згорнути в лінію")
        menu.addAction(toggle_lbl).triggered.connect(lambda: self.collapse_toggled.emit(not self._collapsed))
        menu.addAction("Refresh now" if en else "Оновити зараз").triggered.connect(self.refresh_requested.emit)
        menu.addAction("Detect location" if en else "Визначити за геолокацією").triggered.connect(self.auto_geo_requested.emit)
        menu.addSeparator()

        win_menu = menu.addMenu("Window style" if en else "Стиль вікна")
        win_menu.setStyleSheet(style)
        for key, label in (
            ("auto", "Auto (match taskbar)" if en else "Авто (під панель)"),
            ("transparent", "Transparent" if en else "Прозоре"),
            ("dark", "Dark" if en else "Темне"),
            ("light", "Light" if en else "Світле"),
        ):
            act = win_menu.addAction(label)
            act.setCheckable(True)
            act.setChecked(self._popup_theme == key)
            act.triggered.connect(lambda checked=False, k=key: self.popup_theme_requested.emit(k))

        lang_menu = menu.addMenu("Мова / Language")
        lang_menu.setStyleSheet(style)
        for code, label in (("uk", "Українська (UA)"), ("en", "English (EN)")):
            act = lang_menu.addAction(label)
            act.setCheckable(True)
            act.setChecked(self._language == code)
            act.triggered.connect(lambda checked=False, c=code: self.language_changed.emit(c))

        pos_menu = menu.addMenu("Taskbar offset" if en else "Зсув на панелі завдань")
        pos_menu.setStyleSheet(style)
        if self._is_vertical:
            pos_menu.addAction("Up (-10 px)" if en else "Вище (-10 px)").triggered.connect(lambda: self.nudge_requested.emit(10))
            pos_menu.addAction("Down (+10 px)" if en else "Нижче (+10 px)").triggered.connect(lambda: self.nudge_requested.emit(-10))
        else:
            pos_menu.addAction("Left (-10 px)" if en else "Вліво (-10 px)").triggered.connect(lambda: self.nudge_requested.emit(10))
            pos_menu.addAction("Right (+10 px)" if en else "Вправо (+10 px)").triggered.connect(lambda: self.nudge_requested.emit(-10))
        pos_menu.addAction("Reset position" if en else "Скинути позицію").triggered.connect(lambda: self.offset_changed.emit(6))

        menu.addSeparator()
        act_auto = menu.addAction("Start with Windows" if en else "Автозапуск з Windows")
        act_auto.setCheckable(True)
        act_auto.setChecked(self._autostart)
        act_auto.toggled.connect(self.autostart_toggled.emit)

        menu.addSeparator()
        menu.addAction("Quit" if en else "Вийти").triggered.connect(self.quit_requested.emit)
        menu.exec(global_pos)
        ensure_topmost(int(self.winId()))
        QTimer.singleShot(50, lambda: ensure_topmost(int(self.winId())))

    def _status_line_color(self, is_light: bool, pulse: float) -> QColor:
        lvl = self._status.level
        if lvl == "alert":
            col = QColor("#c42b1c") if is_light else QColor("#ff5a52")
            col.setAlpha(int(180 + 75 * pulse))
            return col
        if lvl == "nearby":
            col = QColor("#8a5a00") if is_light else QColor("#f2c14e")
            col.setAlpha(int(180 + 75 * pulse))
            return col
        if lvl == "clear":
            return QColor("#137333") if is_light else QColor("#56c288")
        return QColor("#737373") if is_light else QColor("#85858b")

    def paintEvent(self, event) -> None:  # type: ignore[override]
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing, True)

        rect = QRectF(self.rect()).adjusted(0.8, 0.8, -0.8, -0.8)
        lvl = self._status.level
        is_light = self._appearance.is_light
        pulse = 0.5 + 0.5 * math.sin(self._pulse_phase)
        line_col = self._status_line_color(is_light, pulse)

        # No colored outline or background fill — only subtle neutral hover wash!
        if self._hovered:
            hover_fill = QColor(0, 0, 0, 14) if is_light else QColor(255, 255, 255, 20)
            _rr(p, rect, 6.0, hover_fill)

        # Collapsed 1-line mode (no text, no mini-map, just the color-changing line)
        if self._collapsed:
            if self._is_vertical:
                lw = max(16.0, rect.width() - 14.0)
                lh = 3.5
                bar_r = QRectF(rect.center().x() - lw / 2.0, rect.center().y() - lh / 2.0, lw, lh)
            else:
                lw = 3.5
                lh = max(12.0, rect.height() - 10.0)
                bar_r = QRectF(rect.center().x() - lw / 2.0, rect.center().y() - lh / 2.0, lw, lh)
            _rr(p, bar_r, 1.75, line_col)
            p.end()
            return

        fg_pri = QColor("#171717") if is_light else QColor("#f3f3f3")
        if lvl == "alert":
            fg_sub = QColor("#c42b1c") if is_light else QColor("#ff7b72")
        elif lvl == "nearby":
            fg_sub = QColor("#8a5a00") if is_light else QColor("#f5c451")
        else:
            fg_sub = QColor("#525252") if is_light else QColor("#b0b5bd")

        en = self._language == "en"
        region_short = region_short_name(self._status.region_id, self._language) if self._status.region_id in REGION_BY_ID else ("Ukraine" if en else "Україна")
        dur_txt = format_duration(self._status.changed_at, lang=self._language)

        if self._is_vertical:
            # Borderless vertical tile: top color-changing line + mini map + short label
            _rr(p, QRectF(rect.left() + 10.0, rect.top() + 2.0, rect.width() - 20.0, 2.8), 1.4, line_col)

            map_h = max(20.0, min(28.0, rect.height() * 0.42))
            map_rect = QRectF(rect.left() + 4.0, rect.top() + 7.0, rect.width() - 8.0, map_h)
            draw_ukraine_map(
                p,
                map_rect,
                self._alerts,
                self._status.region_id,
                is_mini=True,
                light_mode=is_light,
                pulse_phase=self._pulse_phase,
                lang=self._language,
            )

            tf = _font("Segoe UI", 10.0, QFont.Weight.DemiBold)
            p.setFont(tf)
            fm_t = QFontMetrics(tf)
            elided_reg = fm_t.elidedText(region_short, Qt.TextElideMode.ElideRight, int(rect.width() - 4))
            p.setPen(fg_pri)
            ty = map_rect.bottom() + 1.0
            p.drawText(QRectF(rect.left() + 2.0, ty, rect.width() - 4.0, 14.0), Qt.AlignmentFlag.AlignCenter, elided_reg)

            if lvl == "alert":
                status_txt = dur_txt.replace(" год ", "г ").replace(" хв", "хв") if dur_txt else ("Alert" if en else "Тривога")
                if len(status_txt) > 8:
                    status_txt = "Alert" if en else "Тривога"
            elif lvl == "nearby":
                status_txt = "Nearby" if en else "Поруч"
            elif lvl == "clear":
                status_txt = "Clear" if en else "Тихо"
            else:
                status_txt = "..."

            sf = _font("Segoe UI", 9.5, QFont.Weight.Medium if lvl in ("alert", "nearby") else QFont.Weight.Normal)
            p.setFont(sf)
            p.setPen(fg_sub)
            p.drawText(QRectF(rect.left() + 2.0, ty + 14.0, rect.width() - 4.0, 13.0), Qt.AlignmentFlag.AlignCenter, status_txt)
            p.end()
            return

        # Borderless horizontal pill: left color-changing line + mini map + crisp text
        _rr(p, QRectF(rect.left() + 2.0, rect.top() + 6.0, 3.0, rect.height() - 12.0), 1.5, line_col)

        compact = rect.height() < 31.0
        map_pad_v = 2.0 if compact else 4.0
        map_rect = QRectF(rect.left() + 9.0, rect.top() + map_pad_v, 40.0 if compact else 42.0, rect.height() - 2 * map_pad_v)
        draw_ukraine_map(
            p,
            map_rect,
            self._alerts,
            self._status.region_id,
            is_mini=True,
            light_mode=is_light,
            pulse_phase=self._pulse_phase,
            lang=self._language,
        )

        if len(region_short) > 9:
            region_short = region_short[:8] + "."

        if lvl == "alert":
            top_text = f"{region_short} · {dur_txt}" if dur_txt else region_short
            sub_text = f"Alert ({self._status.total_active})" if en else f"Тривога ({self._status.total_active})"
        elif lvl == "nearby":
            top_text = f"{region_short} · {'nearby' if en else 'поруч'}"
            if self._status.nearby_regions:
                nb = region_short_name(self._status.nearby_regions[0], self._language)
                sub_text = f"{nb} +{len(self._status.nearby_regions) - 1}" if len(self._status.nearby_regions) > 1 else nb
            else:
                sub_text = "Neighbor region" if en else "Сусідній регіон"
        elif lvl == "clear":
            top_text = f"{region_short} · {'clear' if en else 'тихо'}"
            sub_text = self._fetched_at.strftime("%H:%M") if self._fetched_at else ("Calm" if en else "Спокійно")
        else:
            top_text = region_short
            sub_text = "Updating" if en else "Оновлення"

        tx = map_rect.right() + 5.0
        tw = rect.right() - tx - 6.0
        cy = rect.center().y()

        tf = _font("Segoe UI", 10.5 if compact else 11.5, QFont.Weight.DemiBold)
        p.setFont(tf)
        p.setPen(fg_pri)
        p.drawText(
            QRectF(tx, cy - (12.0 if compact else 14.0), tw, 13.0 if compact else 15.0),
            Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter,
            QFontMetrics(tf).elidedText(top_text, Qt.TextElideMode.ElideRight, int(tw)),
        )

        sf = _font("Segoe UI", 9.0 if compact else 10.0, QFont.Weight.Medium if lvl in ("alert", "nearby") else QFont.Weight.Normal)
        p.setFont(sf)
        p.setPen(fg_sub)
        p.drawText(
            QRectF(tx, cy + (0.0 if compact else 1.0), tw, 11.0 if compact else 13.0),
            Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter,
            QFontMetrics(sf).elidedText(sub_text, Qt.TextElideMode.ElideRight, int(tw)),
        )
        p.end()
