"""Windows 11 4-edge taskbar geometry (bottom/top/left/right), DPI-safe positioning, topmost, fullscreen."""

from __future__ import annotations

import ctypes
import logging
import sys
from ctypes import wintypes
from dataclasses import dataclass
from typing import Optional, Tuple

from PyQt6.QtCore import QRect
from PyQt6.QtGui import QGuiApplication, QScreen

from config import APP_NAME

logger = logging.getLogger(APP_NAME)

GWL_EXSTYLE = -20
WS_EX_NOACTIVATE = 0x08000000
WS_EX_TOOLWINDOW = 0x00000080

HWND_TOPMOST = -1
SWP_NOSIZE = 0x0001
SWP_NOMOVE = 0x0002
SWP_NOACTIVATE = 0x0010

MONITOR_DEFAULTTOPRIMARY = 1
DESKTOP_CLASSES = {"Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Progman", "WorkerW", "Windows.UI.Core.CoreWindow"}

PILL_HORIZ_W = 172
PILL_HORIZ_H = 36
PILL_VERT_H = 68
PILL_COLLAPSED_HORIZ_W = 16
PILL_COLLAPSED_VERT_H = 16


@dataclass(frozen=True)
class TaskbarLayout:
    edge: str  # "bottom" | "top" | "left" | "right"
    is_vertical: bool
    pill_rect: QRect
    tray_rect: QRect
    screen_geom: QRect


class _RECT(ctypes.Structure):
    _fields_ = [
        ("left", ctypes.c_long),
        ("top", ctypes.c_long),
        ("right", ctypes.c_long),
        ("bottom", ctypes.c_long),
    ]


class _MONITORINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("rcMonitor", _RECT),
        ("rcWork", _RECT),
        ("dwFlags", wintypes.DWORD),
    ]


def _get_window_rect(hwnd: int) -> Optional[Tuple[int, int, int, int]]:
    if not hwnd or sys.platform != "win32":
        return None
    r = _RECT()
    ok = ctypes.windll.user32.GetWindowRect(wintypes.HWND(hwnd), ctypes.byref(r))
    if not ok or r.right <= r.left or r.bottom <= r.top:
        return None
    return (r.left, r.top, r.right, r.bottom)


def _get_monitor_rect(hwnd: int) -> Optional[Tuple[int, int, int, int]]:
    if not hwnd or sys.platform != "win32":
        return None
    user32 = ctypes.windll.user32
    hmon = user32.MonitorFromWindow(wintypes.HWND(hwnd), MONITOR_DEFAULTTOPRIMARY)
    if not hmon:
        return None
    mi = _MONITORINFO()
    mi.cbSize = ctypes.sizeof(_MONITORINFO)
    if not user32.GetMonitorInfoW(hmon, ctypes.byref(mi)):
        return None
    r = mi.rcMonitor
    return (r.left, r.top, r.right, r.bottom)


def _find_screen_for_rect(phys_rect: Tuple[int, int, int, int]) -> Optional[QScreen]:
    screens = QGuiApplication.screens()
    if not screens:
        return None
    cx = (phys_rect[0] + phys_rect[2]) / 2.0
    cy = (phys_rect[1] + phys_rect[3]) / 2.0
    for screen in screens:
        dpr = screen.devicePixelRatio() or 1.0
        g = screen.geometry()
        px_left = g.x() * dpr
        px_top = g.y() * dpr
        px_right = px_left + g.width() * dpr
        px_bottom = px_top + g.height() * dpr
        if px_left - 2 <= cx <= px_right + 2 and px_top - 2 <= cy <= px_bottom + 2:
            return screen
    return QGuiApplication.primaryScreen()


def _phys_to_logical_rect(
    phys_rect: Tuple[int, int, int, int],
    mon_phys: Optional[Tuple[int, int, int, int]],
    screen: QScreen,
) -> QRect:
    dpr = screen.devicePixelRatio() or 1.0
    sg = screen.geometry()
    if mon_phys is not None:
        ox, oy = mon_phys[0], mon_phys[1]
    else:
        ox, oy = int(sg.x() * dpr), int(sg.y() * dpr)
    lx = sg.x() + round((phys_rect[0] - ox) / dpr)
    ly = sg.y() + round((phys_rect[1] - oy) / dpr)
    lw = round((phys_rect[2] - phys_rect[0]) / dpr)
    lh = round((phys_rect[3] - phys_rect[1]) / dpr)
    return QRect(lx, ly, lw, lh)


def compute_taskbar_layout(
    horiz_w: int = PILL_HORIZ_W,
    horiz_h: int = PILL_HORIZ_H,
    vert_h: int = PILL_VERT_H,
    offset: int = 6,
    collapsed: bool = False,
) -> TaskbarLayout:
    """Detect taskbar edge (bottom/top/left/right) and compute exact widget rect inside it."""
    eff_hw = PILL_COLLAPSED_HORIZ_W if collapsed else horiz_w
    eff_vh = PILL_COLLAPSED_VERT_H if collapsed else vert_h

    screen = QGuiApplication.primaryScreen()
    fallback_sg = screen.geometry() if screen else QRect(0, 0, 1920, 1080)
    fallback_h = 48
    fallback_tray = QRect(fallback_sg.left(), fallback_sg.bottom() - fallback_h + 1, fallback_sg.width(), fallback_h)
    fallback_pill = QRect(
        fallback_sg.right() - 280 - eff_hw - offset,
        fallback_tray.top() + (fallback_h - horiz_h) // 2,
        eff_hw,
        horiz_h,
    )
    fallback = TaskbarLayout(
        edge="bottom",
        is_vertical=False,
        pill_rect=fallback_pill,
        tray_rect=fallback_tray,
        screen_geom=fallback_sg,
    )

    if sys.platform != "win32":
        return fallback

    user32 = ctypes.windll.user32
    tray_hwnd = user32.FindWindowW("Shell_TrayWnd", None)
    tray_phys = _get_window_rect(tray_hwnd)
    if tray_phys is None:
        return fallback

    notify_hwnd = user32.FindWindowExW(wintypes.HWND(tray_hwnd), None, "TrayNotifyWnd", None)
    notify_phys = _get_window_rect(notify_hwnd) if notify_hwnd else None

    mon_phys = _get_monitor_rect(tray_hwnd)
    matched_screen = _find_screen_for_rect(tray_phys) or screen
    if matched_screen is None:
        return fallback

    sg = matched_screen.geometry()
    tray_log = _phys_to_logical_rect(tray_phys, mon_phys, matched_screen)
    notify_log = _phys_to_logical_rect(notify_phys, mon_phys, matched_screen) if notify_phys is not None else None

    is_vertical = tray_log.height() > tray_log.width()

    if is_vertical:
        edge = "left" if tray_log.center().x() < sg.center().x() else "right"
        pill_w = max(44, min(64, tray_log.width() - 6))
        pill_h = eff_vh if collapsed else min(eff_vh, max(54, tray_log.height() // 6))
        left_edge = tray_log.left() + (tray_log.width() - pill_w) // 2
        if notify_log is not None and notify_log.top() > tray_log.top() + 120:
            bottom_edge = notify_log.top() - offset
        else:
            bottom_edge = tray_log.bottom() - 220 - offset
        top_edge = max(tray_log.top() + 8, min(tray_log.bottom() - pill_h - 8, bottom_edge - pill_h))
        return TaskbarLayout(
            edge=edge,
            is_vertical=True,
            pill_rect=QRect(left_edge, top_edge, pill_w, pill_h),
            tray_rect=tray_log,
            screen_geom=sg,
        )

    edge = "top" if tray_log.center().y() < sg.center().y() else "bottom"
    eff_h = min(horiz_h, max(24, tray_log.height() - 4))
    if notify_log is not None and notify_log.left() > tray_log.left() + 120:
        right_edge = notify_log.left() - offset
    else:
        right_edge = tray_log.right() - 240 - offset
    left_edge = max(sg.left() + 8, min(sg.right() - eff_hw - 4, right_edge - eff_hw))
    top_edge = tray_log.top() + (tray_log.height() - eff_h) // 2
    return TaskbarLayout(
        edge=edge,
        is_vertical=False,
        pill_rect=QRect(left_edge, top_edge, eff_hw, eff_h),
        tray_rect=tray_log,
        screen_geom=sg,
    )


def compute_pill_geometry(pill_width: int = PILL_HORIZ_W, pill_height: int = PILL_HORIZ_H, offset_x: int = 6) -> Tuple[QRect, QRect]:
    layout = compute_taskbar_layout(horiz_w=pill_width, horiz_h=pill_height, offset=offset_x)
    return layout.pill_rect, layout.screen_geom


def compute_popup_geometry(layout: TaskbarLayout, popup_w: int, popup_h: int) -> QRect:
    """Place popup cleanly next to the taskbar edge without overlapping it or overflowing screen."""
    margin = 10
    sg = layout.screen_geom
    pr = layout.pill_rect
    tr = layout.tray_rect

    if layout.edge == "right":
        x = tr.left() - popup_w - margin
        y = pr.bottom() - popup_h + 12
    elif layout.edge == "left":
        x = tr.right() + margin
        y = pr.bottom() - popup_h + 12
    elif layout.edge == "top":
        x = pr.right() - popup_w + 18
        y = tr.bottom() + margin
    else:  # bottom
        x = pr.right() - popup_w + 18
        y = tr.top() - popup_h - margin

    x = max(sg.left() + margin, min(sg.right() - popup_w - margin + 1, x))
    y = max(sg.top() + margin, min(sg.bottom() - popup_h - margin + 1, y))
    return QRect(x, y, popup_w, popup_h)


def apply_no_activate_style(hwnd: int) -> None:
    if sys.platform != "win32" or not hwnd:
        return
    try:
        user32 = ctypes.windll.user32
        ex = user32.GetWindowLongW(wintypes.HWND(hwnd), GWL_EXSTYLE)
        user32.SetWindowLongW(
            wintypes.HWND(hwnd),
            GWL_EXSTYLE,
            ex | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
        )
    except Exception:
        logger.debug("apply_no_activate_style failed", exc_info=True)


def ensure_topmost(hwnd: int) -> None:
    if sys.platform != "win32" or not hwnd:
        return
    try:
        ctypes.windll.user32.SetWindowPos(
            wintypes.HWND(hwnd),
            wintypes.HWND(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    except Exception:
        logger.debug("ensure_topmost failed", exc_info=True)


def is_fullscreen_app_active(self_hwnds: Tuple[int, ...] = ()) -> bool:
    if sys.platform != "win32":
        return False
    try:
        user32 = ctypes.windll.user32
        fg = user32.GetForegroundWindow()
        if not fg or fg in self_hwnds:
            return False
        buf = ctypes.create_unicode_buffer(128)
        user32.GetClassNameW(wintypes.HWND(fg), buf, 128)
        if buf.value in DESKTOP_CLASSES:
            return False
        fg_rect = _get_window_rect(fg)
        if fg_rect is None:
            return False
        tray_hwnd = user32.FindWindowW("Shell_TrayWnd", None)
        mon_rect = _get_monitor_rect(tray_hwnd or fg)
        if mon_rect is None:
            return False
        return (
            fg_rect[0] <= mon_rect[0] + 1
            and fg_rect[1] <= mon_rect[1] + 1
            and fg_rect[2] >= mon_rect[2] - 1
            and fg_rect[3] >= mon_rect[3] - 1
        )
    except Exception:
        return False


def get_tray_debug_info() -> dict:
    if sys.platform != "win32":
        return {"platform": sys.platform}
    user32 = ctypes.windll.user32
    tray = user32.FindWindowW("Shell_TrayWnd", None)
    notify = user32.FindWindowExW(wintypes.HWND(tray), None, "TrayNotifyWnd", None) if tray else 0
    return {
        "tray_hwnd": tray,
        "tray_rect": _get_window_rect(tray),
        "notify_hwnd": notify,
        "notify_rect": _get_window_rect(notify),
    }


def get_pill_sample_point_phys(offset: int = 6, collapsed: bool = False) -> Tuple[Optional[int], Optional[int], bool]:
    """Return physical (x, y, is_vertical) for sampling taskbar RGB just outside our widget."""
    if sys.platform != "win32":
        return None, None, False
    user32 = ctypes.windll.user32
    tray_hwnd = user32.FindWindowW("Shell_TrayWnd", None)
    tray_phys = _get_window_rect(tray_hwnd)
    if tray_phys is None:
        return None, None, False
    notify_hwnd = user32.FindWindowExW(wintypes.HWND(tray_hwnd), None, "TrayNotifyWnd", None)
    notify_phys = _get_window_rect(notify_hwnd) if notify_hwnd else None
    matched_screen = _find_screen_for_rect(tray_phys) or QGuiApplication.primaryScreen()
    dpr = matched_screen.devicePixelRatio() if matched_screen else 1.0
    is_vertical = (tray_phys[3] - tray_phys[1]) > (tray_phys[2] - tray_phys[0])
    off_phys = int(round(offset * dpr))

    if is_vertical:
        cx_phys = (tray_phys[0] + tray_phys[2]) // 2
        if notify_phys is not None and notify_phys[1] > tray_phys[1] + int(120 * dpr):
            bottom_phys = notify_phys[1] - off_phys
        else:
            bottom_phys = tray_phys[3] - int(220 * dpr) - off_phys
        vh = PILL_COLLAPSED_VERT_H if collapsed else PILL_VERT_H
        top_phys = bottom_phys - int(round(vh * dpr))
        return cx_phys, top_phys, True

    hw = PILL_COLLAPSED_HORIZ_W if collapsed else PILL_HORIZ_W
    pill_w_phys = int(round(hw * dpr))
    right_phys = (notify_phys[0] - off_phys) if (notify_phys and notify_phys[0] > tray_phys[0] + int(120 * dpr)) else (tray_phys[2] - int(round(240 * dpr)) - off_phys)
    left_phys = right_phys - pill_w_phys
    cy_phys = (tray_phys[1] + tray_phys[3]) // 2
    return left_phys, cy_phys, False
