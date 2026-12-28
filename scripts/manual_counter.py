"""Live AI-synced manual counter for ground-truth validation.

Manual keys stay the original ones (q/w/e/l, Shift to decrement, r reset, ESC
quit) and mouse +/- buttons work inside each card. On top of that the window
polls /api/v1/traffic-data once a second in a daemon thread, so the OpenCV
loop never blocks on network I/O, and shows the AI delta plus live accuracy
next to every manual count. SPACE starts/stops a timed benchmark session,
S (or closing the window) writes a JSON + Markdown report through
scripts/evaluate_accuracy.py.

Standalone fallback: when the API is unreachable the HUD reads
"API: OFFLINE (Standalone Mode)" and the counter keeps working.

Run:  python scripts/manual_counter.py [--api-url URL] [--node ID] [--zone NAME]
"""
from __future__ import annotations

import argparse
import json
import re
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

import cv2
import numpy as np

try:
    from scripts.evaluate_accuracy import (compute_accuracy_report,
                                           format_markdown, normalize_counts)
except ImportError:   # launched as `python scripts/manual_counter.py`
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
    from scripts.evaluate_accuracy import (compute_accuracy_report,
                                           format_markdown, normalize_counts)

# Manual-count key -> (BGR accent, canonical evaluate_accuracy key)
CLASSES = (
    ("motor", (64, 230, 0), "motor"),
    ("mobil", (0, 208, 255), "mobil"),
    ("bus", (235, 99, 37), "bus"),
    ("truk", (26, 26, 255), "truk"),
)
CLASS_NAMES = tuple(name for name, _, _ in CLASSES)
CANON = tuple(canon for _, _, canon in CLASSES)

KEYMAP_INC = {ord("q"): "motor", ord("w"): "mobil", ord("e"): "bus", ord("l"): "truk"}
KEYMAP_DEC = {ord("Q"): "motor", ord("W"): "mobil", ord("E"): "bus", ord("L"): "truk"}
CLASS_HOTKEYS = {"motor": "Q", "mobil": "W", "bus": "E", "truk": "L"}

W, H = 860, 468
FONT = cv2.FONT_HERSHEY_SIMPLEX
_NODE_TOTAL_KEY = "__node__"
_UNSET = object()
_SAFE_SLUG_RE = re.compile(r"[^A-Za-z0-9_-]+")

INK = (240, 244, 248)
MUTED = (150, 160, 175)
PANEL = (38, 45, 60)
PANEL_HI = (52, 62, 80)
BG = (24, 30, 42)
GREEN = (110, 220, 140)
AMBER = (60, 200, 250)
RED = (90, 90, 240)

POLL_SEC = 0.2
HTTP_TIMEOUT = 1.0
SYNC_TIMEOUT = 0.3

# Filled by render(); consumed by the mouse callback in main().
UI_REGIONS: list = []


def zeros() -> dict:
    return {key: 0 for key in CANON}


def _extract_node_counts(raw: dict) -> dict:
    """Normalize backend node counts into canonical {motor, mobil, bus, truk} ints."""
    if not isinstance(raw, dict):
        return zeros()
    norm = normalize_counts(raw)
    bus_raw = raw.get("bus")
    if bus_raw is not None:
        try:
            bus_val = max(0, int(bus_raw))
        except (TypeError, ValueError):
            bus_val = 0
    else:
        bus_val = max(0, int(norm.get("bus", 0) or 0))
    truk_val = None
    for alias in ("truk", "truk/bus", "bis/truk", "truk_bus"):
        if alias in raw and raw[alias] is not None:
            try:
                truk_val = max(0, int(raw[alias]))
            except (TypeError, ValueError):
                truk_val = 0
            break
    if truk_val is None:
        truk_val = max(0, int(norm.get("truk", 0) or 0))
    return {
        "motor": max(0, int(norm.get("motor", 0) or 0)),
        "mobil": max(0, int(norm.get("mobil", 0) or 0)),
        "bus": bus_val,
        "truk": truk_val,
    }


def _sanitize_slug(raw: str | None, fallback: str) -> str:
    cleaned = _SAFE_SLUG_RE.sub("_", str(raw or "").strip()).strip("_")
    return cleaned or fallback


def _hex_to_bgr(hex_color: str | None, default=AMBER) -> tuple[int, int, int]:
    if not isinstance(hex_color, str):
        return default
    h = hex_color.strip().lstrip("#")
    if len(h) == 3:
        h = "".join(ch * 2 for ch in h)
    if len(h) != 6:
        return default
    try:
        return (int(h[4:6], 16), int(h[2:4], 16), int(h[0:2], 16))
    except ValueError:
        return default


def _extract_node_zones(raw: dict) -> tuple[list[str], dict[str, dict], dict[str, dict]]:
    """Extract ordered zone names, metadata, and per-zone AI counts from a node payload."""
    zone_names: list[str] = []
    zone_meta: dict[str, dict] = {}
    ai_zones: dict[str, dict] = {_NODE_TOTAL_KEY: _extract_node_counts(raw)}
    if not isinstance(raw, dict):
        return zone_names, zone_meta, ai_zones

    raw_zones = raw.get("zones")
    if isinstance(raw_zones, list):
        total = len(raw_zones)
        for idx, z in enumerate(raw_zones):
            if not isinstance(z, dict):
                continue
            default_name = "Utama" if total == 1 else f"Zona {idx + 1}"
            zname = str(z.get("name") or default_name).strip() or default_name
            if zname not in zone_meta:
                zone_names.append(zname)
                zone_meta[zname] = {
                    "id": str(z.get("id") or "").strip(),
                    "name": zname,
                    "direction": str(z.get("direction") or "all").strip().lower() or "all",
                    "color": z.get("color"),
                }
            ai_zones.setdefault(zname, zeros())

    by_dir = raw.get("by_direction")
    if isinstance(by_dir, dict):
        for raw_name, bucket in by_dir.items():
            zname = str(raw_name).strip()
            if not zname:
                continue
            if zname not in zone_meta:
                zone_names.append(zname)
                zone_meta[zname] = {
                    "id": "",
                    "name": zname,
                    "direction": "all",
                    "color": None,
                }
            ai_zones[zname] = _extract_node_counts(bucket)

    return zone_names, zone_meta, ai_zones


def _resolve_requested_zone(
    requested: str | None,
    zone_names: list[str],
    zone_meta: dict[str, dict],
) -> str | None:
    if not requested:
        return None
    req = requested.strip()
    if not req:
        return None
    if req in zone_names:
        return req
    low = req.lower()
    for zname in zone_names:
        if zname.lower() == low:
            return zname
    for zname in zone_names:
        zid = str((zone_meta.get(zname) or {}).get("id") or "").strip()
        if zid and zid.lower() == low:
            return zname
    return req


def fmt_mmss(seconds: float) -> str:
    seconds = max(0, int(seconds))
    return f"{seconds // 60:02d}:{seconds % 60:02d}"


def fetch_traffic_data(api_url: str, timeout: float = HTTP_TIMEOUT) -> dict:
    """GET {api_url}/api/v1/traffic-data -> parsed JSON. Raises on any failure."""
    url = api_url.rstrip("/") + "/api/v1/traffic-data"
    with urllib.request.urlopen(url, timeout=timeout) as resp:
        return json.loads(resp.read().decode("utf-8"))


def fetch_nodes_registry(api_url: str, timeout: float = HTTP_TIMEOUT) -> dict:
    """GET {api_url}/api/v1/nodes -> normalized {"nodes": {id: {...}}} fallback."""
    url = api_url.rstrip("/") + "/api/v1/nodes"
    with urllib.request.urlopen(url, timeout=timeout) as resp:
        raw = json.loads(resp.read().decode("utf-8"))
    nodes_list = (raw or {}).get("nodes")
    if not isinstance(nodes_list, list):
        return {"nodes": {}}
    return {
        "nodes": {
            str(item["id"]): {
                "nama": item.get("nama") or item["id"],
                "motor": 0,
                "mobil": 0,
                "bus": 0,
                "truk": 0,
                "zones": item.get("zones") or [],
            }
            for item in nodes_list
            if isinstance(item, dict) and item.get("id")
        }
    }


class BenchmarkSession:
    """Manual counts + AI snapshots + timed session state, no OpenCV inside."""

    def __init__(self, api_url="http://127.0.0.1:8000", node_id=None,
                 zone_name=None, scenario="Live RTSP Validation",
                 clock=time.monotonic):
        self.api_url = api_url
        self.scenario = scenario
        self._clock = clock

        clean_zone = str(zone_name).strip() if zone_name else ""
        self._requested_zone: str | None = clean_zone or None
        self.active_zone: str | None = self._requested_zone
        self.zone_names: list[str] = [self.active_zone] if self.active_zone else []
        self.zone_meta: dict[str, dict] = {}
        self._zone_counts: dict[str | None, dict[str, int]] = {
            self.active_zone: {name: 0 for name in CLASS_NAMES}
        }
        self.counts = self._zone_counts[self.active_zone]
        self.state = "IDLE"

        self.node_ids: list = []
        self._nodes: dict = {}
        self._requested_node = node_id
        self.node_id = node_id
        self.node_name = node_id or "-"

        self.ai_latest = zeros()
        self.ai_baseline = None
        self.ai_stop_snapshot = None
        self.ai_zone_latest: dict[str, dict] = {_NODE_TOTAL_KEY: zeros()}
        self.ai_zone_baselines: dict[str, dict] = {}
        self.ai_zone_stop_snapshots: dict[str, dict] = {}

        self.api_connected = False
        self.api_error = ""

        self.started_at = None
        self.stopped_at = None

        self.toast = ""
        self.toast_until = 0.0
        self._saved_signature = None

        self._stop = threading.Event()
        self._poller = None
        self._lock = threading.Lock()
        self._http_enabled = False

    # ---- counts ---------------------------------------------------

    def _counts_for_zone_locked(self, zone_key: str | None) -> dict[str, int]:
        if zone_key is not None:
            return dict(self._zone_counts.get(zone_key) or {n: 0 for n in CLASS_NAMES})
        base = dict(self._zone_counts.get(None) or {n: 0 for n in CLASS_NAMES})
        for zk, bucket in self._zone_counts.items():
            if zk is not None:
                for n in CLASS_NAMES:
                    base[n] += int(bucket.get(n, 0))
        return base

    def view_counts(self, zone: str | None = _UNSET) -> dict[str, int]:
        """Return manual counts for the selected zone, or aggregated across zones for ALL."""
        with self._lock:
            target = self.active_zone if zone is _UNSET else zone
            return self._counts_for_zone_locked(target)

    def adjust(self, name: str, delta: int = 1) -> int:
        """Clamped at zero; returns the new count for the active zone."""
        with self._lock:
            bucket = self._zone_counts.setdefault(
                self.active_zone, {n: 0 for n in CLASS_NAMES}
            )
            self.counts = bucket
            bucket[name] = max(0, bucket.get(name, 0) + delta)
            return bucket[name]

    def increment(self, name: str) -> int:
        return self.adjust(name, 1)

    def decrement(self, name: str) -> int:
        return self.adjust(name, -1)

    @property
    def manual_total(self) -> int:
        return sum(self.view_counts().values())

    @property
    def all_zones_total(self) -> int:
        return sum(self.view_counts(None).values())

    def _sync_active_ai_views_locked(self) -> None:
        key = self.active_zone or _NODE_TOTAL_KEY
        if key in self.ai_zone_latest:
            self.ai_latest = dict(self.ai_zone_latest[key])
        elif self.active_zone is not None:
            self.ai_latest = zeros()
        if self.state != "IDLE" and self.ai_zone_baselines:
            self.ai_baseline = dict(self.ai_zone_baselines.get(key, zeros()))
        if self.state == "STOPPED" and self.ai_zone_stop_snapshots:
            self.ai_stop_snapshot = dict(self.ai_zone_stop_snapshots.get(key, zeros()))

    def select_zone(self, zone_name: str | None) -> str | None:
        """Switch the active manual-count tab while keeping per-zone counts and baselines."""
        target = str(zone_name).strip() if zone_name else None
        target = target or None
        with self._lock:
            if target is not None:
                resolved = _resolve_requested_zone(target, self.zone_names, self.zone_meta)
                target = resolved
                if target not in self.zone_names:
                    self.zone_names.append(target)
            self._requested_zone = None
            self.active_zone = target
            self.counts = self._zone_counts.setdefault(
                target, {name: 0 for name in CLASS_NAMES}
            )
            self._sync_active_ai_views_locked()
        self.set_toast(f"Zone -> {target or 'SEMUA ZONA'}")
        return target

    def cycle_zone(self) -> str | None:
        """Cycle between ALL and each discovered zone in the current node."""
        with self._lock:
            choices: list[str | None] = [None, *self.zone_names]
            if len(choices) <= 1:
                return self.active_zone
            idx = choices.index(self.active_zone) if self.active_zone in choices else 0
            nxt = choices[(idx + 1) % len(choices)]
        return self.select_zone(nxt)

    def reset(self, sync: bool | None = None):
        do_sync = self._http_enabled if sync is None else bool(sync)
        if do_sync:
            self.sync_snapshot(timeout=SYNC_TIMEOUT)
        with self._lock:
            self._zone_counts = {
                self.active_zone: {name: 0 for name in CLASS_NAMES}
            }
            for zn in self.zone_names:
                self._zone_counts.setdefault(zn, {name: 0 for name in CLASS_NAMES})
            self.counts = self._zone_counts[self.active_zone]
            self.state = "IDLE"
            self.started_at = self.stopped_at = None
            self.ai_baseline = None
            self.ai_stop_snapshot = None
            self.ai_zone_baselines = {}
            self.ai_zone_stop_snapshots = {}
            self._saved_signature = None
        self.set_toast("Session reset")

    # ---- session --------------------------------------------------

    def sync_snapshot(self, timeout: float = SYNC_TIMEOUT) -> bool:
        """Immediate synchronous backend fetch; falls back to cached ai_latest if offline."""
        try:
            payload = fetch_traffic_data(self.api_url, timeout=timeout)
        except urllib.error.HTTPError as e:
            if e.code == 404:
                try:
                    fallback = fetch_nodes_registry(self.api_url, timeout=timeout)
                    return self.apply_payload(fallback)
                except (urllib.error.URLError, OSError, ValueError, TimeoutError):
                    return False
            return False
        except (urllib.error.URLError, OSError, ValueError, TimeoutError):
            return False
        if isinstance(payload, dict) and "nodes" in payload:
            if self.apply_payload(payload):
                return True
            try:
                fallback = fetch_nodes_registry(self.api_url, timeout=timeout)
                return self.apply_payload(fallback)
            except (urllib.error.URLError, OSError, ValueError, TimeoutError):
                return False
        return False

    def start_session(self, sync: bool | None = None):
        do_sync = self._http_enabled if sync is None else bool(sync)
        if do_sync:
            self.sync_snapshot(timeout=SYNC_TIMEOUT)
        with self._lock:
            self.state = "RUNNING"
            self.started_at = self._clock()
            self.stopped_at = None
            self.ai_zone_baselines = {k: dict(v) for k, v in self.ai_zone_latest.items()}
            active_key = self.active_zone or _NODE_TOTAL_KEY
            self.ai_zone_baselines.setdefault(active_key, dict(self.ai_latest))
            self.ai_baseline = dict(self.ai_zone_baselines[active_key])
            self.ai_stop_snapshot = None
            self.ai_zone_stop_snapshots = {}
        self.set_toast("Benchmark started" if self.api_connected
                       else "Benchmark started (standalone)")

    def stop_session(self):
        with self._lock:
            if self.state != "RUNNING":
                return
            self.state = "STOPPED"
            self.stopped_at = self._clock()
            self.ai_zone_stop_snapshots = {k: dict(v) for k, v in self.ai_zone_latest.items()}
            active_key = self.active_zone or _NODE_TOTAL_KEY
            self.ai_zone_stop_snapshots.setdefault(active_key, dict(self.ai_latest))
            self.ai_stop_snapshot = dict(self.ai_zone_stop_snapshots[active_key])
        self.set_toast("Benchmark stopped - press S to save")

    def toggle_session(self, sync: bool | None = None):
        if self.state == "RUNNING":
            self.stop_session()
        else:
            self.start_session(sync=sync)

    def elapsed_seconds(self, now=None) -> float:
        if self.started_at is None:
            return 0.0
        end = self.stopped_at if self.stopped_at is not None \
            else (now if now is not None else self._clock())
        return max(0.0, end - self.started_at)

    # ---- nodes / API ----------------------------------------------

    def _apply_node_state_locked(self, raw: dict) -> None:
        self.node_name = raw.get("nama") or self.node_id
        znames, zmeta, ai_zones = _extract_node_zones(raw)
        self.zone_meta = zmeta
        self.ai_zone_latest = ai_zones
        if self._requested_zone:
            resolved = _resolve_requested_zone(self._requested_zone, znames, zmeta)
            if resolved and resolved != self.active_zone and self.active_zone == self._requested_zone:
                old_bucket = self._zone_counts.pop(self.active_zone, None)
                if old_bucket is not None:
                    self._zone_counts[resolved] = old_bucket
                self.active_zone = resolved
                self.counts = self._zone_counts.setdefault(
                    resolved, {n: 0 for n in CLASS_NAMES}
                )
            if resolved and resolved in znames:
                self._requested_zone = None
            else:
                self._requested_zone = resolved
                if resolved and resolved not in znames:
                    znames.append(resolved)
        self.zone_names = znames
        for zn in znames:
            self._zone_counts.setdefault(zn, {n: 0 for n in CLASS_NAMES})
        key = self.active_zone or _NODE_TOTAL_KEY
        self.ai_latest = dict(ai_zones.get(key, zeros()))

    def apply_payload(self, payload: dict) -> bool:
        """Consume one /traffic-data (or /nodes) response. Returns True on success."""
        raw_nodes = (payload or {}).get("nodes")
        if isinstance(raw_nodes, list):
            nodes = {
                str(item["id"]): item
                for item in raw_nodes
                if isinstance(item, dict) and item.get("id")
            }
        else:
            nodes = raw_nodes or {}
        if not isinstance(nodes, dict) or not nodes:
            return False          # nothing to sync against
        with self._lock:
            self._nodes = nodes
            ids = sorted(nodes)
            if ids != self.node_ids:
                self.node_ids = ids
            if self._requested_node and self._requested_node in nodes:
                self.node_id = self._requested_node
            elif self.node_id not in nodes:
                self.node_id = ids[0] if ids else None
            if self.node_id:
                self._apply_node_state_locked(nodes.get(self.node_id) or {})
            self.api_connected = True
            self.api_error = ""
        return True

    def poll_once(self, timeout: float = HTTP_TIMEOUT) -> bool:
        """One blocking fetch; never raises, so the poller thread cannot die."""
        self._http_enabled = True
        try:
            payload = fetch_traffic_data(self.api_url, timeout=timeout)
        except urllib.error.HTTPError as e:
            if e.code == 404:
                try:
                    fallback = fetch_nodes_registry(self.api_url, timeout=timeout)
                    if self.apply_payload(fallback):
                        return True
                except (urllib.error.URLError, OSError, ValueError, TimeoutError):
                    pass
            with self._lock:
                self.api_connected = False
                self.api_error = str(getattr(e, "reason", e))[:80]
            return False
        except (urllib.error.URLError, OSError, ValueError, TimeoutError) as e:
            with self._lock:
                self.api_connected = False
                self.api_error = str(getattr(e, "reason", e))[:80]
            return False
        if isinstance(payload, dict) and "nodes" in payload:
            if self.apply_payload(payload):
                return True
            try:
                fallback = fetch_nodes_registry(self.api_url, timeout=timeout)
                return self.apply_payload(fallback)
            except (urllib.error.URLError, OSError, ValueError, TimeoutError):
                return False
        return False

    def cycle_node(self) -> str:
        """Next discovered node; only meaningful while IDLE."""
        with self._lock:
            if len(self.node_ids) < 2 or self.state != "IDLE":
                return self.node_id
            i = self.node_ids.index(self.node_id) \
                if self.node_id in self.node_ids else -1
            self.node_id = self.node_ids[(i + 1) % len(self.node_ids)]
            self._requested_node = self.node_id
            self._requested_zone = None
            self.active_zone = None
            self._zone_counts = {None: {n: 0 for n in CLASS_NAMES}}
            self.counts = self._zone_counts[None]
            self.ai_baseline = None
            self.ai_stop_snapshot = None
            self.ai_zone_baselines = {}
            self.ai_zone_stop_snapshots = {}
            self._apply_node_state_locked(self._nodes.get(self.node_id) or {})
            node_id = self.node_id
        self.set_toast(f"Node -> {node_id}")
        return node_id

    def start_poller(self, interval: float = POLL_SEC):
        if self._poller is not None:
            return
        self._http_enabled = True
        self._stop.clear()

        def loop():
            while not self._stop.is_set():
                self.poll_once()
                self._stop.wait(interval)

        self._poller = threading.Thread(target=loop, daemon=True,
                                        name="atcs-bench-poll")
        self._poller.start()

    def stop_poller(self, join_timeout: float = 2.0):
        self._stop.set()
        if self._poller is not None:
            self._poller.join(join_timeout)
            self._poller = None

    # ---- accuracy ---------------------------------------------------

    def _ai_delta_locked(self, target_key: str) -> dict:
        if self.state == "IDLE" or self.ai_baseline is None:
            return zeros()
        active_key = self.active_zone or _NODE_TOTAL_KEY
        if self.ai_zone_baselines and target_key in self.ai_zone_baselines:
            base = self.ai_zone_baselines[target_key]
        elif self.ai_zone_baselines:
            base = zeros() if target_key != active_key else self.ai_baseline
        else:
            base = self.ai_baseline if target_key == active_key else zeros()

        if self.ai_zone_stop_snapshots and target_key in self.ai_zone_stop_snapshots:
            cur = self.ai_zone_stop_snapshots[target_key]
        elif self.ai_stop_snapshot is not None and target_key == active_key:
            cur = self.ai_stop_snapshot
        elif target_key in self.ai_zone_latest:
            cur = self.ai_zone_latest[target_key]
        else:
            cur = self.ai_latest if target_key == active_key else zeros()

        return {k: max(0, int(cur.get(k, 0)) - int(base.get(k, 0))) for k in CANON}

    def ai_delta(self, zone: str | None = _UNSET) -> dict:
        with self._lock:
            target = self.active_zone if zone is _UNSET else zone
            return self._ai_delta_locked(target or _NODE_TOTAL_KEY)

    def live_report(self, zone: str | None = _UNSET) -> dict:
        target = self.active_zone if zone is _UNSET else zone
        label = f"{self.scenario} [{target}]" if target else self.scenario
        return compute_accuracy_report(gt=self.view_counts(target),
                                       pred=self.ai_delta(target),
                                       scenario=label)

    def _zone_breakdown_keys_locked(self) -> list[str]:
        keys = list(self.zone_names)
        for zk, bucket in self._zone_counts.items():
            if zk is not None and zk not in keys and any(bucket.values()):
                keys.append(zk)
        return keys

    def _signature(self) -> tuple:
        with self._lock:
            zone_sig = tuple(
                (zk, tuple(self._zone_counts[zk].get(n, 0) for n in CLASS_NAMES))
                for zk in sorted(self._zone_counts, key=lambda x: (x is not None, x or ""))
            )
            delta = self._ai_delta_locked(self.active_zone or _NODE_TOTAL_KEY)
            return (self.active_zone, zone_sig, self.state,
                    tuple(delta[k] for k in CANON))

    # ---- persistence --------------------------------------------------

    def save_report(self, output_dir, stamp=None, quiet=False) -> Path:
        """Write benchmark_<node>[_<zone>]_<ts>.json + .md; returns the JSON path."""
        report = self.live_report()
        delta = self.ai_delta()
        stamp = stamp or time.strftime("%Y%m%d_%H%M%S")
        out = Path(output_dir)
        out.mkdir(parents=True, exist_ok=True)

        node_slug = _sanitize_slug(self.node_id, "manual")
        if self.active_zone:
            zone_slug = _sanitize_slug(self.active_zone, "zone")
            stem = f"benchmark_{node_slug}_{zone_slug}_{stamp}"
        else:
            stem = f"benchmark_{node_slug}_{stamp}"
        base = out / stem
        if base.resolve().parent != out.resolve():
            raise ValueError(f"Unsafe benchmark path: {base}")

        with self._lock:
            active_zone = self.active_zone
            manual_view = self._counts_for_zone_locked(active_zone)
            zone_keys = self._zone_breakdown_keys_locked()
            by_zone = {}
            for zn in zone_keys:
                z_manual = self._counts_for_zone_locked(zn)
                z_base = dict(self.ai_zone_baselines.get(zn, zeros()))
                z_final = dict(
                    self.ai_zone_stop_snapshots.get(zn)
                    or self.ai_zone_latest.get(zn)
                    or zeros()
                )
                z_delta = self._ai_delta_locked(zn)
                z_rep = compute_accuracy_report(
                    gt=z_manual, pred=z_delta, scenario=f"{self.scenario} [{zn}]"
                )
                by_zone[zn] = {
                    "manual_counts": z_manual,
                    "ai_baseline": z_base,
                    "ai_final": z_final,
                    "ai_delta": z_delta,
                    "report": z_rep,
                }

        payload = {
            "timestamp": time.strftime("%Y-%m-%dT%H:%M:%S"),
            "scenario": self.scenario,
            "node_id": self.node_id,
            "node_name": self.node_name,
            "zone": active_zone,
            "duration_sec": round(self.elapsed_seconds(), 1),
            "api_connected": self.api_connected,
            "manual_counts": manual_view,
            "ai_baseline": self.ai_baseline or zeros(),
            "ai_final": self.ai_stop_snapshot or dict(self.ai_latest),
            "ai_delta": delta,
            "report": report,
        }
        if by_zone:
            payload["by_zone"] = by_zone
        with open(base.with_suffix(".json"), "w", encoding="utf-8") as f:
            json.dump(payload, f, ensure_ascii=False, indent=2)

        md_lines = [
            f"# Benchmark - {self.node_name}",
            "",
            f"- Node: `{self.node_id}`",
        ]
        if active_zone:
            md_lines.append(f"- Zone: `{active_zone}`")
        md_lines.extend([
            f"- Duration: {fmt_mmss(self.elapsed_seconds())} "
            f"({payload['duration_sec']}s)",
            f"- Timestamp: {payload['timestamp']}",
            f"- API: {'ONLINE' if self.api_connected else 'OFFLINE (Standalone Mode)'}",
            "",
            format_markdown(report),
            "",
        ])
        if by_zone and (active_zone is None or len(by_zone) > 1):
            md_lines.extend(["## Rincian Per Zona", ""])
            for zn, zentry in by_zone.items():
                md_lines.extend([f"#### Zona: {zn}", "", format_markdown(zentry["report"]), ""])
        md = "\n".join(md_lines)
        with open(base.with_suffix(".md"), "w", encoding="utf-8") as f:
            f.write(md)

        self._saved_signature = self._signature()
        if not quiet:
            print(format_markdown(report))
            print(f"\nDisimpan ke: {base}.json / {base}.md")
        self.set_toast(f"Saved to {out}")
        return base.with_suffix(".json")

    def maybe_save_on_exit(self, output_dir) -> Path:
        """Auto-save on quit when something was counted and not yet saved."""
        if self.all_zones_total == 0 and sum(self.ai_delta(None).values()) == 0:
            return None
        if self._saved_signature == self._signature():
            return None
        return self.save_report(output_dir, quiet=True)

    # ---- HUD helpers ------------------------------------------------

    def set_toast(self, text: str, seconds: float = 3.0):
        self.toast = text
        self.toast_until = self._clock() + seconds

    def toast_text(self, now=None) -> str:
        now = now if now is not None else self._clock()
        return self.toast if now < self.toast_until else ""

    def status_label(self) -> str:
        if self.state == "RUNNING":
            return f"REC {fmt_mmss(self.elapsed_seconds())}"
        if self.state == "STOPPED":
            return f"STOPPED {fmt_mmss(self.elapsed_seconds())}"
        return "IDLE - Press SPACE"

    def api_badge_text(self) -> str:
        if not self.api_connected:
            return "API: OFFLINE (Standalone Mode)"
        with self._lock:
            node_total = sum(int(v) for v in self.ai_latest.values())
            scope = "ZONE" if self.active_zone else "NODE"
        return f"API: ONLINE | {scope}: {node_total}"


# ---- Rendering (pure: returns the frame, opens no window) -------------

def _text(img, s, x, y, scale=0.5, color=INK, thick=1):
    cv2.putText(img, s, (int(x), int(y)), FONT, scale, color, thick,
                cv2.LINE_AA)


def _text_size(s, scale=0.5, thick=1):
    return cv2.getTextSize(s, FONT, scale, thick)[0]


def _pill(img, s, x, y, h=22, fg=GREEN, bg=PANEL, scale=0.45, pad=10):
    w = _text_size(s, scale, 1)[0] + pad * 2
    cv2.rectangle(img, (x, y), (x + w, y + h), bg, -1)
    cv2.rectangle(img, (x, y), (x + w, y + h), fg, 1)
    _text(img, s, x + pad, y + h - 7, scale, fg, 1)
    return x + w


def _button(img, s, x, y, w, h, action, payload=None, fg=INK, active=False):
    bg = PANEL_HI if active else PANEL
    cv2.rectangle(img, (x, y), (x + w, y + h), bg, -1)
    cv2.rectangle(img, (x, y), (x + w, y + h), fg, 1)
    tw = _text_size(s, 0.45, 1)[0]
    _text(img, s, x + (w - tw) // 2, y + h - (h - 12) // 2 - 1, 0.45, fg, 1)
    UI_REGIONS.append(((x, y, x + w, y + h), action, payload))


def _fit_tab_label(text: str, max_w: int, scale: float = 0.40) -> str:
    if _text_size(text, scale, 1)[0] <= max_w:
        return text
    trimmed = text
    while len(trimmed) > 3 and _text_size(trimmed + "..", scale, 1)[0] > max_w:
        trimmed = trimmed[:-1]
    return trimmed + ".."


def render(session: BenchmarkSession, now=None) -> np.ndarray:
    """Draw the whole HUD and return it as a (H, W, 3) uint8 BGR array."""
    UI_REGIONS.clear()
    img = np.full((H, W, 3), BG, np.uint8)
    report = session.live_report()
    delta = session.ai_delta()
    rows = {r["key"]: r for r in report["rows"]}
    display_counts = session.view_counts()
    margin = 18

    # ---- header -------------------------------------------------
    cv2.rectangle(img, (0, 0), (W, 62), PANEL, -1)
    cv2.line(img, (0, 62), (W, 62), (70, 82, 100), 1)
    _text(img, "TRAFFIC MANUAL COUNTER & LIVE BENCHMARK", 16, 26, 0.55, INK, 1)

    node_label = f"Node: {session.node_id or '-'} [N]"
    _text(img, node_label, 16, 50, 0.44, MUTED, 1)
    node_w = _text_size(node_label, 0.44, 1)[0]
    UI_REGIONS.append(((16, 36, 16 + node_w + 8, 56), "cycle", None))

    zone_x = 16 + node_w + 18
    zone_title = session.active_zone or "ALL"
    if len(zone_title) > 16:
        zone_title = zone_title[:14] + ".."
    zone_label = f"Zone: {zone_title} [Z]"
    _text(img, zone_label, zone_x, 50, 0.44, AMBER if session.active_zone else MUTED, 1)
    zone_w = _text_size(zone_label, 0.44, 1)[0]
    UI_REGIONS.append(((zone_x, 36, zone_x + zone_w + 8, 56), "cycle_zone", None))

    api_text = session.api_badge_text()
    api_fg = GREEN if session.api_connected else AMBER
    status = session.status_label()
    status_fg = RED if session.state == "RUNNING" else \
        (AMBER if session.state == "STOPPED" else MUTED)
    right_w = _text_size(status, 0.44, 1)[0] + 18
    api_w = _text_size(api_text, 0.44, 1)[0] + 18
    _pill(img, status, W - 14 - right_w, 6, 22, status_fg, scale=0.44, pad=9)
    _pill(img, api_text, W - 14 - api_w, 34, 22, api_fg, scale=0.44, pad=9)

    # ---- zone tabs ----------------------------------------------
    tab_y, tab_h, tab_gap = 70, 28, 8
    zone_tabs: list[tuple[str, str | None, tuple[int, int, int]]] = [("ALL", None, GREEN)]
    for idx, zn in enumerate(session.zone_names):
        zmeta = session.zone_meta.get(zn) or {}
        zdir = zmeta.get("direction", "all")
        zcolor = _hex_to_bgr(zmeta.get("color"), AMBER)
        ztot = sum(session.view_counts(zn).values())
        lbl = f"{idx + 1}:{zn}"
        if zdir and zdir != "all":
            lbl += f" ({zdir})"
        if ztot:
            lbl += f" [{ztot}]"
        zone_tabs.append((lbl, zn, zcolor))

    n_tabs = len(zone_tabs)
    avail_w = W - 2 * margin - tab_gap * max(0, n_tabs - 1)
    tab_w = min(210, max(54, avail_w // max(1, n_tabs)))
    tx = margin
    for raw_lbl, zkey, zcolor in zone_tabs:
        is_active = session.active_zone == zkey
        bg_c = PANEL_HI if is_active else PANEL
        bd_c = zcolor if is_active else (70, 82, 100)
        fg_c = INK if is_active else MUTED
        cv2.rectangle(img, (tx, tab_y), (tx + tab_w, tab_y + tab_h), bg_c, -1)
        cv2.rectangle(img, (tx, tab_y), (tx + tab_w, tab_y + tab_h), bd_c, 1)
        if is_active:
            cv2.rectangle(img, (tx, tab_y + tab_h - 3), (tx + tab_w, tab_y + tab_h), zcolor, -1)
        lbl = _fit_tab_label(raw_lbl, tab_w - 12, 0.40)
        lw = _text_size(lbl, 0.40, 1)[0]
        _text(img, lbl, tx + (tab_w - lw) // 2, tab_y + 18, 0.40, fg_c, 1)
        UI_REGIONS.append(((tx, tab_y, tx + tab_w, tab_y + tab_h), "select_zone", zkey))
        tx += tab_w + tab_gap

    # ---- class cards --------------------------------------------
    gap, top = 14, 110
    card_w = (W - 2 * margin - (len(CLASSES) - 1) * gap) // len(CLASSES)
    card_h = 196
    peak = max([display_counts[n] for n in CLASS_NAMES] + [1])

    for i, (name, color, canon) in enumerate(CLASSES):
        x = margin + i * (card_w + gap)
        y = top
        cv2.rectangle(img, (x, y), (x + card_w, y + card_h), PANEL, -1)
        cv2.rectangle(img, (x, y), (x + card_w, y + card_h), (70, 82, 100), 1)
        cv2.rectangle(img, (x, y), (x + 6, y + card_h), color, -1)

        _text(img, name.upper(), x + 16, y + 28, 0.55, color, 1)
        hk = CLASS_HOTKEYS.get(name)
        if hk:
            hk_lbl = f"[{hk}]"
            hk_w = _text_size(hk_lbl, 0.42, 1)[0]
            _text(img, hk_lbl, x + card_w - 14 - hk_w, y + 27, 0.42, MUTED, 1)
        count = display_counts[name]
        _text(img, str(count), x + 16, y + 82, 1.5, INK, 2)

        bar_x, bar_y, bar_w = x + 16, y + 98, card_w - 32
        cv2.rectangle(img, (bar_x, bar_y), (bar_x + bar_w, bar_y + 7),
                      (28, 34, 46), -1)
        fill = int(bar_w * count / peak)
        if fill:
            cv2.rectangle(img, (bar_x, bar_y), (bar_x + fill, bar_y + 7),
                          color, -1)

        acc = rows.get(canon, {}).get("accuracy", 0.0)
        _text(img, f"AI: {delta.get(canon, 0)}  |  Acc: {acc:.1f}%",
              x + 16, y + 130, 0.41, MUTED, 1)

        btn_y, btn_h, btn_w = y + card_h - 44, 28, (card_w - 32 - 10) // 2
        _button(img, "-", x + 16, btn_y, btn_w, btn_h, "dec", name, fg=color)
        _button(img, "+", x + 16 + btn_w + 10, btn_y, btn_w, btn_h, "inc",
                name, fg=color)

    # ---- summary --------------------------------------------------
    sum_y = top + card_h + 14
    cv2.rectangle(img, (margin, sum_y), (W - margin, sum_y + 44), PANEL, -1)
    acc_total = report["weighted_accuracy"]
    acc_color = GREEN if report["passed"] else AMBER
    if session.active_zone:
        sum_text = (
            f"ZONE: {session.manual_total}  |  ALL: {session.all_zones_total}  |  "
            f"AI DELTA: {sum(delta.values())}  |  ACC: {acc_total:.1f}%"
        )
    else:
        sum_text = (
            f"MANUAL TOTAL: {session.manual_total}   |   "
            f"AI DELTA: {sum(delta.values())}   |   ACCURACY: {acc_total:.1f}%"
        )
    _text(img, sum_text, margin + 16, sum_y + 28, 0.48, acc_color, 1)

    # ---- action bar -------------------------------------------------
    btn_y = sum_y + 56
    _button(img, "[SPACE] START/STOP", margin, btn_y, 214, 38, "toggle",
            fg=RED if session.state == "RUNNING" else GREEN,
            active=session.state == "RUNNING")
    _button(img, "[S] SAVE REPORT", margin + 224, btn_y, 178, 38, "save",
            fg=INK)
    _button(img, "[R] RESET", margin + 412, btn_y, 122, 38, "reset", fg=MUTED)
    _button(img, "[Z] ZONE", margin + 544, btn_y, 140, 38, "cycle_zone", fg=AMBER)

    toast = session.toast_text(now)
    hint = toast or "[Q] motor  [W] mobil  [E] bus  [L] truk  (SHIFT -1)  Z/0-9 zone  SPACE rec  N node  S save  ESC quit"
    _text(img, hint, margin, H - 14, 0.39, AMBER if toast else MUTED, 1)
    return img


# ---- Interactive app -------------------------------------------------

def parse_args(argv=None) -> argparse.Namespace:
    p = argparse.ArgumentParser(
        description="Manual ground-truth counter with live AI accuracy sync")
    p.add_argument("--api-url", default="http://127.0.0.1:8000",
                   help="FastAPI base URL (default: %(default)s)")
    p.add_argument("--node", default=None,
                   help="node_id to sync against (default: first from API)")
    p.add_argument("--zone", default=None,
                   help="Initial zone name or id to focus (default: all zones)")
    p.add_argument("--scenario", default="Live RTSP Validation",
                   help="Scenario label in the report (default: %(default)s)")
    p.add_argument("--output-dir", default="logs/benchmarks",
                   help="Where benchmark reports are written (default: %(default)s)")
    return p.parse_args(argv)


def handle_key(session: BenchmarkSession, key: int, output_dir) -> bool:
    """Apply one waitKey code. Returns False when the app should exit."""
    if key == 27:
        return False
    if key in KEYMAP_INC:
        session.increment(KEYMAP_INC[key])
    elif key in KEYMAP_DEC:
        session.decrement(KEYMAP_DEC[key])
    elif key in (ord("r"), ord("R")):
        session.reset(sync=True)
    elif key == 32:
        session.toggle_session(sync=True)
    elif key in (ord("n"), ord("N"), 9):
        session.cycle_node()
    elif key in (ord("z"), ord("Z")):
        session.cycle_zone()
    elif key == ord("0"):
        session.select_zone(None)
    elif ord("1") <= key <= ord("9"):
        idx = key - ord("1")
        if idx < len(session.zone_names):
            session.select_zone(session.zone_names[idx])
    elif key in (ord("s"), ord("S")):
        session.save_report(output_dir)
    return True


def handle_click(session: BenchmarkSession, x: int, y: int, output_dir):
    for (x0, y0, x1, y1), action, payload in UI_REGIONS:
        if x0 <= x <= x1 and y0 <= y <= y1:
            if action == "inc":
                session.increment(payload)
            elif action == "dec":
                session.decrement(payload)
            elif action == "toggle":
                session.toggle_session(sync=True)
            elif action == "save":
                session.save_report(output_dir)
            elif action == "reset":
                session.reset(sync=True)
            elif action == "cycle":
                session.cycle_node()
            elif action == "cycle_zone":
                session.cycle_zone()
            elif action == "select_zone":
                session.select_zone(payload)
            return action
    return None


def run(session: BenchmarkSession, output_dir, fps: int = 50) -> int:
    """Blocking OpenCV loop. Kept out of import scope so tests stay headless."""
    session.poll_once()
    session.start_poller()
    win = "Manual Counter - Live Benchmark"
    cv2.namedWindow(win, cv2.WINDOW_NORMAL)
    cv2.resizeWindow(win, W, H)
    cv2.setMouseCallback(
        win, lambda e, x, y, f, s: (
            e == cv2.EVENT_LBUTTONDOWN and handle_click(s, x, y, output_dir)),
        session)

    delay = min(100, max(1, int(1000 / max(1, fps))))
    try:
        while True:
            cv2.imshow(win, render(session))
            key = cv2.waitKey(delay)
            if key == -1:
                # Window closed by the user: getWindowProperty raises.
                try:
                    if cv2.getWindowProperty(win, cv2.WND_PROP_VISIBLE) < 1:
                        break
                except cv2.error:
                    break
                continue
            if not handle_key(session, key & 0xFF, output_dir):
                break
    finally:
        session.stop_poller()
        saved = session.maybe_save_on_exit(output_dir)
        if saved:
            print(f"Auto-saved benchmark: {saved}")
        cv2.destroyAllWindows()
    return 0


def main(argv=None) -> int:
    args = parse_args(argv)
    session = BenchmarkSession(api_url=args.api_url, node_id=args.node,
                               zone_name=args.zone, scenario=args.scenario)
    return run(session, args.output_dir)


if __name__ == "__main__":
    raise SystemExit(main())
