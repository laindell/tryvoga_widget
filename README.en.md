<div align="center">

<img src="rust/assets/tryvoga.ico" width="76" alt="TryvogaWidget icon" />

# TryvogaWidget — Ukraine Air Raid Alert Widget

[🇺🇦 Українська](README.md) | **🇬🇧 English**

A lightweight native Windows 11 taskbar widget displaying real-time air raid alerts across Ukraine.  
Available in two self-contained implementations — **Rust (Win32 + Direct2D)** and **Python (PyQt6)**.

*Publisher: **Kawoman***

</div>

---

## Screenshots

| Air Raid Alert (Dark Theme, Red Dry-Brush Wash) | Alert Nearby + Settings Drawer (UA / EN) |
|:---:|:---:|
| ![Air Raid Alert — dark theme](docs/screenshots/map_alert_dark.png) | ![Alert Nearby — settings drawer](docs/screenshots/map_nearby_drawer.png) |

| English UI + Light Theme + `135%` Zoom | Taskbar Indicator States (Dark & Light) |
|:---:|:---:|
| ![English UI — light theme](docs/screenshots/map_english_light.png) | ![Taskbar states](docs/screenshots/taskbar_states.png) |

---

## Features

- **Borderless taskbar indicator:** sits right next to the system tray chevron with a single semantic line (**red** = alert in your region, **yellow** = alert in a neighboring oblast, **green** = all clear, **gray** = offline) — no noisy box or outline.
- **4-edge taskbar adaptation:** seamlessly adapts to **bottom, top, left, and right** taskbars, compact heights, and Windows DPI scaling (`100%`–`200%+`).
- **Windows 11 / TranslucentTB theme sync:** detects **TranslucentTB** (`clear`, `blur`, `acrylic`), light/dark mode, and Windows accent color so the popup surface adapts automatically.
- **Interactive vector map with neighboring context:**
  - All **27 regions of Ukraine** (including AR Crimea, Sevastopol, and Kyiv City) plus **139 neighboring ADM1 regions** across 7 bordering countries (2–3 regions deep).
  - **Cursor-anchored wheel zoom (`65%`–`400%`)**, **left-click drag-to-pan**, floating `−` / `+` / `100%` buttons, and keyboard shortcuts.
  - Hover tooltips for both Ukrainian oblasts and neighboring foreign regions.
- **Live `UA` / `EN` language switch:** instant switching between **Ukrainian** and **English** across the popup, oblast/country names, durations, tooltips, tray, and context menu (via the `UA` / `EN` toggle in the drawer or `Мова / Language` context menu).
- **Textured diagonal background washes:** distinct soft watercolor/chalk texture for *Alert Nearby* (yellow) and directional dry-brush texture for *Air Raid Alert* (red).
- **Collapse-to-1-line mode:** reduces the indicator to a single color-changing bar with no text or mini-map (middle-click, context menu, or drawer checkbox).
- **Auto-geolocation, sound & autostart:** automatic region detection with manual click/dropdown override, optional alert chime, and Windows Startup integration (`HKCU\...\Run\TryvogaWidget`).

---

## Rust vs Python Comparison

| Metric | [`rust/`](rust/) *(recommended)* | [`python/`](python/) *(alternative)* |
|---|---|---|
| **Stack** | Rust + Win32 API + Direct2D + DirectWrite + WinHTTP | Python 3.12 + PyQt6 + requests |
| **Passive RAM** | **~16–18 MB** | ~48 MB |
| **Passive CPU** | **~0.07%** | ~3.8% |
| **Footprint** | **~0.9 MB** (single standalone `.exe`) | Requires Python + PyQt6 |
| **PE Metadata** | Embedded icon + `CompanyName = Kawoman` | — |
| **Unit Tests** | `cargo test` (**6/6**) | `pytest` (**16/16**) |

---

## Project Layout

```text
tryvoga_widget/
├── rust/                  # Native Windows implementation (Win32 + Direct2D)
│   ├── src/               # Rust sources (main, d2d, ui_pill, ui_popup, map_renderer, wash, api, ...)
│   ├── assets/            # Multi-size tryvoga.ico (16/32/48/256 px)
│   ├── data/              # Embedded GeoJSON polygons for Ukraine & neighbors
│   ├── build.rs           # Zero-dependency PE resource compiler (icon + Kawoman publisher)
│   ├── Cargo.toml
│   ├── start_widget.bat
│   └── run_widget.vbs
├── python/                # Python 3.12 + PyQt6 implementation
│   ├── app.py, api.py, config.py, icons.py, map_renderer.py, regions.py, ...
│   ├── data/
│   ├── tests/
│   ├── requirements.txt
│   ├── start_widget.bat
│   └── run_widget.vbs
├── docs/screenshots/      # Screenshots embedded in README
├── README.md              # Documentation (Ukrainian)
└── README.en.md           # Documentation (English)
```

---

## Build & Run

### Rust Edition (`rust/`) — Recommended

Run the compiled executable directly:
```powershell
.\rust\target\release\tryvoga_widget.exe
```
or via `rust\start_widget.bat` / `rust\run_widget.vbs` / `rust\Віджет Тривога.lnk`.

Build from source & test:
```powershell
cd rust
cargo test
cargo build --release
```

### Python Edition (`python/`)

```powershell
cd python
pip install -r requirements.txt
pythonw.exe app.py
```

Run tests:
```powershell
$env:PYTHONDONTWRITEBYTECODE = '1'
pytest -p no:cacheprovider python\tests\test_tryvoga.py -v
```

*(Demo preview mode is also available: `python app.py --demo red | yellow | clear`.)*

---

## Controls

| Action | Effect |
|---|---|
| **LMB on widget** | Open / close map flyout |
| **MMB on widget** | Collapse to 1 line / expand |
| **RMB on widget or tray icon** | Context menu (theme, language `UA/EN`, offset, autostart, quit) |
| **Shift + drag widget** | Slide position along the taskbar axis |
| **Mouse wheel / `+` `-` `0`** | Zoom (`65%`–`400%`) and reset view (`100%`) |
| **LMB drag on map** | Pan the map |
| **Click region on map** | Select as your region |
| **`Esc`** | Close map popup |

---

## Configuration

Settings are persisted in `%APPDATA%\TryvogaWidget\config.json` (logs in `widget.log` alongside it):

```json
{
  "region_id": "kyiv_city",
  "auto_geo": true,
  "offset_x": 6,
  "poll_interval_sec": 15,
  "sound_enabled": false,
  "autostart": true,
  "detected_city": "Kyiv",
  "popup_theme": "auto",
  "collapsed": false,
  "language": "en"
}
```

---

## Data Sources

- **Real-time alerts:** [`ubilling.net.ua/aerialalerts/`](https://ubilling.net.ua/aerialalerts/) (Vadym Klymenko API, fallback `?source=aiu`).
- **Map geometry:** simplified Ukraine oblast polygons and Natural Earth data for neighboring-country regions (depth 1–3).
- **Geolocation:** Windows Location API (when available) or IP geolocation fallback chain (`ipwho.is` → `ipapi.co` → `ip-api.com`).

---

<div align="center">
Copyright © 2026 <b>Kawoman</b>
</div>
