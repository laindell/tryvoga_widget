"""Air raid alert API client, status evaluation, and geolocation detection."""

from __future__ import annotations

import json
import logging
import subprocess
from dataclasses import dataclass, field
from datetime import datetime, timezone
from typing import Dict, List, Optional
from zoneinfo import ZoneInfo

import requests

from config import APP_NAME
from regions import (
    NEIGHBORS,
    REGION_BY_ID,
    REGIONS,
    is_in_ukraine_bbox,
    normalize_region_name,
    resolve_region_by_coords,
)

logger = logging.getLogger(APP_NAME)

USER_AGENT = "TryvogaWidget/1.0 (+https://ubilling.net.ua/aerialalerts/)"
PRIMARY_URL = "https://ubilling.net.ua/aerialalerts/"
FALLBACK_URL = "https://ubilling.net.ua/aerialalerts/?source=aiu"

try:
    KYIV_TZ = ZoneInfo("Europe/Kyiv")
except Exception:
    KYIV_TZ = None  # type: ignore[assignment]


@dataclass
class AlertSnapshot:
    alerts: Dict[str, bool] = field(default_factory=dict)
    changed_at: Dict[str, str] = field(default_factory=dict)
    fetched_at: Optional[datetime] = None
    source: str = ""
    error: Optional[str] = None
    unmapped_keys: List[str] = field(default_factory=list)


@dataclass
class RegionStatus:
    region_id: str
    level: str  # "alert" | "nearby" | "clear" | "error"
    nearby_regions: List[str] = field(default_factory=list)
    total_active: int = 0
    duration_text: str = ""
    changed_at: str = ""
    error: Optional[str] = None


def _now_kyiv() -> datetime:
    if KYIV_TZ is not None:
        return datetime.now(KYIV_TZ).replace(tzinfo=None)
    return datetime.now()


def parse_changed_timestamp(raw: str) -> Optional[datetime]:
    if not raw:
        return None
    text = str(raw).strip()
    for fmt in ("%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M:%SZ"):
        try:
            dt = datetime.strptime(text[:19], fmt)
            if text.endswith("Z") and KYIV_TZ is not None:
                dt = dt.replace(tzinfo=timezone.utc).astimezone(KYIV_TZ).replace(tzinfo=None)
            return dt
        except ValueError:
            continue
    return None


def format_duration(raw_changed: str, now: Optional[datetime] = None, lang: str = "uk") -> str:
    dt = parse_changed_timestamp(raw_changed)
    if dt is None:
        return ""
    ref = now or _now_kyiv()
    delta_sec = int((ref - dt).total_seconds())
    en = lang == "en"
    if delta_sec < 0:
        return "just now" if en else "щойно"
    minutes = delta_sec // 60
    if minutes < 1:
        return "<1m" if en else "<1 хв"
    if minutes < 60:
        return f"{minutes}m" if en else f"{minutes} хв"
    hours = minutes // 60
    rem_min = minutes % 60
    if hours < 24:
        if en:
            return f"{hours}h {rem_min}m" if rem_min else f"{hours}h"
        return f"{hours} год {rem_min} хв" if rem_min else f"{hours} год"
    days = hours // 24
    return f"{days}d" if en else f"{days} дн"


def format_duration_uk(raw_changed: str, now: Optional[datetime] = None) -> str:
    return format_duration(raw_changed, now=now, lang="uk")


def parse_ubilling_payload(data: dict) -> AlertSnapshot:
    states = data.get("states")
    if not isinstance(states, dict):
        return AlertSnapshot(error="Невірний формат відповіді API")

    alerts: Dict[str, bool] = {}
    changed_at: Dict[str, str] = {}
    unmapped: List[str] = []

    for raw_name, params in states.items():
        if not isinstance(params, dict):
            continue
        rid = normalize_region_name(raw_name)
        if rid is None:
            unmapped.append(raw_name)
            continue
        is_alert = bool(params.get("alertnow", False))
        alerts[rid] = is_alert
        changed = params.get("changed") or params.get("last_change") or params.get("lastchange") or ""
        if changed:
            changed_at[rid] = str(changed)

    # Ensure every canonical region exists in alerts dict (default False if upstream omitted e.g. Crimea)
    for r in REGIONS:
        alerts.setdefault(r.id, False)

    return AlertSnapshot(
        alerts=alerts,
        changed_at=changed_at,
        fetched_at=_now_kyiv(),
        source=str(data.get("source", "")),
        error=None,
        unmapped_keys=unmapped,
    )


class AlertClient:
    """Fetches real-time air raid alert statuses with no API key required."""

    def __init__(self, timeout: float = 8.0) -> None:
        self.timeout = timeout
        self.session = requests.Session()
        self.session.headers.update({"User-Agent": USER_AGENT, "Accept": "application/json"})

    def fetch(self) -> AlertSnapshot:
        last_err = ""
        for url in (PRIMARY_URL, FALLBACK_URL):
            try:
                resp = self.session.get(url, timeout=self.timeout)
                if resp.status_code != 200:
                    last_err = f"HTTP {resp.status_code}"
                    continue
                payload = resp.json()
                snap = parse_ubilling_payload(payload)
                if snap.error:
                    last_err = snap.error
                    continue
                if snap.unmapped_keys:
                    logger.warning("Unmapped API region keys: %s", snap.unmapped_keys)
                return snap
            except Exception as exc:
                last_err = str(exc)
                logger.warning("Alert fetch failed for %s: %s", url, exc)
        return AlertSnapshot(error=last_err or "Немає з'єднання")


def evaluate_region_status(
    region_id: str,
    snapshot: Optional[AlertSnapshot],
    now: Optional[datetime] = None,
) -> RegionStatus:
    """Evaluate Red (alert), Yellow (nearby), Green (clear), or Error for a region."""
    if region_id not in REGION_BY_ID:
        region_id = "kyiv_city"

    if snapshot is None or (snapshot.error and not snapshot.alerts):
        return RegionStatus(
            region_id=region_id,
            level="error",
            error=(snapshot.error if snapshot else "Завантаження..."),
        )

    total_active = sum(1 for v in snapshot.alerts.values() if v)
    changed_raw = snapshot.changed_at.get(region_id, "")
    is_alert = bool(snapshot.alerts.get(region_id, False))
    nearby = [nid for nid in NEIGHBORS.get(region_id, []) if snapshot.alerts.get(nid, False)]

    if is_alert:
        return RegionStatus(
            region_id=region_id,
            level="alert",
            nearby_regions=nearby,
            total_active=total_active,
            duration_text=format_duration_uk(changed_raw, now=now),
            changed_at=changed_raw,
            error=snapshot.error,
        )

    if nearby:
        return RegionStatus(
            region_id=region_id,
            level="nearby",
            nearby_regions=nearby,
            total_active=total_active,
            duration_text=format_duration_uk(changed_raw, now=now),
            changed_at=changed_raw,
            error=snapshot.error,
        )

    return RegionStatus(
        region_id=region_id,
        level="clear",
        nearby_regions=[],
        total_active=total_active,
        duration_text=format_duration_uk(changed_raw, now=now),
        changed_at=changed_raw,
        error=snapshot.error,
    )


def build_demo_snapshot(mode: str, region_id: str) -> AlertSnapshot:
    """Create a realistic synthetic snapshot for testing Red / Yellow / Clear states."""
    if region_id not in REGION_BY_ID:
        region_id = "kyiv_city"
    alerts = {r.id: False for r in REGIONS}
    changed = {}
    now = _now_kyiv()
    ts_recent = now.strftime("%Y-%m-%d %H:%M:%S")
    if mode == "alert":
        alerts[region_id] = True
        changed[region_id] = ts_recent
        for nid in NEIGHBORS.get(region_id, [])[:2]:
            alerts[nid] = True
            changed[nid] = ts_recent
        for extra in ("kharkiv", "donetsk", "luhansk", "zaporizhzhia"):
            if extra in alerts:
                alerts[extra] = True
                changed[extra] = ts_recent
    elif mode == "nearby":
        neighbors = NEIGHBORS.get(region_id, [])
        if neighbors:
            alerts[neighbors[0]] = True
            changed[neighbors[0]] = ts_recent
            if len(neighbors) > 1:
                alerts[neighbors[1]] = True
                changed[neighbors[1]] = ts_recent
        for extra in ("sumy", "poltava"):
            if extra != region_id:
                alerts[extra] = True
                changed[extra] = ts_recent
    # mode == "clear" keeps all False
    return AlertSnapshot(
        alerts=alerts,
        changed_at=changed,
        fetched_at=now,
        source=f"demo:{mode}",
        error=None,
    )


@dataclass
class GeoResult:
    region_id: Optional[str] = None
    city: str = ""
    lat: Optional[float] = None
    lon: Optional[float] = None
    source: str = ""
    in_ukraine: bool = False
    error: Optional[str] = None


class GeolocationClient:
    """Detects user location using Windows Location API (if available) or IP geolocation."""

    def __init__(self, timeout: float = 5.0) -> None:
        self.timeout = timeout
        self.session = requests.Session()
        self.session.headers.update({"User-Agent": USER_AGENT, "Accept": "application/json"})

    def detect(self, prefer_windows: bool = True) -> GeoResult:
        if prefer_windows:
            win_res = self._try_windows_geolocator()
            if win_res is not None and win_res.region_id:
                return win_res

        providers = (
            self._via_ipwho,
            self._via_ipapi_co,
            self._via_ip_api,
        )
        last_err = ""
        for fn in providers:
            try:
                res = fn()
                if res is not None:
                    return res
            except Exception as exc:
                last_err = str(exc)
                logger.info("Geolocation provider %s failed: %s", fn.__name__, exc)
        return GeoResult(error=last_err or "Не вдалося визначити геолокацію")

    def _try_windows_geolocator(self) -> Optional[GeoResult]:
        ps_script = (
            "Add-Type -AssemblyName System.Runtime.WindowsRuntime; "
            "$null = [Windows.Devices.Geolocation.Geolocator,Windows.Devices.Geolocation,ContentType=WindowsRuntime]; "
            "$g = New-Object Windows.Devices.Geolocation.Geolocator; "
            "$g.DesiredAccuracyInMeters = 5000; "
            "$op = $g.GetGeopositionAsync(); "
            "$sw = [Diagnostics.Stopwatch]::StartNew(); "
            "while ($op.Status -eq 'Started' -and $sw.ElapsedMilliseconds -lt 2500) { Start-Sleep -Milliseconds 100 }; "
            "if ($op.Status -eq 'Completed') { "
            "  $p = $op.GetResults().Coordinate.Point.Position; "
            "  @{lat=$p.Latitude; lon=$p.Longitude} | ConvertTo-Json -Compress "
            "}"
        )
        try:
            creation_flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
            proc = subprocess.run(
                ["powershell", "-NoProfile", "-NonInteractive", "-Command", ps_script],
                capture_output=True,
                text=True,
                timeout=3.5,
                creationflags=creation_flags,
            )
            out = proc.stdout.strip()
            if not out:
                return None
            data = json.loads(out)
            lat = float(data["lat"])
            lon = float(data["lon"])
            if not is_in_ukraine_bbox(lat, lon):
                return GeoResult(lat=lat, lon=lon, source="windows", in_ukraine=False, error="Геолокація поза Україною")
            rid = resolve_region_by_coords(lat, lon)
            return GeoResult(
                region_id=rid,
                city=REGION_BY_ID[rid].short_name,
                lat=lat,
                lon=lon,
                source="windows",
                in_ukraine=True,
            )
        except Exception:
            return None

    def _build_from_ip(self, country_code: str, region_name: str, city: str, lat: Optional[float], lon: Optional[float], source: str) -> GeoResult:
        in_ua = (country_code or "").upper() == "UA"
        if not in_ua:
            return GeoResult(
                city=city or country_code,
                lat=lat,
                lon=lon,
                source=source,
                in_ukraine=False,
                error=f"IP поза Україною ({city or country_code})",
            )
        rid = None
        if lat is not None and lon is not None:
            rid = resolve_region_by_coords(lat, lon)
        if rid is None and region_name:
            rid = normalize_region_name(region_name)
        if rid is None and city:
            rid = normalize_region_name(city)
        return GeoResult(
            region_id=rid,
            city=city or (REGION_BY_ID[rid].short_name if rid else ""),
            lat=lat,
            lon=lon,
            source=source,
            in_ukraine=True,
        )

    def _via_ipwho(self) -> Optional[GeoResult]:
        r = self.session.get("https://ipwho.is/", timeout=self.timeout)
        if r.status_code != 200:
            return None
        d = r.json()
        if not d.get("success", False):
            return None
        return self._build_from_ip(
            d.get("country_code", ""),
            d.get("region", ""),
            d.get("city", ""),
            float(d["latitude"]) if "latitude" in d else None,
            float(d["longitude"]) if "longitude" in d else None,
            "ipwho.is",
        )

    def _via_ipapi_co(self) -> Optional[GeoResult]:
        r = self.session.get("https://ipapi.co/json/", timeout=self.timeout)
        if r.status_code != 200:
            return None
        d = r.json()
        if d.get("error"):
            return None
        return self._build_from_ip(
            d.get("country_code", ""),
            d.get("region", ""),
            d.get("city", ""),
            float(d["latitude"]) if d.get("latitude") is not None else None,
            float(d["longitude"]) if d.get("longitude") is not None else None,
            "ipapi.co",
        )

    def _via_ip_api(self) -> Optional[GeoResult]:
        r = self.session.get(
            "http://ip-api.com/json/?fields=status,countryCode,regionName,city,lat,lon",
            timeout=self.timeout,
        )
        if r.status_code != 200:
            return None
        d = r.json()
        if d.get("status") != "success":
            return None
        return self._build_from_ip(
            d.get("countryCode", ""),
            d.get("regionName", ""),
            d.get("city", ""),
            float(d["lat"]) if "lat" in d else None,
            float(d["lon"]) if "lon" in d else None,
            "ip-api.com",
        )
