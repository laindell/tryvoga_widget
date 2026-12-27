"""Main entrypoint and controller for the Windows 11 Tryvoga taskbar widget."""

from __future__ import annotations

import argparse
import ctypes
import sys
import time
from pathlib import Path
from typing import Optional

# Ensure imports work regardless of current working directory
_THIS_DIR = Path(__file__).resolve().parent
if str(_THIS_DIR) not in sys.path:
    sys.path.insert(0, str(_THIS_DIR))

from PyQt6.QtCore import QObject, QThread, QTimer, pyqtSignal
from PyQt6.QtGui import QAction, QColor, QIcon, QPainter, QPixmap
from PyQt6.QtWidgets import QApplication, QMenu, QSystemTrayIcon

from api import (
    AlertClient,
    AlertSnapshot,
    GeolocationClient,
    GeoResult,
    RegionStatus,
    build_demo_snapshot,
    evaluate_region_status,
)
from config import (
    WidgetConfig,
    is_autostart_enabled,
    set_autostart,
    setup_logging,
)
from regions import REGION_BY_ID
from taskbar import (
    TaskbarLayout,
    compute_popup_geometry,
    compute_taskbar_layout,
    ensure_topmost,
    get_pill_sample_point_phys,
    is_fullscreen_app_active,
)
from theme_sync import TaskbarAppearance, detect_taskbar_appearance
from ui_pill import TaskbarAlertPill
from ui_popup import POPUP_HEIGHT_BASE, POPUP_WIDTH, AlertMapPopup

logger = setup_logging()

_MUTEX_HANDLE = None


def _acquire_single_instance() -> bool:
    global _MUTEX_HANDLE
    if sys.platform != "win32":
        return True
    kernel32 = ctypes.windll.kernel32
    handle = kernel32.CreateMutexW(None, False, "Local\\TryvogaWidgetSingleInstance")
    ERROR_ALREADY_EXISTS = 183
    if not handle:
        return True
    if kernel32.GetLastError() == ERROR_ALREADY_EXISTS:
        kernel32.CloseHandle(handle)
        return False
    _MUTEX_HANDLE = handle
    return True


def _make_tray_icon(level: str) -> QIcon:
    size = 32
    pm = QPixmap(size, size)
    pm.fill(QColor(0, 0, 0, 0))
    p = QPainter(pm)
    p.setRenderHint(QPainter.RenderHint.Antialiasing, True)
    color_map = {
        "alert": QColor(239, 68, 68),
        "nearby": QColor(250, 204, 21),
        "clear": QColor(34, 197, 94),
        "error": QColor(148, 163, 184),
    }
    col = color_map.get(level, color_map["error"])
    p.setBrush(col)
    p.setPen(QColor(15, 23, 42, 220))
    p.drawEllipse(3, 3, size - 6, size - 6)
    p.setBrush(QColor(255, 255, 255, 110))
    p.setPen(QColor(0, 0, 0, 0))
    p.drawEllipse(8, 7, 10, 8)
    p.end()
    return QIcon(pm)


def _play_alert_sound() -> None:
    if sys.platform != "win32":
        return
    try:
        import winsound

        winsound.MessageBeep(winsound.MB_ICONEXCLAMATION)
    except Exception:
        pass


class FetchWorker(QObject):
    finished = pyqtSignal(object)  # AlertSnapshot

    def run(self) -> None:
        client = AlertClient()
        snap = client.fetch()
        self.finished.emit(snap)


class GeoWorker(QObject):
    finished = pyqtSignal(object)  # GeoResult

    def run(self) -> None:
        client = GeolocationClient()
        res = client.detect(prefer_windows=True)
        self.finished.emit(res)


class TryvogaController(QObject):
    def __init__(self, app: QApplication, initial_demo: str = "") -> None:
        super().__init__()
        self.app = app
        self.config = WidgetConfig.load()
        self.config.autostart = is_autostart_enabled()

        if self.config.region_id not in REGION_BY_ID:
            self.config.region_id = "kyiv_city"

        self.demo_mode = initial_demo  # "" | "alert" | "nearby" | "clear"
        self.snapshot: Optional[AlertSnapshot] = None
        self.last_level: Optional[str] = None
        self.geo_note: str = ""
        self.appearance: TaskbarAppearance = self._detect_appearance()
        self.layout_info: TaskbarLayout = compute_taskbar_layout(
            offset=self.config.offset_x,
            collapsed=self.config.collapsed,
        )
        self._last_popup_close_ts: float = 0.0
        self._fetch_thread: Optional[QThread] = None
        self._fetch_worker: Optional[FetchWorker] = None
        self._geo_thread: Optional[QThread] = None
        self._geo_worker: Optional[GeoWorker] = None

        logger.info("Taskbar appearance detected: %s (bg=%s, light=%s)", self.appearance.source_label, self.appearance.bg_rgb, self.appearance.is_light)

        self.pill = TaskbarAlertPill()
        self.popup = AlertMapPopup()
        self.tray = QSystemTrayIcon(self)

        self._connect_signals()
        self._setup_tray()

        # Position & show pill
        self._reposition_pill()
        self.pill.show()
        self._render_all()

        # Timers
        self.poll_timer = QTimer(self)
        self.poll_timer.setInterval(self.config.poll_interval_sec * 1000)
        self.poll_timer.timeout.connect(self.trigger_fetch)
        self.poll_timer.start()

        self.position_timer = QTimer(self)
        self.position_timer.setInterval(1200)
        self.position_timer.timeout.connect(self._maintain_window)
        self.position_timer.start()

        self.theme_timer = QTimer(self)
        self.theme_timer.setInterval(2000)
        self.theme_timer.timeout.connect(self._sync_appearance_tick)
        self.theme_timer.start()

        self.topmost_timer = QTimer(self)
        self.topmost_timer.setInterval(350)
        self.topmost_timer.timeout.connect(self._keep_pill_above_taskbar)
        self.topmost_timer.start()

        # Kick off initial network requests asynchronously
        if self.demo_mode:
            self._render_all()
        else:
            QTimer.singleShot(150, self.trigger_fetch)
        if self.config.auto_geo and not self.demo_mode:
            QTimer.singleShot(600, self.trigger_geo)

    def _connect_signals(self) -> None:
        self.pill.clicked.connect(self.toggle_popup)
        self.pill.refresh_requested.connect(self.trigger_fetch)
        self.pill.auto_geo_requested.connect(self.trigger_geo)
        self.pill.popup_theme_requested.connect(self.set_popup_theme)
        self.pill.language_changed.connect(self.set_language)
        self.pill.collapse_toggled.connect(self.set_collapsed)
        self.pill.offset_changed.connect(self.set_offset_x)
        self.pill.nudge_requested.connect(self.nudge_offset)
        self.pill.autostart_toggled.connect(self.set_autostart_enabled)
        self.pill.quit_requested.connect(self.quit)

        self.popup.region_selected.connect(self.select_region)
        self.popup.auto_geo_requested.connect(self.trigger_geo)
        self.popup.refresh_requested.connect(self.trigger_fetch)
        self.popup.popup_theme_changed.connect(self.set_popup_theme)
        self.popup.language_changed.connect(self.set_language)
        self.popup.collapse_toggled.connect(self.set_collapsed)
        self.popup.nudge_requested.connect(self.nudge_offset)
        self.popup.sound_toggled.connect(self.set_sound_enabled)
        self.popup.autostart_toggled.connect(self.set_autostart_enabled)
        self.popup.drawer_toggled.connect(self._on_drawer_toggled)
        self.popup.quit_requested.connect(self.quit)
        self.popup.closed.connect(self._on_popup_closed)

    def _setup_tray(self) -> None:
        menu = QMenu()
        act_open = QAction("Відкрити карту", self)
        act_open.triggered.connect(self.toggle_popup)
        menu.addAction(act_open)

        act_ref = QAction("Оновити зараз", self)
        act_ref.triggered.connect(self.trigger_fetch)
        menu.addAction(act_ref)

        act_geo = QAction("Авто-геолокація", self)
        act_geo.triggered.connect(self.trigger_geo)
        menu.addAction(act_geo)

        menu.addSeparator()
        act_quit = QAction("Вийти", self)
        act_quit.triggered.connect(self.quit)
        menu.addAction(act_quit)

        self.tray.setContextMenu(menu)
        self.tray.setIcon(_make_tray_icon("error"))
        self.tray.setToolTip("Віджет Тривога")
        self.tray.activated.connect(self._on_tray_activated)
        self.tray.show()

    def _on_tray_activated(self, reason: QSystemTrayIcon.ActivationReason) -> None:
        if reason in (
            QSystemTrayIcon.ActivationReason.Trigger,
            QSystemTrayIcon.ActivationReason.DoubleClick,
        ):
            self.toggle_popup()

    def _keep_pill_above_taskbar(self) -> None:
        if self.pill.isVisible():
            ensure_topmost(int(self.pill.winId()))

    def _on_popup_closed(self) -> None:
        self._last_popup_close_ts = time.monotonic()
        self._keep_pill_above_taskbar()
        QTimer.singleShot(0, self._keep_pill_above_taskbar)
        QTimer.singleShot(80, self._keep_pill_above_taskbar)

    def _detect_appearance(self) -> TaskbarAppearance:
        sx, sy, is_vert = get_pill_sample_point_phys(self.config.offset_x, collapsed=self.config.collapsed)
        return detect_taskbar_appearance(sx, sy, is_vertical=is_vert)

    def _sync_appearance_tick(self) -> None:
        if not self.pill.isVisible():
            return
        new_app = self._detect_appearance()
        if new_app != self.appearance:
            self.appearance = new_app
            self._render_all()

    def _reposition_popup(self) -> None:
        self.layout_info = compute_taskbar_layout(offset=self.config.offset_x, collapsed=self.config.collapsed)
        pop_rect = compute_popup_geometry(self.layout_info, POPUP_WIDTH, self.popup.height() or POPUP_HEIGHT_BASE)
        self.popup.setGeometry(pop_rect)

    def _on_drawer_toggled(self, open_state: bool) -> None:
        self._reposition_popup()

    def toggle_popup(self) -> None:
        if self.popup.isVisible():
            self.popup.hide_popup()
            return
        # Prevent instant reopen when clicking the pill caused WindowDeactivate just now
        if time.monotonic() - self._last_popup_close_ts < 0.25:
            return
        self.appearance = self._detect_appearance()
        self._reposition_popup()
        self._render_all()
        self.popup.show_popup()

    def _reposition_pill(self) -> None:
        old_edge = self.layout_info.edge
        layout = compute_taskbar_layout(offset=self.config.offset_x, collapsed=self.config.collapsed)
        self.layout_info = layout
        pr = layout.pill_rect
        self.pill.set_layout_mode(layout.is_vertical, pr.width(), pr.height(), collapsed=self.config.collapsed)
        if self.pill.geometry() != pr:
            self.pill.setGeometry(pr)
        if layout.edge != old_edge:
            logger.info("Taskbar edge changed: %s -> %s (pill=%s)", old_edge, layout.edge, pr)
            if self.popup.isVisible():
                self._reposition_popup()

    def _maintain_window(self) -> None:
        hwnds = (int(self.pill.winId()), int(self.popup.winId()))
        if not self.popup.isVisible() and is_fullscreen_app_active(hwnds):
            if self.pill.isVisible():
                self.pill.hide()
            return
        if not self.pill.isVisible():
            self.pill.show()
        self._reposition_pill()
        ensure_topmost(int(self.pill.winId()))

    def _effective_snapshot(self) -> Optional[AlertSnapshot]:
        if self.demo_mode:
            return build_demo_snapshot(self.demo_mode, self.config.region_id)
        return self.snapshot

    def _render_all(self) -> None:
        snap = self._effective_snapshot()
        status = evaluate_region_status(self.config.region_id, snap)
        alerts = snap.alerts if snap else {}
        changed_at = snap.changed_at if snap else {}
        fetched_at = snap.fetched_at if snap else None

        # Notify sound when transitioning into active alert
        if self.last_level in ("clear", "nearby") and status.level == "alert":
            if self.config.sound_enabled and not self.demo_mode:
                _play_alert_sound()
        self.last_level = status.level

        self.pill.update_state(
            status,
            alerts,
            fetched_at=fetched_at,
            demo_mode=self.demo_mode,
            autostart=self.config.autostart,
            offset_x=self.config.offset_x,
            appearance=self.appearance,
            popup_theme=self.config.popup_theme,
            collapsed=self.config.collapsed,
            language=self.config.language,
        )
        self.popup.update_state(
            status,
            alerts,
            changed_at,
            fetched_at,
            auto_geo=self.config.auto_geo,
            detected_city=self.config.detected_city,
            geo_note=self.geo_note,
            demo_mode=self.demo_mode,
            offset_x=self.config.offset_x,
            sound_enabled=self.config.sound_enabled,
            autostart=self.config.autostart,
            appearance=self.appearance,
            popup_theme=self.config.popup_theme,
            collapsed=self.config.collapsed,
            language=self.config.language,
        )

        self.tray.setIcon(_make_tray_icon(status.level))
        info = REGION_BY_ID.get(status.region_id)
        rname = info.short_name if info else status.region_id
        if self.config.language == "en":
            lvl_map = {"alert": "ALERT", "nearby": "Nearby", "clear": "Clear", "error": "Offline"}
            self.tray.setToolTip(f"Alert: {rname} — {lvl_map.get(status.level, '')}")
        else:
            lvl_map = {"alert": "ТРИВОГА", "nearby": "Поруч", "clear": "Тихо", "error": "Офлайн"}
            self.tray.setToolTip(f"Тривога: {rname} — {lvl_map.get(status.level, '')}")

    def select_region(self, region_id: str) -> None:
        if region_id not in REGION_BY_ID:
            return
        self.config.region_id = region_id
        self.config.auto_geo = False
        self.geo_note = ""
        self.config.save()
        logger.info("Region selected manually: %s", region_id)
        self._render_all()

    def set_offset_x(self, value: int) -> None:
        self.config.offset_x = max(-400, min(1200, int(value)))
        self.config.save()
        self._reposition_pill()
        self._render_all()

    def nudge_offset(self, delta: int) -> None:
        self.set_offset_x(self.config.offset_x + delta)

    def set_sound_enabled(self, enabled: bool) -> None:
        self.config.sound_enabled = bool(enabled)
        self.config.save()

    def set_popup_theme(self, theme: str) -> None:
        if theme not in ("auto", "transparent", "dark", "light"):
            return
        self.config.popup_theme = theme
        self.config.save()
        logger.info("Popup theme changed: %s", theme)
        self._render_all()

    def set_language(self, lang: str) -> None:
        if lang not in ("uk", "en"):
            return
        self.config.language = lang
        self.config.save()
        logger.info("Language changed: %s", lang)
        self._render_all()

    def set_collapsed(self, collapsed: bool) -> None:
        self.config.collapsed = bool(collapsed)
        self.config.save()
        logger.info("Collapsed line mode: %s", self.config.collapsed)
        self._reposition_pill()
        if self.popup.isVisible():
            self._reposition_popup()
        self._render_all()

    def set_autostart_enabled(self, enabled: bool) -> None:
        ok = set_autostart(bool(enabled))
        self.config.autostart = bool(enabled) if ok else is_autostart_enabled()
        self.config.save()
        self._render_all()

    def trigger_fetch(self) -> None:
        if self._fetch_thread is not None and self._fetch_thread.isRunning():
            return
        self._fetch_thread = QThread(self)
        self._fetch_worker = FetchWorker()
        self._fetch_worker.moveToThread(self._fetch_thread)
        self._fetch_thread.started.connect(self._fetch_worker.run)
        self._fetch_worker.finished.connect(self._on_fetch_done)
        self._fetch_worker.finished.connect(self._fetch_thread.quit)
        self._fetch_thread.finished.connect(self._cleanup_fetch)
        self._fetch_thread.start()

    def _on_fetch_done(self, snap: AlertSnapshot) -> None:
        if snap.error and not snap.alerts and self.snapshot and self.snapshot.alerts:
            # Keep last good snapshot, attach error note
            self.snapshot.error = snap.error
            logger.warning("Alert refresh failed, keeping cached data: %s", snap.error)
        else:
            self.snapshot = snap
            if snap.error:
                logger.warning("Alert fetch error: %s", snap.error)
            else:
                active = sum(1 for v in snap.alerts.values() if v)
                logger.info("Alerts updated: %d active (source=%s)", active, snap.source)
        self._render_all()

    def _cleanup_fetch(self) -> None:
        if self._fetch_worker:
            self._fetch_worker.deleteLater()
            self._fetch_worker = None
        if self._fetch_thread:
            self._fetch_thread.deleteLater()
            self._fetch_thread = None

    def trigger_geo(self) -> None:
        if self._geo_thread is not None and self._geo_thread.isRunning():
            return
        self.geo_note = "Пошук локації..."
        self._render_all()
        self._geo_thread = QThread(self)
        self._geo_worker = GeoWorker()
        self._geo_worker.moveToThread(self._geo_thread)
        self._geo_thread.started.connect(self._geo_worker.run)
        self._geo_worker.finished.connect(self._on_geo_done)
        self._geo_worker.finished.connect(self._geo_thread.quit)
        self._geo_thread.finished.connect(self._cleanup_geo)
        self._geo_thread.start()

    def _on_geo_done(self, res: GeoResult) -> None:
        if res.region_id and res.region_id in REGION_BY_ID:
            self.config.region_id = res.region_id
            self.config.auto_geo = True
            self.config.detected_city = res.city or REGION_BY_ID[res.region_id].short_name
            self.config.save()
            self.geo_note = f"Локація: {self.config.detected_city}"
            logger.info("Geolocation resolved: %s (%s via %s)", res.region_id, res.city, res.source)
        else:
            self.geo_note = res.error or "Локацію не знайдено"
            logger.info("Geolocation unavailable: %s", self.geo_note)
        self._render_all()

    def _cleanup_geo(self) -> None:
        if self._geo_worker:
            self._geo_worker.deleteLater()
            self._geo_worker = None
        if self._geo_thread:
            self._geo_thread.deleteLater()
            self._geo_thread = None

    def quit(self) -> None:
        logger.info("Shutting down TryvogaWidget")
        self.poll_timer.stop()
        self.position_timer.stop()
        self.theme_timer.stop()
        self.topmost_timer.stop()
        self.popup.hide()
        self.pill.hide()
        self.tray.hide()
        self.app.quit()


def main() -> int:
    parser = argparse.ArgumentParser(description="Windows 11 Air Raid Alert Taskbar Widget")
    parser.add_argument(
        "--demo",
        choices=("red", "yellow", "clear", "alert", "nearby"),
        default="",
        help="Launch in demo color preview mode",
    )
    args = parser.parse_args()

    demo_map = {"red": "alert", "yellow": "nearby", "alert": "alert", "nearby": "nearby", "clear": "clear"}
    initial_demo = demo_map.get(args.demo, "")

    if not initial_demo and not _acquire_single_instance():
        logger.info("Another TryvogaWidget instance is already running; exiting.")
        return 0

    app = QApplication(sys.argv)
    app.setQuitOnLastWindowClosed(False)
    app.setApplicationName("TryvogaWidget")

    logger.info("Starting TryvogaWidget (demo=%r)", initial_demo)
    _controller = TryvogaController(app, initial_demo=initial_demo)
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
