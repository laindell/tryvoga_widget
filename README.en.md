<div align="center">

<img src="rust/assets/tryvoga.ico" width="76" alt="TryvogaWidget icon" />

# Tryvoga Widget

[🇺🇦 Українська](README.md) | **🇬🇧 English**

Lightweight native Windows 11 taskbar Air Raid Alert map widget for Ukraine, written in **Rust (Win32 + Direct2D + SQLite)**.

*Publisher: **Kawoman***

</div>

---

## Screenshots

> Screenshots below show the core UI modes (dark/light themes, UA/EN localization, and taskbar pill states).

| Active alert (dark theme, brush wash) | Alert nearby + settings view (UA / EN) |
|:---:|:---:|
| ![Active alert — dark theme](docs/screenshots/map_alert_dark.png) | ![Alert nearby — settings view](docs/screenshots/map_nearby_drawer.png) |

| English UI + light theme | Taskbar indicator states |
|:---:|:---:|
| ![English UI — light theme](docs/screenshots/map_english_light.png) | ![Taskbar states](docs/screenshots/taskbar_states.png) |

---

## Features

### Taskbar Indicator & Windows 11 Integration
- **Borderless live taskbar pill:** adapts to all 4 taskbar edges (**bottom, top, left, right**), compact taskbar heights, and **Per-Monitor DPI v2**.
- **Theme & TranslucentTB sync:** detects clear/blur/acrylic **TranslucentTB** states, light/dark Windows themes, and accent colors so the popup matches your taskbar automatically.
- **Collapse to 1 line:** middle-click, tray menu, or Settings toggle reduces the widget to a single minimal status line.
- **Custom tray icon:** 32×32 Ukraine silhouette tile with a top-right status dot (distinct from generic circular app icons).
- **Screenshot-overlay safe:** fullscreen snipping tools and shell popups (`WS_EX_TOOLWINDOW` / `WS_EX_TRANSPARENT`) never hide the taskbar pill.

### Multi-Level Interactive Map (`65%`–`1600%`)
- **Automatic Level of Detail (LOD):**
  - **27 oblasts** (including AR Crimea, Kyiv City, and Sevastopol; clean land-only geometry without sea polygons).
  - **136 districts** (2020 reform) — optional district-level alert highlighting even on the full-country overview.
  - **1,469 territorial hromadas** (WGS84, **KATOTTG** IDs) + **139 neighboring regions across 7 countries**.
- **Home marker:** green dot anchored to the selected hromada, district, or oblast; clicking selects a territory directly.
- **Pan & zoom:** cursor-anchored mouse wheel zoom, left-drag panning, `−` / `+` buttons, and `100%` reset.

### Status Color System

| State | Color | Meaning |
|---|---|---|
| **Alert** | Red | Official air raid alert in the region |
| **Partial / District** | Orange | Alert active in specific districts or hromadas |
| **Yellow level** | Yellow | Official warning (yellow) threat level |
| **Nearby** | Bright green + translucent gradient (~72%) | Your region is calm, with an active alert in a neighboring region (gradient tint matches neighbor severity) |
| **Your region (clear)** | Dark green | Calm in your selected region and neighbors |
| **Source conflict** | Pink | Primary and fallback providers disagree |
| **No data** | Gray | Missing or stale data (**never** silently turned into "clear") |

### Unified Providers (`AlertProvider` + `ProviderManager`)
- **NEPTUN** (`https://neptun.in.ua/api/v1/alerts`) — official administrative statuses for oblasts and districts with mandatory attribution. **No** coordinates, headings, speeds, or flight-route telemetry streams are connected.
- **Ubilling** (`https://ubilling.net.ua/aerialalerts/`) — supports all 6 `source` variants within one aggregator API: `default`, `skog`, `klimenko`, `jaam`, `aiu`, `ual`.
- **Alerts.in.ua API v2** (with v1 fallback) — oblast, district, and hromada statuses, `If-Modified-Since` caching, and `HTTP 401 / 403 / 429` handling. Personal tokens are encrypted locally via **Windows DPAPI** (`crypt32.dll`).
- **Failover & diagnostics:** auto/manual selection modes, freshness-checked fallback switching, explicit conflict preservation, and live **Test connection** latency checks.

### Aerial Threat Categories, Event Feed & Legend
- **`ThreatCategoryRegistry` (11 categories):** Shahed, Jet Shahed, Banderol, FPV Drone, Recon UAV, Aviation, Cruise Missile, Ballistic, High-Speed Target, Guided Bomb (KAB, nose-down), and Unknown Target. Never guesses unconfirmed types.
- **Switchable aerial target text feeds:** `Air Force (PS ZSU)` (default), `war_monitor`, `radar_raketaa`, `All`, or `Off`. Strictly administrative level (oblast/city, no coordinates or routes) and **never triggers the siren**.
- **Feed tab (`EventFeed`):** oblast and category filters, received vs. source timestamps, relative time ("2m ago"), read/unread state, deduplication, explicit-only interception badges, and local **SQLite** history (`winsqlite3.dll`).
- **Legend tab:** all 11 threat icons, map notations (`2m`, `+1`, `×` intercepted, Home marker), and color scale.

### Ukraine Shelters Layer
- **4,466** verified points **strictly inside Ukraine's borders** in [geodata/shelters.json](geodata/shelters.json):
  - **118** OpenStreetMap (ODbL) points queried strictly within `area["ISO3166-1"="UA"]`.
  - **4,348** official civil-defense shelter points from **Kyiv City Administration (KMDA)** (`gis.kyivcity.gov.ua` / `data.kyivcity.gov.ua`).
- Scale-aware thinning & icons, hover tooltips with name/address/coordinates/source, and strict runtime polygon filtering (`contains_ukraine_point`). You can place a custom JSON or GeoJSON `FeatureCollection` (e.g. from `data.gov.ua`) at `%APPDATA%\TryvogaWidget\shelters.json` to override the bundled file.

### Settings (4 Sections) & Notifications
- Clean borderless layout with 4 segmented sections:
  - **General** — region selector, auto-geo, refresh, `UA` / `EN`, compact window (`560×452`), popup theme, taskbar offset, collapse-to-line, autostart, quit.
  - **Sources** — alert provider, auto/manual mode, fallback provider, poll interval, interactive **Alerts.in.ua** token input (`Ctrl+V` / `Enter` / `Esc`, DPAPI), target feed source, connection test.
  - **Map** — district-level alert overview, info event feed, and shelters layer (with loaded point count).
  - **Alerts** — Windows toast notifications (official alert, status change, source errors) with custom **48×48** severity badges + official-only siren sound.
- Custom Direct2D dropdowns styled to match the active theme.

---

## Architecture & Performance

| Metric | Value (`rust/`) |
|---|---|
| **Stack** | Rust + Win32 API + Direct2D + DirectWrite + WinHTTP + Windows DPAPI + `winsqlite3` |
| **Idle RAM** | **~16–20 MB** |
| **Idle CPU** | **< 0.1%** |
| **Binary size** | **~1.33 MB** (single standalone `.exe`, no extra DLLs) |
| **PE resources** | Embedded icon + `CompanyName = Kawoman` |
| **Tests** | `cargo test` (**75 passed**, 2 optional live tests), geodata `pytest` |

---

## Project Structure

```text
tryvoga_widget/
├── rust/                            # Native widget (Win32 + Direct2D)
│   ├── src/
│   │   ├── main.rs                  # Win32 loop, tray, hotkeys, menus
│   │   ├── d2d.rs                   # Direct2D/DirectWrite helpers, gradients, icons
│   │   ├── ui_pill.rs               # Taskbar indicator (horiz./vert./collapsed line)
│   │   ├── ui_popup.rs              # Map, Feed, Legend, 4-section Settings UI
│   │   ├── map_renderer.rs          # Multi-level LOD map, hit testing, shelters
│   │   ├── wash.rs                  # Textured diagonal brush washes
│   │   ├── taskbar.rs               # 4-edge positioning, DPI, overlay exemptions
│   │   ├── theme_sync.rs            # Windows light/dark theme + TranslucentTB
│   │   ├── api.rs                   # Status model, WinHTTP, geolocation, time
│   │   ├── provider.rs              # AlertProvider contract & unified response
│   │   ├── provider_manager.rs      # Auto selection, failover, freshness, conflicts
│   │   ├── neptun_provider.rs       # NEPTUN (/api/v1/alerts only + attribution)
│   │   ├── ubilling_provider.rs     # Ubilling (6 source variants)
│   │   ├── alerts_in_ua_provider.rs # Alerts.in.ua API v2 (+ v1 fallback, IMS)
│   │   ├── threat_categories.rs     # 11 aerial threat categories registry
│   │   ├── threat_feed.rs           # Switchable text target feeds (admin-level)
│   │   ├── event_feed.rs            # Event feed, filters, deduplication
│   │   ├── sqlite.rs                # Local DB via Windows winsqlite3.dll
│   │   ├── background_sync.rs       # Background polling, 32×32 tray & 48×48 toast icons
│   │   ├── secret_store.rs          # Windows DPAPI secret encryption
│   │   ├── config.rs                # config.json & logging
│   │   └── regions.rs               # 27 regions, neighbors, UA/EN names
│   ├── assets/tryvoga.ico           # App icon
│   ├── data/                        # Embedded fallback polygons & sample JSON
│   ├── build.rs                     # PE resources (icon + publisher Kawoman)
│   ├── Cargo.toml
│   ├── start_widget.bat
│   └── run_widget.vbs
├── geodata/                         # Verified Ukraine geodata (WGS84, KATOTTG)
│   ├── oblasts.geojson              # 27 oblasts / AR Crimea / Kyiv / Sevastopol
│   ├── districts.geojson            # 136 districts
│   ├── hromadas.geojson             # 1,469 territorial hromadas
│   ├── shelters.json                # 4,466 Ukrainian shelters (OSM + KMDA)
│   ├── region_mapping.json          # KATOTTG ↔ API ID mapping
│   ├── build_geodata.py             # Reproducible build & validation script
│   ├── tests/test_geodata.py        # Automated geodata integrity tests
│   └── README.md                    # Geodata documentation
├── docs/screenshots/                # README screenshots
├── README.md                        # Documentation (Ukrainian)
└── README.en.md                     # Documentation (English)
```

---

## Build & Run

Launch the built executable:
```powershell
.\rust\target\release\tryvoga_widget.exe
```
or via `rust\start_widget.bat` / `rust\run_widget.vbs` / `rust\Віджет Тривога.lnk`.

Run tests and build release:
```powershell
cd rust
cargo test
cargo build --release
```

Validate geodata:
```powershell
$env:PYTHONDONTWRITEBYTECODE = '1'
pytest -p no:cacheprovider geodata\tests\test_geodata.py -v
```

---

## Controls

| Action | Result |
|---|---|
| **Left-click indicator** | Toggle popup window |
| **Middle-click indicator** | Collapse to 1 line / expand |
| **Right-click indicator or tray** | Context menu (theme, language, source, offset, autostart, quit) |
| **Shift + drag indicator** | Reposition along the taskbar |
| **Mouse wheel / `+` `−` / `100%`** | Zoom map (`65%`–`1600%`) and reset |
| **Left-drag on map** | Pan map |
| **Click territory on map** | Select oblast, district, or hromada |
| **`Ctrl+V` / `Enter` / `Esc` (Sources)** | Paste, save, or cancel Alerts.in.ua token input |
| **`Esc`** | Close open dropdown or popup window |

---

## Configuration

App data is stored under `%APPDATA%\TryvogaWidget\`:
- `config.json` — UI, providers, layers, and notification settings;
- `events.db` — local SQLite database for event feed history;
- `shelters.json` *(optional)* — custom shelter list (JSON or GeoJSON `FeatureCollection`), overrides `geodata/shelters.json`;
- `widget.log` — runtime log.

Example `config.json` (tokens are always stored DPAPI-encrypted):

```json
{
  "region_id": "kyiv_city",
  "auto_geo": true,
  "offset_x": 6,
  "poll_interval_sec": 15,
  "sound_enabled": false,
  "autostart": true,
  "popup_theme": "auto",
  "collapsed": false,
  "language": "en",
  "provider": "neptun",
  "selection_mode": "auto",
  "fallback_provider": "ubilling",
  "ubilling_source": "default",
  "alerts_in_ua_token": "dpapi:...",
  "district_detail_overview": true,
  "show_shelters": false,
  "show_info_feed": true,
  "threat_source": "kpszsu",
  "notify_official_alert": true,
  "notify_status_change": true,
  "notify_source_error": true,
  "compact_mode": false
}
```

---

## Data Sources

- **Official alerts (administrative level):**
  - **NEPTUN** — [`neptun.in.ua`](https://neptun.in.ua) (`/api/v1/alerts`, mandatory attribution).
  - **Ubilling** — [`ubilling.net.ua/aerialalerts/`](https://ubilling.net.ua/aerialalerts/) (`default`, `skog`, `klimenko`, `jaam`, `aiu`, `ual` source variants).
  - **Alerts.in.ua** — [`alerts.in.ua`](https://alerts.in.ua) (API v2 with personal token; [API request form](https://alerts.in.ua/api-request)).
- **Aerial target text feeds:** public Telegram channels (`kpszsu`, `war_monitor`, `radar_raketaa`), strictly administrative level (oblast/city).
- **Ukraine shelters:** [OpenStreetMap (ODbL)](https://www.openstreetmap.org) and Kyiv City Open Data Portal [`data.kyivcity.gov.ua`](https://data.kyivcity.gov.ua) (KMDA).
- **Map geometry:** see [geodata/README.md](geodata/README.md).
- **Geolocation:** Windows Location API with IP fallback (`ipwho.is` → `ipapi.co` → `ip-api.com`).

---

<div align="center">
Copyright © 2026 <b>Kawoman</b>
</div>
