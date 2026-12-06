"""Fusion stage: decide which camera bite candidates the jaw sensor confirms.

The camera proposes a bite when a hand reaches the mouth while food is visible. The sensor knows
when the jaw is actually working. Each candidate is scored against the jaw activity in a window
around it; the fused count, duration and rate are the ones the behaviour stage reports.

Both streams are on the device clock (``device_ms``), so no clock fitting is needed: the sensor
samples and the frame timestamps were taken by the same board.
"""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import pandas as pd

from .sessions import load_session, pipeline_dir, relative_seconds


@dataclass
class JawSeries:
    t: np.ndarray
    jaw: np.ndarray
    chewing: np.ndarray
    envelope: np.ndarray
    threshold: np.ndarray
    noise: np.ndarray
    t0_ms: float


def jaw_series(session) -> JawSeries:
    """Normalised jaw activity in 0..1 plus the raw traces, on a seconds timeline."""
    sensor = session.sensor
    if sensor.empty:
        raise ValueError("session has no sensor data")
    t = relative_seconds(sensor["device_ms"]).to_numpy(dtype=float)
    envelope = sensor["envelope"].to_numpy(dtype=float) if "envelope" in sensor else np.zeros_like(t)
    threshold = sensor["threshold"].to_numpy(dtype=float) if "threshold" in sensor else np.zeros_like(t)
    noise = sensor["noise"].to_numpy(dtype=float) if "noise" in sensor else np.zeros_like(t)
    chewing = sensor["chewing"].to_numpy(dtype=int) if "chewing" in sensor else np.zeros(len(t), int)

    span = np.maximum(threshold - noise, 1e-3)
    activity = np.clip((envelope - noise) / span, 0.0, 2.0) / 2.0
    # The firmware's rhythm detector is the better signal when it is sure; blend it in.
    jaw = np.clip(np.maximum(activity, chewing.astype(float) * 0.9), 0.0, 1.0)
    return JawSeries(
        t=t,
        jaw=jaw,
        chewing=chewing,
        envelope=envelope,
        threshold=threshold,
        noise=noise,
        t0_ms=float(sensor["device_ms"].iloc[0]),
    )


def _window_mean(t: np.ndarray, values: np.ndarray, start: float, end: float) -> float:
    if end <= start:
        return 0.0
    lo = int(np.searchsorted(t, start, side="left"))
    hi = int(np.searchsorted(t, end, side="right"))
    if hi <= lo:
        return 0.0
    return float(np.mean(values[lo:hi]))


def _binned(t: np.ndarray, values: np.ndarray, bin_s: float) -> tuple[np.ndarray, np.ndarray]:
    if len(t) == 0:
        return np.zeros(0), np.zeros(0)
    bins = np.floor(t / bin_s).astype(int)
    bins = bins - bins.min()
    grouped = pd.Series(values).groupby(bins).mean()
    centres = (grouped.index.to_numpy() + 0.5) * bin_s
    return centres, grouped.to_numpy(dtype=float)


def analyze_session(
    path: str | Path,
    params: dict | None = None,
    progress=None,
    should_stop=None,
) -> dict:
    params = params or {}
    progress = progress or (lambda pct, message: None)
    should_stop = should_stop or (lambda: False)

    session = load_session(path)
    out_dir = pipeline_dir(session.root)
    detections_path = out_dir / "detections.csv"
    if not detections_path.exists():
        raise ValueError("vision analysis has not run for this session (pipeline/detections.csv missing)")

    window_s = float(params.get("window_s") or 1.0)
    accept = float(params.get("accept") or 0.35)
    bin_s = float(params.get("bin_s") or 0.25)

    progress(5.0, "loading sensor and detections")
    jaw = jaw_series(session)
    detections = pd.read_csv(detections_path)
    if detections.empty:
        raise ValueError("vision produced no detections")
    if "device_ms" not in detections:
        raise ValueError("detections.csv has no device_ms column")

    # Vision time is relative to the first analysed frame; convert to the sensor's timeline.
    detections["t_sensor"] = (detections["device_ms"].astype("float64") - jaw.t0_ms) / 1000.0
    candidates = detections[detections.get("bite", 0).astype(int) == 1].copy()
    candidates = candidates.sort_values("t_sensor")

    sensor_start = float(jaw.t[0])
    sensor_end = float(jaw.t[-1])
    rows = []
    for index, (_, candidate) in enumerate(candidates.iterrows()):
        if should_stop():
            break
        if index % 10 == 0:
            progress(10.0 + 80.0 * index / max(len(candidates), 1), f"bite {index + 1}/{len(candidates)}")
        t = float(candidate["t_sensor"])
        inside = sensor_start - 0.5 <= t <= sensor_end + 0.5
        before = _window_mean(jaw.t, jaw.jaw, t - window_s, t)
        after = _window_mean(jaw.t, jaw.jaw, t, t + window_s)
        chewing_fraction = _window_mean(jaw.t, jaw.chewing.astype(float), t - window_s, t + window_s)
        peak = _window_mean(jaw.t, jaw.jaw, t - window_s, t + window_s)
        confirmed = bool(inside and (chewing_fraction >= accept or peak >= accept))
        rows.append(
            {
                "t": round(t, 3),
                "device_ms": int(candidate["device_ms"]),
                "score": round(float(candidate.get("score", 0.0) or 0.0), 3),
                "jaw_before": round(before, 3),
                "jaw_after": round(after, 3),
                "jaw_peak": round(peak, 3),
                "chewing_fraction": round(chewing_fraction, 3),
                "confirmed": int(confirmed),
                "inside_sensor": int(inside),
            }
        )

    progress(92.0, "summarising")
    fusion = pd.DataFrame(rows)
    fusion_csv = out_dir / "fusion.csv"
    if not fusion.empty:
        fusion = fusion.sort_values("t").reset_index(drop=True)
    fusion.to_csv(fusion_csv, index=False)

    # Timeline for the UI: binned jaw activity, bite impulses and confirmed bite impulses.
    t_bin, jaw_bin = _binned(jaw.t, jaw.jaw, bin_s)
    bite_bin = np.zeros_like(t_bin)
    confirmed_bin = np.zeros_like(t_bin)
    for row in rows:
        idx = int(np.searchsorted(t_bin, row["t"], side="left"))
        idx = min(max(idx, 0), len(bite_bin) - 1) if len(bite_bin) else 0
        if len(bite_bin):
            bite_bin[idx] = 1.0
            if row["confirmed"]:
                confirmed_bin[idx] = 1.0
    if len(t_bin):
        bite_bin = _spread_impulses(bite_bin, 2)
        confirmed_bin = _spread_impulses(confirmed_bin, 2)

    bites_camera = int(len(rows))
    confirmed = int(sum(row["confirmed"] for row in rows))
    times = [row["t"] for row in rows]
    confirmed_times = [row["t"] for row in rows if row["confirmed"]]
    camera_duration = round(times[-1] - times[0], 2) if len(times) > 1 else 0.0
    fused_duration = round(confirmed_times[-1] - confirmed_times[0], 2) if len(confirmed_times) > 1 else 0.0
    around = float(np.mean([row["chewing_fraction"] for row in rows])) if rows else 0.0
    unconfirmed_times = [row["t"] for row in rows if not row["confirmed"]]

    summary = {
        "session": session.id,
        "window_s": window_s,
        "accept": accept,
        "bites_camera": bites_camera,
        "bites_fused": confirmed,
        "rejected": bites_camera - confirmed,
        "agreement": round(confirmed / bites_camera, 3) if bites_camera else None,
        "camera_duration_s": camera_duration,
        "fused_duration_s": fused_duration,
        "camera_rate_per_min": round(bites_camera / camera_duration * 60.0, 1) if camera_duration > 0 else None,
        "fused_rate_per_min": round(confirmed / fused_duration * 60.0, 1) if fused_duration > 0 else None,
        "chewing_around_bite": round(around, 3),
        "jaw_mean": round(float(np.mean(jaw.jaw)), 3),
        "chewing_fraction": round(float(np.mean(jaw.chewing)), 3),
        "sensor_duration_s": round(sensor_end - sensor_start, 2),
        "unconfirmed_t": [round(t, 3) for t in unconfirmed_times[:200]],
        "fusion_csv": str(fusion_csv),
    }
    (out_dir / "fusion_summary.json").write_text(json.dumps(summary, indent=2))

    progress(100.0, f"fusion done: {confirmed}/{bites_camera} bites confirmed")
    return {
        "summary": summary,
        "series": {
            "t": t_bin.round(3).tolist(),
            "jaw": jaw_bin.round(3).tolist(),
            "bite": bite_bin.tolist(),
            "confirmed": confirmed_bin.tolist(),
        },
        "rows": rows[:5000],
    }


def _spread_impulses(values: np.ndarray, radius: int) -> np.ndarray:
    """Makes single-bin impulses visible as thin spikes in a line plot."""
    out = values.copy()
    for index in np.nonzero(values)[0]:
        for offset in range(1, radius + 1):
            out[max(0, index - offset)] = min(1.0, values[index] * (1.0 - offset / (radius + 1)))
            out[min(len(out) - 1, index + offset)] = min(1.0, values[index] * (1.0 - offset / (radius + 1)))
    return out


def load_fusion(path: str | Path) -> pd.DataFrame:
    csv = pipeline_dir(path) / "fusion.csv"
    if not csv.exists():
        raise FileNotFoundError("fusion analysis has not run for this session")
    return pd.read_csv(csv)
