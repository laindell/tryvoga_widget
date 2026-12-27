"""Persistent configuration, logging setup, and Windows autostart helpers."""

from __future__ import annotations

import json
import logging
import os
import sys
import tempfile
from dataclasses import asdict, dataclass
from logging.handlers import RotatingFileHandler
from pathlib import Path

APP_NAME = "TryvogaWidget"
RUN_REG_PATH = r"Software\Microsoft\Windows\CurrentVersion\Run"
VALID_POPUP_THEMES = ("auto", "transparent", "dark", "light")
VALID_LANGUAGES = ("uk", "en")


def get_app_data_dir() -> Path:
    appdata = os.environ.get("APPDATA") or str(Path.home() / "AppData" / "Roaming")
    path = Path(appdata) / APP_NAME
    path.mkdir(parents=True, exist_ok=True)
    return path


def get_config_path() -> Path:
    return get_app_data_dir() / "config.json"


def get_log_path() -> Path:
    return get_app_data_dir() / "widget.log"


def setup_logging() -> logging.Logger:
    logger = logging.getLogger(APP_NAME)
    if logger.handlers:
        return logger
    logger.setLevel(logging.INFO)
    try:
        handler = RotatingFileHandler(
            get_log_path(), maxBytes=512 * 1024, backupCount=2, encoding="utf-8"
        )
        fmt = logging.Formatter("%(asctime)s [%(levelname)s] %(name)s: %(message)s")
        handler.setFormatter(fmt)
        logger.addHandler(handler)
    except OSError:
        logger.addHandler(logging.NullHandler())
    return logger


@dataclass
class WidgetConfig:
    region_id: str = "kyiv_city"
    auto_geo: bool = True
    offset_x: int = 6
    poll_interval_sec: int = 15
    sound_enabled: bool = False
    autostart: bool = False
    detected_city: str = ""
    popup_theme: str = "auto"
    collapsed: bool = False
    language: str = "uk"

    @classmethod
    def load(cls) -> "WidgetConfig":
        path = get_config_path()
        if not path.exists():
            return cls()
        try:
            with path.open("r", encoding="utf-8") as f:
                raw = json.load(f)
            defaults = asdict(cls())
            # Gracefully ignore legacy keys (e.g. taskbar_style / custom_bg_*)
            filtered = {k: raw[k] for k in defaults if k in raw}
            cfg = cls(**filtered)
            cfg.offset_x = max(-400, min(1200, int(cfg.offset_x)))
            cfg.poll_interval_sec = max(5, min(300, int(cfg.poll_interval_sec)))
            if cfg.popup_theme not in VALID_POPUP_THEMES:
                cfg.popup_theme = "auto"
            cfg.collapsed = bool(cfg.collapsed)
            if cfg.language not in VALID_LANGUAGES:
                cfg.language = "uk"
            return cfg
        except Exception:
            logging.getLogger(APP_NAME).exception("Failed to load config; using defaults")
            return cls()

    def save(self) -> None:
        path = get_config_path()
        data = asdict(self)
        fd, tmp_name = tempfile.mkstemp(prefix="cfg_", suffix=".tmp", dir=str(path.parent))
        try:
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                json.dump(data, f, ensure_ascii=False, indent=2)
            os.replace(tmp_name, path)
        except Exception:
            logging.getLogger(APP_NAME).exception("Failed to save config")
            try:
                os.unlink(tmp_name)
            except OSError:
                pass


def _get_pythonw_path() -> str:
    exe = Path(sys.executable)
    pythonw = exe.with_name("pythonw.exe")
    if pythonw.exists():
        return str(pythonw)
    return str(exe)


def is_autostart_enabled() -> bool:
    if sys.platform != "win32":
        return False
    import winreg

    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_REG_PATH, 0, winreg.KEY_READ) as key:
            winreg.QueryValueEx(key, APP_NAME)
            return True
    except OSError:
        return False


def set_autostart(enabled: bool) -> bool:
    if sys.platform != "win32":
        return False
    import winreg

    app_script = Path(__file__).resolve().parent / "app.py"
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, RUN_REG_PATH, 0, winreg.KEY_SET_VALUE) as key:
            if enabled:
                cmd = f'"{_get_pythonw_path()}" "{app_script}"'
                winreg.SetValueEx(key, APP_NAME, 0, winreg.REG_SZ, cmd)
            else:
                try:
                    winreg.DeleteValue(key, APP_NAME)
                except FileNotFoundError:
                    pass
        return True
    except OSError:
        logging.getLogger(APP_NAME).exception("Failed to update autostart registry key")
        return False
