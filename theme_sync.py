"""Windows 11 taskbar appearance detection, TranslucentTB sync, and blur helpers."""

from __future__ import annotations

import ctypes
import json
import logging
import os
import sys
from ctypes import wintypes
from dataclasses import dataclass
from pathlib import Path
from typing import Optional, Tuple

from config import APP_NAME

logger = logging.getLogger(APP_NAME)

PERSONALIZE_KEY = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
DWM_KEY = r"Software\Microsoft\Windows\DWM"

# Toolhelp32 constants for lightweight process scan (zero subprocesses)
TH32CS_SNAPPROCESS = 0x00000002
INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value


class _PROCESSENTRY32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("cntUsage", wintypes.DWORD),
        ("th32ProcessID", wintypes.DWORD),
        ("th32DefaultHeapID", ctypes.c_size_t),
        ("th32ModuleID", wintypes.DWORD),
        ("cntThreads", wintypes.DWORD),
        ("th32ParentProcessID", wintypes.DWORD),
        ("pcPriClassBase", ctypes.c_long),
        ("dwFlags", wintypes.DWORD),
        ("szExeFile", wintypes.WCHAR * 260),
    ]


@dataclass(frozen=True)
class TaskbarAppearance:
    bg_rgb: Tuple[int, int, int] = (0, 0, 0)
    is_light: bool = False
    sampled_live: bool = False
    translucent_tb_installed: bool = False
    translucent_tb_running: bool = False
    translucent_tb_mode: str = ""  # "clear" | "blur" | "acrylic" | "opaque" | "normal" | ""
    windows_system_light: bool = False
    windows_apps_light: bool = False
    windows_accent_rgb: Optional[Tuple[int, int, int]] = None
    source_label: str = "Windows 11 · Темна"


_TTB_MODE_LABELS = {
    "clear": "Прозора",
    "blur": "Розмиття",
    "acrylic": "Акрил",
    "opaque": "Суцільна",
    "normal": "Звичайна",
}


def relative_luminance(rgb: Tuple[int, int, int]) -> float:
    """Compute WCAG 2.x relative luminance (0.0 black .. 1.0 white)."""

    def _chan(c: int) -> float:
        s = max(0.0, min(1.0, c / 255.0))
        return s / 12.92 if s <= 0.03928 else ((s + 0.055) / 1.055) ** 2.4

    r, g, b = rgb
    return 0.2126 * _chan(r) + 0.7152 * _chan(g) + 0.0722 * _chan(b)


def parse_translucent_tb_settings(raw: dict) -> str:
    """Extract active desktop taskbar accent mode from TranslucentTB settings.json."""
    if not isinstance(raw, dict):
        return ""
    for section in ("desktop_appearance", "normal_appearance", "maximized_window_appearance"):
        node = raw.get(section)
        if isinstance(node, dict):
            accent = str(node.get("accent", "")).strip().lower()
            if accent in _TTB_MODE_LABELS:
                return accent
    return ""


def _read_registry_theme() -> Tuple[bool, bool, Optional[Tuple[int, int, int]], bool]:
    """Return (system_light, apps_light, accent_rgb, color_prevalence)."""
    if sys.platform != "win32":
        return False, False, None, False
    import winreg

    sys_light = False
    apps_light = False
    color_prev = False
    accent_rgb: Optional[Tuple[int, int, int]] = None

    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, PERSONALIZE_KEY) as k:
            try:
                sys_light = int(winreg.QueryValueEx(k, "SystemUsesLightTheme")[0]) == 1
            except OSError:
                pass
            try:
                apps_light = int(winreg.QueryValueEx(k, "AppsUseLightTheme")[0]) == 1
            except OSError:
                pass
            try:
                color_prev = int(winreg.QueryValueEx(k, "ColorPrevalence")[0]) == 1
            except OSError:
                pass
    except OSError:
        pass

    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, DWM_KEY) as k:
            abgr = int(winreg.QueryValueEx(k, "AccentColor")[0])
            r = abgr & 0xFF
            g = (abgr >> 8) & 0xFF
            b = (abgr >> 16) & 0xFF
            accent_rgb = (r, g, b)
    except OSError:
        pass

    return sys_light, apps_light, accent_rgb, color_prev


def _is_process_running(exe_name: str) -> bool:
    if sys.platform != "win32":
        return False
    target = exe_name.lower()
    kernel32 = ctypes.windll.kernel32
    snap = kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if snap == INVALID_HANDLE_VALUE or not snap:
        return False
    try:
        pe = _PROCESSENTRY32W()
        pe.dwSize = ctypes.sizeof(_PROCESSENTRY32W)
        if not kernel32.Process32FirstW(snap, ctypes.byref(pe)):
            return False
        while True:
            if pe.szExeFile.lower() == target:
                return True
            if not kernel32.Process32NextW(snap, ctypes.byref(pe)):
                return False
    except Exception:
        return False
    finally:
        kernel32.CloseHandle(snap)


def _find_translucent_tb_info() -> Tuple[bool, bool, str]:
    """Return (installed, running, mode) for TranslucentTB without launching subprocesses."""
    if sys.platform != "win32":
        return False, False, ""

    installed = False
    mode = ""
    candidates = []

    local_app = os.environ.get("LOCALAPPDATA") or ""
    roaming = os.environ.get("APPDATA") or ""
    if local_app:
        pkg_dir = Path(local_app) / "Packages"
        if pkg_dir.exists():
            try:
                for p in pkg_dir.glob("*TranslucentTB*"):
                    installed = True
                    candidates.append(p / "LocalState" / "settings.json")
                    candidates.append(p / "RoamingState" / "settings.json")
            except OSError:
                pass
    if roaming:
        cfg_dir = Path(roaming) / "TranslucentTB"
        if cfg_dir.exists():
            installed = True
            candidates.append(cfg_dir / "settings.json")

    for path in candidates:
        if path.exists():
            try:
                raw = json.loads(path.read_text(encoding="utf-8"))
                parsed = parse_translucent_tb_settings(raw)
                if parsed:
                    mode = parsed
                    break
            except Exception:
                continue

    running = _is_process_running("TranslucentTB.exe")
    if running:
        installed = True
        if not mode:
            # Default TranslucentTB desktop mode when settings.json uses defaults
            mode = "clear"
    return installed, running, mode


def _sample_taskbar_rgb(
    phys_x: int,
    phys_y: int,
    is_vertical: bool = False,
) -> Optional[Tuple[int, int, int]]:
    """Sample 5 pixels just outside the widget on the taskbar (never inside the widget)."""
    if sys.platform != "win32" or phys_x < 0 or phys_y < 0:
        return None
    if not is_vertical and phys_x < 32:
        return None
    if is_vertical and phys_y < 32:
        return None
    user32 = ctypes.windll.user32
    gdi32 = ctypes.windll.gdi32
    hdc = user32.GetDC(0)
    if not hdc:
        return None
    try:
        rs, gs, bs = [], [], []
        for delta in (10, 14, 18, 22, 26):
            sx = phys_x if is_vertical else (phys_x - delta)
            sy = (phys_y - delta) if is_vertical else phys_y
            color_ref = int(gdi32.GetPixel(hdc, int(sx), int(sy)))
            if color_ref < 0 or color_ref == 0xFFFFFFFF:
                continue
            r = color_ref & 0xFF
            g = (color_ref >> 8) & 0xFF
            b = (color_ref >> 16) & 0xFF
            rs.append(r)
            gs.append(g)
            bs.append(b)
        if not rs:
            return None
        return (round(sum(rs) / len(rs)), round(sum(gs) / len(gs)), round(sum(bs) / len(bs)))
    except Exception:
        return None
    finally:
        user32.ReleaseDC(0, hdc)


def detect_taskbar_appearance(
    sample_phys_x: Optional[int] = None,
    sample_phys_y: Optional[int] = None,
    is_vertical: bool = False,
) -> TaskbarAppearance:
    """Detect Windows 11 theme, TranslucentTB status/mode, and live taskbar RGB."""
    sys_light, apps_light, accent_rgb, color_prev = _read_registry_theme()
    ttb_installed, ttb_running, ttb_mode = _find_translucent_tb_info()

    sampled_rgb: Optional[Tuple[int, int, int]] = None
    if sample_phys_x is not None and sample_phys_y is not None:
        sampled_rgb = _sample_taskbar_rgb(sample_phys_x, sample_phys_y, is_vertical=is_vertical)

    if sampled_rgb is not None:
        bg_rgb = sampled_rgb
        is_light = relative_luminance(bg_rgb) > 0.36
        sampled_live = True
    elif color_prev and accent_rgb is not None:
        bg_rgb = accent_rgb
        is_light = relative_luminance(bg_rgb) > 0.36
        sampled_live = False
    elif sys_light:
        bg_rgb = (243, 243, 243)
        is_light = True
        sampled_live = False
    else:
        bg_rgb = (20, 20, 22)
        is_light = False
        sampled_live = False

    if ttb_running and ttb_mode:
        source_label = f"TranslucentTB · {_TTB_MODE_LABELS.get(ttb_mode, ttb_mode)}"
    elif ttb_installed and ttb_mode:
        source_label = f"TranslucentTB · {_TTB_MODE_LABELS.get(ttb_mode, ttb_mode)}"
    elif ttb_installed:
        source_label = "TranslucentTB · знайдено"
    elif color_prev and accent_rgb is not None:
        source_label = "Windows 11 · Акцент"
    elif sys_light:
        source_label = "Windows 11 · Світла"
    else:
        source_label = "Windows 11 · Темна"

    return TaskbarAppearance(
        bg_rgb=bg_rgb,
        is_light=is_light,
        sampled_live=sampled_live,
        translucent_tb_installed=ttb_installed,
        translucent_tb_running=ttb_running,
        translucent_tb_mode=ttb_mode,
        windows_system_light=sys_light,
        windows_apps_light=apps_light,
        windows_accent_rgb=accent_rgb,
        source_label=source_label,
    )
