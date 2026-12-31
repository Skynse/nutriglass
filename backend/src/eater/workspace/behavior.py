"""Behaviour stage: meal KPIs and the PNG report the app shows.

It reads whatever is available — sensor always, vision/fusion when they ran — and writes
``pipeline/metrics.json`` plus four plots. Plots use the app's dark palette so they sit inside the
UI without a white card glaring back at the user.
"""

from __future__ import annotations

import json
import os
from pathlib import Path

import numpy as np
import pandas as pd

from .sessions import archive_results, load_session, pipeline_dir, project_root, relative_seconds, session_chews

# Matplotlib wants a writable config dir; ~/.config may be read-only in sandboxes.
_MPL_CACHE = project_root() / ".cache" / "matplotlib"
_MPL_CACHE.mkdir(parents=True, exist_ok=True)
os.environ.setdefault("MPLCONFIGDIR", str(_MPL_CACHE))

BG = "#1f2227"
PANEL = "#17191d"
TEXT = "#e4e7ec"
DIM = "#9aa1ad"
FAINT = "#626976"
ACCENT = "#4fdcab"
BLUE = "#6ea6ff"
WARNING = "#e9b44c"
DANGER = "#f0656f"


def _plt():
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    return plt


def _figure(width=11.0, height=3.6):
    plt = _plt()
    fig, ax = plt.subplots(figsize=(width, height))
    fig.patch.set_facecolor(BG)
    ax.set_facecolor(PANEL)
    for spine in ax.spines.values():
        spine.set_color("#2a2e35")
    ax.tick_params(colors=DIM, labelsize=9)
    ax.xaxis.label.set_color(DIM)
    ax.yaxis.label.set_color(DIM)
    ax.title.set_color(TEXT)
    ax.grid(True, color="#ffffff14", linewidth=0.6)
    return fig, ax


def _save(fig, path: Path) -> str:
    fig.tight_layout()
    fig.savefig(path, dpi=120, facecolor=fig.get_facecolor())
    _plt().close(fig)
    return str(path)


def _runs(flags: np.ndarray, t: np.ndarray) -> list[tuple[float, float]]:
    """Contiguous runs of a boolean array as (start_s, end_s)."""
    runs: list[tuple[float, float]] = []
    start = None
    for index, flag in enumerate(flags):
        if flag and start is None:
            start = t[index]
        elif not flag and start is not None:
            runs.append((float(start), float(t[index])))
            start = None
    if start is not None:
        runs.append((float(start), float(t[-1])))
    return runs


def _load_optional(path: Path) -> pd.DataFrame:
    if not path.exists():
        return pd.DataFrame()
    return pd.read_csv(path)


def compute_metrics(session) -> dict:
    sensor = session.sensor
    out_dir = pipeline_dir(session.root)
    fusion = _load_optional(out_dir / "fusion.csv")
    detections = _load_optional(out_dir / "detections.csv")

    if sensor.empty:
        raise ValueError("session has no sensor data")

    t = relative_seconds(sensor["device_ms"]).to_numpy(dtype=float)
    dt = np.diff(t)
    rate_hz = 1.0 / float(np.median(dt)) if len(dt) else float(session.manifest.get("sensor_rate_hz") or 50.0)
    envelope = sensor["envelope"].to_numpy(dtype=float) if "envelope" in sensor else np.zeros_like(t)
    chewing = sensor["chewing"].to_numpy(dtype=int) if "chewing" in sensor else np.zeros(len(t), int)
    rate_series = sensor["rate_cpm"].to_numpy(dtype=float) if "rate_cpm" in sensor else np.zeros_like(t)
    counts = session_chews(session) if "chews" in sensor else None
    chews_total = int(counts.iloc[-1]) if counts is not None else None

    bouts = _runs(chewing.astype(bool), t)
    bout_lengths = np.array([end - start for start, end in bouts], dtype=float)
    chew_rates = rate_series[chewing.astype(bool) & (rate_series > 0)]
    gaps = dt[dt > 0.1] if len(dt) else np.zeros(0)

    bites_camera = int(len(fusion)) if not fusion.empty else 0
    if not fusion.empty and "confirmed" in fusion:
        confirmed = fusion[fusion["confirmed"].astype(int) == 1]
    else:
        confirmed = pd.DataFrame()
    bites_fused = int(len(confirmed))
    bite_times = confirmed["t"].to_numpy(dtype=float) if not confirmed.empty else np.zeros(0)
    camera_times = fusion["t"].to_numpy(dtype=float) if not fusion.empty else np.zeros(0)
    intervals = np.diff(bite_times) if len(bite_times) > 1 else np.zeros(0)

    duration_source = "unavailable"
    if len(bite_times) > 1:
        duration_source = "confirmed_bite_span"
        meal_start, meal_end = float(bite_times[0]), float(bite_times[-1])
    elif bouts:
        duration_source = "chewing_bout_span"
        meal_start, meal_end = bouts[0][0], bouts[-1][1]
    else:
        meal_start, meal_end = None, None
    meal_duration = round(meal_end - meal_start, 2) if meal_start is not None and meal_end is not None else None

    plate = {"start_fill": None, "end_fill": None, "consumed_fraction": None}
    if not detections.empty and "fill" in detections:
        fills = detections["fill"].dropna()
        if len(fills):
            plate["start_fill"] = round(float(fills.iloc[0]), 3)
            plate["end_fill"] = round(float(fills.iloc[-1]), 3)
            if plate["start_fill"]:
                plate["consumed_fraction"] = round(1.0 - plate["end_fill"] / plate["start_fill"], 3)

    metrics = {
        "session": session.id,
        "duration_s": round(float(t[-1] - t[0]), 2),
        "samples": int(len(sensor)),
        "frames": int(len(session.frames)),
        "sensor_rate_hz": round(rate_hz, 1),
        "sensor_gap_fraction": round(float(len(gaps)) / max(len(dt), 1), 4),
        "chews_total": chews_total,
        "chewing_fraction": round(float(np.mean(chewing)), 3),
        "active_chewing_s": round(float(bout_lengths.sum()), 2) if len(bout_lengths) else 0.0,
        "chewing_bouts": int(len(bouts)),
        "mean_bout_s": round(float(bout_lengths.mean()), 2) if len(bout_lengths) else None,
        "longest_bout_s": round(float(bout_lengths.max()), 2) if len(bout_lengths) else None,
        "chew_rate_cpm": round(float(np.median(chew_rates)), 1) if len(chew_rates) else None,
        "chew_rate_cv": round(float(np.std(chew_rates) / np.mean(chew_rates)), 3)
        if len(chew_rates) and np.mean(chew_rates) > 0
        else None,
        "bites_camera": bites_camera,
        "bites_fused": bites_fused,
        "bite_rate_per_min": round(bites_fused / meal_duration * 60.0, 1)
        if len(bite_times) > 1 and meal_duration and meal_duration > 0
        else None,
        "bite_interval_mean_s": round(float(intervals.mean()), 2) if len(intervals) else None,
        "bite_interval_std_s": round(float(intervals.std()), 2) if len(intervals) > 1 else None,
        "longest_pause_s": round(float(intervals.max()), 2) if len(intervals) else None,
        "meal_start_s": round(meal_start, 2) if meal_start is not None else None,
        "meal_end_s": round(meal_end, 2) if meal_end is not None else None,
        "meal_duration_s": meal_duration,
        "duration_source": duration_source,
        "confirmed_bite_span_s": meal_duration if len(bite_times) > 1 else None,
        "chewing_bout_span_s": round(bouts[-1][1] - bouts[0][0], 2) if bouts else None,
        "plate": plate,
        "quality": {
            "sensor": bool(len(sensor) > 10),
            "vision": bool(not detections.empty),
            "fusion": "confirmed" in fusion,
            "camera_bites": bites_camera,
            "confirmed": bites_fused,
        },
    }
    return {
        "metrics": metrics,
        "t": t,
        "envelope": envelope,
        "chewing": chewing,
        "rate_series": rate_series,
        "chews_series": counts.to_numpy(dtype=float) if counts is not None else np.zeros_like(t),
        "bout_lengths": bout_lengths,
        "bouts": bouts,
        "bite_times": bite_times,
        "camera_times": camera_times,
        "fusion": fusion,
        "intervals": intervals,
    }


def _plot_timeline(data, out_dir: Path) -> str:
    fig, ax = _figure()
    t = data["t"]
    ax.fill_between(t, 0, data["chewing"] * 1.0, step="post", color=ACCENT, alpha=0.12, label="chewing")
    ax.plot(t, data["envelope"], color=ACCENT, linewidth=0.8, label="envelope (mV)")
    for start, end in data["bouts"]:
        ax.axvspan(start, end, color=ACCENT, alpha=0.06)
    for bite in data["camera_times"]:
        ax.axvline(bite, color=FAINT, linewidth=0.8, linestyle=":")
    for bite in data["bite_times"]:
        ax.axvline(bite, color=DANGER, linewidth=1.2)
    ax.set_xlabel("time (s)")
    ax.set_ylabel("envelope (mV)")
    ax.set_title("Chewing activity and bites")
    handles, labels = ax.get_legend_handles_labels()
    if data["camera_times"].size:
        from matplotlib.lines import Line2D

        handles.append(Line2D([0], [0], color=FAINT, linestyle=":", label="camera bite candidate"))
        labels.append("camera bite candidate")
    if data["bite_times"].size:
        from matplotlib.lines import Line2D

        handles.append(Line2D([0], [0], color=DANGER, linewidth=1.2, label="confirmed bite"))
        labels.append("confirmed bite")
    ax.legend(handles, labels, loc="upper right", fontsize=8, facecolor=PANEL, edgecolor="#2a2e35", labelcolor=TEXT)
    return _save(fig, out_dir / "behavior_timeline.png")


def _plot_bite_intervals(data, out_dir: Path) -> str:
    fig, ax = _figure(height=3.2)
    intervals = data["intervals"]
    if len(intervals) == 0:
        ax.text(0.5, 0.5, "not enough confirmed bites", ha="center", va="center", color=DIM, transform=ax.transAxes)
        ax.set_xticks([])
        ax.set_yticks([])
    else:
        ax.hist(intervals, bins=min(20, max(4, len(intervals))), color=BLUE, alpha=0.85, edgecolor=BG)
        ax.axvline(float(np.mean(intervals)), color=WARNING, linewidth=1.2, label=f"mean {np.mean(intervals):.1f} s")
        ax.legend(facecolor=PANEL, edgecolor="#2a2e35", labelcolor=TEXT, fontsize=8)
        ax.set_xlabel("bite interval (s)")
        ax.set_ylabel("count")
    ax.set_title("Bite intervals")
    return _save(fig, out_dir / "behavior_bite_intervals.png")


def _plot_chew_rate(data, out_dir: Path) -> str:
    fig, ax = _figure()
    t = data["t"]
    rate = data["rate_series"]
    chewing = data["chewing"].astype(bool)
    ax.plot(t[chewing], rate[chewing], ".", markersize=2, color=BLUE, label="chew rate (cpm)")
    if chewing.any() and np.any(rate[chewing] > 0):
        median = float(np.median(rate[chewing][rate[chewing] > 0]))
        ax.axhline(median, color=ACCENT, linewidth=1.0, linestyle="--", label=f"median {median:.0f} cpm")
    ax.set_xlabel("time (s)")
    ax.set_ylabel("chews per minute")
    ax.set_title("Chew rate")
    ax.legend(facecolor=PANEL, edgecolor="#2a2e35", labelcolor=TEXT, fontsize=8)
    return _save(fig, out_dir / "behavior_chew_rate.png")


def _plot_cumulative(data, out_dir: Path) -> str:
    fig, ax = _figure()
    t = data["t"]
    ax.plot(t, data["chews_series"], color=ACCENT, linewidth=1.4, label="chews")
    ax.set_xlabel("time (s)")
    ax.set_ylabel("cumulative chews")
    if data["bite_times"].size:
        ax2 = ax.twinx()
        ax2.set_facecolor("none")
        ax2.plot(
            data["bite_times"],
            np.arange(1, len(data["bite_times"]) + 1),
            color=DANGER,
            linewidth=1.4,
            label="confirmed bites",
        )
        ax2.tick_params(colors=DIM, labelsize=9)
        ax2.yaxis.label.set_color(DIM)
        ax2.set_ylabel("cumulative bites", color=DIM)
        lines = ax.get_lines() + ax2.get_lines()
        ax.legend(
            lines,
            [line.get_label() for line in lines],
            facecolor=PANEL,
            edgecolor="#2a2e35",
            labelcolor=TEXT,
            fontsize=8,
        )
    else:
        ax.legend(facecolor=PANEL, edgecolor="#2a2e35", labelcolor=TEXT, fontsize=8)
    ax.set_title("Cumulative intake")
    return _save(fig, out_dir / "behavior_cumulative.png")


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
    archive_results(session.root, "behavior")
    progress(10.0, "computing metrics")
    data = compute_metrics(session)
    if should_stop():
        raise RuntimeError("cancelled")
    progress(40.0, "plotting timeline")
    plots = {
        "timeline": _plot_timeline(data, out_dir),
        "bite_intervals": _plot_bite_intervals(data, out_dir),
        "chew_rate": _plot_chew_rate(data, out_dir),
        "cumulative": _plot_cumulative(data, out_dir),
    }
    progress(90.0, "writing metrics")
    metrics = data["metrics"]
    metrics["plots"] = plots
    metrics_json = out_dir / "metrics.json"
    metrics_json.write_text(json.dumps(metrics, indent=2))
    progress(100.0, "behaviour done")
    return {"metrics": metrics, "plots": plots, "metrics_json": str(metrics_json)}
