"""Discover, validate and load recorded NutriGlass sessions.

A session is one directory under ``<repo>/sessions/<id>/`` written by the Rust app:

.. code-block::

    session.json   SessionManifest
    sensor.csv     host_ms,device_ms,seq,envelope,threshold,noise,chewing,chews,rate_cpm,bias
    events.csv     host_ms,device_ms,seq,event,value
    frames.csv     seq,device_ms,host_ms,file,bytes
    frames/        JPEGs
    pipeline/      analysis outputs (created by this backend)
"""

from __future__ import annotations

import json
import os
import tempfile
from dataclasses import dataclass
from pathlib import Path

import pandas as pd


def project_root() -> Path:
    """The repository root, i.e. the parent of ``backend/``.

    Overridable with ``NUTRIGLASS_ROOT`` so tests and headless runs can point elsewhere.
    """
    env = os.environ.get("NUTRIGLASS_ROOT")
    if env:
        return Path(env).expanduser().resolve()
    here = Path(__file__).resolve()
    for parent in here.parents:
        if (parent / "backend" / "pyproject.toml").exists() and (parent / "crates").is_dir():
            return parent
    # Installed as a wheel: fall back to the current directory, which is what the Rust app uses.
    return Path.cwd().resolve()


def sessions_dir() -> Path:
    """Where the Rust app writes sessions. Overridable with ``NUTRIGLASS_SESSIONS``."""
    env = os.environ.get("NUTRIGLASS_SESSIONS")
    if env:
        return Path(env).expanduser().resolve()
    return project_root() / "sessions"


def pipeline_dir(root: str | Path) -> Path:
    """The per-session output directory, created on demand."""
    out = Path(root) / "pipeline"
    out.mkdir(parents=True, exist_ok=True)
    return out


def archive_results(root: Path, stage: str) -> None:
    """Retire derived files and their dependents before a rerun, preserving prior work."""
    out = pipeline_dir(root)
    files = {
        "vision": ["vision_summary.json", "detections.csv", "annotated"],
        "fusion": ["fusion_summary.json", "fusion.csv"],
        "behavior": ["metrics.json", *[p.name for p in out.glob("behavior_*.png")]],
    }
    archive = None
    for name in list(files)[list(files).index(stage):]:
        for filename in files[name]:
            original = out / filename
            if original.exists():
                if archive is None:
                    archive = Path(tempfile.mkdtemp(prefix=".previous-", dir=out))
                original.rename(archive / filename)


def session_chews(session: SessionData) -> pd.Series:
    """Firmware reports total since boot. Only increments within the session are observed."""
    sensor = session.sensor
    counts = sensor["chews"].astype("int64")
    if (counts.diff() < 0).any():
        raise ValueError("device chew counter reset; separate the recordings before analysis")
    # Older device recordings can include an initial history buffer. When
    # present, use the last count before camera observation as the baseline.
    baseline = counts.iloc[0]
    if (
        session.manifest.get("source") == "device"
        and not session.manifest.get("recording_start_device_ms")
        and not session.frames.empty
        and "device_ms" in session.frames
    ):
        before = counts[sensor["device_ms"] < session.frames["device_ms"].iloc[0]]
        if not before.empty:
            baseline = before.iloc[-1]
    return (counts - baseline).clip(lower=0)


def _read_csv(path: Path) -> pd.DataFrame:
    if not path.exists() or path.stat().st_size == 0:
        return pd.DataFrame()
    try:
        return pd.read_csv(path)
    except Exception:
        return pd.DataFrame()


@dataclass
class SessionData:
    root: Path
    manifest: dict
    sensor: pd.DataFrame
    frames: pd.DataFrame
    events: pd.DataFrame

    @property
    def id(self) -> str:
        return str(self.manifest.get("id", self.root.name))

    @property
    def duration_s(self) -> float:
        if self.sensor.empty:
            return float(self.manifest.get("duration_s", 0.0))
        ms = self.sensor["device_ms"].astype("int64")
        return float((ms.max() - ms.min()) / 1000.0)

    @property
    def frame_paths(self) -> list[Path]:
        if self.frames.empty or "file" not in self.frames:
            return []
        root = self.root / "frames"
        paths = [root / str(name) for name in self.frames["file"]]
        return [p for p in paths if p.exists()]


def list_sessions(base: Path | None = None) -> list[dict]:
    base = Path(base) if base else sessions_dir()
    if not base.exists():
        return []
    out = []
    for path in sorted(base.iterdir(), reverse=True):
        if not path.is_dir():
            continue
        manifest_path = path / "session.json"
        if not manifest_path.exists():
            continue
        try:
            manifest = json.loads(manifest_path.read_text())
        except Exception:
            continue
        frames_dir = path / "frames"
        preview = None
        if frames_dir.exists():
            jpgs = sorted(frames_dir.glob("*.jpg"))
            if jpgs:
                preview = str(jpgs[0])
        out.append(
            {
                "id": manifest.get("id", path.name),
                "path": str(path),
                "manifest": manifest,
                "has_sensor": (path / "sensor.csv").exists(),
                "has_frames": (path / "frames.csv").exists(),
                "preview": preview,
            }
        )
    return out


def load_session(path: str | Path) -> SessionData:
    root = Path(path)
    if not root.is_absolute():
        root = (sessions_dir() / root).resolve()
    if not root.exists():
        raise FileNotFoundError(f"session not found: {root}")
    manifest_path = root / "session.json"
    manifest = json.loads(manifest_path.read_text()) if manifest_path.exists() else {"id": root.name}
    if manifest.get("source") == "device" and not manifest.get("finished_at"):
        raise ValueError("recording is unfinished or interrupted; inspect raw files before analysis")
    sensor = _read_csv(root / "sensor.csv")
    if "device_ms" in sensor and (sensor["device_ms"].diff() <= 0).any():
        raise ValueError("non-increasing sensor clock; check for a device reboot")
    if "chewing" in sensor:
        sensor["chewing"] = sensor["chewing"].astype(int)
    frames = _read_csv(root / "frames.csv")
    events = _read_csv(root / "events.csv")
    return SessionData(root=root, manifest=manifest, sensor=sensor, frames=frames, events=events)


def scan_session(path: str | Path) -> dict:
    session = load_session(path)
    sensor = session.sensor
    frames = session.frames
    summary = {
        "id": session.id,
        "path": str(session.root),
        "manifest": session.manifest,
        "samples": int(len(sensor)),
        "frames": int(len(frames)),
        "duration_s": round(session.duration_s, 2),
        "sensor_rate_hz": None,
        "chews": None,
        "chewing_fraction": None,
        "preview": None,
        "has_signal": (session.root / "pipeline" / "signal.csv").exists(),
        "has_vision": (session.root / "pipeline" / "detections.csv").exists(),
        "has_fusion": (session.root / "pipeline" / "fusion.csv").exists(),
        "has_behavior": (session.root / "pipeline" / "metrics.json").exists(),
    }
    if not sensor.empty and len(sensor) > 1:
        dt = sensor["device_ms"].astype("int64").diff().median() / 1000.0
        summary["sensor_rate_hz"] = round(1.0 / dt, 1) if dt > 0 else None
        if "chewing" in sensor:
            summary["chewing_fraction"] = round(float(sensor["chewing"].mean()), 3)
        if "chews" in sensor:
            summary["chews"] = int(session_chews(session).iloc[-1])
    if not frames.empty and "file" in frames:
        first = frames.iloc[0]["file"]
        candidate = session.root / "frames" / str(first)
        if candidate.exists():
            summary["preview"] = str(candidate)
    return summary


def relative_seconds(values: pd.Series) -> pd.Series:
    v = values.astype("float64")
    return (v - v.iloc[0]) / 1000.0
