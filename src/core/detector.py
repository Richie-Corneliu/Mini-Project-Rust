"""RT-DETR inference + cross-class NMS. No tracking, no counting here."""
from __future__ import annotations

import logging
import math
from typing import List, Optional, Sequence, Tuple, Union

import cv2
import numpy as np
import supervision as sv
from pathlib import Path

log = logging.getLogger(__name__)

# COCO ids: 2 car, 3 motorcycle, 5 bus, 7 truck. mobil/bus/truk > motor.
CLASS_PRIORITY = {2: 2, 5: 2, 7: 2, 3: 1}


# Size heuristic: COCO's `truck` (7) and `bus` (5) heads swallow small pickups
# and box cars. A truck/bus box smaller than this many pixels is demoted to car
# (2). Pixels, not a frame ratio, so it lines up with min_area and the
# pixel-space zones/nodes config; operators tune it per camera perspective
# (detector.truck_min_area, per-node override in nodes.yaml).
CAR_CLS = 2
MOTOR_CLS = 3
BUS_CLS = 5
TRUCK_ONLY_CLS = 7
HEAVY_CLS = (5, 7)
TRUCK_CLS = HEAVY_CLS  # compatibility alias
DEFAULT_TRUCK_MIN_AREA = 12000
DEFAULT_TRUCK_MIN_HEIGHT_RATIO = 0.070
DEFAULT_CAR_MIN_AREA = 3000
DEFAULT_BUS_MIN_AREA_RATIO = 0.75
DEFAULT_BUS_MIN_HEIGHT_RATIO_MULT = 0.85
DEFAULT_BUS_DEMOTE_CONF = 0.70
DEFAULT_SCALE_FAR = 0.42
DEFAULT_SCALE_NEAR = 1.95
MIN_PERSPECTIVE_SPAN_PX = 40.0


def is_heavy_cls(cls_id: int) -> bool:
    return int(cls_id) in HEAVY_CLS


def perspective_linear_scale_for_y(
    y: float,
    far: Optional[float],
    mid: Optional[float],
    near: Optional[float],
    scale_far: float,
    scale_near: float,
    perspective_scaling: bool = True,
) -> float:
    """Center-anchored 1D linear perspective scale along image Y."""
    if not perspective_scaling or far is None or near is None or (near - far) < MIN_PERSPECTIVE_SPAN_PX:
        return 1.0
    mid_raw = 0.5 * (far + near) if mid is None else float(mid)
    y_mid = float(np.clip(mid_raw, far + 1.0, near - 1.0))
    lin_far = math.sqrt(max(0.04, float(scale_far)))
    lin_near = math.sqrt(max(0.04, float(scale_near)))
    yf = float(y)
    if yf < far:
        return float(max(0.55 * lin_far, lin_far + ((yf - far) / (y_mid - far)) * (1.0 - lin_far)))
    if yf <= y_mid:
        t = (yf - far) / (y_mid - far)
        return float(lin_far + t * (1.0 - lin_far))
    t = float(np.clip((yf - y_mid) / (near - y_mid), 0.0, 1.0))
    return float(1.0 + t * (lin_near - 1.0))


def perspective_scale_for_y(
    y: float,
    far: Optional[float],
    mid: Optional[float],
    near: Optional[float],
    scale_far: float,
    scale_near: float,
    perspective_scaling: bool = True,
) -> float:
    """Quadratic area scale matching the squared 1D linear perspective factor."""
    lin = perspective_linear_scale_for_y(
        y, far, mid, near, scale_far, scale_near, perspective_scaling=perspective_scaling
    )
    return float(lin * lin)


def _polygons_cache_key(polygons: Optional[Sequence]):
    if polygons is None:
        return None
    if isinstance(polygons, (sv.PolygonZone, dict)) or (
        isinstance(polygons, np.ndarray) and polygons.ndim == 2
    ):
        items = [polygons]
    else:
        items = polygons
    parts = []
    for item in items:
        pts = item.polygon if hasattr(item, "polygon") else (
            (item.get("points") if item.get("points") is not None else item.get("polygon"))
            if isinstance(item, dict) else item
        )
        if pts is None:
            continue
        if isinstance(pts, np.ndarray):
            parts.append((id(pts), pts.shape, pts.tobytes()))
        else:
            arr = np.asarray(pts, dtype=float)
            parts.append((arr.shape, arr.tobytes()))
    return tuple(parts)


def _extract_polygon_y_bounds(polygons: Optional[Sequence]) -> Tuple[Optional[float], Optional[float]]:
    """Return (min_y, max_y) across PolygonZone objects, zone dicts, or point sequences."""
    if polygons is None:
        return None, None
    if isinstance(polygons, (sv.PolygonZone, dict)) or (
        isinstance(polygons, np.ndarray) and polygons.ndim == 2
    ):
        items = [polygons]
    else:
        items = polygons
    ys = []
    for item in items:
        pts = item.polygon if hasattr(item, "polygon") else (
            (item.get("points") if item.get("points") is not None else item.get("polygon"))
            if isinstance(item, dict) else item
        )
        if pts is None:
            continue
        arr = np.asarray(pts, dtype=float)
        if arr.size == 0:
            continue
        arr = arr.reshape(-1, 2)
        ys.append(arr[:, 1])
    if not ys:
        return None, None
    all_y = np.concatenate(ys)
    return float(np.min(all_y)), float(np.max(all_y))


def reclassify_small_trucks(dets: sv.Detections,
                            truck_min_area: Union[float, np.ndarray],
                            truck_classes: Sequence[int] = HEAVY_CLS,
                            car_class: int = CAR_CLS,
                            truck_min_height: Union[float, np.ndarray] = 0.0,
                            bus_min_area: Optional[Union[float, np.ndarray]] = None,
                            bus_min_height: Optional[Union[float, np.ndarray]] = None,
                            bus_demote_conf: float = DEFAULT_BUS_DEMOTE_CONF) -> sv.Detections:
    """Demote truck/bus boxes below `truck_min_area` px^2 or `truck_min_height` px to car.

    One vectorised pass over the final post-NMS boxes (no per-box Python loop),
    negligible beside inference. Returns `dets` untouched when thresholds <= 0
    or empty.

    ponytail: box size alone cannot separate a far-away large truck from a
    near small pickup - both are small boxes. This is a per-camera heuristic
    with that known ceiling; a camera showing both at once needs a trained
    class head instead.
    """
    thr = np.asarray(truck_min_area, dtype=float)
    h_thr = np.asarray(truck_min_height, dtype=float)
    bus_thr = (
        DEFAULT_BUS_MIN_AREA_RATIO * thr
        if bus_min_area is None else np.asarray(bus_min_area, dtype=float)
    )
    bus_h_thr = (
        DEFAULT_BUS_MIN_HEIGHT_RATIO_MULT * h_thr
        if bus_min_height is None else np.asarray(bus_min_height, dtype=float)
    )
    if (
        dets.class_id is None
        or len(dets) == 0
        or (
            np.all(thr <= 0)
            and np.all(h_thr <= 0)
            and np.all(bus_thr <= 0)
            and np.all(bus_h_thr <= 0)
        )
    ):
        return dets
    xyxy = dets.xyxy
    areas = (xyxy[:, 2] - xyxy[:, 0]) * (xyxy[:, 3] - xyxy[:, 1])
    heights = xyxy[:, 3] - xyxy[:, 1]
    area_fail = (thr > 0) & (areas < thr)
    height_fail = (h_thr > 0) & (heights < h_thr)
    is_bus = dets.class_id == BUS_CLS
    bus_area_fail = (bus_thr > 0) & (areas < bus_thr)
    bus_h_fail = (bus_h_thr > 0) & (heights < bus_h_thr)
    confs = dets.confidence
    if confs is not None and len(confs) == len(dets):
        bus_conf_ok = confs < float(bus_demote_conf)
    else:
        bus_conf_ok = np.ones(len(dets), dtype=bool)
    is_other_truck = np.isin(dets.class_id, truck_classes) & ~is_bus
    demote = (is_bus & (bus_area_fail | bus_h_fail) & bus_conf_ok) | (
        is_other_truck & (area_fail | height_fail)
    )
    if demote.any():
        if "raw_class_id" not in dets.data:
            dets.data["raw_class_id"] = dets.class_id.copy()
        cls = dets.class_id.copy()
        cls[demote] = car_class
        dets.class_id = cls
        # Tag the demoted rows so downstream logic can tell them apart from a
        # genuine car. The flag rides in Detections.data and survives the
        # tracker's row-slice, so ZoneCounter can exempt these from the
        # cabin-suppression filter (a demoted truck is not a truck cabin).
        dets.data["reclassified"] = demote
    return dets


def reclassify_small_cars(dets: sv.Detections,
                          car_min_area: Union[float, np.ndarray],
                          car_class: int = CAR_CLS,
                          motor_class: int = MOTOR_CLS) -> sv.Detections:
    """Demote car boxes with area < `car_min_area` px to motorcycle, in place.

    A motorcycle turning sideways at an angle briefly widens its box into
    car-sized territory AND RT-DETR's attention flips the label to car; the
    flip is momentary but the resulting false car count is permanent. Small
    `car` boxes are far more often a sideways bike than a distant car — and a
    genuinely distant car will flicker between the two classes, which the
    counter's temporal voting absorbs. Same per-camera ceiling as the truck
    heuristic above.
    """
    thr = np.asarray(car_min_area, dtype=float)
    if dets.class_id is None or len(dets) == 0 or np.all(thr <= 0):
        return dets
    xyxy = dets.xyxy
    areas = (xyxy[:, 2] - xyxy[:, 0]) * (xyxy[:, 3] - xyxy[:, 1])
    confs = dets.confidence
    if confs is not None and len(confs) == len(dets):
        conf_ok = (confs < 0.72) | (areas < 0.45 * thr)
    else:
        conf_ok = np.ones(len(dets), dtype=bool)
    demote = (dets.class_id == car_class) & (thr > 0) & (areas < thr) & conf_ok
    if demote.any():
        cls = dets.class_id.copy()
        cls[demote] = motor_class
        dets.class_id = cls
        # Tag the rows so ZoneCounter's cabin filter can still suppress a
        # small car box that is really a truck cabin — otherwise this sweep
        # would turn cabins into false motorcycle counts.
        dets.data["demoted_car"] = demote
    return dets


def apply_size_heuristics(dets: sv.Detections,
                          truck_min_area: Union[float, np.ndarray],
                          car_min_area: Union[float, np.ndarray],
                          truck_min_height: Union[float, np.ndarray] = 0.0,
                          bus_min_area: Optional[Union[float, np.ndarray]] = None,
                          bus_min_height: Optional[Union[float, np.ndarray]] = None,
                          bus_demote_conf: float = DEFAULT_BUS_DEMOTE_CONF) -> sv.Detections:
    """Both tier demotions in one call. Car sweep first so a truck demoted to
    car by the second sweep lands on car (its final class) and is never
    re-demoted to motorcycle by the car threshold."""
    if dets.class_id is not None and len(dets) > 0 and "raw_class_id" not in dets.data:
        dets.data["raw_class_id"] = dets.class_id.copy()
    dets = reclassify_small_cars(dets, car_min_area)
    return reclassify_small_trucks(
        dets,
        truck_min_area,
        truck_min_height=truck_min_height,
        bus_min_area=bus_min_area,
        bus_min_height=bus_min_height,
        bus_demote_conf=bus_demote_conf,
    )


def _box_ioa(inner: np.ndarray, outer: np.ndarray) -> float:
    ix1 = max(float(inner[0]), float(outer[0]))
    iy1 = max(float(inner[1]), float(outer[1]))
    ix2 = min(float(inner[2]), float(outer[2]))
    iy2 = min(float(inner[3]), float(outer[3]))
    inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
    if inter <= 0.0:
        return 0.0
    area_inner = max(0.0, float(inner[2] - inner[0])) * max(0.0, float(inner[3] - inner[1]))
    return inter / max(area_inner, 1e-6)


def suppress_duplicates_and_nested(dets: sv.Detections,
                                   duplicate_iou: float = 0.65) -> sv.Detections:
    """Cross-class NMS plus Pass B4 nested BUS <-> TRUCK suppression."""
    if dets is None or len(dets) <= 1 or dets.class_id is None:
        return dets
    dets = cross_class_nms(dets, duplicate_iou)
    n = len(dets)
    if n <= 1:
        return dets
    xyxy = dets.xyxy
    cls = dets.class_id
    areas = np.maximum(0.0, xyxy[:, 2] - xyxy[:, 0]) * np.maximum(0.0, xyxy[:, 3] - xyxy[:, 1])
    keep = np.ones(n, dtype=bool)
    # Pass B4: Nested BUS <-> TRUCK suppression
    for i in range(n):
        if not keep[i] or not is_heavy_cls(int(cls[i])):
            continue
        for j in range(i + 1, n):
            if not keep[j] or not is_heavy_cls(int(cls[j])) or int(cls[i]) == int(cls[j]):
                continue
            if areas[i] < areas[j]:
                smaller, larger = i, j
            elif areas[j] < areas[i]:
                smaller, larger = j, i
            else:
                continue
            if areas[smaller] < 0.85 * areas[larger] and _box_ioa(xyxy[smaller], xyxy[larger]) >= 0.70:
                keep[smaller] = False
                if smaller == i:
                    break
    return dets[keep]


def cross_class_nms(dets: sv.Detections,
                    duplicate_iou: float) -> sv.Detections:
    """Suppress overlapping cross-class boxes. Higher class priority wins;
    on a tie the bigger box (area-descending sweep) wins. The IoU matrix is
    computed once; the sweep is O(n²) over the kept candidates."""
    xyxy, cls = dets.xyxy, dets.class_id
    areas = (xyxy[:, 2] - xyxy[:, 0]) * (xyxy[:, 3] - xyxy[:, 1])
    order = np.argsort(-areas)
    iou_m = sv.box_iou_batch(xyxy, xyxy)
    keep = np.ones(len(dets), dtype=bool)
    for ai in range(len(order)):
        i = order[ai]
        if not keep[i]:
            continue
        for bi in range(ai + 1, len(order)):
            j = order[bi]
            if not keep[j] or iou_m[i, j] < duplicate_iou:
                continue
            if CLASS_PRIORITY.get(int(cls[i]), 0) < CLASS_PRIORITY.get(int(cls[j]), 0):
                keep[i] = False
                break
            keep[j] = False
    return dets[keep]


def centroids(xyxy: np.ndarray) -> np.ndarray:
    """(N,2) bounding-box centers."""
    return (xyxy[:, :2] + xyxy[:, 2:]) / 2.0


_HALF_TRUE = ("1", "true", "yes", "on")
_HALF_AUTO = ("", "auto", "none", "null")
_DIR_VECTORS: dict = {
    "down": (0.0, 1.0),
    "up": (0.0, -1.0),
    "left": (-1.0, 0.0),
    "right": (1.0, 0.0),
    "down-left": (-1.0, 1.0),
    "down-right": (1.0, 1.0),
    "up-left": (-1.0, -1.0),
    "up-right": (1.0, -1.0),
}
NIGHT_GLARE_MAX_CONF = 0.50


def estimate_frame_luma(frame: Optional[np.ndarray], stride: int = 16) -> float:
    """Stride-sampled BT.601 luminance estimate for OpenCV BGR or grayscale frames."""
    if frame is None or not hasattr(frame, "shape") or frame.size == 0 or frame.ndim < 2:
        return 128.0
    step = max(1, int(stride))
    sample = frame[::step, ::step]
    if sample.ndim == 2:
        return float(np.mean(sample))
    return float(
        np.mean(
            0.114 * sample[..., 0]
            + 0.587 * sample[..., 1]
            + 0.299 * sample[..., 2]
        )
    )


def _build_night_tone_map_lut() -> np.ndarray:
    """Precomputed shadow-lift + soft highlight roll-off LUT for night frames."""
    x = np.arange(256, dtype=np.float32) / 255.0
    y = np.power(x, 0.82)
    y = np.where(y > 0.78, 0.78 + (y - 0.78) * 0.65, y)
    return np.clip(np.round(y * 255.0), 0, 255).astype(np.uint8)


_NIGHT_TONE_LUT = _build_night_tone_map_lut()


class SceneLightingState:
    """EMA-smoothed day/night state with hysteresis thresholds."""

    def __init__(self, mode: str = "auto", luma_enter: float = 65.0,
                 luma_exit: float = 85.0, ema_alpha: float = 0.02) -> None:
        self.mode = self._normalize_mode(mode)
        self.luma_enter = float(luma_enter)
        self.luma_exit = float(luma_exit)
        self.ema_alpha = float(ema_alpha)
        self.ema_luma: Optional[float] = None
        self.is_night: bool = (self.mode == "on")

    @staticmethod
    def _normalize_mode(mode: str) -> str:
        m = str(mode or "auto").strip().lower()
        return m if m in ("auto", "on", "off") else "auto"

    def configure(self, mode: Optional[str] = None,
                  luma_enter: Optional[float] = None,
                  luma_exit: Optional[float] = None) -> None:
        if mode is not None:
            self.mode = self._normalize_mode(mode)
        if luma_enter is not None:
            self.luma_enter = float(luma_enter)
        if luma_exit is not None:
            self.luma_exit = float(luma_exit)
        if self.mode == "on":
            self.is_night = True
        elif self.mode == "off":
            self.is_night = False

    def update(self, frame: np.ndarray) -> bool:
        luma = estimate_frame_luma(frame)
        if self.ema_luma is None:
            self.ema_luma = luma
        else:
            a = self.ema_alpha
            self.ema_luma = a * luma + (1.0 - a) * self.ema_luma
        if self.mode == "on":
            self.is_night = True
        elif self.mode == "off":
            self.is_night = False
        elif not self.is_night and self.ema_luma <= self.luma_enter:
            self.is_night = True
        elif self.is_night and self.ema_luma >= self.luma_exit:
            self.is_night = False
        return self.is_night


def _extract_zone_dir_specs(zones: Optional[Sequence]) -> List[Tuple[Optional[np.ndarray], List[Tuple[float, float]]]]:
    if not zones:
        return []
    out: List[Tuple[Optional[np.ndarray], List[Tuple[float, float]]]] = []
    for z in zones:
        raw_dirs = None
        raw_pts = None
        if isinstance(z, dict):
            raw_dirs = z.get("allowed_directions")
            if raw_dirs is None:
                zd = str(z.get("direction") or "").strip().lower()
                if zd in _DIR_VECTORS:
                    raw_dirs = [zd]
            raw_pts = z.get("points") if z.get("points") is not None else z.get("polygon")
        else:
            raw_dirs = getattr(z, "allowed_directions", None)
            if raw_dirs is None:
                zd = str(getattr(z, "direction", "") or "").strip().lower()
                if zd in _DIR_VECTORS:
                    raw_dirs = [zd]
            raw_pts = getattr(z, "polygon", None)
        if not raw_dirs:
            continue
        vecs: List[Tuple[float, float]] = []
        for spec in raw_dirs:
            if isinstance(spec, str):
                vec = _DIR_VECTORS.get(spec.strip().lower().replace("_", "-"))
                if vec is None:
                    continue
                dx, dy = vec
            else:
                dx, dy = float(spec[0]), float(spec[1])
            norm = math.hypot(dx, dy)
            if norm > 1e-6:
                vecs.append((dx / norm, dy / norm))
        if not vecs:
            continue
        contour: Optional[np.ndarray] = None
        if raw_pts is not None:
            arr = np.asarray(raw_pts, dtype=np.float32).reshape(-1, 2)
            if arr.shape[0] >= 3:
                contour = arr.reshape(-1, 1, 2)
        out.append((contour, vecs))
    return out


def _sample_patch_stats(frame: np.ndarray, box: np.ndarray) -> Optional[Tuple[float, float, float, float, float, float, float]]:
    fh, fw = frame.shape[:2]
    x1 = max(0, min(fw - 1, int(math.floor(float(box[0])))))
    y1 = max(0, min(fh - 1, int(math.floor(float(box[1])))))
    x2 = max(x1 + 1, min(fw, int(math.ceil(float(box[2])))))
    y2 = max(y1 + 1, min(fh, int(math.ceil(float(box[3])))))
    if x2 <= x1 or y2 <= y1:
        return None
    ys = np.linspace(y1, y2 - 1, 8, dtype=int)
    xs = np.linspace(x1, x2 - 1, 8, dtype=int)
    patch = frame[np.ix_(ys, xs)].astype(np.float32)
    if patch.ndim == 2:
        luma = patch
        sat = np.zeros_like(luma)
    else:
        luma = 0.114 * patch[..., 0] + 0.587 * patch[..., 1] + 0.299 * patch[..., 2]
        sat = np.max(patch, axis=2) - np.min(patch, axis=2)
    mean_luma = float(np.mean(luma))
    std_luma = float(np.std(luma))
    mean_sat = float(np.mean(sat))
    sat_frac = float(np.mean(luma >= 235.0))
    dark_frac = float(np.mean(luma <= 40.0))
    mid_frac = float(np.mean((luma > 40.0) & (luma < 200.0)))
    gx = float(np.mean(np.abs(np.diff(luma, axis=1))))
    gy = float(np.mean(np.abs(np.diff(luma, axis=0))))
    return mean_luma, std_luma, mean_sat, sat_frac, dark_frac, mid_frac, 0.5 * (gx + gy)


def filter_night_glare(
    dets: sv.Detections,
    frame: Optional[np.ndarray],
    zones: Optional[Sequence] = None,
) -> Tuple[sv.Detections, int]:
    """Drop low-conf (<0.50) night headlight bloom, road reflections, and twin-lamp motor splits."""
    if (dets is None or len(dets) == 0 or frame is None
            or dets.confidence is None or dets.class_id is None):
        return dets, 0
    xyxy = dets.xyxy
    confs = dets.confidence
    cls_ids = dets.class_id
    n = len(dets)
    keep = np.ones(n, dtype=bool)
    areas = np.maximum(0.0, xyxy[:, 2] - xyxy[:, 0]) * np.maximum(0.0, xyxy[:, 3] - xyxy[:, 1])
    cents = centroids(xyxy)
    zone_specs = _extract_zone_dir_specs(zones)

    for i in range(n):
        ci = float(confs[i])
        if ci >= NIGHT_GLARE_MAX_CONF:
            continue
        stats = _sample_patch_stats(frame, xyxy[i])
        if stats is None:
            continue
        mean_luma, std_luma, mean_sat, sat_frac, dark_frac, mid_frac, grad = stats

        # Rule 1: pure bloom/flare with saturated core and little mid-tone structure.
        is_bloom = (
            (sat_frac >= 0.30 and mean_sat < 28.0 and mid_frac < 0.35)
            or (sat_frac >= 0.18 and dark_frac >= 0.45 and mid_frac < 0.25 and grad < 14.0)
            or (mean_luma > 210.0 and std_luma < 22.0 and mean_sat < 25.0)
        )
        if is_bloom:
            keep[i] = False
            continue

        bright_enough = (mean_luma >= 145.0 or sat_frac >= 0.10)
        if not bright_enough:
            continue

        # Rule 2: road reflection ahead of a confident vehicle along its zone flow.
        if zone_specs:
            for j in range(n):
                if j == i or float(confs[j]) < 0.55 or areas[i] > 0.75 * areas[j]:
                    continue
                anchor_pt = (float(cents[j, 0]), float(cents[j, 1]))
                anchor_dirs = [
                    vec
                    for contour, vecs in zone_specs
                    if contour is None or cv2.pointPolygonTest(contour, anchor_pt, False) >= 0
                    for vec in vecs
                ]
                if not anchor_dirs:
                    continue
                dx = float(cents[i, 0] - anchor_pt[0])
                dy = float(cents[i, 1] - anchor_pt[1])
                dist = math.hypot(dx, dy)
                max_dim = max(float(xyxy[j, 2] - xyxy[j, 0]), float(xyxy[j, 3] - xyxy[j, 1]), 1.0)
                if dist <= 1e-6 or dist > 1.8 * max_dim:
                    continue
                ux, uy = dx / dist, dy / dist
                if any(
                    ux * vx + uy * vy >= 0.75 and abs(dx * (-vy) + dy * vx) <= 0.75 * max_dim
                    for vx, vy in anchor_dirs
                ):
                    keep[i] = False
                    break
            if not keep[i]:
                continue

        # Rule 3: twin-headlight motor split overlapping a confident car box.
        if int(cls_ids[i]) == MOTOR_CLS and areas[i] > 0.0:
            cx_i, cy_i = float(cents[i, 0]), float(cents[i, 1])
            for j in range(n):
                if j == i or int(cls_ids[j]) != CAR_CLS or float(confs[j]) < 0.45:
                    continue
                ix1, iy1 = max(float(xyxy[i, 0]), float(xyxy[j, 0])), max(float(xyxy[i, 1]), float(xyxy[j, 1]))
                ix2, iy2 = min(float(xyxy[i, 2]), float(xyxy[j, 2])), min(float(xyxy[i, 3]), float(xyxy[j, 3]))
                inter = max(0.0, ix2 - ix1) * max(0.0, iy2 - iy1)
                ioa = inter / max(float(areas[i]), 1e-6)
                inside = (xyxy[j, 0] <= cx_i <= xyxy[j, 2] and xyxy[j, 1] <= cy_i <= xyxy[j, 3])
                if ioa >= 0.55 or (inside and areas[i] < 0.40 * areas[j]):
                    keep[i] = False
                    break

    dropped = int(n - int(np.sum(keep)))
    return (dets[keep] if dropped > 0 else dets), dropped


def resolve_half(half, device: str = "cuda:0") -> bool:
    """Resolve the FP16 request into a real boolean.

    `None` / "auto" enables FP16 only when the device is CUDA *and* CUDA is
    genuinely available — half-precision weights on CPU or MPS either crash or
    silently fall back, so auto must never opt in there. An explicit value
    (bool or yaml string) always wins.
    """
    if isinstance(half, str):
        s = half.strip().lower()
        half = None if s in _HALF_AUTO else (s in _HALF_TRUE)
    if half is not None:
        return bool(half)
    try:
        import torch
    except Exception:
        return False
    return str(device).startswith("cuda") and bool(torch.cuda.is_available())


class Detector:
    """RT-DETR-L via ultralytics. Single conf floor for all classes so
    small/distant vehicles survive; higher imgsz preserves small-object detail."""

    def __init__(self, conf: float = 0.20, model_size: str = "rtdetr-l",
                 classes: Optional[Sequence[int]] = None, min_area: int = 20,
                 imgsz: int = 640, device: str = "cuda:0", half: Optional[bool] = None,
                 duplicate_iou: float = 0.65,
                 truck_min_area: float = DEFAULT_TRUCK_MIN_AREA,
                 car_min_area: float = DEFAULT_CAR_MIN_AREA,
                 truck_min_height_ratio: float = DEFAULT_TRUCK_MIN_HEIGHT_RATIO,
                 bus_min_area: Optional[float] = None,
                 bus_min_height_ratio: Optional[float] = None,
                 bus_demote_conf: float = DEFAULT_BUS_DEMOTE_CONF,
                 perspective_scaling: bool = True,
                 y_ref_far: Optional[float] = None,
                 y_ref_mid: Optional[float] = None,
                 y_ref_near: Optional[float] = None,
                 scale_far: float = DEFAULT_SCALE_FAR,
                 scale_near: float = DEFAULT_SCALE_NEAR,
                 polygons: Optional[Sequence] = None,
                 night_mode: str = "auto",
                 night_luma_enter: float = 65.0,
                 night_luma_exit: float = 85.0,
                 night_conf_boost: float = 0.08,
                 night_glare_filter: bool = True,
                 night_tone_map: bool = False) -> None:
        import torch
        from ultralytics import RTDETR

        self.conf = float(conf)
        self.classes = list(classes) if classes else [2, 3, 5, 7]
        self.min_area = int(min_area)
        self.imgsz = int(imgsz)
        self.device = device
        self.half = resolve_half(half, device)
        self.duplicate_iou = float(duplicate_iou)
        self.truck_min_area = float(truck_min_area)
        self.car_min_area = float(car_min_area)
        self.truck_min_height_ratio = max(0.0, float(truck_min_height_ratio))
        self.bus_min_area = None if bus_min_area is None else float(bus_min_area)
        self.bus_min_height_ratio = (
            None if bus_min_height_ratio is None else max(0.0, float(bus_min_height_ratio))
        )
        self.bus_demote_conf = float(bus_demote_conf)
        self.perspective_scaling = bool(perspective_scaling)
        self.y_ref_far = None if y_ref_far is None else float(y_ref_far)
        self.y_ref_near = None if y_ref_near is None else float(y_ref_near)
        self.y_ref_mid = None if y_ref_mid is None else float(y_ref_mid)
        self.scale_far = float(scale_far)
        self.scale_near = float(scale_near)
        self.night_mode = SceneLightingState._normalize_mode(night_mode)
        self.night_luma_enter = float(night_luma_enter)
        self.night_luma_exit = float(night_luma_exit)
        self.night_conf_boost = float(night_conf_boost)
        self.night_glare_filter = bool(night_glare_filter)
        self.night_tone_map = bool(night_tone_map)
        self.lighting = SceneLightingState(
            mode=self.night_mode,
            luma_enter=self.night_luma_enter,
            luma_exit=self.night_luma_exit,
        )
        self.last_glare_dropped = 0
        self._batch_supported: bool = True
        self._poly_bounds_cache: Optional[Tuple[object, Tuple[Optional[float], Optional[float]]]] = None
        if polygons is not None:
            self.configure_perspective_from_polygons(
                polygons,
                y_ref_far=self.y_ref_far,
                y_ref_mid=self.y_ref_mid,
                y_ref_near=self.y_ref_near,
            )
        elif (self.y_ref_mid is None and self.y_ref_far is not None
              and self.y_ref_near is not None):
            self.y_ref_mid = 0.5 * (self.y_ref_far + self.y_ref_near)

        path = str(model_size)
        if "." not in Path(path).name:
            path += ".pt"
        self.model = RTDETR(path)
        # Model-level FP16 weights (ultralytics >=8.4: predict kwarg half is
        # deprecated). TensorRT .engine is already built fp16: skip.
        if self.half and path.endswith(".pt") \
                and str(device).startswith("cuda") and torch.cuda.is_available():
            self.model.model.half()

    def configure_perspective_from_polygons(
        self,
        polygons: Optional[Sequence],
        y_ref_far: Optional[float] = None,
        y_ref_mid: Optional[float] = None,
        y_ref_near: Optional[float] = None,
        scale_far: Optional[float] = None,
        scale_near: Optional[float] = None,
        perspective_scaling: Optional[bool] = None,
    ) -> Tuple[Optional[float], Optional[float], Optional[float]]:
        """Calibrate y_ref_far / y_ref_near from polygon vertex min/max Y."""
        poly_far, poly_near = _extract_polygon_y_bounds(polygons)
        if perspective_scaling is not None:
            self.perspective_scaling = bool(perspective_scaling)
        if scale_far is not None:
            self.scale_far = float(scale_far)
        if scale_near is not None:
            self.scale_near = float(scale_near)
        self.y_ref_far = float(y_ref_far) if y_ref_far is not None else poly_far
        self.y_ref_near = float(y_ref_near) if y_ref_near is not None else poly_near
        if y_ref_mid is not None:
            self.y_ref_mid = float(y_ref_mid)
        elif self.y_ref_far is not None and self.y_ref_near is not None:
            self.y_ref_mid = 0.5 * (self.y_ref_far + self.y_ref_near)
        else:
            self.y_ref_mid = None
        return self.y_ref_far, self.y_ref_mid, self.y_ref_near

    def _compute_perspective_scale(
        self,
        y: float,
        *,
        perspective_scaling: Optional[bool] = None,
        y_ref_far: Optional[float] = None,
        y_ref_mid: Optional[float] = None,
        y_ref_near: Optional[float] = None,
        scale_far: Optional[float] = None,
        scale_near: Optional[float] = None,
    ) -> float:
        """Center-anchored piecewise linear area scale along image Y."""
        ps = self.perspective_scaling if perspective_scaling is None else bool(perspective_scaling)
        far = self.y_ref_far if y_ref_far is None else float(y_ref_far)
        near = self.y_ref_near if y_ref_near is None else float(y_ref_near)
        mid = self.y_ref_mid if y_ref_mid is None else float(y_ref_mid)
        sf = self.scale_far if scale_far is None else float(scale_far)
        sn = self.scale_near if scale_near is None else float(scale_near)
        return perspective_scale_for_y(y, far, mid, near, sf, sn, perspective_scaling=ps)

    def update_night_config(
        self,
        *,
        night_mode: Optional[str] = None,
        night_luma_enter: Optional[float] = None,
        night_luma_exit: Optional[float] = None,
        night_conf_boost: Optional[float] = None,
        night_glare_filter: Optional[bool] = None,
        night_tone_map: Optional[bool] = None,
    ) -> None:
        if night_mode is not None:
            self.night_mode = SceneLightingState._normalize_mode(night_mode)
        if night_luma_enter is not None:
            self.night_luma_enter = float(night_luma_enter)
        if night_luma_exit is not None:
            self.night_luma_exit = float(night_luma_exit)
        if night_conf_boost is not None:
            self.night_conf_boost = float(night_conf_boost)
        if night_glare_filter is not None:
            self.night_glare_filter = bool(night_glare_filter)
        if night_tone_map is not None:
            self.night_tone_map = bool(night_tone_map)
        self.lighting.configure(
            mode=self.night_mode,
            luma_enter=self.night_luma_enter,
            luma_exit=self.night_luma_exit,
        )

    def _apply_size_heuristics(
        self,
        dets: sv.Detections,
        truck_min_area: Optional[float] = None,
        car_min_area: Optional[float] = None,
        polygons: Optional[Sequence] = None,
        perspective_scaling: Optional[bool] = None,
        y_ref_far: Optional[float] = None,
        y_ref_mid: Optional[float] = None,
        y_ref_near: Optional[float] = None,
        scale_far: Optional[float] = None,
        scale_near: Optional[float] = None,
        truck_min_height_ratio: Optional[float] = None,
        bus_min_area: Optional[float] = None,
        bus_min_height_ratio: Optional[float] = None,
        bus_demote_conf: Optional[float] = None,
        frame_height: Optional[int] = None,
    ) -> sv.Detections:
        if dets.class_id is None or len(dets) == 0:
            return dets
        if "raw_class_id" not in dets.data:
            dets.data["raw_class_id"] = dets.class_id.copy()
        base_truck = self.truck_min_area if truck_min_area is None else float(truck_min_area)
        base_car = self.car_min_area if car_min_area is None else float(car_min_area)
        h_ratio = (
            self.truck_min_height_ratio
            if truck_min_height_ratio is None else max(0.0, float(truck_min_height_ratio))
        )
        base_truck_h = (float(frame_height) * h_ratio) if (frame_height and h_ratio > 0) else 0.0
        raw_bus_area = getattr(self, "bus_min_area", None) if bus_min_area is None else float(bus_min_area)
        base_bus_area = (
            base_truck * DEFAULT_BUS_MIN_AREA_RATIO if raw_bus_area is None else float(raw_bus_area)
        )
        raw_bus_h_ratio = (
            getattr(self, "bus_min_height_ratio", None)
            if bus_min_height_ratio is None else max(0.0, float(bus_min_height_ratio))
        )
        eff_bus_h_ratio = (
            h_ratio * DEFAULT_BUS_MIN_HEIGHT_RATIO_MULT
            if raw_bus_h_ratio is None else max(0.0, float(raw_bus_h_ratio))
        )
        base_bus_h = (float(frame_height) * eff_bus_h_ratio) if (frame_height and eff_bus_h_ratio > 0) else 0.0
        b_demote_conf = (
            getattr(self, "bus_demote_conf", DEFAULT_BUS_DEMOTE_CONF)
            if bus_demote_conf is None else float(bus_demote_conf)
        )
        if base_truck <= 0 and base_car <= 0 and base_truck_h <= 0 and base_bus_area <= 0 and base_bus_h <= 0:
            return dets
        if polygons is not None:
            pkey = _polygons_cache_key(polygons)
            cached = getattr(self, "_poly_bounds_cache", None)
            if cached is not None and cached[0] == pkey:
                poly_far, poly_near = cached[1]
            else:
                poly_far, poly_near = _extract_polygon_y_bounds(polygons)
                self._poly_bounds_cache = (pkey, (poly_far, poly_near))
        else:
            poly_far, poly_near = (None, None)
        far = float(y_ref_far) if y_ref_far is not None else (
            poly_far if polygons is not None else self.y_ref_far
        )
        near = float(y_ref_near) if y_ref_near is not None else (
            poly_near if polygons is not None else self.y_ref_near
        )
        if y_ref_mid is not None:
            mid = float(y_ref_mid)
        elif polygons is not None or y_ref_far is not None or y_ref_near is not None:
            mid = 0.5 * (far + near) if (far is not None and near is not None) else self.y_ref_mid
        else:
            mid = self.y_ref_mid
        ps = self.perspective_scaling if perspective_scaling is None else bool(perspective_scaling)
        persp_active = bool(ps and far is not None and near is not None and (near - far) >= MIN_PERSPECTIVE_SPAN_PX)
        if persp_active:
            sf = self.scale_far if scale_far is None else float(scale_far)
            sn = self.scale_near if scale_near is None else float(scale_near)
            mid_raw = 0.5 * (far + near) if mid is None else float(mid)
            y_mid = float(np.clip(mid_raw, far + 1.0, near - 1.0))
            lin_far = math.sqrt(max(0.04, sf))
            lin_near = math.sqrt(max(0.04, sn))
            y2 = dets.xyxy[:, 3].astype(float, copy=False)
            ratio_far = (y2 - far) / (y_mid - far)
            lin_extrap = np.maximum(0.55 * lin_far, lin_far + ratio_far * (1.0 - lin_far))
            lin_mid = lin_far + np.clip(ratio_far, 0.0, 1.0) * (1.0 - lin_far)
            lin_near_i = 1.0 + np.clip((y2 - y_mid) / (near - y_mid), 0.0, 1.0) * (lin_near - 1.0)
            lin_scales = np.where(y2 < far, lin_extrap, np.where(y2 <= y_mid, lin_mid, lin_near_i))
            area_scales = lin_scales * lin_scales
        else:
            lin_scales = np.ones(len(dets), dtype=float)
            area_scales = lin_scales
        eff_truck_areas = base_truck * area_scales
        eff_truck_heights = base_truck_h * lin_scales
        eff_bus_areas = base_bus_area * area_scales
        eff_bus_heights = base_bus_h * lin_scales
        out = apply_size_heuristics(
            dets,
            eff_truck_areas,
            base_car * area_scales,
            truck_min_height=eff_truck_heights,
            bus_min_area=eff_bus_areas,
            bus_min_height=eff_bus_heights,
            bus_demote_conf=b_demote_conf,
        )
        if out.class_id is not None and len(out):
            out.data["effective_truck_min_area"] = eff_truck_areas.astype(np.float32)
            out.data["effective_truck_min_height"] = eff_truck_heights.astype(np.float32)
            out.data["effective_bus_min_area"] = eff_bus_areas.astype(np.float32)
            out.data["effective_bus_min_height"] = eff_bus_heights.astype(np.float32)
            if persp_active:
                out.data["perspective_truck"] = np.isin(out.class_id, HEAVY_CLS)
        return out

    def _result_to_raw_detections(self, r) -> sv.Detections:
        b = r.boxes
        if b is None or len(b) == 0:
            return sv.Detections.empty()
        data = getattr(b, "data", None)
        if data is not None and hasattr(data, "ndim") and data.ndim == 2 and data.shape[1] >= 6:
            arr = data.cpu().numpy() if hasattr(data, "cpu") else np.asarray(data)
            xyxy = arr[:, :4].astype(np.float32, copy=False)
            confs = arr[:, -2].astype(np.float32, copy=False)
            cls_ids = arr[:, -1].astype(np.int64)
        else:
            confs = b.conf.cpu().numpy()
            cls_ids = b.cls.int().cpu().numpy()
            xyxy = b.xyxy.cpu().numpy()
        mask = confs >= self.conf
        if self.min_area > 0:
            areas = (xyxy[:, 2] - xyxy[:, 0]) * (xyxy[:, 3] - xyxy[:, 1])
            mask &= areas >= self.min_area
        if not mask.any():
            return sv.Detections.empty()
        return sv.Detections(
            xyxy=xyxy[mask],
            confidence=confs[mask],
            class_id=cls_ids[mask],
        )

    @staticmethod
    def _is_batch_shape_error(exc: Exception) -> bool:
        msg = str(exc).lower()
        if "out of memory" in msg:
            return False
        return any(
            tok in msg
            for tok in (
                "max model size",
                "not equal to",
                "batch",
                "shape",
                "size",
                "dimension",
                "profile",
                "binding",
                "dynamic",
                "mismatch",
            )
        )

    def _prepare_infer_frame(self, frame: np.ndarray) -> np.ndarray:
        lighting = getattr(self, "lighting", None)
        if lighting is not None and lighting.is_night and getattr(self, "night_tone_map", False):
            return cv2.LUT(frame, _NIGHT_TONE_LUT)
        return frame

    def predict_raw(self, frame: np.ndarray) -> sv.Detections:
        """Run model inference and filter by confidence and minimum box area."""
        infer_frame = self._prepare_infer_frame(frame)
        r = self.model.predict(
            infer_frame, conf=self.conf, imgsz=self.imgsz,
            device=self.device, classes=self.classes,
            verbose=False,
        )[0]
        return self._result_to_raw_detections(r)

    def predict_raw_batch(self, frames: Sequence[np.ndarray]) -> List[sv.Detections]:
        """Run batched model inference, falling back per-frame if the engine rejects batch > 1."""
        frame_list = list(frames)
        if not frame_list:
            return []
        if len(frame_list) == 1:
            return [self.predict_raw(frame_list[0])]
        if not getattr(self, "_batch_supported", True):
            return [self.predict_raw(f) for f in frame_list]
        try:
            results = self.model.predict(
                frame_list, conf=self.conf, imgsz=self.imgsz,
                device=self.device, classes=self.classes,
                verbose=False,
            )
            if len(results) != len(frame_list):
                raise ValueError(
                    f"batch predict returned {len(results)} results for {len(frame_list)} frames"
                )
            return [self._result_to_raw_detections(r) for r in results]
        except (AssertionError, RuntimeError, ValueError) as exc:
            if self._is_batch_shape_error(exc):
                self._batch_supported = False
                log.warning(
                    "Batched inference rejected by engine (%s); falling back to per-frame predict_raw",
                    exc,
                )
                return [self.predict_raw(f) for f in frame_list]
            raise

    def postprocess(self, dets: sv.Detections,
                    frame_height: Optional[int] = None,
                    truck_min_area: Optional[float] = None,
                    car_min_area: Optional[float] = None,
                    polygons: Optional[Sequence] = None,
                    perspective_scaling: Optional[bool] = None,
                    y_ref_far: Optional[float] = None,
                    y_ref_mid: Optional[float] = None,
                    y_ref_near: Optional[float] = None,
                    scale_far: Optional[float] = None,
                    scale_near: Optional[float] = None,
                    truck_min_height_ratio: Optional[float] = None,
                    bus_min_area: Optional[float] = None,
                    bus_min_height_ratio: Optional[float] = None,
                    bus_demote_conf: Optional[float] = None,
                    frame: Optional[np.ndarray] = None,
                    _update_lighting: bool = True) -> sv.Detections:
        """Run CPU cross-class NMS, perspective/size heuristics, and night glare filter."""
        lighting = getattr(self, "lighting", None)
        if frame is not None and _update_lighting and lighting is not None:
            lighting.update(frame)
        if dets is None or len(dets) == 0:
            self.last_glare_dropped = 0
            return sv.Detections.empty() if dets is None else dets
        if dets.class_id is not None:
            dets = suppress_duplicates_and_nested(dets, self.duplicate_iou)
        dets = self._apply_size_heuristics(
            dets,
            truck_min_area=truck_min_area,
            car_min_area=car_min_area,
            polygons=polygons,
            perspective_scaling=perspective_scaling,
            y_ref_far=y_ref_far,
            y_ref_mid=y_ref_mid,
            y_ref_near=y_ref_near,
            scale_far=scale_far,
            scale_near=scale_near,
            truck_min_height_ratio=truck_min_height_ratio,
            bus_min_area=bus_min_area,
            bus_min_height_ratio=bus_min_height_ratio,
            bus_demote_conf=bus_demote_conf,
            frame_height=frame_height,
        )
        if (frame is not None and lighting is not None and lighting.is_night
                and getattr(self, "night_glare_filter", True)):
            dets, dropped = filter_night_glare(dets, frame, zones=polygons)
            self.last_glare_dropped = dropped
        else:
            self.last_glare_dropped = 0
        return dets

    def detect(self, frame: np.ndarray,
               truck_min_area: Optional[float] = None,
               car_min_area: Optional[float] = None,
               polygons: Optional[Sequence] = None,
               perspective_scaling: Optional[bool] = None,
               y_ref_far: Optional[float] = None,
               y_ref_mid: Optional[float] = None,
               y_ref_near: Optional[float] = None,
               scale_far: Optional[float] = None,
               scale_near: Optional[float] = None,
               truck_min_height_ratio: Optional[float] = None,
               bus_min_area: Optional[float] = None,
               bus_min_height_ratio: Optional[float] = None,
               bus_demote_conf: Optional[float] = None) -> sv.Detections:
        lighting = getattr(self, "lighting", None)
        if frame is not None and lighting is not None:
            lighting.update(frame)
        fh = int(frame.shape[0]) if hasattr(frame, "shape") and len(frame.shape) >= 2 else None
        return self.postprocess(
            self.predict_raw(frame),
            frame_height=fh,
            truck_min_area=truck_min_area,
            car_min_area=car_min_area,
            polygons=polygons,
            perspective_scaling=perspective_scaling,
            y_ref_far=y_ref_far,
            y_ref_mid=y_ref_mid,
            y_ref_near=y_ref_near,
            scale_far=scale_far,
            scale_near=scale_near,
            truck_min_height_ratio=truck_min_height_ratio,
            bus_min_area=bus_min_area,
            bus_min_height_ratio=bus_min_height_ratio,
            bus_demote_conf=bus_demote_conf,
            frame=frame,
            _update_lighting=False,
        )
