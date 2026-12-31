"""Vision stage: food/plate detection, hand landmarks, bite candidates, annotated frames.

The ESP32 records VGA JPEGs at ~5 fps. For every analysed frame this module runs:

* **YOLO** (Ultralytics, the food/plate weights from ``research/training``) to find food, plates and
  glasses. Those boxes give the plate progress curve.
* **MediaPipe HandLandmarker** (Tasks API; the legacy ``solutions`` API is gone in MediaPipe 1.3) to
  find hands and their landmarks.
* A small state machine turns "a hand is at the mouth while food was just visible" into **bite
  candidates**. Bite candidates are deliberately permissive: ``fusion`` decides which of them the
  jaw sensor confirms.

Outputs, all under ``<session>/pipeline/``::

    detections.csv     one row per analysed frame
    annotated/         optionally, the frame with boxes and bite markers drawn
    vision_summary.json

Both models must run successfully to report a bite count. Missing models and
inference failures stop the stage so they cannot appear as zero bites.
"""

from __future__ import annotations

import json
import os
import urllib.request
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import pandas as pd

from .sessions import archive_results, load_session, pipeline_dir, project_root

# LiteRT/TFLite log spam from MediaPipe would otherwise interleave with the JSON protocol.
os.environ.setdefault("GLOG_minloglevel", "2")
os.environ.setdefault("TF_CPP_MIN_LOG_LEVEL", "3")

HAND_MODEL_URL = (
    "https://storage.googleapis.com/mediapipe-models/hand_landmarker/hand_landmarker/float16/1/hand_landmarker.task"
)
HAND_MODEL_NAME = "hand_landmarker.task"
DEFAULT_YOLO = "research/training/runs/detect/unified-1-runpod/weights/best.pt"
DISH_CLASSES = {"food", "plate_empty", "glass_full", "glass_empty"}
# Normalised mouth region, overridable per run. Same default as the Rust config.
DEFAULT_MOUTH_ZONE = [0.30, 0.52, 0.70, 1.00]
FINGERTIPS = (4, 8, 12)  # thumb, index, middle

_YOLO_CACHE: dict[str, object] = {}
_HANDS_CACHE: dict[str, object] = {}


# --------------------------------------------------------------------------------------------------
# model locations


def yolo_weights(params: dict | None = None) -> Path:
    """The weights path. ``params["yolo"]`` may also be a bool toggle: true keeps the default
    weights, false is handled by the caller as "skip YOLO"."""
    params = params or {}
    raw = params.get("yolo")
    if not raw or isinstance(raw, bool):
        raw = os.environ.get("NUTRIGLASS_YOLO") or DEFAULT_YOLO
    path = Path(raw)
    if not path.is_absolute():
        path = project_root() / path
    return path


def hand_model_path() -> Path:
    env = os.environ.get("NUTRIGLASS_HAND_MODEL")
    if env:
        return Path(env).expanduser()
    return project_root() / "models" / HAND_MODEL_NAME


def _download(url: str, dest: Path, log) -> None:
    """Downloads `url` to `dest` atomically, logging progress at 10% steps."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(dest.suffix + ".part")
    log(f"downloading {url}")
    with urllib.request.urlopen(url, timeout=60) as response, tmp.open("wb") as out:
        total = int(response.headers.get("Content-Length") or 0)
        done = 0
        step = 0
        while True:
            chunk = response.read(1 << 20)
            if not chunk:
                break
            out.write(chunk)
            done += len(chunk)
            if total and done * 10 // total > step:
                step = done * 10 // total
                log(f"hand model {step * 10}% ({done // 1024} KiB)")
    tmp.replace(dest)


def ensure_hand_model(log=lambda _m: None) -> Path | None:
    """Returns the hand landmarker model, downloading it once if needed. ``None`` on failure."""
    path = hand_model_path()
    if path.exists() and path.stat().st_size > 0:
        return path
    try:
        _download(HAND_MODEL_URL, path, log)
        return path if path.exists() else None
    except Exception as exc:  # network, permissions, disk
        log(f"hand model unavailable: {exc}")
        return None


def _load_yolo(path: Path, conf: float, log) -> tuple[object | None, str | None]:
    key = str(path)
    if key in _YOLO_CACHE:
        return _YOLO_CACHE[key], None
    try:
        from ultralytics import YOLO
    except Exception as exc:
        return None, f"ultralytics not importable: {exc}"
    if not path.exists():
        return None, f"YOLO weights not found at {path}"
    try:
        model = YOLO(str(path))
        # The first inference pays the compile/warm-up cost; do it once and cache the model.
        model.predict(np.zeros((64, 64, 3), np.uint8), conf=conf, device="cpu", verbose=False)
    except Exception as exc:
        return None, f"cannot load YOLO weights {path}: {exc}"
    _YOLO_CACHE[key] = model
    return model, None


def _load_hands(log) -> tuple[object | None, str | None]:
    key = "default"
    if key in _HANDS_CACHE:
        return _HANDS_CACHE[key], None
    try:
        from mediapipe.tasks.python import BaseOptions, vision
    except Exception as exc:
        return None, f"mediapipe not importable: {exc}"
    model = ensure_hand_model(log)
    if model is None:
        return None, "hand landmarker model unavailable"
    try:
        options = vision.HandLandmarkerOptions(
            base_options=BaseOptions(model_asset_path=str(model)),
            running_mode=vision.RunningMode.IMAGE,
            num_hands=2,
            min_hand_detection_confidence=0.4,
            min_hand_presence_confidence=0.4,
            min_tracking_confidence=0.4,
        )
        hands = vision.HandLandmarker.create_from_options(options)
    except Exception as exc:
        return None, f"cannot create hand landmarker: {exc}"
    _HANDS_CACHE[key] = hands
    return hands, None


def probe() -> dict:
    """Dependency/model availability, used by the app before running a job."""
    root = project_root()
    out = {
        "repo_root": str(root),
        "sessions_dir": str(root / "sessions"),
        "yolo_weights": str(yolo_weights()),
        "yolo_exists": yolo_weights().exists(),
        "hand_model": str(hand_model_path()),
        "hand_model_exists": hand_model_path().exists(),
        "cv2": False,
        "ultralytics": False,
        "mediapipe": False,
        "torch": False,
    }
    import importlib.util

    for name in ("cv2", "ultralytics", "mediapipe", "torch"):
        out[name] = importlib.util.find_spec(name) is not None
    return out


# --------------------------------------------------------------------------------------------------
# geometry helpers


def _clamp01(v: float) -> float:
    return float(min(max(v, 0.0), 1.0))


def _intersection(a: tuple[float, float, float, float], b: tuple[float, float, float, float]) -> float:
    w = min(a[2], b[2]) - max(a[0], b[0])
    h = min(a[3], b[3]) - max(a[1], b[1])
    return max(0.0, w) * max(0.0, h)


def _area(box: tuple[float, float, float, float]) -> float:
    return max(0.0, box[2] - box[0]) * max(0.0, box[3] - box[1])


def _mouth_rect(zone: list[float], width: int, height: int) -> tuple[float, float, float, float]:
    x0, y0, x1, y1 = (float(v) for v in zone)
    return (x0 * width, y0 * height, x1 * width, y1 * height)


def _hand_box(landmarks, width: int, height: int) -> tuple[float, float, float, float]:
    xs = [p.x for p in landmarks]
    ys = [p.y for p in landmarks]
    return (
        _clamp01(min(xs)) * width,
        _clamp01(min(ys)) * height,
        _clamp01(max(xs)) * width,
        _clamp01(max(ys)) * height,
    )


@dataclass
class BiteDetector:
    """Turns per-frame hand/food evidence into bite candidates.

    A candidate is raised when a hand touches the mouth region and food has been visible recently
    (or the hand is holding food). One candidate per contact, with a refractory gap.
    """

    min_gap_s: float = 1.5
    contact_ratio: float = 0.15
    food_window_s: float = 5.0

    def __post_init__(self) -> None:
        self.in_mouth = False
        self.last_bite_t = -1e9
        self.last_food_t = -1e9
        self.count = 0

    def update(self, t: float, hands: list[dict], foods: list[tuple[float, float, float, float]]) -> dict:
        mouth = self.mouth
        contact = 0.0
        held = False
        for hand in hands:
            box = hand["box"]
            overlap = _intersection(box, mouth) / max(_area(box), 1e-6)
            contact = max(contact, overlap)
            for tip in FINGERTIPS:
                if tip < len(hand["points"]):
                    x, y = hand["points"][tip]
                    if mouth[0] <= x <= mouth[2] and mouth[1] <= y <= mouth[3]:
                        contact = max(contact, 1.0)
            for food in foods:
                if _intersection(box, food) > 0.0:
                    held = True
        if foods:
            self.last_food_t = t
        food_recent = (t - self.last_food_t) <= self.food_window_s or held
        raised = contact >= self.contact_ratio
        bite = False
        if raised and not self.in_mouth and food_recent and (t - self.last_bite_t) >= self.min_gap_s:
            bite = True
            self.count += 1
            self.last_bite_t = t
        self.in_mouth = raised
        score = contact * 0.75 + (0.25 if held else 0.0)
        return {"bite": bite, "score": round(min(score, 1.0), 3), "contact": round(contact, 3), "held": held}

    def set_mouth(self, rect: tuple[float, float, float, float]) -> None:
        self.mouth = rect


# --------------------------------------------------------------------------------------------------
# drawing


def _annotate(frame, t: float, foods, hands, mouth, bite: bool, bites: int, fill: float | None):
    import cv2

    vis = frame.copy()
    colour_food = (171, 220, 79)  # mint accent (BGR)
    colour_hand = (255, 166, 110)
    colour_mouth = (76, 180, 233)

    cv2.rectangle(
        vis,
        (int(mouth[0]), int(mouth[1])),
        (int(mouth[2]), int(mouth[3])),
        colour_mouth,
        1 if not bite else 2,
    )
    for name, conf, box in foods:
        x0, y0, x1, y1 = (int(v) for v in box)
        cv2.rectangle(vis, (x0, y0), (x1, y1), colour_food, 2)
        cv2.putText(vis, f"{name} {conf:.2f}", (x0, max(12, y0 - 6)), 0, 0.5, colour_food, 1)
    for hand in hands:
        x0, y0, x1, y1 = (int(v) for v in hand["box"])
        cv2.rectangle(vis, (x0, y0), (x1, y1), colour_hand, 1)
        for x, y in hand["points"]:
            cv2.circle(vis, (int(x), int(y)), 2, colour_hand, -1)

    _height, width = vis.shape[:2]
    hud = f"t={t:6.1f}s  bites={bites}" + ("" if fill is None else f"  plate={fill:4.0%}")
    cv2.rectangle(vis, (0, 0), (width, 22), (10, 11, 13), -1)
    cv2.putText(vis, hud, (8, 15), 0, 0.45, (236, 231, 228), 1)
    if bite:
        cv2.circle(vis, (width - 18, 34), 8, (111, 101, 240), -1)
        cv2.putText(vis, "bite", (width - 60, 58), 0, 0.45, (111, 101, 240), 1)
    return vis


# --------------------------------------------------------------------------------------------------
# main entry point


def analyze_session(
    path: str | Path,
    params: dict | None = None,
    progress=None,
    should_stop=None,
) -> dict:
    """Runs the vision stage on a session and writes ``pipeline/`` outputs."""
    params = params or {}
    progress = progress or (lambda pct, message: None)
    should_stop = should_stop or (lambda: False)

    session = load_session(path)
    archive_results(session.root, "vision")
    if session.frames.empty or "file" not in session.frames:
        raise ValueError("session has no frames.csv; record a session with the camera first")

    frames = session.frames.copy()
    frames["device_ms"] = pd.to_numeric(frames["device_ms"], errors="coerce").fillna(0).astype("int64")
    frames["seq"] = pd.to_numeric(frames["seq"], errors="coerce").fillna(0).astype("int64")
    frames = frames.sort_values("device_ms")
    stride = max(1, int(params.get("stride") or 1))
    max_frames = max(0, int(params.get("max_frames") or 0))
    frames = frames.iloc[::stride]
    if max_frames:
        frames = frames.iloc[:max_frames]

    annotate = bool(params.get("annotate", True))
    conf = float(params.get("conf") or 0.25)
    mouth_zone = [float(v) for v in (params.get("mouth_zone") or DEFAULT_MOUTH_ZONE)]
    log_lines: list[str] = []
    progress(1.0, "loading models")

    if params.get("yolo") is False:
        model, yolo_error = None, "YOLO disabled in the run parameters"
    else:
        model, yolo_error = _load_yolo(yolo_weights(params), conf, log_lines.append)
    if model is None:
        raise RuntimeError(f"bite detection requires YOLO: {yolo_error}")
    hands_engine, hands_error = _load_hands(log_lines.append)
    if hands_engine is None:
        raise RuntimeError(f"bite detection requires hand tracking: {hands_error}")
    evidence = params.get("bite_evidence", "food")
    if evidence not in ("food", "legacy_dish"):
        raise ValueError("bite_evidence must be food or legacy_dish")
    classes = DISH_CLASSES if evidence == "legacy_dish" else {"food"}
    detector = BiteDetector(min_gap_s=float(params.get("min_bite_gap_s") or 1.5))
    detector.set_mouth((0.0, 0.0, 0.0, 0.0))  # replaced once the frame size is known

    out_dir = pipeline_dir(session.root)
    annotated_dir = out_dir / "annotated"
    if annotate:
        annotated_dir.mkdir(parents=True, exist_ok=True)

    rows: list[dict] = []
    annotated: list[str] = []
    frames_total = len(frames)
    hands_seen = 0
    food_frames = 0
    failures = 0
    t0_ms: int | None = None
    running_max_area = 0.0

    for index, (_, frame_row) in enumerate(frames.iterrows()):
        if should_stop():
            raise RuntimeError("vision cancelled")
        if index % 5 == 0:
            progress(2.0 + 96.0 * index / max(frames_total, 1), f"frame {index + 1}/{frames_total}")

        jpeg_path = session.root / "frames" / str(frame_row["file"])
        if not jpeg_path.exists():
            failures += 1
            continue
        data = np.fromfile(jpeg_path, dtype=np.uint8)
        frame = _decode(data)
        if frame is None:
            failures += 1
            continue
        height, width = frame.shape[:2]
        if t0_ms is None:
            t0_ms = int(frame_row["device_ms"])
            detector.set_mouth(_mouth_rect(mouth_zone, width, height))
        t = (int(frame_row["device_ms"]) - t0_ms) / 1000.0

        foods: list[tuple[str, float, tuple[float, float, float, float]]] = []
        if model is not None:
            try:
                result = model.predict(frame, conf=conf, device="cpu", verbose=False)[0]
                for cls, score, box in zip(
                    result.boxes.cls.tolist(),
                    result.boxes.conf.tolist(),
                    result.boxes.xyxy.tolist(),
                    strict=True,
                ):
                    name = str(model.names[int(cls)])
                    if name in classes:
                        foods.append((name, float(score), tuple(float(v) for v in box)))
            except Exception as exc:
                raise RuntimeError(f"YOLO failed on frame {index}: {exc}") from exc
        if foods:
            food_frames += 1

        detected_hands: list[dict] = []
        if hands_engine is not None:
            try:
                import mediapipe as mp

                rgb = np.ascontiguousarray(frame[:, :, ::-1])
                mp_image = mp.Image(image_format=mp.ImageFormat.SRGB, data=rgb)
                result = hands_engine.detect(mp_image)
                for landmarks in result.hand_landmarks:
                    points = [(_clamp01(p.x) * width, _clamp01(p.y) * height) for p in landmarks]
                    detected_hands.append({"box": _hand_box(landmarks, width, height), "points": points})
                hands_seen += len(detected_hands)
            except Exception as exc:
                raise RuntimeError(f"hand tracking failed on frame {index}: {exc}") from exc

        food_boxes = [box for _name, _score, box in foods]
        frame_area = max((_area(box) for box in food_boxes), default=0.0)
        running_max_area = max(running_max_area, frame_area)
        live_fill = frame_area / running_max_area if running_max_area > 1e-6 else None
        state = detector.update(t, detected_hands, food_boxes)

        row = {
            "frame": int(frame_row["seq"]),
            "t": round(t, 3),
            "device_ms": int(frame_row["device_ms"]),
            "bite": int(state["bite"]),
            "score": state["score"],
            "mouth_contact": state["contact"],
            "hand": _best_hand(detected_hands),
            "food": max(foods, key=lambda f: f[1])[2] if foods else None,
            "food_area": max((_area(box) for box in food_boxes), default=0.0),
            "mouth": detector.mouth,
        }
        rows.append(row)

        if annotate and len(annotated) < 600:
            vis = _annotate(
                frame, t, foods, detected_hands, detector.mouth, bool(state["bite"]), detector.count, live_fill
            )
            target = annotated_dir / f"{jpeg_path.stem}.jpg"
            import cv2

            if not cv2.imwrite(str(target), vis, [int(cv2.IMWRITE_JPEG_QUALITY), 82]):
                raise OSError(f"cannot save annotation for frame {index}")
            annotated.append(str(target))

    if should_stop():
        raise RuntimeError("vision cancelled")
    if not rows:
        raise ValueError("no readable camera frames")
    progress(98.0, "writing outputs")

    # Plate progress: food box area relative to the largest area seen in this session.
    max_area = max((row["food_area"] for row in rows), default=0.0)
    for row in rows:
        row["fill"] = round(row["food_area"] / max_area, 4) if max_area > 1e-6 else None
    for row in rows:
        row.pop("food_area", None)

    table = _rows_to_frame(rows)
    detections_csv = out_dir / "detections.csv"
    table.to_csv(detections_csv, index=False)

    summary = {
        "session": session.id,
        "available": True,
        "bite_evidence": evidence,
        "yolo": model is not None,
        "hands": hands_engine is not None,
        "notes": [note for note in (yolo_error, hands_error) if note] + log_lines,
        "frames_total": int(len(session.frames)),
        "frames_processed": int(len(rows)),
        "stride": stride,
        "duration_s": round(float(rows[-1]["t"]), 2) if rows else 0.0,
        "bites": int(detector.count),
        "bites_per_min": round(detector.count / max(rows[-1]["t"] / 60.0, 1e-6), 1)
        if rows and rows[-1]["t"] > 0
        else 0.0,
        "hands_seen": int(hands_seen),
        "food_frames": int(food_frames),
        "food_fraction": round(food_frames / max(len(rows), 1), 3),
        "mean_fill": round(float(np.mean([r["fill"] for r in rows if r["fill"] is not None])), 3)
        if any(r["fill"] is not None for r in rows)
        else None,
        "mouth_zone": mouth_zone,
        "conf": conf,
        "failures": failures,
        "cancelled": False,
        "annotated": annotated,
        "detections_csv": str(detections_csv),
    }
    (out_dir / "vision_summary.json").write_text(json.dumps(summary, indent=2))
    summary["summary_json"] = str(out_dir / "vision_summary.json")
    summary["preview"] = annotated[0] if annotated else None

    progress(100.0, f"vision done: {summary['bites']} bite candidates")
    return {"summary": summary, "detections": _json_rows(rows), "preview": summary["preview"]}


def _decode(data: np.ndarray):
    try:
        import cv2

        return cv2.imdecode(data, cv2.IMREAD_COLOR)
    except Exception:
        return None


def _best_hand(hands: list[dict]) -> tuple[float, float, float, float] | None:
    if not hands:
        return None
    return max(hands, key=lambda h: _area(h["box"]))["box"]


def _rows_to_frame(rows: list[dict]) -> pd.DataFrame:
    def box_cols(box, prefix: str) -> dict:
        if box is None:
            return {f"{prefix}_{k}": None for k in ("x0", "y0", "x1", "y1")}
        return {f"{prefix}_{k}": round(float(v), 1) for k, v in zip(("x0", "y0", "x1", "y1"), box, strict=True)}

    flat = []
    for row in rows:
        entry = {
            "frame": row["frame"],
            "t": row["t"],
            "device_ms": row["device_ms"],
            "bite": row["bite"],
            "score": row["score"],
            "mouth_contact": row["mouth_contact"],
            "fill": row["fill"],
        }
        entry.update(box_cols(row["hand"], "hand"))
        entry.update(box_cols(row["food"], "food"))
        entry.update(box_cols(row["mouth"], "mouth"))
        flat.append(entry)
    return pd.DataFrame(flat)


def _json_rows(rows: list[dict]) -> list[dict]:
    return [
        {
            "frame": r["frame"],
            "t": r["t"],
            "device_ms": r["device_ms"],
            "bite": bool(r["bite"]),
            "score": r["score"],
            "mouth_contact": r["mouth_contact"],
            "hand": list(r["hand"]) if r["hand"] else None,
            "food": list(r["food"]) if r["food"] else None,
            "mouth": list(r["mouth"]),
            "fill": r["fill"],
        }
        for r in rows
    ]


def load_detections(path: str | Path) -> pd.DataFrame:
    """Reads ``pipeline/detections.csv`` for the fusion stage."""
    csv = pipeline_dir(path) / "detections.csv"
    if not csv.exists():
        raise FileNotFoundError("vision analysis has not run for this session")
    return pd.read_csv(csv)
