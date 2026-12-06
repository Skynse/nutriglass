"""Discover, validate and load recorded NutriGlass sessions."""

from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path

import pandas as pd


def repo_root() -> Path:
    path = Path(__file__).resolve()
    for parent in path.parents:
        if (parent / "pyproject.toml").exists() and (parent / "src").exists():
            return parent
    return Path.cwd()


SESSIONS = repo_root() / "sessions"


@dataclass
class SessionData:
    root: Path
    manifest: dict
    sensor: pd.DataFrame
    frames: pd.DataFrame

    @property
    def id(self) -> str:
        return str(self.manifest.get("id", self.root.name))

    @property
    def duration_s(self) -> float:
        if self.sensor.empty:
            return float(self.manifest.get("duration_s", 0.0))
        ms = self.sensor["device_ms"].astype("int64")
        return float((ms.max() - ms.min()) / 1000.0)


def list_sessions(base: Path | None = None) -> list[dict]:
    base = Path(base) if base else SESSIONS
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
    manifest_path = root / "session.json"
    manifest = json.loads(manifest_path.read_text()) if manifest_path.exists() else {"id": root.name}
    sensor = pd.DataFrame()
    sensor_path = root / "sensor.csv"
    if sensor_path.exists() and sensor_path.stat().st_size > 0:
        sensor = pd.read_csv(sensor_path)
        if "chewing" in sensor:
            sensor["chewing"] = sensor["chewing"].astype(int)
    frames = pd.DataFrame()
    frames_path = root / "frames.csv"
    if frames_path.exists() and frames_path.stat().st_size > 0:
        frames = pd.read_csv(frames_path)
    return SessionData(root=root, manifest=manifest, sensor=sensor, frames=frames)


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
            summary["chews"] = int(sensor["chews"].max())
    if not frames.empty:
        first = frames.iloc[0]["file"]
        summary["preview"] = str(session.root / "frames" / first)
    return summary


def relative_seconds(values: pd.Series) -> pd.Series:
    v = values.astype("float64")
    return (v - v.iloc[0]) / 1000.0
