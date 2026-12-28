"""C-BIoU tracking + polygon-zone crossing counting.

A track counts in a zone when its centroid is inside the polygon, or when the
segment prev_centroid -> centroid crosses a zone edge: HLS bursts let fast
motorcycles jump over a thin polygon between frames. The permanent per-zone
id latch stops recounts; spatial-temporal dedup (dedup_radius_px +
dedup_cooldown_sec) only catches one-frame re-ID ghosts — an id seen
STABLE_FRAMES+ times with conf >= STABLE_CONF is trusted over the spatial
check, so swarm riders passing the same spot count individually.
Class uses mode of the last CLASS_WINDOW frames, conf breaks ties.

Three class-accuracy filters run before a count is accepted:
  1. Displacement gate: a track must move >= min_displacement_px from its first
     seen centroid, else it is a static false positive (bush in the wind).
  2. Majority vote: the counted class is the mode of the track's class history,
     not the instantaneous frame prediction (fixes car/truck flicker).
  3. Cabin suppression: a car voted inside a truck/bus box is the truck cabin,
     not a vehicle, and is discarded.

Post-count class drift is handled by atomic re-attribution: a counted id that
stays inside the zone gets its class re-voted every frame, and a stabilized
flip (truck -> car mid-zone on a pickup) shifts total_by_class without ever
touching the total. Motorcycle inertia: once a track has >= motor_lock_frames
motorcycle observations, a car run shorter than motor_flip_frames is treated
as a turning bike's RT-DETR flicker and cannot flip the resolved class.
Car inertia mirrors it against truck/bus inflation: a track seen as car
car_lock_frames times (and not opening as truck/bus in its first 2 frames)
holds car through a truck/bus run of <= car_flip_frames — approaching
perspective growth and diagonal turns inflate the box, not the vehicle — and
an already-counted car id is never re-attributed to truck/bus.

Two RTSP-specific guards sit around those filters:
  * Pre-zone anchor — the displacement gate's origin (_start) is recorded on
    the first frame a tracker_id appears ANYWHERE in the view, not on zone
    entry, so a fast vehicle tracked for a frame or two outside the polygon
    still clears min_displacement_px on the single frame it lands inside,
    while a jittering roadside object never drifts from its birth centroid.
  * Ghost handover — an id counted inside a zone leaves a ghost (its last
    in-zone centroid plus the frame it was last seen). A new id born strictly
    after that frame (so the two never shared a frame), within
    ghost_ttl_frames of it and born within ghost_radius_px of it, inherits the
    counted latch and the class history instead of counting the same vehicle
    twice when ByteTrack drops the id under occlusion or stream stutter.
"""
from __future__ import annotations

import math
import threading
import time
from collections import defaultdict, deque
from typing import Dict, List, Optional, Tuple, Union

import cv2
import numpy as np
import supervision as sv

from .detector import (
    BUS_CLS,
    DEFAULT_BUS_MIN_AREA_RATIO,
    DEFAULT_BUS_MIN_HEIGHT_RATIO_MULT,
    DEFAULT_SCALE_FAR,
    DEFAULT_SCALE_NEAR,
    DEFAULT_TRUCK_MIN_HEIGHT_RATIO,
    HEAVY_CLS,
    TRUCK_ONLY_CLS,
    _extract_polygon_y_bounds,
    centroids,
    is_heavy_cls,
    perspective_linear_scale_for_y,
    perspective_scale_for_y,
)


ZONE_COLOR_PALETTE: Tuple[str, ...] = ("#22c55e", "#38bdf8", "#eab308", "#f97316")
LEGACY_DEFAULT_COLOR: str = "#eab308"
HEAVY_LABELS = frozenset({"bus", "truk", "truk/bus"})


def is_heavy_label(label: str) -> bool:
    return label in HEAVY_LABELS


def _hex_to_bgr(color: Optional[str], default: Tuple[int, int, int] = (250, 206, 135)) -> Tuple[int, int, int]:
    if not color or not isinstance(color, str):
        return default
    h = color.strip().lstrip("#")
    if len(h) == 3:
        h = "".join(ch * 2 for ch in h)
    if len(h) != 6:
        return default
    try:
        r = int(h[0:2], 16)
        g = int(h[2:4], 16)
        b = int(h[4:6], 16)
        return (b, g, r)
    except ValueError:
        return default


def _dir_bucket_key(label: str) -> str:
    if label == "bus":
        return "bus"
    if label == "truk" or label == "truk/bus" or label.startswith("truk"):
        return "truk"
    return label


def _parse_zone_entry(
    z, idx: int, total_len: int
) -> Tuple[sv.PolygonZone, dict, Optional[list], Optional[float]]:
    """Parse sv.PolygonZone, labeled/legacy dict, or raw polygon into (PolygonZone, meta, ad, ang)."""
    default_id = f"zone_{idx + 1}"
    default_name = "Utama" if total_len == 1 else f"Zona {idx + 1}"
    default_color = LEGACY_DEFAULT_COLOR if total_len == 1 else ZONE_COLOR_PALETTE[idx % len(ZONE_COLOR_PALETTE)]

    if isinstance(z, dict):
        raw_pts = z.get("points") if z.get("points") is not None else z.get("polygon")
        pts = np.asarray(raw_pts, dtype=np.float32).reshape(-1, 2)
        if pts.shape[0] < 3:
            raise ValueError("polygon needs >= 3 points")
        pz = sv.PolygonZone(polygon=pts)
        ad = z.get("allowed_directions")
        ang = z.get("flow_max_angle_deg")
        if ad is not None:
            _normalize_directions(ad)
            pz.allowed_directions = ad
        if ang is not None:
            pz.flow_max_angle_deg = ang
        zid = str(z.get("id") or default_id).strip() or default_id
        zname = str(z.get("name") or default_name).strip() or default_name
        zdir = str(z.get("direction") or "all").strip().lower() or "all"
        if zdir not in ("all", "up", "down", "left", "right", "up-left", "up-right", "down-left", "down-right"):
            raise ValueError(f"unknown zone direction: {zdir!r}")
        zcolor = str(z.get("color") or default_color).strip() or default_color
    elif isinstance(z, sv.PolygonZone):
        pts = np.asarray(z.polygon, dtype=np.float32).reshape(-1, 2)
        if pts.shape[0] < 3:
            raise ValueError("polygon needs >= 3 points")
        pz = z
        ad = getattr(z, "allowed_directions", None)
        ang = getattr(z, "flow_max_angle_deg", None)
        if ad is not None:
            _normalize_directions(ad)
        zid = str(getattr(z, "zone_id", None) or default_id).strip() or default_id
        zname = str(getattr(z, "zone_name", None) or getattr(z, "name", None) or default_name).strip() or default_name
        zdir = str(getattr(z, "direction", None) or "all").strip().lower() or "all"
        if zdir not in ("all", "up", "down", "left", "right", "up-left", "up-right", "down-left", "down-right"):
            raise ValueError(f"unknown zone direction: {zdir!r}")
        zcolor = str(getattr(z, "color", None) or default_color).strip() or default_color
    else:
        pts = np.asarray(z, dtype=np.float32).reshape(-1, 2)
        if pts.shape[0] < 3:
            raise ValueError("polygon needs >= 3 points")
        pz = sv.PolygonZone(polygon=pts)
        ad = None
        ang = None
        zid = default_id
        zname = default_name
        zdir = "all"
        zcolor = default_color

    pz.zone_id = zid
    pz.zone_name = zname
    pz.direction = zdir
    pz.color = zcolor
    meta = {"id": zid, "name": zname, "direction": zdir, "color": zcolor}
    return pz, meta, ad, ang


_DIRECTION_VECTORS: Dict[str, Tuple[float, float]] = {
    "down": (0.0, 1.0),
    "up": (0.0, -1.0),
    "left": (-1.0, 0.0),
    "right": (1.0, 0.0),
    "down-left": (-1.0, 1.0),
    "down-right": (1.0, 1.0),
    "up-left": (-1.0, -1.0),
    "up-right": (1.0, -1.0),
}


def _normalize_directions(specs) -> List[Tuple[float, float]]:
    """Convert direction tokens or 2-element [dx, dy] vectors into unit tuples."""
    if not specs:
        return []
    out: List[Tuple[float, float]] = []
    for spec in specs:
        if isinstance(spec, str):
            key = spec.strip().lower().replace("_", "-")
            vec = _DIRECTION_VECTORS.get(key)
            if vec is None:
                raise ValueError(f"unknown direction spec: {spec!r}")
            dx, dy = vec
        else:
            dx, dy = float(spec[0]), float(spec[1])
        norm = math.hypot(dx, dy)
        if norm <= 1e-9:
            continue
        out.append((dx / norm, dy / norm))
    return out


def _orient(a, b, c) -> int:
    v = (float(b[0]) - float(a[0])) * (float(c[1]) - float(a[1])) \
        - (float(b[1]) - float(a[1])) * (float(c[0]) - float(a[0]))
    return (v > 0) - (v < 0)


def segments_cross(a, b, c, d) -> bool:
    """True if segment a-b crosses segment c-d (proper crossing only)."""
    if max(a[0], b[0]) < min(c[0], d[0]) or max(c[0], d[0]) < min(a[0], b[0]) \
            or max(a[1], b[1]) < min(c[1], d[1]) or max(c[1], d[1]) < min(a[1], b[1]):
        return False
    return (_orient(a, b, c) != _orient(a, b, d)
            and _orient(c, d, a) != _orient(c, d, b))


def _crosses_polygon(poly: np.ndarray, a, b) -> bool:
    """True if segment a-b crosses any edge of the polygon."""
    n = len(poly)
    for k in range(n):
        if segments_cross(a, b, poly[k], poly[(k + 1) % n]):
            return True
    return False


def _validate_motion_mode(val) -> str:
    if not isinstance(val, str) or val not in ("legacy", "stop_and_go"):
        raise ValueError(f"invalid motion_mode: {val!r}")
    return val


def _validate_finite_float(
    name: str,
    val,
    min_val: Optional[float] = 0.0,
    max_val: Optional[float] = None,
    min_inclusive: bool = True,
) -> float:
    if isinstance(val, (bool, np.bool_)):
        raise ValueError(f"{name} must be float, got bool")
    try:
        f = float(val)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"{name} must be finite float: {val!r}") from exc
    if not math.isfinite(f):
        raise ValueError(f"{name} must be finite: {val!r}")
    if min_val is not None and ((f < min_val) if min_inclusive else (f <= min_val)):
        op = ">=" if min_inclusive else ">"
        raise ValueError(f"{name} must be {op} {min_val}: {f}")
    if max_val is not None and f > max_val:
        raise ValueError(f"{name} must be <= {max_val}: {f}")
    return f


def _validate_int_range(name: str, val, min_val: int, max_val: int) -> int:
    if isinstance(val, (bool, np.bool_)) or not isinstance(val, (int, np.integer)):
        raise ValueError(f"{name} must be int, got {type(val).__name__}")
    iv = int(val)
    if not min_val <= iv <= max_val:
        raise ValueError(f"{name} must be in [{min_val}, {max_val}]: {iv}")
    return iv


def _bbox_iou(
    a: Tuple[float, float, float, float],
    b: Tuple[float, float, float, float],
) -> float:
    ix1, iy1 = max(a[0], b[0]), max(a[1], b[1])
    ix2, iy2 = min(a[2], b[2]), min(a[3], b[3])
    inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
    if inter <= 0.0:
        return 0.0
    area_a = max(0.0, a[2] - a[0]) * max(0.0, a[3] - a[1])
    area_b = max(0.0, b[2] - b[0]) * max(0.0, b[3] - b[1])
    return inter / max(area_a + area_b - inter, 1e-6)


def _box_ioa(
    inner: Tuple[float, float, float, float],
    outer: Tuple[float, float, float, float],
) -> float:
    ix1, iy1 = max(inner[0], outer[0]), max(inner[1], outer[1])
    ix2, iy2 = min(inner[2], outer[2]), min(inner[3], outer[3])
    inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
    if inter <= 0.0:
        return 0.0
    area_inner = max(0.0, inner[2] - inner[0]) * max(0.0, inner[3] - inner[1])
    return inter / max(area_inner, 1e-6)


class ZoneCounter:
    CLASS_WINDOW = 15    # frames of class history for the crossing vote
    TRAIL_LEN = 30       # debug trajectory tail length
    STABLE_FRAMES = 5    # frames in view before a track id beats spatial dedup
    STABLE_CONF = 0.35   # current-frame conf floor for that trust
    CAR_CLS = 2          # COCO id for car
    MOTOR_CLS = 3        # COCO id for motorcycle
    BUS_CLS = BUS_CLS    # COCO id for bus
    TRUCK_ONLY_CLS = TRUCK_ONLY_CLS  # COCO id for truck
    TRUCK_CLS = HEAVY_CLS  # COCO bus + truck (heavy classes)
    MOTOR_LOCK_FRAMES = 3   # motor sightings that lock a track's class
    MOTOR_FLIP_FRAMES = 4   # car run <= this stays a flicker under the lock
    CAR_LOCK_FRAMES = 3     # car sightings that lock a track's class
    CAR_FLIP_FRAMES = 6     # truck run <= this stays a flicker under the lock
    GHOST_TTL_FRAMES = 12   # frames a counted id stays claimable after vanishing
    GHOST_RADIUS_PX = 35.0  # base/motor birth-centroid distance for ghost handover
    MAX_STALE_FRAMES = 300  # frames before inactive tracker state is pruned
    FLOW_MAX_ANGLE_DEG = 75.0  # max angular deviation from allowed flow direction
    MIN_DISPLACEMENT_PX = 12.0
    MIN_TRACK_FRAMES = 2
    ZONE_DWELL_FRAMES = 1
    RECENT_TRACK_TTL_SEC = 2.5
    RECENT_TRACK_IOU = 0.35
    TRUCK_MIN_AREA = 12000.0
    TRUCK_PROMOTE_MAX_ASPECT = 2.0
    BUS_PROMOTE_MAX_ASPECT = 3.0
    BUS_TRUCK_FLIP_FRAMES = 4
    TRUCK_CONFIRM_FRAMES = 5
    TRUCK_FAST_TRACK_FRAMES = 2
    MAX_STATIONARY_LOCKS_PER_ZONE = 256

    def __init__(self, zones: List[Union[sv.PolygonZone, dict]],
                 class_labels: Optional[Dict[int, str]] = None,
                 tracker_config: Optional[dict] = None,
                 dedup_cooldown_sec: float = 4.0, dedup_radius_px: float = 10.0,
                 min_displacement_px: float = MIN_DISPLACEMENT_PX,
                 class_window: int = CLASS_WINDOW,
                 motor_lock_frames: int = MOTOR_LOCK_FRAMES,
                 motor_flip_frames: int = MOTOR_FLIP_FRAMES,
                 car_lock_frames: int = CAR_LOCK_FRAMES,
                 car_flip_frames: int = CAR_FLIP_FRAMES,
                 cabin_iou: float = 0.6, cabin_area_ratio: float = 0.55,
                 still_count_frames: int = 30, still_min_conf: float = 0.35,
                 ghost_ttl_frames: int = GHOST_TTL_FRAMES,
                 ghost_radius_px: float = GHOST_RADIUS_PX,
                 max_stale_frames: int = MAX_STALE_FRAMES,
                 allowed_directions: Optional[List[Union[str, List[float], Tuple[float, float]]]] = None,
                 flow_max_angle_deg: float = FLOW_MAX_ANGLE_DEG,
                 min_track_frames: int = MIN_TRACK_FRAMES,
                 zone_dwell_frames: int = ZONE_DWELL_FRAMES,
                 truck_min_area: float = TRUCK_MIN_AREA,
                 truck_promote_area: Optional[float] = None,
                 truck_promote_max_aspect: float = TRUCK_PROMOTE_MAX_ASPECT,
                 truck_confirm_frames: int = TRUCK_CONFIRM_FRAMES,
                 truck_min_height_ratio: float = DEFAULT_TRUCK_MIN_HEIGHT_RATIO,
                 bus_min_area: Optional[float] = None,
                 bus_promote_area: Optional[float] = None,
                 bus_promote_max_aspect: float = BUS_PROMOTE_MAX_ASPECT,
                 bus_min_height_ratio: Optional[float] = None,
                 bus_truck_flip_frames: int = BUS_TRUCK_FLIP_FRAMES,
                 scale_far: float = DEFAULT_SCALE_FAR,
                 scale_near: float = DEFAULT_SCALE_NEAR,
                 y_ref_far: Optional[float] = None,
                 y_ref_mid: Optional[float] = None,
                 y_ref_near: Optional[float] = None,
                 debug: bool = False,
                 motion_mode: str = "legacy",
                 motion_window_frames: int = 5,
                 stop_speed_px: float = 1.5,
                 stop_frames: int = 10,
                 resume_displacement_px: float = 22.0,
                 creep_displacement_px: float = 45.0,
                 resume_frames: int = 3,
                 move_step_px: float = 2.0,
                 stationary_lock_iou: float = 0.5,
                 stationary_lock_clear_frames: int = 15,
                 allow_overtake_cross_zone: bool = True,
                 overtake_max_dist_px: Optional[float] = None,
                 overtake_min_frames: int = 2,
                 overtake_max_angle_deg: float = 45.0,
                 overtake_min_disp_mult: float = 2.0,
                 occlusion_ghost_ttl_mult: float = 2.5,
                 cabin_rel_speed_px: float = 3.0):
        from trackers import CBIoUTracker

        self.zones: List[sv.PolygonZone] = []
        self.zone_meta: List[dict] = []
        self._zone_lock = threading.RLock()
        self._zone_allowed_directions = []
        self._zone_flow_max_angle_deg = []
        zone_list = list(zones or [])
        for idx, z in enumerate(zone_list):
            pz, meta, ad, ang = _parse_zone_entry(z, idx, len(zone_list))
            self.zones.append(pz)
            self.zone_meta.append(meta)
            self._zone_allowed_directions.append(ad)
            self._zone_flow_max_angle_deg.append(ang)
        self.class_labels = class_labels or {2: "mobil", 3: "motor", 5: "bus", 7: "truk"}
        self.dedup_cooldown = float(dedup_cooldown_sec)
        self.dedup_r2 = float(dedup_radius_px) ** 2
        self._min_disp_px = float(min_displacement_px)
        self.min_disp2 = self._min_disp_px ** 2
        self.motion_mode = _validate_motion_mode(motion_mode)
        self.motion_window_frames = _validate_int_range("motion_window_frames", motion_window_frames, 2, 60)
        self.stop_speed_px = _validate_finite_float("stop_speed_px", stop_speed_px, min_val=0.0)
        self.stop_frames = _validate_int_range("stop_frames", stop_frames, 1, 600)
        self.resume_displacement_px = _validate_finite_float(
            "resume_displacement_px", resume_displacement_px, min_val=0.0
        )
        self.creep_displacement_px = _validate_finite_float(
            "creep_displacement_px", creep_displacement_px, min_val=0.0
        )
        self.resume_frames = _validate_int_range("resume_frames", resume_frames, 1, 60)
        self.move_step_px = _validate_finite_float("move_step_px", move_step_px, min_val=0.0)
        self.stationary_lock_iou = _validate_finite_float(
            "stationary_lock_iou", stationary_lock_iou, min_val=0.0, max_val=1.0, min_inclusive=False
        )
        self.stationary_lock_clear_frames = _validate_int_range(
            "stationary_lock_clear_frames", stationary_lock_clear_frames, 1, 600
        )
        self.allow_overtake_cross_zone = bool(allow_overtake_cross_zone)
        self.overtake_max_dist_px = (
            None if overtake_max_dist_px is None
            else _validate_finite_float("overtake_max_dist_px", overtake_max_dist_px, min_val=0.0)
        )
        self.overtake_min_frames = _validate_int_range("overtake_min_frames", overtake_min_frames, 1, 60)
        self.overtake_max_angle_deg = _validate_finite_float(
            "overtake_max_angle_deg", overtake_max_angle_deg, min_val=0.0, max_val=180.0
        )
        self.overtake_min_disp_mult = _validate_finite_float(
            "overtake_min_disp_mult", overtake_min_disp_mult, min_val=0.0
        )
        self.occlusion_ghost_ttl_mult = _validate_finite_float(
            "occlusion_ghost_ttl_mult", occlusion_ghost_ttl_mult, min_val=1.0
        )
        self.cabin_rel_speed_px = _validate_finite_float("cabin_rel_speed_px", cabin_rel_speed_px, min_val=0.0)
        self.class_window = int(class_window)
        self.motor_lock_frames = int(motor_lock_frames)
        self.motor_flip_frames = int(motor_flip_frames)
        self.car_lock_frames = int(car_lock_frames)
        self.car_flip_frames = int(car_flip_frames)
        self.truck_labels = {self._label(c) for c in self.TRUCK_CLS}
        self.cabin_iou = float(cabin_iou)
        self.cabin_area_ratio = float(cabin_area_ratio)
        self.still_count_frames = int(still_count_frames)
        self.still_min_conf = float(still_min_conf)
        self.ghost_ttl_frames = int(ghost_ttl_frames)
        self.ghost_radius_px = float(ghost_radius_px)
        self.ghost_r2 = self.ghost_radius_px ** 2
        self.recent_track_ttl_sec = self.RECENT_TRACK_TTL_SEC
        self.recent_track_iou = self.RECENT_TRACK_IOU
        self.max_stale_frames = max(int(max_stale_frames), self.ghost_ttl_frames + 1)
        self.allowed_directions = allowed_directions
        self.flow_max_angle_deg = float(flow_max_angle_deg)
        self.min_track_frames = max(1, int(min_track_frames))
        self.zone_dwell_frames = max(1, int(zone_dwell_frames))
        self.truck_min_area = float(truck_min_area)
        self._explicit_truck_promote_area = truck_promote_area is not None
        self.truck_promote_area = (
            self.truck_min_area * 1.25 if truck_promote_area is None
            else float(truck_promote_area)
        )
        self.truck_promote_max_aspect = float(truck_promote_max_aspect)
        self.truck_confirm_frames = max(1, int(truck_confirm_frames))
        self.truck_min_height_ratio = max(0.0, float(truck_min_height_ratio))
        self.bus_min_area = None if bus_min_area is None else float(bus_min_area)
        self.bus_promote_area = None if bus_promote_area is None else float(bus_promote_area)
        self.bus_promote_max_aspect = float(bus_promote_max_aspect)
        self.bus_min_height_ratio = (
            None if bus_min_height_ratio is None else max(0.0, float(bus_min_height_ratio))
        )
        self.bus_truck_flip_frames = max(1, int(bus_truck_flip_frames))
        self.scale_far = float(scale_far)
        self.scale_near = float(scale_near)
        self._explicit_y_ref_far = None if y_ref_far is None else float(y_ref_far)
        self._explicit_y_ref_mid = None if y_ref_mid is None else float(y_ref_mid)
        self._explicit_y_ref_near = None if y_ref_near is None else float(y_ref_near)
        self._frame_height = 720.0
        self._refresh_zone_y_bounds()
        self._rebuild_zone_geometry_cache()
        self._rebuild_direction_cache()
        self.debug = bool(debug)
        self.tracker = CBIoUTracker(**(tracker_config or {
            "lost_track_buffer": 90,
            "track_activation_threshold": 0.20,
            "minimum_consecutive_frames": 1,
        }))
        self.total = 0
        self.suppressed = 0
        self.suppressed_cabin = 0
        self.suppressed_direction = 0
        self.total_by_class = defaultdict(int)
        self.counts_by_direction: Dict[str, Dict[str, int]] = {
            m["name"]: {"motor": 0, "mobil": 0, "bus": 0, "truk": 0}
            for m in self.zone_meta
        }
        self._counted_track_zone: Dict[int, int] = {}
        self._single_count_per_track = self._compute_single_count_per_track()
        self.n_frames = 0
        self.reattributed_count = 0
        self.overtake_count = 0
        self.class_hist = {}   # tid -> deque of (class_id, confidence, area, is_demoted)
        # counted_id_class[zi][tid] = label registered when this id first
        # counted in zone zi. Drives atomic re-attribution: a counted id whose
        # stabilized class drifts while still active in the zone moves its
        # count from the old class bucket to the new one (total unchanged).
        self.counted_id_class = [dict() for _ in self.zones]
        self.trails = {}       # tid -> deque of centroid pts (debug render)
        self._first_cls = {}   # tid -> first 2 class ids, for the car lock
        self._car_lock_latched = set()  # tids permanently locked against truck/bus upgrade
        self._truck_lock_latched = set()  # tids locked as truk/bus (receding or promoted)
        self._truck_frames = {}         # tid -> total TRUCK_CLS observations
        self._consec_valid_truck = {}   # tid -> consecutive perspective-validated TRUCK_CLS frames
        self._consec_fast_truck = {}    # tid -> consecutive fast-track TRUCK_CLS frames
        self._peak_truck_area = {}      # tid -> max bbox area seen under TRUCK_CLS
        self._last_area = {}            # tid -> most recent bbox area
        self._last_truck_cls = {}       # tid -> most recent COCO heavy class id (5 or 7)
        self._heavy_subclass_streak: Dict[int, Tuple[int, int]] = {}  # tid -> (cls_id, consecutive_frames)
        self._heavy_reattrib_flipped: set = set()  # tids that already performed one-time bus <-> truk flip
        self._prev = {}        # tid -> last centroid, for jump-over-edge sweep
        self._vel = {}         # tid -> (vx, vy) px/frame last observed velocity
        self._vel_sec: Dict[int, Tuple[float, float]] = {}  # tid -> (vx, vy) px/sec
        self._last_valid_dir: Dict[int, Tuple[float, float]] = {}  # tid -> last non-trivial (dx, dy)
        self._last_box = {}    # tid -> (x1, y1, x2, y2) last seen bbox
        self._start = {}       # tid -> first centroid, for the displacement gate
        self._age = {}         # tid -> frames seen, for the stable-id trust rule
        self._missing = {}     # tid -> frames since last seen (hist eviction)
        self._zone_still = {}  # tid -> {zi: frames blocked by displacement gate}
        self._counted = [set() for _ in self.zones]   # permanent per-zone id latch
        self._recent = [deque() for _ in self.zones]  # (t, x, y) accepted count events
        self._recent_counted_tracks = [dict() for _ in self.zones]
        self._last_now = None
        # ---- ghost handover bookkeeping --------------------------------
        # A counted id that vanishes inside a zone leaves a "ghost": its last
        # in-zone centroid plus the frame it was last seen. A tracker_id born
        # AFTER that (never coexisting) within ghost_ttl_frames and born within
        # ghost_radius_px of the ghost inherits the counted latch instead of
        # counting the same vehicle twice (occlusion / RTSP micro-stutter).
        self._frame_idx = 0            # monotonic frame clock, gaps included
        self._born_frame = {}          # tid -> _frame_idx first seen anywhere
        self._born_t: Dict[int, float] = {}
        self._birth_centroid = {}      # tid -> centroid on that first frame
        self._birth_box = {}           # tid -> bbox on that first frame
        self._birth_area = {}          # tid -> bbox area on first frame
        self._birth_y = {}             # tid -> bottom y on first frame
        self._counted_area = {}        # tid -> bbox area at count acceptance
        self._frames_since_in_zone = {}  # tid -> consecutive frames outside all zones
        self._occluded_by_truck = set()  # counted tids overlapped by a truck/bus box
        self._last_seen_frame = {}     # tid -> _frame_idx last seen
        self._last_seen_t: Dict[int, float] = {}
        self._last_centroid = {}       # tid -> last known centroid
        self._zone_ghost = [dict() for _ in self.zones]    # zi -> {old_tid: centroid}
        self.ghost_handovers = 0
        self._pos_hist: Dict[int, deque] = {}
        self._motion_state: Dict[int, str] = {}
        self._stop_streak: Dict[int, int] = {}
        self._stop_anchor: Dict[int, Tuple[float, float]] = {}
        self._was_stationary: set = set()
        self._resume_streak: Dict[int, int] = {}
        self._cabin_deferred_tids: set = set()
        self._stationary_locks: List[Dict[int, dict]] = [dict() for _ in self.zones]
        # no separate _last_centroid: self._prev already is the last centroid,
        # and a ghost keeps the last IN-ZONE one in _zone_ghost.

    def track(self, dets: sv.Detections, frame: np.ndarray) -> sv.Detections:
        if frame is not None and hasattr(frame, "shape") and len(frame.shape) >= 2:
            self._frame_height = float(frame.shape[0])
        return self.tracker.update(dets)

    def _label(self, cls: int) -> str:
        return self.class_labels.get(cls, f"class_{cls}")

    def _voted_class(self, tid: int, fallback: int) -> int:
        """Area*conf weighted vote with penalty on demoted entries once larger non-demoted frames exist."""
        h = self.class_hist.get(tid)
        if not h:
            return fallback
        max_area = max((e[2] for e in h), default=1.0)
        non_demoted_areas = [e[2] for e in h if not e[3]]
        votes = defaultdict(lambda: [0.0, 0])
        for cls, conf, area, is_demoted in h:
            scale_w = min(1.0, max(0.35, math.sqrt(max(0.0, area) / max(max_area, 1.0))))
            w = max(0.0, float(conf)) * scale_w
            if is_demoted and sum(1 for a in non_demoted_areas if a > area) >= 2:
                w *= 0.45
            votes[cls][0] += w
            votes[cls][1] += 1
        return max(votes, key=lambda c: (votes[c][0], votes[c][1]))

    def _resolve_heavy_subclass(self, tid: int, fallback: int) -> int:
        """Weighted vote over heavy classes (5/7) in class_hist[tid]; tie-break count -> fallback."""
        default_cls = fallback if is_heavy_cls(fallback) else self.TRUCK_ONLY_CLS
        h = self.class_hist.get(tid)
        if not h:
            return default_cls
        heavy_entries = [e for e in h if is_heavy_cls(e[0])]
        if not heavy_entries:
            return default_cls
        max_area = max(max((e[2] for e in heavy_entries), default=0.0), 1.0)
        scores = {self.BUS_CLS: [0.0, 0], self.TRUCK_ONLY_CLS: [0.0, 0]}
        for cls, conf, area, _ in heavy_entries:
            scale_w = min(1.0, max(0.35, math.sqrt(max(0.0, area) / max_area)))
            w = max(0.0, float(conf)) * scale_w
            key = self.BUS_CLS if cls == self.BUS_CLS else self.TRUCK_ONLY_CLS
            scores[key][0] += w
            scores[key][1] += 1
        bus_s = tuple(scores[self.BUS_CLS])
        truk_s = tuple(scores[self.TRUCK_ONLY_CLS])
        if bus_s > truk_s:
            return self.BUS_CLS
        if truk_s > bus_s:
            return self.TRUCK_ONLY_CLS
        return default_cls

    def _resolved_class(self, tid: int, fallback: int) -> int:
        """Vote with motorcycle/car turn inertia applied."""
        h = self.class_hist.get(tid)
        if not h:
            return fallback
        vote = self._voted_class(tid, fallback)
        if vote == self.MOTOR_CLS:
            return vote
        # Exclude demoted_car frames so distant cars do not latch motorcycle inertia.
        motor_seen = sum(1 for cls, _, _, is_demoted in h if cls == self.MOTOR_CLS and not is_demoted)
        if (motor_seen >= self.motor_lock_frames
                and self._longest_non_run(h, self.MOTOR_CLS, ignore_demoted=True) <= self.motor_flip_frames):
            return self.MOTOR_CLS
        if tid in self._truck_lock_latched:
            return self._resolve_heavy_subclass(tid, self._last_truck_cls.get(tid, self.TRUCK_ONLY_CLS))
        fc = self._first_cls.get(tid, ())
        if vote in self.TRUCK_CLS and (
            self._car_locked(tid)
            or (fc and fc[0] == self.CAR_CLS and tid not in self._truck_lock_latched)
        ):
            return self.CAR_CLS
        return vote

    @staticmethod
    def _longest_non_run(hist, cls: int, ignore_demoted: bool = False) -> int:
        """Longest consecutive stretch of classes other than `cls`."""
        longest = run = 0
        for entry in hist:
            c = entry[0]
            is_demoted = entry[3] if len(entry) >= 4 else False
            match = (c == cls) and not (ignore_demoted and is_demoted)
            run = 0 if match else run + 1
            longest = max(longest, run)
        return longest

    def _car_locked(self, tid: int) -> bool:
        """True once a track opened as car (after >=2 sightings) or accumulated
        car_lock_frames car sightings without opening as truck/bus or promoting."""
        if tid in self._truck_lock_latched:
            return False
        if tid in self._car_lock_latched:
            return True
        if any(c in self.TRUCK_CLS for c in self._first_cls.get(tid, ())):
            return False
        h = self.class_hist.get(tid)
        return bool(h) and sum(1 for e in h if e[0] == self.CAR_CLS and not e[3]) >= self.car_lock_frames

    def _refresh_zone_y_bounds(self) -> None:
        poly_far, poly_near = _extract_polygon_y_bounds(self.zones)
        self._zone_y_far = (
            self._explicit_y_ref_far if self._explicit_y_ref_far is not None else poly_far
        )
        self._zone_y_near = (
            self._explicit_y_ref_near if self._explicit_y_ref_near is not None else poly_near
        )
        if self._explicit_y_ref_mid is not None:
            self._zone_y_mid = self._explicit_y_ref_mid
        elif self._zone_y_far is not None and self._zone_y_near is not None:
            self._zone_y_mid = 0.5 * (self._zone_y_far + self._zone_y_near)
        else:
            self._zone_y_mid = None

    @staticmethod
    def _poly_signature(poly) -> Tuple[int, Tuple[int, ...], bytes]:
        arr = poly if isinstance(poly, np.ndarray) else np.asarray(poly)
        return (id(poly), arr.shape, arr.tobytes())

    def _rebuild_zone_geometry_cache(self) -> None:
        polys = [np.asarray(z.polygon, dtype=np.float64) for z in self.zones]
        self._cached_polys = polys
        self._cached_contours = [p.reshape(-1, 1, 2).astype(np.int32) for p in polys]
        self._cached_poly_sigs = [self._poly_signature(z.polygon) for z in self.zones]

    def _ensure_zone_geometry_cache(self) -> Tuple[List[np.ndarray], List[np.ndarray]]:
        sigs = self._cached_poly_sigs
        if len(self.zones) != len(sigs):
            self._refresh_zone_y_bounds()
            self._rebuild_zone_geometry_cache()
            self._rebuild_direction_cache()
            return self._cached_polys, self._cached_contours
        for z, sig in zip(self.zones, sigs):
            if self._poly_signature(z.polygon) != sig:
                self._refresh_zone_y_bounds()
                self._rebuild_zone_geometry_cache()
                break
        return self._cached_polys, self._cached_contours

    def _raw_zone_direction_spec(self, zone_idx: int) -> Tuple[object, float]:
        zone = self.zones[zone_idx] if 0 <= zone_idx < len(self.zones) else None
        raw_dirs = getattr(zone, "allowed_directions", None) if zone is not None else None
        if raw_dirs is None and 0 <= zone_idx < len(self._zone_allowed_directions):
            raw_dirs = self._zone_allowed_directions[zone_idx]
        if raw_dirs is None:
            zdir = None
            if 0 <= zone_idx < len(self.zone_meta):
                zdir = self.zone_meta[zone_idx].get("direction")
            elif zone is not None:
                zdir = getattr(zone, "direction", None)
            if zdir in _DIRECTION_VECTORS:
                raw_dirs = [zdir]
        if raw_dirs is None:
            raw_dirs = self.allowed_directions
        angle = getattr(zone, "flow_max_angle_deg", None) if zone is not None else None
        if angle is None and 0 <= zone_idx < len(self._zone_flow_max_angle_deg):
            angle = self._zone_flow_max_angle_deg[zone_idx]
        if angle is None:
            angle = self.flow_max_angle_deg
        return raw_dirs, float(angle)

    def _rebuild_direction_cache(self) -> None:
        default_dirs = _normalize_directions(self.allowed_directions)
        default_angle = float(self.flow_max_angle_deg)
        self._cached_default_dirs = default_dirs
        self._cached_default_cos_thr = math.cos(math.radians(default_angle))
        self._cached_default_dir_key = (self.allowed_directions, default_angle)
        for zd in self._zone_allowed_directions:
            if zd is not None:
                _normalize_directions(zd)
        zone_dirs: List[List[Tuple[float, float]]] = []
        zone_cos: List[float] = []
        zone_keys: List[Tuple[object, float]] = []
        for zi in range(len(self.zones)):
            raw_dirs, angle = self._raw_zone_direction_spec(zi)
            target_dirs = (
                default_dirs if raw_dirs is self.allowed_directions
                else _normalize_directions(raw_dirs)
            )
            zone_dirs.append(target_dirs)
            zone_cos.append(math.cos(math.radians(angle)))
            zone_keys.append((raw_dirs, angle))
        self._cached_zone_dirs = zone_dirs
        self._cached_zone_cos_thr = zone_cos
        self._cached_zone_dir_keys = zone_keys

    def invalidate_zone_cache(self) -> None:
        """Rebuild cached zone geometry, perspective Y bounds, and flow vectors."""
        with self._zone_lock:
            self._refresh_zone_y_bounds()
            self._rebuild_zone_geometry_cache()
            self._rebuild_direction_cache()

    def _perspective_scale(self, y2: float) -> float:
        return perspective_scale_for_y(
            y2, self._zone_y_far, self._zone_y_mid, self._zone_y_near,
            self.scale_far, self.scale_near,
        )

    def _linear_perspective_scale(self, y2: float) -> float:
        return perspective_linear_scale_for_y(
            y2, self._zone_y_far, self._zone_y_mid, self._zone_y_near,
            self.scale_far, self.scale_near,
        )

    def _pos_hist_maxlen(self) -> int:
        return max(self.motion_window_frames + 1, 10)

    def _update_track_motion(
        self,
        tid: int,
        pt: Tuple[float, float],
        prev: Optional[Tuple[float, float]],
        prev_seen: Optional[int],
        lin_scale: float,
    ) -> None:
        hist = self._pos_hist.setdefault(tid, deque(maxlen=self._pos_hist_maxlen()))
        hist.append(pt)
        state = self._motion_state.setdefault(tid, "unknown")
        if prev is None or prev_seen is None or len(hist) < 2:
            self._stop_streak.setdefault(tid, 0)
            self._resume_streak.setdefault(tid, 0)
            return

        dt_f = max(1, self._frame_idx - prev_seen)
        step_dx = pt[0] - prev[0]
        step_dy = pt[1] - prev[1]
        step_speed = math.hypot(step_dx, step_dy) / dt_f

        win_span = min(len(hist) - 1, self.motion_window_frames)
        ref_pt = hist[-1 - win_span]
        win_speed = math.hypot(pt[0] - ref_pt[0], pt[1] - ref_pt[1]) / win_span

        stop_thr = self.stop_speed_px * lin_scale
        resume_disp_thr = self.resume_displacement_px * lin_scale
        creep_disp_thr = self.creep_displacement_px * lin_scale
        move_step_thr = self.move_step_px * lin_scale
        min_disp_thr = self._min_disp_px * lin_scale
        is_slow = (win_speed < stop_thr) and (step_speed < max(stop_thr * 1.5, move_step_thr))

        if state in ("unknown", "moving"):
            if is_slow:
                streak = self._stop_streak.get(tid, 0) + 1
                self._stop_streak[tid] = streak
                if streak >= self.stop_frames:
                    self._motion_state[tid] = "stationary"
                    self._was_stationary.add(tid)
                    self._stop_anchor[tid] = pt
                    self._resume_streak[tid] = 0
            else:
                self._stop_streak[tid] = 0
                if state == "unknown":
                    sx, sy = self._start.get(tid, pt)
                    if math.hypot(pt[0] - sx, pt[1] - sy) >= min_disp_thr:
                        self._motion_state[tid] = "moving"
        elif state == "stationary":
            ax, ay = self._stop_anchor.get(tid, pt)
            anchor_dx = pt[0] - ax
            anchor_dy = pt[1] - ay
            anchor_dist = math.hypot(anchor_dx, anchor_dy)
            aligned = (step_dx * anchor_dx + step_dy * anchor_dy) > 0.0
            if step_speed >= move_step_thr and aligned:
                self._resume_streak[tid] = self._resume_streak.get(tid, 0) + 1
            else:
                self._resume_streak[tid] = 0
            if (anchor_dist >= resume_disp_thr and self._resume_streak[tid] >= self.resume_frames) or (
                anchor_dist >= creep_disp_thr
            ):
                self._motion_state[tid] = "moving"
                self._stop_streak[tid] = 0

    def _effective_truck_min_area(self, y2: float) -> float:
        return self.truck_min_area * self._perspective_scale(y2)

    def _effective_truck_min_height(self, y2: float) -> float:
        if self.truck_min_height_ratio <= 0.0:
            return 0.0
        return (self._frame_height * self.truck_min_height_ratio) * self._linear_perspective_scale(y2)

    def update_thresholds(
        self,
        *,
        min_displacement_px: Optional[float] = None,
        allowed_directions=...,
        flow_max_angle_deg: Optional[float] = None,
        ghost_ttl_frames: Optional[int] = None,
        ghost_radius_px: Optional[float] = None,
        truck_min_area: Optional[float] = None,
        truck_confirm_frames: Optional[int] = None,
        truck_min_height_ratio: Optional[float] = None,
        scale_far: Optional[float] = None,
        scale_near: Optional[float] = None,
        min_track_frames: Optional[int] = None,
        motion_mode: Optional[str] = None,
        motion_window_frames: Optional[int] = None,
        stop_speed_px: Optional[float] = None,
        stop_frames: Optional[int] = None,
        resume_displacement_px: Optional[float] = None,
        creep_displacement_px: Optional[float] = None,
        resume_frames: Optional[int] = None,
        move_step_px: Optional[float] = None,
        stationary_lock_iou: Optional[float] = None,
        stationary_lock_clear_frames: Optional[int] = None,
        allow_overtake_cross_zone: Optional[bool] = None,
        overtake_max_dist_px=...,
        overtake_min_frames: Optional[int] = None,
        overtake_max_angle_deg: Optional[float] = None,
        overtake_min_disp_mult: Optional[float] = None,
        occlusion_ghost_ttl_mult: Optional[float] = None,
        cabin_rel_speed_px: Optional[float] = None,
    ) -> None:
        """Apply hot-reloaded YAML thresholds in place without dropping latches."""
        if allowed_directions is not ...:
            _normalize_directions(allowed_directions)
        new_motion_mode = _validate_motion_mode(motion_mode) if motion_mode is not None else None
        new_win = (
            _validate_int_range("motion_window_frames", motion_window_frames, 2, 60)
            if motion_window_frames is not None else None
        )
        new_stop_speed = (
            _validate_finite_float("stop_speed_px", stop_speed_px, min_val=0.0)
            if stop_speed_px is not None else None
        )
        new_stop_frames = (
            _validate_int_range("stop_frames", stop_frames, 1, 600)
            if stop_frames is not None else None
        )
        new_resume_disp = (
            _validate_finite_float("resume_displacement_px", resume_displacement_px, min_val=0.0)
            if resume_displacement_px is not None else None
        )
        new_creep_disp = (
            _validate_finite_float("creep_displacement_px", creep_displacement_px, min_val=0.0)
            if creep_displacement_px is not None else None
        )
        new_resume_frames = (
            _validate_int_range("resume_frames", resume_frames, 1, 60)
            if resume_frames is not None else None
        )
        new_move_step = (
            _validate_finite_float("move_step_px", move_step_px, min_val=0.0)
            if move_step_px is not None else None
        )
        new_lock_iou = (
            _validate_finite_float(
                "stationary_lock_iou", stationary_lock_iou, min_val=0.0, max_val=1.0, min_inclusive=False
            )
            if stationary_lock_iou is not None else None
        )
        new_lock_clear = (
            _validate_int_range("stationary_lock_clear_frames", stationary_lock_clear_frames, 1, 600)
            if stationary_lock_clear_frames is not None else None
        )
        new_overtake_cap = ...
        if overtake_max_dist_px is not ...:
            new_overtake_cap = (
                None if overtake_max_dist_px is None
                else _validate_finite_float("overtake_max_dist_px", overtake_max_dist_px, min_val=0.0)
            )
        new_ov_min_frames = (
            _validate_int_range("overtake_min_frames", overtake_min_frames, 1, 60)
            if overtake_min_frames is not None else None
        )
        new_ov_max_angle = (
            _validate_finite_float("overtake_max_angle_deg", overtake_max_angle_deg, min_val=0.0, max_val=180.0)
            if overtake_max_angle_deg is not None else None
        )
        new_ov_min_disp = (
            _validate_finite_float("overtake_min_disp_mult", overtake_min_disp_mult, min_val=0.0)
            if overtake_min_disp_mult is not None else None
        )
        new_occ_ttl_mult = (
            _validate_finite_float("occlusion_ghost_ttl_mult", occlusion_ghost_ttl_mult, min_val=1.0)
            if occlusion_ghost_ttl_mult is not None else None
        )
        new_cabin_rel = (
            _validate_finite_float("cabin_rel_speed_px", cabin_rel_speed_px, min_val=0.0)
            if cabin_rel_speed_px is not None else None
        )
        with self._zone_lock:
            if min_displacement_px is not None:
                self._min_disp_px = float(min_displacement_px)
                self.min_disp2 = self._min_disp_px ** 2
            if allowed_directions is not ...:
                self.allowed_directions = allowed_directions
            if flow_max_angle_deg is not None:
                self.flow_max_angle_deg = float(flow_max_angle_deg)
            if ghost_ttl_frames is not None:
                self.ghost_ttl_frames = int(ghost_ttl_frames)
                self.max_stale_frames = max(self.max_stale_frames, self.ghost_ttl_frames + 1)
            if ghost_radius_px is not None:
                self.ghost_radius_px = float(ghost_radius_px)
                self.ghost_r2 = self.ghost_radius_px ** 2
            if truck_min_area is not None:
                self.truck_min_area = float(truck_min_area)
                if not self._explicit_truck_promote_area:
                    self.truck_promote_area = self.truck_min_area * 1.25
            if truck_confirm_frames is not None:
                self.truck_confirm_frames = max(1, int(truck_confirm_frames))
            if truck_min_height_ratio is not None:
                self.truck_min_height_ratio = max(0.0, float(truck_min_height_ratio))
            if scale_far is not None:
                self.scale_far = float(scale_far)
            if scale_near is not None:
                self.scale_near = float(scale_near)
            if min_track_frames is not None:
                self.min_track_frames = max(1, int(min_track_frames))
            if new_motion_mode is not None:
                self.motion_mode = new_motion_mode
            if new_win is not None:
                self.motion_window_frames = new_win
                new_maxlen = self._pos_hist_maxlen()
                for tid, dq in list(self._pos_hist.items()):
                    if dq.maxlen != new_maxlen:
                        self._pos_hist[tid] = deque(dq, maxlen=new_maxlen)
            if new_stop_speed is not None:
                self.stop_speed_px = new_stop_speed
            if new_stop_frames is not None:
                self.stop_frames = new_stop_frames
            if new_resume_disp is not None:
                self.resume_displacement_px = new_resume_disp
            if new_creep_disp is not None:
                self.creep_displacement_px = new_creep_disp
            if new_resume_frames is not None:
                self.resume_frames = new_resume_frames
            if new_move_step is not None:
                self.move_step_px = new_move_step
            if new_lock_iou is not None:
                self.stationary_lock_iou = new_lock_iou
            if new_lock_clear is not None:
                self.stationary_lock_clear_frames = new_lock_clear
            if allow_overtake_cross_zone is not None:
                self.allow_overtake_cross_zone = bool(allow_overtake_cross_zone)
            if new_overtake_cap is not ...:
                self.overtake_max_dist_px = new_overtake_cap
            if new_ov_min_frames is not None:
                self.overtake_min_frames = new_ov_min_frames
            if new_ov_max_angle is not None:
                self.overtake_max_angle_deg = new_ov_max_angle
            if new_ov_min_disp is not None:
                self.overtake_min_disp_mult = new_ov_min_disp
            if new_occ_ttl_mult is not None:
                self.occlusion_ghost_ttl_mult = new_occ_ttl_mult
            if new_cabin_rel is not None:
                self.cabin_rel_speed_px = new_cabin_rel
            if allowed_directions is not ... or flow_max_angle_deg is not None:
                self._rebuild_direction_cache()

    def _motor_locked(self, tid: int) -> bool:
        """Read-only mirror of the motor-inertia branch in `_resolved_class`."""
        h = self.class_hist.get(tid)
        if not h:
            return False
        return (sum(1 for c, _, _, is_demoted in h if c == self.MOTOR_CLS and not is_demoted) >= self.motor_lock_frames
                and self._longest_non_run(h, self.MOTOR_CLS, ignore_demoted=True) <= self.motor_flip_frames)

    def get_track_diagnostics(self, tid: int,
                              bbox: Optional[Tuple] = None) -> dict:
        """Per-track telemetry for the diagnostic HUD (`ui.show_diagnostics`).

        Lock-guarded read: safe to call from the display thread while the AI
        thread mutates tracking state in `update()`. `bbox` is the live
        (x1, y1, x2, y2) row; without it `area_px` is None.
        """
        area = None
        if bbox is not None:
            b = np.asarray(bbox, dtype=float).ravel()
            if b.size == 4:
                area = int(max(0.0, b[2] - b[0]) * max(0.0, b[3] - b[1]))
        with self._zone_lock:
            start, last = self._start.get(tid), self._prev.get(tid)
            disp = None
            if start is not None and last is not None:
                disp = round(float(((last[0] - start[0]) ** 2
                                    + (last[1] - start[1]) ** 2) ** 0.5), 1)
            return {"tid": int(tid),
                    "area_px": area,
                    "displacement_px": disp,
                    "car_locked": self._car_locked(tid),
                    "motor_locked": self._motor_locked(tid),
                    "counted_zones": [zi for zi in range(len(self.zones))
                                      if tid in self._counted[zi]]}

    def diagnostics_summary(self) -> dict:
        """Counter health for the diagnostic strip. Lock-guarded read."""
        with self._zone_lock:
            return {"handovers": self.ghost_handovers,
                    "suppressed": self.suppressed,
                    "suppressed_cabin": self.suppressed_cabin,
                    "suppressed_direction": self.suppressed_direction,
                    "total": self.total,
                    "frames": self.n_frames}

    def _zone_direction_spec(self, zone_idx: int) -> Tuple[List[Tuple[float, float]], float]:
        if 0 <= zone_idx < len(self._cached_zone_dirs):
            raw_dirs, angle = self._raw_zone_direction_spec(zone_idx)
            cached_raw, cached_angle = self._cached_zone_dir_keys[zone_idx]
            if raw_dirs is cached_raw and angle == cached_angle:
                return self._cached_zone_dirs[zone_idx], self._cached_zone_cos_thr[zone_idx]
            target_dirs = _normalize_directions(raw_dirs)
            cos_thr = math.cos(math.radians(angle))
            self._cached_zone_dirs[zone_idx] = target_dirs
            self._cached_zone_cos_thr[zone_idx] = cos_thr
            self._cached_zone_dir_keys[zone_idx] = (raw_dirs, angle)
            return target_dirs, cos_thr
        angle = float(self.flow_max_angle_deg)
        cached_raw, cached_angle = self._cached_default_dir_key
        if self.allowed_directions is cached_raw and angle == cached_angle:
            return self._cached_default_dirs, self._cached_default_cos_thr
        target_dirs = _normalize_directions(self.allowed_directions)
        cos_thr = math.cos(math.radians(angle))
        self._cached_default_dirs = target_dirs
        self._cached_default_cos_thr = cos_thr
        self._cached_default_dir_key = (self.allowed_directions, angle)
        return target_dirs, cos_thr

    def _is_direction_allowed(self, dx: float, dy: float, zone_idx: int = 0) -> bool:
        """True if movement (dx, dy) aligns within flow_max_angle_deg of allowed flows."""
        target_dirs, cos_thr = self._zone_direction_spec(zone_idx)
        if not target_dirs:
            return True
        norm = math.hypot(dx, dy)
        if norm <= 1e-9:
            return False
        ux, uy = dx / norm, dy / norm
        return max(ux * vx + uy * vy for vx, vy in target_dirs) >= cos_thr

    def _compute_single_count_per_track(self) -> bool:
        return (
            any(m.get("direction", "all") != "all" for m in self.zone_meta)
            or any(ad is not None for ad in self._zone_allowed_directions)
        )

    def get_counts_by_direction(self) -> Dict[str, Dict[str, int]]:
        """Thread-safe snapshot of per-direction vehicle counts."""
        with self._zone_lock:
            return {k: dict(v) for k, v in self.counts_by_direction.items()}

    def _zone_meta_for(self, zi: int) -> dict:
        if 0 <= zi < len(self.zone_meta):
            return self.zone_meta[zi]
        return {"id": f"zone_{zi + 1}", "name": f"Zona {zi + 1}", "direction": "all", "color": LEGACY_DEFAULT_COLOR}

    def _reattribute(self, zi: int, tid: int, vote: int, conf: float,
                     cx: float, cy: float, now: float) -> Optional[dict]:
        """Shift an already-counted id's class bucket when its stabilized
        class changes while it is still inside the zone (pickup: truck on the
        boundary, car mid-zone). One id = one count: `total` never moves, the
        old bucket decrements (floored at 0), the new one increments, and a
        re-attribute event is returned so hourly/delta reporting stays true.
        A brief non-motor flicker that falls back to the registered class is
        ignored entirely."""
        old_label = self.counted_id_class[zi][tid]
        new_label = self._label(vote)
        if new_label == old_label:
            return None
        old_is_heavy = is_heavy_label(old_label) or old_label in self.truck_labels
        new_is_heavy = is_heavy_label(new_label) or new_label in self.truck_labels
        # A counted car locked as mobil never becomes a truck/bus: box growth
        # near the bottom or mid-turn is perspective inflation, not a truck.
        if (new_is_heavy and old_label == self._label(self.CAR_CLS)
                and self._car_locked(tid)):
            return None
        if old_is_heavy and not new_is_heavy and tid in self._truck_lock_latched:
            return None
        if old_is_heavy and new_is_heavy:
            if tid in self._heavy_reattrib_flipped:
                return None
            streak = self._heavy_subclass_streak.get(tid)
            min_flip = max(1, self.bus_truck_flip_frames)
            if streak is None or streak[0] != vote or streak[1] < min_flip:
                return None
            self._heavy_reattrib_flipped.add(tid)
        if new_label == self._label(self.CAR_CLS):
            self._car_lock_latched.add(tid)
        self.total_by_class[old_label] = max(0, self.total_by_class[old_label] - 1)
        self.total_by_class[new_label] += 1
        self.counted_id_class[zi][tid] = new_label
        meta = self._zone_meta_for(zi)
        zname = meta["name"]
        db = self.counts_by_direction.setdefault(zname, {"motor": 0, "mobil": 0, "bus": 0, "truk": 0})
        old_dkey = _dir_bucket_key(old_label)
        new_dkey = _dir_bucket_key(new_label)
        if old_dkey in db:
            db[old_dkey] = max(0, db[old_dkey] - 1)
        if new_dkey in db:
            db[new_dkey] += 1
        self.reattributed_count += 1
        return {"zone": zi, "zone_id": meta["id"], "zone_name": zname,
                "zone_direction": meta["direction"], "track_id": tid,
                "class_id": vote, "class_name": new_label, "confidence": conf,
                "cx": cx, "cy": cy, "t": now, "reattributed_from": old_label}

    @staticmethod
    def _inside_truck(car: np.ndarray, trucks: List[np.ndarray],
                      iou_thr: float, area_ratio: float) -> bool:
        """True if a car box is the cabin of a truck.

        Centroid-in-box: only fires when car is also smaller than the truck
        (area_ratio guard). This prevents suppressing a real car that is
        directly behind a bus in dense traffic — same-size vehicles are not
        cabins even if one centroid overlaps the other box.
        IoU path is unchanged: heavy overlap regardless of size = cabin."""
        cx = (car[0] + car[2]) * 0.5
        cy = (car[1] + car[3]) * 0.5
        ca = (car[2] - car[0]) * (car[3] - car[1])
        for t in trucks:
            ta = (t[2] - t[0]) * (t[3] - t[1])
            if (t[0] <= cx <= t[2] and t[1] <= cy <= t[3]
                    and ca < area_ratio * ta):
                return True
            ix1, iy1 = max(car[0], t[0]), max(car[1], t[1])
            ix2, iy2 = min(car[2], t[2]), min(car[3], t[3])
            inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
            if inter / max(ca + ta - inter, 1e-6) >= iou_thr:
                return True
        return False

    def _is_jitter_duplicate(self, zi: int, pt: Tuple[float, float], now: float) -> bool:
        """True if an accepted count < dedup_cooldown ago sits within
        dedup_radius of pt. Expired events pruned in the same pass."""
        events = self._recent[zi]
        while events and now - events[0][0] > self.dedup_cooldown:
            events.popleft()
        return any((ex - pt[0]) ** 2 + (ey - pt[1]) ** 2 <= self.dedup_r2
                   for _, ex, ey in events)

    def _class_group(self, cls_or_label) -> str:
        motor_lbl = self._label(self.MOTOR_CLS)
        if isinstance(cls_or_label, str):
            return "motor" if cls_or_label == motor_lbl else "non_motor"
        return "motor" if int(cls_or_label) == self.MOTOR_CLS else "non_motor"

    def _record_counted_track(self, zi: int, tid: int, group: str,
                              bbox: Tuple[float, float, float, float],
                              now: float) -> None:
        vx, vy = self._vel.get(tid, (0.0, 0.0))
        vx_sec, vy_sec = self._vel_sec.get(tid, (0.0, 0.0))
        self._recent_counted_tracks[zi][tid] = {
            "tid": tid,
            "group": group,
            "bbox": bbox,
            "vx": vx,
            "vy": vy,
            "vx_sec": vx_sec,
            "vy_sec": vy_sec,
            "frame_idx": self._frame_idx,
            "t": now,
        }

    def _dedup_zone_indices(self, zi: int):
        return range(len(self.zones)) if self._single_count_per_track else (zi,)

    def _match_live_counted_overlap(
        self,
        zi: int,
        tid: int,
        group: str,
        bbox: Tuple[float, float, float, float],
        live: set,
        live_boxes: Dict[int, Tuple[float, float, float, float]],
        lin_scale: float,
    ) -> Tuple[Optional[Tuple[int, int]], bool]:
        """Match an uncounted track overlapping an already-counted live track."""
        vx, vy = self._vel.get(tid, (0.0, 0.0))
        rel_thr = self.cabin_rel_speed_px * lin_scale
        area_new = max(0.0, bbox[2] - bbox[0]) * max(0.0, bbox[3] - bbox[1])
        deferred = False
        for zj in self._dedup_zone_indices(zi):
            counted_map = self.counted_id_class[zj]
            for old_tid, old_lbl in counted_map.items():
                if old_tid == tid or old_tid not in live:
                    continue
                if self._class_group(old_lbl) != group:
                    continue
                old_box = live_boxes.get(old_tid)
                if old_box is None:
                    continue
                ix1 = max(bbox[0], old_box[0])
                iy1 = max(bbox[1], old_box[1])
                ix2 = min(bbox[2], old_box[2])
                iy2 = min(bbox[3], old_box[3])
                inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
                if inter <= 0.0:
                    continue
                ovx, ovy = self._vel.get(old_tid, (0.0, 0.0))
                rel_speed = math.hypot(vx - ovx, vy - ovy)
                area_old = max(0.0, old_box[2] - old_box[0]) * max(0.0, old_box[3] - old_box[1])
                iou = inter / max(area_new + area_old - inter, 1e-6)
                ioa_new = inter / max(area_new, 1e-6)
                ioa_old = inter / max(area_old, 1e-6)
                x_ov = max(0.0, min(bbox[2], old_box[2]) - max(bbox[0], old_box[0]))
                min_w = max(1.0, min(bbox[2] - bbox[0], old_box[2] - old_box[0]))
                motor_split_hit = (
                    group == "motor"
                    and rel_speed < 2.0 * lin_scale
                    and (x_ov / min_w) >= 0.60
                    and (iou >= 0.18 or ioa_new >= 0.35 or ioa_old >= 0.35)
                )
                box_cab_split_hit = (
                    group == "non_motor"
                    and rel_speed < 2.5 * lin_scale
                    and (
                        (area_new <= 0.30 * area_old and ioa_new >= 0.25)
                        or (area_old <= 0.30 * area_new and ioa_old >= 0.25)
                    )
                )
                if iou < self.recent_track_iou and not motor_split_hit and not box_cab_split_hit:
                    continue
                if self.motion_mode == "stop_and_go":
                    if rel_speed >= rel_thr:
                        continue
                    # Defer ambiguous slow overlap with a truck/bus instead of permanent suppress.
                    uncertain_vel = (
                        self._age.get(tid, 0) < 2
                        or (math.hypot(vx, vy) < 1.0 and math.hypot(ovx, ovy) < 1.0)
                    )
                    if (is_heavy_label(old_lbl) or old_lbl in self.truck_labels) and iou < 0.50 and uncertain_vel:
                        deferred = True
                        continue
                return (zj, old_tid), False
        return None, deferred

    def _match_vanished_track(self, zi: int, tid: int, group: str,
                              bbox: Tuple[float, float, float, float],
                              pt: Tuple[float, float], live: set,
                              now: float) -> Optional[Tuple[int, int]]:
        """Suppress re-ID continuations matching a vanished counted track's projected bbox."""
        x1, y1, x2, y2 = bbox
        area_new = max(0.0, x2 - x1) * max(0.0, y2 - y1)
        born = self._born_frame.get(tid)
        birth_c = self._birth_centroid.get(tid)
        last_c = self._last_centroid.get(tid)
        new_move = (
            (last_c[0] - birth_c[0], last_c[1] - birth_c[1])
            if (birth_c is not None and last_c is not None)
            else None
        )
        for zj in self._dedup_zone_indices(zi):
            recent = self._recent_counted_tracks[zj]
            for old in [o for o, ent in recent.items()
                        if now - ent["t"] > self.recent_track_ttl_sec]:
                recent.pop(old, None)
            for old, ent in recent.items():
                if old == tid or old in live or ent["group"] != group:
                    continue
                if born is not None and born < ent["frame_idx"]:
                    continue
                missed = max(0, self._frame_idx - ent["frame_idx"])
                ox1, oy1, ox2, oy2 = ent["bbox"]
                candidates = [(ent["vx"] * missed, ent["vy"] * missed, 0.0)]
                dt_t = max(0.0, now - ent["t"])
                vxs = ent.get("vx_sec", 0.0)
                vys = ent.get("vy_sec", 0.0)
                if 0.15 < dt_t <= self.recent_track_ttl_sec and math.hypot(vxs, vys) > 20.0:
                    opposite = (
                        new_move is not None
                        and math.hypot(new_move[0], new_move[1]) >= 8.0
                        and (new_move[0] * vxs + new_move[1] * vys) < 0.0
                    )
                    if not opposite:
                        eff_dt = min(dt_t, 2.0)
                        pad = 0.20 * max(ox2 - ox1, oy2 - oy1) if dt_t >= 0.35 else 0.0
                        candidates.append((vxs * eff_dt, vys * eff_dt, pad))
                for dx, dy, pad in candidates:
                    px1, py1, px2, py2 = ox1 + dx - pad, oy1 + dy - pad, ox2 + dx + pad, oy2 + dy + pad
                    if px1 <= pt[0] <= px2 and py1 <= pt[1] <= py2:
                        return (zj, old)
                    ix1, iy1 = max(x1, px1), max(y1, py1)
                    ix2, iy2 = min(x2, px2), min(y2, py2)
                    inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
                    if inter > 0.0:
                        area_old = max(0.0, px2 - px1) * max(0.0, py2 - py1)
                        if (
                            inter / max(area_new + area_old - inter, 1e-6) >= self.recent_track_iou
                            or inter / max(area_new, 1e-6) >= 0.55
                            or inter / max(area_old, 1e-6) >= 0.55
                        ):
                            return (zj, old)
        return None

    def _ghost_ttl_for(self, tid: int) -> int:
        if tid in self._occluded_by_truck:
            return int(round(self.ghost_ttl_frames * self.occlusion_ghost_ttl_mult))
        return self.ghost_ttl_frames

    def _match_ghost(self, zi: int, tid: int, live: set) -> Optional[Tuple[int, int]]:
        """Nearest unclaimed ghost that `tid` may inherit across eligible zones."""
        born = self._born_frame.get(tid)
        birth = self._birth_centroid.get(tid)
        born_t = self._born_t.get(tid)
        if born is None or birth is None:
            return None
        new_is_motor = (self._resolved_class(tid, -1) == self.MOTOR_CLS)
        motor_label = self._label(self.MOTOR_CLS)
        new_box = self._last_box.get(tid)
        new_dim = max(new_box[2] - new_box[0], new_box[3] - new_box[1]) if new_box else 0.0
        best, best_d2 = None, float("inf")
        for zj in self._dedup_zone_indices(zi):
            ghosts = self._zone_ghost[zj]
            if not ghosts:
                continue
            for old, (ox, oy) in ghosts.items():
                if old == tid or old in live:
                    continue
                gap = born - self._last_seen_frame.get(old, born)
                ttl = self._ghost_ttl_for(old)
                if not 1 <= gap <= ttl:
                    continue
                old_lbl = self.counted_id_class[zj].get(old)
                old_is_motor = (old_lbl == motor_label if old_lbl is not None
                                else self._resolved_class(old, -1) == self.MOTOR_CLS)
                if new_is_motor != old_is_motor:
                    continue
                if new_is_motor:
                    radius = self.ghost_radius_px
                else:
                    old_box = self._last_box.get(old)
                    old_dim = max(old_box[2] - old_box[0], old_box[3] - old_box[1]) if old_box else 0.0
                    radius = max(self.ghost_radius_px, 0.65 * max(old_dim, new_dim))
                vx, vy = self._vel.get(old, (0.0, 0.0))
                new_last = self._last_centroid.get(tid)
                if new_last is not None:
                    ndx = new_last[0] - birth[0]
                    ndy = new_last[1] - birth[1]
                    if math.hypot(ndx, ndy) >= 8.0 and math.hypot(vx, vy) >= 1.0:
                        if ndx * vx + ndy * vy < 0.0:
                            continue
                px, py = ox + vx * gap, oy + vy * gap
                d2_last = (birth[0] - ox) ** 2 + (birth[1] - oy) ** 2
                d2_pred = (birth[0] - px) ** 2 + (birth[1] - py) ** 2
                d2 = min(d2_last, d2_pred)
                old_t = self._last_seen_t.get(old)
                old_vs = self._vel_sec.get(old)
                if born_t is not None and old_t is not None and old_vs is not None:
                    dt_t = max(0.0, born_t - old_t)
                    if 0.15 < dt_t <= 2.5 and math.hypot(old_vs[0], old_vs[1]) > 20.0:
                        tpx = ox + old_vs[0] * dt_t
                        tpy = oy + old_vs[1] * dt_t
                        d2 = min(d2, (birth[0] - tpx) ** 2 + (birth[1] - tpy) ** 2)
                        if dt_t >= 0.35:
                            radius = max(radius, self.ghost_radius_px * 1.6)
                if d2 <= radius ** 2 and d2 < best_d2:
                    best, best_d2 = (zj, old), d2
        return best

    def _handover(self, zi: int, old: int, new: int,
                  count_as_suppressed: bool = False) -> None:
        """Move `old`'s counted latch and class state onto `new`, then retire
        the ghost. Same physical vehicle, so `total` and the class buckets do
        not move — only the id that owns the existing count changes."""
        label = self.counted_id_class[zi].pop(old, None)
        self._zone_ghost[zi].pop(old, None)   # consume: never claimed twice
        self._counted[zi].add(new)
        self._counted_track_zone[new] = zi
        if label is not None:
            self.counted_id_class[zi][new] = label
            if label == self._label(self.CAR_CLS):
                self._car_lock_latched.add(new)
        if old in self._car_lock_latched:
            self._car_lock_latched.add(new)
        if old in self._truck_lock_latched:
            self._truck_lock_latched.add(new)
            self._car_lock_latched.discard(new)
        if old in self._heavy_reattrib_flipped:
            self._heavy_reattrib_flipped.add(new)
        if old in self._heavy_subclass_streak:
            s_cls, s_cnt = self._heavy_subclass_streak[old]
            cur = self._heavy_subclass_streak.get(new)
            if cur is None:
                self._heavy_subclass_streak[new] = (s_cls, s_cnt)
            elif cur[0] == s_cls:
                self._heavy_subclass_streak[new] = (s_cls, max(cur[1], s_cnt))
        if old in self._truck_frames:
            self._truck_frames[new] = self._truck_frames.get(new, 0) + self._truck_frames[old]
        if old in self._consec_valid_truck:
            self._consec_valid_truck[new] = max(
                self._consec_valid_truck.get(new, 0), self._consec_valid_truck[old]
            )
        if old in self._consec_fast_truck:
            self._consec_fast_truck[new] = max(
                self._consec_fast_truck.get(new, 0), self._consec_fast_truck[old]
            )
        prev_ent = self._recent_counted_tracks[zi].pop(old, None)
        if new in self._last_box and self._last_now is not None:
            grp = self._class_group(label) if label is not None else (prev_ent["group"] if prev_ent else "non_motor")
            self._record_counted_track(zi, new, grp, self._last_box[new], self._last_now)
        if old in self._peak_truck_area:
            self._peak_truck_area[new] = max(
                self._peak_truck_area.get(new, 0.0), self._peak_truck_area[old]
            )
        if old in self._last_area:
            self._last_area.setdefault(new, self._last_area[old])
        if old in self._last_truck_cls:
            self._last_truck_cls.setdefault(new, self._last_truck_cls[old])
        # Class history carries over (oldest entries drop first) so the vote,
        # motor/car inertia and _reattribute keep working on the new id.
        oh = self.class_hist.get(old)
        if oh:
            own = list(self.class_hist.get(new) or ())
            nh = self.class_hist.setdefault(new, deque(maxlen=self.class_window))
            nh.clear()
            nh.extend(list(oh) + own)
        if old in self._first_cls:      # keeps _car_locked truthful
            self._first_cls[new] = list(self._first_cls[old])
        if old in self._start:          # keeps the displacement anchor
            self._start[new] = self._start[old]
        if old in self._last_valid_dir:
            self._last_valid_dir.setdefault(new, self._last_valid_dir[old])
        oh_pos = self._pos_hist.get(old)
        if oh_pos:
            own_pos = list(self._pos_hist.get(new) or ())
            self._pos_hist[new] = deque(
                list(oh_pos) + own_pos, maxlen=self._pos_hist_maxlen()
            )
        if old in self._birth_box:
            self._birth_box.setdefault(new, self._birth_box[old])
        if old in self._birth_area:
            self._birth_area.setdefault(new, self._birth_area[old])
        if old in self._birth_y:
            self._birth_y.setdefault(new, self._birth_y[old])
        if old in self._counted_area:
            self._counted_area.setdefault(new, self._counted_area[old])
        if old in self._frames_since_in_zone:
            self._frames_since_in_zone.setdefault(new, self._frames_since_in_zone[old])
        if old in self._occluded_by_truck:
            self._occluded_by_truck.add(new)
        if old in self._was_stationary:
            self._was_stationary.add(new)
        if old in self._cabin_deferred_tids:
            self._cabin_deferred_tids.add(new)
        if old in self._motion_state and self._motion_state.get(new, "unknown") == "unknown":
            self._motion_state[new] = self._motion_state[old]
            if old in self._stop_streak:
                self._stop_streak[new] = self._stop_streak[old]
            if old in self._stop_anchor:
                self._stop_anchor[new] = self._stop_anchor[old]
            if old in self._resume_streak:
                self._resume_streak[new] = self._resume_streak[old]
        self._age[new] = self._age.get(new, 0) + self._age.get(old, 0)
        if count_as_suppressed:
            self.suppressed += 1
        else:
            self.ghost_handovers += 1

    def _record_stationary_lock(
        self,
        zi: int,
        tid: int,
        bbox: Tuple[float, float, float, float],
        group: str,
        label: str,
    ) -> None:
        locks = self._stationary_locks[zi]
        if tid not in locks and len(locks) >= self.MAX_STATIONARY_LOCKS_PER_ZONE:
            oldest = min(locks, key=lambda k: locks[k]["last_alive_frame"])
            locks.pop(oldest, None)
        locks[tid] = {
            "bbox": bbox,
            "group": group,
            "label": label,
            "last_alive_frame": self._frame_idx,
            "last_seen_frame": self._frame_idx,
        }

    def _refresh_stationary_locks(
        self,
        live: set,
        live_boxes: Dict[int, Tuple[float, float, float, float]],
    ) -> None:
        if self.motion_mode != "stop_and_go":
            return
        det_boxes = list(live_boxes.values())
        for locks in self._stationary_locks:
            for old_tid in list(locks):
                lock = locks[old_tid]
                if old_tid in live:
                    cur_box = live_boxes[old_tid]
                    state = self._motion_state.get(old_tid)
                    if state == "stationary":
                        lock["bbox"] = cur_box
                        lock["last_alive_frame"] = self._frame_idx
                        lock["last_seen_frame"] = self._frame_idx
                    elif state == "moving" and _bbox_iou(cur_box, lock["bbox"]) < self.stationary_lock_iou:
                        locks.pop(old_tid, None)
                else:
                    if any(_bbox_iou(b, lock["bbox"]) >= self.stationary_lock_iou for b in det_boxes):
                        lock["last_alive_frame"] = self._frame_idx
                    elif self._frame_idx - lock["last_alive_frame"] > self.stationary_lock_clear_frames:
                        locks.pop(old_tid, None)

    def _match_stationary_lock(
        self,
        zi: int,
        tid: int,
        group: str,
        pt: Tuple[float, float],
        live: set,
    ) -> Optional[Tuple[int, int]]:
        born = self._born_frame.get(tid)
        if born is None:
            return None
        birth_pt = self._birth_centroid.get(tid, pt)
        birth_box = self._birth_box.get(tid)
        for zj in self._dedup_zone_indices(zi):
            locks = self._stationary_locks[zj]
            if not locks:
                continue
            for old_tid, lock in locks.items():
                if old_tid == tid or old_tid in live or lock["group"] != group:
                    continue
                if born <= lock["last_seen_frame"]:
                    continue
                bx1, by1, bx2, by2 = lock["bbox"]
                inside_lock = (bx1 <= birth_pt[0] <= bx2 and by1 <= birth_pt[1] <= by2)
                iou_match = (
                    birth_box is not None
                    and _bbox_iou(birth_box, lock["bbox"]) >= self.stationary_lock_iou
                )
                if inside_lock or iou_match:
                    return (zj, old_tid)
        return None

    def _resolve_direction_vector(
        self,
        tid: int,
        pt: Tuple[float, float],
        sx: float,
        sy: float,
        zi: int,
        lin_scale: float,
        still_escaped: bool = False,
    ) -> Tuple[bool, float, float]:
        if self.motion_mode == "stop_and_go" and tid in self._stop_anchor:
            ax, ay = self._stop_anchor[tid]
            dir_dx, dir_dy = pt[0] - ax, pt[1] - ay
        else:
            dir_dx, dir_dy = pt[0] - sx, pt[1] - sy
            if still_escaped and math.hypot(dir_dx, dir_dy) <= 1e-9 and tid in self._last_valid_dir:
                dir_dx, dir_dy = self._last_valid_dir[tid]
        if self._is_direction_allowed(dir_dx, dir_dy, zi):
            return True, dir_dx, dir_dy
        if self.motion_mode == "stop_and_go":
            hist = self._pos_hist.get(tid)
            if hist and len(hist) >= 2:
                wx = pt[0] - hist[0][0]
                wy = pt[1] - hist[0][1]
                if math.hypot(wx, wy) >= self._min_disp_px * lin_scale:
                    if self._is_direction_allowed(wx, wy, zi):
                        return True, wx, wy
        return False, dir_dx, dir_dy

    def _find_overtake_zone(
        self,
        tid: int,
        pt: Tuple[float, float],
        fallback_dx: float,
        fallback_dy: float,
        rejected_zis: set,
        lin_scale: float,
        contours: List[np.ndarray],
    ) -> Optional[int]:
        dx, dy = fallback_dx, fallback_dy
        hist = self._pos_hist.get(tid)
        if hist and len(hist) >= 2:
            wx = pt[0] - hist[0][0]
            wy = pt[1] - hist[0][1]
            if math.hypot(wx, wy) >= self._min_disp_px * lin_scale:
                dx, dy = wx, wy
        norm = math.hypot(dx, dy)
        if norm <= 1e-9:
            return None
        ux, uy = dx / norm, dy / norm
        ov_cos_thr = math.cos(math.radians(self.overtake_max_angle_deg))
        best_zj = None
        best_score = None
        for zj, contour in enumerate(contours):
            if zj in rejected_zis or tid in self._counted[zj]:
                continue
            target_dirs, cos_thr = self._zone_direction_spec(zj)
            if not target_dirs:
                continue
            cos_align = max(ux * vx + uy * vy for vx, vy in target_dirs)
            if cos_align < max(cos_thr, ov_cos_thr):
                continue
            dist_to_poly = max(0.0, -float(cv2.pointPolygonTest(contour, pt, True)))
            if self.overtake_max_dist_px is not None and dist_to_poly > self.overtake_max_dist_px * lin_scale:
                continue
            score = (cos_align, -dist_to_poly)
            if best_score is None or score > best_score:
                best_score = score
                best_zj = zj
        return best_zj

    def _handle_counted_in_zone(
        self,
        zi: int,
        tid: int,
        cls: int,
        conf: float,
        pt: Tuple[float, float],
        bbox: Tuple[float, float, float, float],
        in_zone: bool,
        now: float,
        events: list,
    ) -> None:
        if tid not in self.counted_id_class[zi]:
            return
        if not in_zone:
            gap = self._frames_since_in_zone.get(tid, 0) + 1
            self._frames_since_in_zone[tid] = gap
            c_area = self._counted_area.get(tid, 0.0)
            cur_area = max(0.0, (bbox[2] - bbox[0]) * (bbox[3] - bbox[1]))
            if gap <= 30 and c_area > 0.0 and cur_area > 1.25 * c_area:
                re = self._reattribute(
                    zi, tid, self._resolved_class(tid, cls), conf, pt[0], pt[1], now
                )
                if re is not None:
                    events.append(re)
            return
        self._frames_since_in_zone[tid] = 0
        self._zone_ghost[zi][tid] = pt
        re = self._reattribute(
            zi, tid, self._resolved_class(tid, cls), conf, pt[0], pt[1], now
        )
        if re is not None:
            events.append(re)
        label = self.counted_id_class[zi][tid]
        group = self._class_group(label)
        self._record_counted_track(zi, tid, group, bbox, now)
        if self.motion_mode == "stop_and_go":
            state = self._motion_state.get(tid)
            if state == "stationary":
                self._record_stationary_lock(zi, tid, bbox, group, label)
            elif state == "moving" and tid in self._stationary_locks[zi]:
                if _bbox_iou(bbox, self._stationary_locks[zi][tid]["bbox"]) < self.stationary_lock_iou:
                    self._stationary_locks[zi].pop(tid, None)

    def _try_accept_count(
        self,
        zi: int,
        i: int,
        tid: int,
        cls: int,
        conf: float,
        pt: Tuple[float, float],
        bbox: Tuple[float, float, float, float],
        sx: float,
        sy: float,
        lin_scale: float,
        live: set,
        live_boxes: Dict[int, Tuple[float, float, float, float]],
        now: float,
        dets: sv.Detections,
        truck_boxes: list,
        flags,
        car_demoted,
        ghost: Optional[Tuple[int, int]],
        events: list,
    ) -> str:
        vote = self._resolved_class(tid, cls)
        cabin_box = (
            vote == self.CAR_CLS
            or (car_demoted is not None and bool(car_demoted[i]))
        )
        if cabin_box and truck_boxes and not (flags is not None and bool(flags[i])):
            if self.motion_mode == "stop_and_go":
                cvx, cvy = self._vel.get(tid, (0.0, 0.0))
                rel_thr = self.cabin_rel_speed_px * lin_scale
                other_trucks = [
                    box for j, box, t_tid in truck_boxes
                    if j != i and math.hypot(
                        cvx - self._vel.get(t_tid, (0.0, 0.0))[0],
                        cvy - self._vel.get(t_tid, (0.0, 0.0))[1],
                    ) < rel_thr
                ]
            else:
                other_trucks = [box for j, box, _ in truck_boxes if j != i]
            if other_trucks and self._inside_truck(
                dets.xyxy[i], other_trucks, self.cabin_iou, self.cabin_area_ratio
            ):
                if self.motion_mode == "stop_and_go":
                    if tid not in self._cabin_deferred_tids:
                        self._cabin_deferred_tids.add(tid)
                        self.suppressed_cabin += 1
                    return "deferred"
                self._counted[zi].add(tid)
                self._counted_track_zone[tid] = zi
                self.suppressed_cabin += 1
                return "suppressed"

        if self.motion_mode == "stop_and_go":
            trusted = self._age[tid] >= self.STABLE_FRAMES and (
                conf >= self.STABLE_CONF
                or (
                    self._motion_state.get(tid) == "moving"
                    and math.hypot(pt[0] - sx, pt[1] - sy) >= self.resume_displacement_px * lin_scale
                )
            )
        else:
            trusted = self._age[tid] >= self.STABLE_FRAMES and conf >= self.STABLE_CONF
        if not trusted and self._is_jitter_duplicate(zi, pt, now):
            if self.motion_mode == "stop_and_go":
                return "deferred"
            self._counted[zi].add(tid)
            self._counted_track_zone[tid] = zi
            self.suppressed += 1
            for old in [
                o for o, (ox, oy) in self._zone_ghost[zi].items()
                if (ox - pt[0]) ** 2 + (oy - pt[1]) ** 2 <= self.dedup_r2
            ]:
                self._zone_ghost[zi].pop(old, None)
            return "suppressed"

        if ghost is not None:
            self._handover(ghost[0], ghost[1], tid)
            return "handover"

        group = self._class_group(vote)
        live_hit, live_deferred = self._match_live_counted_overlap(
            zi, tid, group, bbox, live, live_boxes, lin_scale
        )
        if live_deferred:
            return "deferred"
        if live_hit is not None:
            self._counted[live_hit[0]].add(tid)
            self._counted_track_zone[tid] = live_hit[0]
            self.suppressed += 1
            return "suppressed"

        dup_old = self._match_vanished_track(zi, tid, group, bbox, pt, live, now)
        if dup_old is not None:
            self._handover(dup_old[0], dup_old[1], tid, count_as_suppressed=True)
            return "handover"

        self._counted[zi].add(tid)
        self._counted_track_zone[tid] = zi
        label = self._label(vote)
        self.counted_id_class[zi][tid] = label
        self._zone_ghost[zi][tid] = pt
        self._counted_area[tid] = max(0.0, (bbox[2] - bbox[0]) * (bbox[3] - bbox[1]))
        self._frames_since_in_zone[tid] = 0
        self._recent[zi].append((now, pt[0], pt[1]))
        self._record_counted_track(zi, tid, group, bbox, now)
        self.total += 1
        self.total_by_class[label] += 1
        meta = self._zone_meta_for(zi)
        zname = meta["name"]
        dkey = _dir_bucket_key(label)
        db = self.counts_by_direction.setdefault(zname, {"motor": 0, "mobil": 0, "bus": 0, "truk": 0})
        if dkey in db:
            db[dkey] += 1
        events.append({
            "zone": zi,
            "zone_id": meta["id"],
            "zone_name": zname,
            "zone_direction": meta["direction"],
            "track_id": tid,
            "class_id": vote,
            "class_name": label,
            "confidence": conf,
            "cx": pt[0],
            "cy": pt[1],
            "t": now,
            "was_stationary": tid in self._was_stationary,
        })
        return "accepted"

    def _prune_stale_tracks(self) -> None:
        """Drop expired ghosts/recent tracks and prune stale track state every 100 frames."""
        with self._zone_lock:
            for ghosts in self._zone_ghost:
                for old in [
                    o for o in ghosts
                    if self._last_seen_frame.get(o, 0) < self._frame_idx - self._ghost_ttl_for(o)
                ]:
                    ghosts.pop(old, None)
            if self._last_now is not None:
                for recent in self._recent_counted_tracks:
                    for old in [o for o, ent in recent.items()
                                if self._last_now - ent["t"] > self.recent_track_ttl_sec]:
                        recent.pop(old, None)
            for locks in self._stationary_locks:
                for old_tid in [
                    o for o, lock in locks.items()
                    if self._frame_idx - lock["last_alive_frame"] > self.stationary_lock_clear_frames
                ]:
                    locks.pop(old_tid, None)
            if self._frame_idx % 100 != 0:
                return
            max_ghost_ttl = int(round(self.ghost_ttl_frames * self.occlusion_ghost_ttl_mult))
            stale_cutoff = self._frame_idx - max(self.max_stale_frames, max_ghost_ttl * 3)
            stale_tids = [tid for tid, last_seen in self._last_seen_frame.items()
                          if last_seen < stale_cutoff]
            for tid in stale_tids:
                self.class_hist.pop(tid, None)
                self.trails.pop(tid, None)
                self._prev.pop(tid, None)
                self._vel.pop(tid, None)
                self._vel_sec.pop(tid, None)
                self._last_valid_dir.pop(tid, None)
                self._last_box.pop(tid, None)
                self._start.pop(tid, None)
                self._first_cls.pop(tid, None)
                self._car_lock_latched.discard(tid)
                self._truck_lock_latched.discard(tid)
                self._truck_frames.pop(tid, None)
                self._consec_valid_truck.pop(tid, None)
                self._consec_fast_truck.pop(tid, None)
                self._peak_truck_area.pop(tid, None)
                self._last_area.pop(tid, None)
                self._last_truck_cls.pop(tid, None)
                self._heavy_subclass_streak.pop(tid, None)
                self._heavy_reattrib_flipped.discard(tid)
                self._zone_still.pop(tid, None)
                self._age.pop(tid, None)
                self._missing.pop(tid, None)
                self._born_frame.pop(tid, None)
                self._born_t.pop(tid, None)
                self._birth_centroid.pop(tid, None)
                self._birth_box.pop(tid, None)
                self._birth_area.pop(tid, None)
                self._birth_y.pop(tid, None)
                self._counted_area.pop(tid, None)
                self._frames_since_in_zone.pop(tid, None)
                self._occluded_by_truck.discard(tid)
                self._last_seen_frame.pop(tid, None)
                self._last_seen_t.pop(tid, None)
                self._last_centroid.pop(tid, None)
                self._pos_hist.pop(tid, None)
                self._motion_state.pop(tid, None)
                self._stop_streak.pop(tid, None)
                self._stop_anchor.pop(tid, None)
                self._was_stationary.discard(tid)
                self._resume_streak.pop(tid, None)
                self._cabin_deferred_tids.discard(tid)
                self._counted_track_zone.pop(tid, None)
                for zi in range(len(self.zones)):
                    self._counted[zi].discard(tid)
                    self.counted_id_class[zi].pop(tid, None)
                    self._zone_ghost[zi].pop(tid, None)
                    self._recent_counted_tracks[zi].pop(tid, None)

    def update(self, dets: sv.Detections, now: Optional[float] = None,
               freeze: bool = False) -> List[dict]:
        """Return count events registered this frame:
        {zone, track_id, class_id, class_name, confidence, cx, cy, t}.
        freeze=True (stream jitter grace): keep debug state current but do
        not register counts while the tracker re-stabilizes its ids."""
        with self._zone_lock:
            return self._update_locked(dets, now=now, freeze=freeze)

    def _update_locked(self, dets: sv.Detections, now: Optional[float] = None,
                       freeze: bool = False) -> List[dict]:
        if now is None:
            now = time.monotonic()
        self._last_now = now
        self.n_frames += 1
        self._frame_idx += 1   # counts empty frames too: occlusion gaps are frames
        events = []
        if len(dets) == 0 or dets.tracker_id is None:
            self._prune_stale_tracks()
            return events
        cents = centroids(dets.xyxy)
        tids = dets.tracker_id.astype(int)
        live = set(int(t) for t in tids)
        polys, contours = self._ensure_zone_geometry_cache()
        # truck/bus boxes this frame, for cabin suppression (raw class: a truck
        # flickering to car for one frame is rare and cheap to miss)
        truck_boxes = ([(j, dets.xyxy[j], int(tids[j])) for j in range(len(dets))
                        if int(dets.class_id[j]) in self.TRUCK_CLS]
                       if dets.class_id is not None else [])
        # Rows the detector demoted truck->car by size (detector.py) carry a
        # flag in Detections.data. A demoted pickup shown as class 2 would
        # otherwise be swallowed by the cabin filter if another truck box
        # overlaps it — but it is a whole vehicle, never a truck cabin.
        flags = dets.data.get("reclassified") if dets.data else None
        if flags is None or len(flags) != len(dets):
            flags = None
        # Rows the detector demoted car->motor by size (detector.py) keep
        # their cabin candidacy: a small car box inside a truck box is the
        # truck cabin even after the sweep relabels it a motorcycle.
        car_demoted = dets.data.get("demoted_car") if dets.data else None
        if car_demoted is None or len(car_demoted) != len(dets):
            car_demoted = None
        persp_trucks = dets.data.get("perspective_truck") if dets.data else None
        if persp_trucks is None or len(persp_trucks) != len(dets):
            persp_trucks = None
        eff_areas = dets.data.get("effective_truck_min_area") if dets.data else None
        if eff_areas is None or len(eff_areas) != len(dets):
            eff_areas = None
        eff_heights = dets.data.get("effective_truck_min_height") if dets.data else None
        if eff_heights is None or len(eff_heights) != len(dets):
            eff_heights = None
        eff_bus_areas = dets.data.get("effective_bus_min_area") if dets.data else None
        if eff_bus_areas is None or len(eff_bus_areas) != len(dets):
            eff_bus_areas = None
        eff_bus_heights = dets.data.get("effective_bus_min_height") if dets.data else None
        if eff_bus_heights is None or len(eff_bus_heights) != len(dets):
            eff_bus_heights = None

        live_boxes: Dict[int, Tuple[float, float, float, float]] = {}
        det_geom = []
        for i in range(len(dets)):
            tid = int(tids[i])
            cls = int(dets.class_id[i]) if dets.class_id is not None else -1
            w_box = max(0.0, float(dets.xyxy[i][2] - dets.xyxy[i][0]))
            h_box = max(0.0, float(dets.xyxy[i][3] - dets.xyxy[i][1]))
            area = w_box * h_box
            aspect = w_box / max(h_box, 1e-6)
            pt = (float(cents[i][0]), float(cents[i][1]))
            bbox = (
                float(dets.xyxy[i][0]), float(dets.xyxy[i][1]),
                float(dets.xyxy[i][2]), float(dets.xyxy[i][3]),
            )
            live_boxes[tid] = bbox
            bottom_pt = (float(cents[i][0]), float(dets.xyxy[i][3]))
            conf = float(dets.confidence[i]) if dets.confidence is not None else -1.0
            prev = self._prev.get(tid)
            prev_seen = self._last_seen_frame.get(tid)
            prev_seen_t = self._last_seen_t.get(tid)
            self._prev[tid] = pt
            self._last_box[tid] = bbox
            if prev is not None and prev_seen is not None:
                dt_f = max(1, self._frame_idx - prev_seen)
                step_dx = pt[0] - prev[0]
                step_dy = pt[1] - prev[1]
                self._vel[tid] = (step_dx / dt_f, step_dy / dt_f)
                if prev_seen_t is not None:
                    dt_t = now - prev_seen_t
                    if 0.015 <= dt_t <= 0.35:
                        ivx, ivy = step_dx / dt_t, step_dy / dt_t
                        old_vs = self._vel_sec.get(tid)
                        self._vel_sec[tid] = (
                            (0.5 * old_vs[0] + 0.5 * ivx, 0.5 * old_vs[1] + 0.5 * ivy)
                            if old_vs is not None
                            else (ivx, ivy)
                        )
                if math.hypot(step_dx, step_dy) >= 2.0:
                    self._last_valid_dir[tid] = (step_dx, step_dy)
            else:
                self._vel.setdefault(tid, (0.0, 0.0))
            self._last_area[tid] = area
            # Displacement anchor on the FIRST frame the id appears anywhere in
            # the view, not on zone entry: a fast bike tracked for a frame or
            # two outside the polygon still clears min_displacement_px on the
            # single frame it lands inside, while a roadside pot jittering on
            # the boundary never drifts from its birth centroid.
            self._start.setdefault(tid, pt)
            if tid not in self._born_frame:
                self._born_frame[tid] = self._frame_idx
                self._born_t[tid] = now
                self._birth_centroid[tid] = pt
                self._birth_box[tid] = bbox
                self._birth_area[tid] = area
                self._birth_y[tid] = bottom_pt[1]
            self._last_seen_frame[tid] = self._frame_idx
            self._last_seen_t[tid] = now
            self._last_centroid[tid] = pt
            self._age[tid] = self._age.get(tid, 0) + 1
            lin_scale = self._linear_perspective_scale(bbox[3])
            self._update_track_motion(tid, pt, prev, prev_seen, lin_scale)
            is_reclassified = bool(flags is not None and flags[i])
            is_demoted_car = bool(car_demoted is not None and car_demoted[i])
            is_demoted = is_reclassified or is_demoted_car
            fc = self._first_cls.setdefault(tid, [])
            if len(fc) < 2 and not (is_reclassified and cls == self.CAR_CLS):
                fc.append(cls)
            self._missing.pop(tid, None)
            h = self.class_hist.setdefault(tid, deque(maxlen=self.class_window))
            h.append((cls, conf, area, is_demoted))
            eff_area = (
                float(eff_areas[i]) if eff_areas is not None
                else self._effective_truck_min_area(bottom_pt[1])
            )
            eff_h = (
                float(eff_heights[i]) if eff_heights is not None
                else self._effective_truck_min_height(bottom_pt[1])
            )
            if is_heavy_cls(cls):
                self._last_truck_cls[tid] = cls
                prev_streak = self._heavy_subclass_streak.get(tid)
                if prev_streak is not None and prev_streak[0] == cls:
                    self._heavy_subclass_streak[tid] = (cls, prev_streak[1] + 1)
                else:
                    self._heavy_subclass_streak[tid] = (cls, 1)
                self._truck_frames[tid] = self._truck_frames.get(tid, 0) + 1
                self._peak_truck_area[tid] = max(self._peak_truck_area.get(tid, 0.0), area)
                if cls == self.BUS_CLS:
                    base_bus_area = (
                        self.truck_min_area * DEFAULT_BUS_MIN_AREA_RATIO
                        if self.bus_min_area is None else self.bus_min_area
                    )
                    ea = (
                        float(eff_bus_areas[i]) if eff_bus_areas is not None
                        else base_bus_area * self._perspective_scale(bottom_pt[1])
                    )
                    if eff_bus_heights is not None:
                        eh = float(eff_bus_heights[i])
                    else:
                        bus_hr = (
                            self.truck_min_height_ratio * DEFAULT_BUS_MIN_HEIGHT_RATIO_MULT
                            if self.bus_min_height_ratio is None else self.bus_min_height_ratio
                        )
                        eh = (
                            self._frame_height * bus_hr * self._linear_perspective_scale(bottom_pt[1])
                            if bus_hr > 0.0 else 0.0
                        )
                    pa = base_bus_area * 1.25 if self.bus_promote_area is None else self.bus_promote_area
                    max_aspect = self.bus_promote_max_aspect
                else:
                    ea = eff_area
                    eh = eff_h
                    pa = self.truck_promote_area
                    max_aspect = self.truck_promote_max_aspect
                aspect_ok = aspect <= max_aspect
                is_persp = persp_trucks is not None and bool(persp_trucks[i])
                height_ok = (eh <= 0.0 or h_box >= eh)
                is_large = area >= pa and height_ok
                is_valid_truck = aspect_ok and (is_persp or is_large)
                is_fast_truck = (
                    aspect_ok
                    and (is_persp or (persp_trucks is None and ea > 0.0))
                    and ea > 0.0
                    and area >= 1.5 * ea
                    and (eh <= 0.0 or h_box >= 1.2 * eh)
                )
                self._consec_valid_truck[tid] = (
                    self._consec_valid_truck.get(tid, 0) + 1 if is_valid_truck else 0
                )
                self._consec_fast_truck[tid] = (
                    self._consec_fast_truck.get(tid, 0) + 1 if is_fast_truck else 0
                )
                birth_y = self._birth_y.get(tid, bottom_pt[1])
                birth_area = self._birth_area.get(tid, 0.0)
                is_approaching = (
                    birth_area > 0.0
                    and bottom_pt[1] > birth_y
                    and area >= 1.4 * birth_area
                )
                approaching_ok = (
                    is_approaching
                    and self._consec_valid_truck[tid] >= 3
                    and (
                        tid not in self._car_lock_latched
                        or (self._zone_y_mid is not None and birth_y < self._zone_y_mid)
                    )
                )
                confirmed_truck = (
                    approaching_ok
                    or self._consec_valid_truck[tid] >= self.truck_confirm_frames
                    or self._consec_fast_truck[tid] >= self.TRUCK_FAST_TRACK_FRAMES
                )
                if confirmed_truck:
                    self._car_lock_latched.discard(tid)
                    self._truck_lock_latched.add(tid)
            else:
                self._consec_valid_truck[tid] = 0
                self._consec_fast_truck[tid] = 0
                self._heavy_subclass_streak.pop(tid, None)
            if tid not in self._truck_lock_latched and not (is_reclassified and cls == self.CAR_CLS) and (
                (fc and fc[0] == self.CAR_CLS and self._age[tid] >= 2)
                or (
                    not (fc and fc[0] in self.TRUCK_CLS)
                    and sum(1 for e in h if e[0] == self.CAR_CLS and not e[3]) >= self.car_lock_frames
                )
            ):
                self._car_lock_latched.add(tid)
            if tid in self._counted_track_zone and truck_boxes:
                for _, t_box, t_tid in truck_boxes:
                    if t_tid != tid and (
                        _box_ioa(bbox, t_box) > 0.25 or _bbox_iou(bbox, t_box) > 0.10
                    ):
                        self._occluded_by_truck.add(tid)
                        break
            if self.debug:
                tr = self.trails.setdefault(tid, deque(maxlen=self.TRAIL_LEN))
                tr.append(pt)
            det_geom.append((tid, cls, pt, bbox, bottom_pt, conf, prev, lin_scale))

        self._refresh_stationary_locks(live, live_boxes)

        for i, (tid, cls, pt, bbox, bottom_pt, conf, prev, lin_scale) in enumerate(det_geom):
            if freeze or tid < 0 or self._age[tid] < self.min_track_frames:
                continue
            claimed_zi = self._counted_track_zone.get(tid) if self._single_count_per_track else None
            if claimed_zi is not None:
                if 0 <= claimed_zi < len(contours):
                    in_any_zone = any(
                        cv2.pointPolygonTest(c, pt, False) >= 0
                        or cv2.pointPolygonTest(c, bottom_pt, False) >= 0
                        for c in contours
                    )
                    self._handle_counted_in_zone(
                        claimed_zi, tid, cls, conf, pt, bbox, in_any_zone, now, events
                    )
                continue

            # Adaptive age gate: slow low-confidence tracks need >= max(min_track_frames, 4).
            sx0, sy0 = self._start[tid]
            disp_tid = math.hypot(pt[0] - sx0, pt[1] - sy0)
            min_disp_thr = self._min_disp_px * lin_scale
            if (conf < 0.40 and disp_tid < 2.0 * min_disp_thr
                    and self._age[tid] < max(self.min_track_frames, 4)
                    and not any(tid in self._counted[zi] for zi in range(len(contours)))):
                continue

            dir_rejected = False
            matched = False
            rejected_zis = set()
            overtake_vec = None
            for zi, contour in enumerate(contours):
                in_zone = (cv2.pointPolygonTest(contour, pt, False) >= 0
                           or cv2.pointPolygonTest(contour, bottom_pt, False) >= 0)
                if tid in self._counted[zi]:
                    self._handle_counted_in_zone(
                        zi, tid, cls, conf, pt, bbox, in_zone, now, events
                    )
                    if self._single_count_per_track:
                        matched = True
                        break
                    continue
                if not in_zone and not (prev is not None
                                        and _crosses_polygon(polys[zi], prev, pt)):
                    continue
                if self.motion_mode == "stop_and_go":
                    grp_pre = self._class_group(self._resolved_class(tid, cls))
                    lock_hit = self._match_stationary_lock(zi, tid, grp_pre, pt, live)
                    if lock_hit is not None:
                        l_zi, lock_old = lock_hit
                        lock = self._stationary_locks[l_zi].pop(lock_old)
                        self._handover(l_zi, lock_old, tid, count_as_suppressed=True)
                        self.counted_id_class[l_zi][tid] = lock["label"]
                        if lock["label"] == self._label(self.CAR_CLS):
                            self._car_lock_latched.add(tid)
                        if self._single_count_per_track:
                            matched = True
                            break
                        continue
                # Inherit pre-occlusion displacement/flow anchor locally for this zone check.
                ghost = self._match_ghost(zi, tid, live)
                sx, sy = (
                    self._start[ghost[1]]
                    if (ghost is not None and ghost[1] in self._start)
                    else self._start[tid]
                )
                still_escaped = False
                if self.motion_mode == "stop_and_go":
                    if self._motion_state.get(tid) != "moving":
                        continue
                elif (pt[0] - sx) ** 2 + (pt[1] - sy) ** 2 < self.min_disp2:
                    still = self._zone_still.setdefault(tid, {})
                    still[zi] = still.get(zi, 0) + 1
                    if still[zi] >= self.still_count_frames and conf >= self.still_min_conf:
                        still.pop(zi)
                        still_escaped = True
                    else:
                        continue
                dir_ok, dir_dx, dir_dy = self._resolve_direction_vector(
                    tid, pt, sx, sy, zi, lin_scale, still_escaped=still_escaped
                )
                if not dir_ok:
                    dir_rejected = True
                    rejected_zis.add(zi)
                    overtake_vec = (dir_dx, dir_dy)
                    continue
                outcome = self._try_accept_count(
                    zi, i, tid, cls, conf, pt, bbox, sx, sy, lin_scale,
                    live, live_boxes, now, dets, truck_boxes, flags, car_demoted, ghost, events,
                )
                if outcome == "deferred":
                    continue
                if self._single_count_per_track:
                    matched = True
                    break
            if (self.motion_mode == "stop_and_go"
                    and self.allow_overtake_cross_zone
                    and dir_rejected and not matched
                    and tid not in self._counted_track_zone
                    and overtake_vec is not None):
                ov_dx, ov_dy = overtake_vec
                ov_disp = math.hypot(ov_dx, ov_dy)
                step_ok = (
                    prev is None
                    or ((pt[0] - prev[0]) * ov_dx + (pt[1] - prev[1]) * ov_dy) > 0.0
                )
                if (self._age[tid] >= self.overtake_min_frames
                        and ov_disp >= self._min_disp_px * self.overtake_min_disp_mult * lin_scale
                        and step_ok):
                    best_zj = self._find_overtake_zone(
                        tid, pt, ov_dx, ov_dy,
                        rejected_zis, lin_scale, contours,
                    )
                    if best_zj is not None:
                        grp_ov = self._class_group(self._resolved_class(tid, cls))
                        lock_ov = self._match_stationary_lock(best_zj, tid, grp_ov, pt, live)
                        if lock_ov is not None:
                            l_zi, lock_old = lock_ov
                            lock = self._stationary_locks[l_zi].pop(lock_old)
                            self._handover(l_zi, lock_old, tid, count_as_suppressed=True)
                            self.counted_id_class[l_zi][tid] = lock["label"]
                            if lock["label"] == self._label(self.CAR_CLS):
                                self._car_lock_latched.add(tid)
                            matched = True
                        else:
                            ghost_ov = self._match_ghost(best_zj, tid, live)
                            sx_ov, sy_ov = (
                                self._start[ghost_ov[1]]
                                if (ghost_ov is not None and ghost_ov[1] in self._start)
                                else self._start[tid]
                            )
                            ov_outcome = self._try_accept_count(
                                best_zj, i, tid, cls, conf, pt, bbox, sx_ov, sy_ov,
                                lin_scale, live, live_boxes, now, dets, truck_boxes, flags, car_demoted,
                                ghost_ov, events,
                            )
                            matched = (ov_outcome != "deferred")
                            if ov_outcome == "accepted":
                                self.overtake_count += 1
            if dir_rejected and not matched:
                self.suppressed_direction += 1
        for tid in [t for t in self.class_hist if t not in live]:
            self._missing[tid] = self._missing.get(tid, 0) + 1
            if self._missing[tid] >= self.class_window:
                self.class_hist.pop(tid, None)
                self._missing.pop(tid, None)
        self._prune_stale_tracks()
        return events

    def reset(self) -> None:
        """Zero counts, latches, and the jitter log."""
        with self._zone_lock:
            self.total = 0
            self.suppressed = 0
            self.suppressed_cabin = 0
            self.suppressed_direction = 0
            self.reattributed_count = 0
            self.overtake_count = 0
            self.total_by_class.clear()
            self.counts_by_direction = {
                m["name"]: {"motor": 0, "mobil": 0, "bus": 0, "truk": 0}
                for m in self.zone_meta
            }
            self._counted_track_zone.clear()
            self.class_hist.clear()
            self.trails.clear()
            self._prev.clear()
            self._vel.clear()
            self._vel_sec.clear()
            self._last_valid_dir.clear()
            self._last_box.clear()
            self._start.clear()
            self._first_cls.clear()
            self._car_lock_latched.clear()
            self._truck_lock_latched.clear()
            self._truck_frames.clear()
            self._consec_valid_truck.clear()
            self._consec_fast_truck.clear()
            self._peak_truck_area.clear()
            self._last_area.clear()
            self._last_truck_cls.clear()
            self._heavy_subclass_streak.clear()
            self._heavy_reattrib_flipped.clear()
            self._zone_still.clear()
            self._age.clear()
            self._missing.clear()
            self._born_frame.clear()
            self._born_t.clear()
            self._birth_centroid.clear()
            self._birth_box.clear()
            self._birth_area.clear()
            self._birth_y.clear()
            self._counted_area.clear()
            self._frames_since_in_zone.clear()
            self._occluded_by_truck.clear()
            self._last_seen_frame.clear()
            self._last_seen_t.clear()
            self._last_centroid.clear()
            self._zone_ghost = [dict() for _ in self.zones]
            self._pos_hist.clear()
            self._motion_state.clear()
            self._stop_streak.clear()
            self._stop_anchor.clear()
            self._was_stationary.clear()
            self._resume_streak.clear()
            self._cabin_deferred_tids.clear()
            self._stationary_locks = [dict() for _ in self.zones]
            self._frame_idx = 0
            self.ghost_handovers = 0
            self._counted = [set() for _ in self.zones]
            self.counted_id_class = [dict() for _ in self.zones]
            self._recent = [deque() for _ in self.zones]
            self._recent_counted_tracks = [dict() for _ in self.zones]

    def update_polygon(self, normalized_points, frame_width: int,
                       frame_height: int, zone_index: int = 0,
                       allowed_directions=None,
                       flow_max_angle_deg=None,
                       preserve_zone_attrs: bool = False,
                       zone_id: Optional[str] = None,
                       zone_name: Optional[str] = None,
                       direction: Optional[str] = None,
                       color: Optional[str] = None) -> None:
        """Swap zone `zone_index` for a polygon drawn on the web dashboard.

        `normalized_points` are 0.0-1.0 ratios of the raw frame (the frontend
        letterbox-maps clicks to the video box first), so they scale to any
        stream resolution. Replaces the sv.PolygonZone in place; the latches
        reset so vehicles inside the new polygon re-qualify. Clears per-zone
        direction overrides unless passed explicitly or `preserve_zone_attrs`.
        """
        pts = np.asarray(normalized_points, dtype=np.float64).reshape(-1, 2)
        if pts.shape[0] < 3:
            raise ValueError("polygon needs >= 3 points")
        pixel_pts = pts * [float(frame_width), float(frame_height)]
        with self._zone_lock:
            old_zone = self.zones[zone_index]
            idx = len(self.zones) + zone_index if zone_index < 0 else zone_index
            old_meta = self._zone_meta_for(idx)
            new_zone = sv.PolygonZone(polygon=pixel_pts.astype(np.float32))
            if preserve_zone_attrs:
                ad = getattr(old_zone, "allowed_directions", None)
                if ad is None and 0 <= idx < len(self._zone_allowed_directions):
                    ad = self._zone_allowed_directions[idx]
                ang = getattr(old_zone, "flow_max_angle_deg", None)
                if ang is None and 0 <= idx < len(self._zone_flow_max_angle_deg):
                    ang = self._zone_flow_max_angle_deg[idx]
                zid = zone_id or old_meta["id"]
                zname = zone_name or old_meta["name"]
                zdir = direction or old_meta["direction"]
                zcolor = color or old_meta["color"]
            else:
                ad = allowed_directions
                ang = flow_max_angle_deg
                zid = zone_id or old_meta["id"]
                zname = zone_name or old_meta["name"]
                zdir = direction or old_meta["direction"]
                zcolor = color or old_meta["color"]
            if ad is not None:
                _normalize_directions(ad)
                new_zone.allowed_directions = ad
            if ang is not None:
                new_zone.flow_max_angle_deg = ang
            new_zone.zone_id = zid
            new_zone.zone_name = zname
            new_zone.direction = zdir
            new_zone.color = zcolor
            self.zones[zone_index] = new_zone
            if 0 <= idx < len(self.zone_meta):
                self.zone_meta[idx] = {"id": zid, "name": zname, "direction": zdir, "color": zcolor}
            self.counts_by_direction.setdefault(zname, {"motor": 0, "mobil": 0, "bus": 0, "truk": 0})
            if 0 <= idx < len(self._zone_allowed_directions):
                self._zone_allowed_directions[idx] = ad
            if 0 <= idx < len(self._zone_flow_max_angle_deg):
                self._zone_flow_max_angle_deg[idx] = ang
            self._single_count_per_track = self._compute_single_count_per_track()
            self._refresh_zone_y_bounds()
            self._rebuild_zone_geometry_cache()
            self._rebuild_direction_cache()
            self._counted = [set() for _ in self.zones]
            self.counted_id_class = [dict() for _ in self.zones]
            self._counted_track_zone.clear()
            self._recent = [deque() for _ in self.zones]
            self._zone_ghost = [dict() for _ in self.zones]
            self._stationary_locks = [dict() for _ in self.zones]
            self._recent_counted_tracks = [dict() for _ in self.zones]   # latches are gone

    def set_zones(self, zones: List[Union[sv.PolygonZone, dict, list]]) -> None:
        """Replace all zone polygons in place while preserving counts and active tracks."""
        new_zones: List[sv.PolygonZone] = []
        new_meta: List[dict] = []
        new_ads = []
        new_angs = []
        zone_list = list(zones or [])
        for idx, z in enumerate(zone_list):
            pz, meta, ad, ang = _parse_zone_entry(z, idx, len(zone_list))
            new_zones.append(pz)
            new_meta.append(meta)
            new_ads.append(ad)
            new_angs.append(ang)
        with self._zone_lock:
            self.zones = new_zones
            self.zone_meta = new_meta
            self._zone_allowed_directions = new_ads
            self._zone_flow_max_angle_deg = new_angs
            for meta in new_meta:
                self.counts_by_direction.setdefault(meta["name"], {"motor": 0, "mobil": 0, "bus": 0, "truk": 0})
            self._single_count_per_track = self._compute_single_count_per_track()
            self._refresh_zone_y_bounds()
            self._rebuild_zone_geometry_cache()
            self._rebuild_direction_cache()
            self._counted = [set() for _ in self.zones]
            self.counted_id_class = [dict() for _ in self.zones]
            self._counted_track_zone.clear()
            self._recent = [deque() for _ in self.zones]
            self._zone_ghost = [dict() for _ in self.zones]
            self._stationary_locks = [dict() for _ in self.zones]
            self._recent_counted_tracks = [dict() for _ in self.zones]

    def draw_zones(self, frame: np.ndarray) -> np.ndarray:
        """Draw each polygon in its configured color with a readable name badge."""
        with self._zone_lock:
            zones_copy = list(self.zones)
            meta_copy = [dict(m) for m in self.zone_meta]
        h, w = frame.shape[:2]
        for zi, zone in enumerate(zones_copy):
            meta = meta_copy[zi] if zi < len(meta_copy) else {}
            bgr = _hex_to_bgr(meta.get("color") or getattr(zone, "color", None))
            pts = np.asarray(zone.polygon, dtype=np.int32).reshape(-1, 2)
            if len(pts) >= 3:
                cv2.polylines(frame, [pts.reshape(-1, 1, 2)], True, bgr, 2, cv2.LINE_AA)
            for p in pts:
                cv2.circle(frame, (int(p[0]), int(p[1])), 5, bgr, -1)
            label = str(meta.get("name") or getattr(zone, "zone_name", "") or "").strip()
            if label and len(pts) > 0:
                min_x = max(4, min(w - 20, int(np.min(pts[:, 0]))))
                min_y = max(24, min(h - 6, int(np.min(pts[:, 1])) + 22))
                font = cv2.FONT_HERSHEY_SIMPLEX
                scale = 0.55
                (tw, th), _ = cv2.getTextSize(label, font, scale, 1)
                x1 = min_x
                y1 = max(2, min_y - th - 8)
                x2 = min(w - 2, x1 + tw + 14)
                y2 = min(h - 2, y1 + th + 10)
                cv2.rectangle(frame, (x1, y1), (x2, y2), (20, 20, 20), -1)
                cv2.rectangle(frame, (x1, y1), (x1 + 4, y2), bgr, -1)
                cv2.putText(frame, label, (x1 + 8, y2 - 5),
                            font, scale, (255, 255, 255), 1, cv2.LINE_AA)
        return frame
