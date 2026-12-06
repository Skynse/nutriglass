"""Shared fixtures: synthetic sessions built on the fly."""

from __future__ import annotations

import json
import sys
from pathlib import Path

import numpy as np
import pandas as pd
import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "backend" / "src"))

from eater.workspace.demo import build_session  # noqa: E402

SENSOR_HEADER = "host_ms,device_ms,seq,envelope,threshold,noise,chewing,chews,rate_cpm,bias"


@pytest.fixture(scope="session")
def demo_session(tmp_path_factory) -> Path:
    """A full 12 s session with frames; shared by tests that only read it."""
    base = tmp_path_factory.mktemp("nutriglass")
    return build_session(base / "demo-1", duration_s=12.0, fps=4.0, session_id="demo-1")


@pytest.fixture
def sensor_factory(tmp_path):
    """Builds sensor-only sessions with chewing confined to given ranges.

    ``sensor_factory(bouts=[(10.0, 13.0), (20.0, 23.0)])`` returns the session directory.
    """

    def make(
        bouts: list[tuple[float, float]], duration_s: float = 30.0, fs: float = 50.0, start_ms: int = 10_000
    ) -> Path:
        root = tmp_path / "session"
        (root / "pipeline").mkdir(parents=True, exist_ok=True)
        count = int(duration_s * fs)
        t = np.arange(count) / fs
        chewing = np.zeros(count, bool)
        for start, end in bouts:
            chewing |= (t >= start) & (t <= end)
        noise = np.full(count, 4.0)
        envelope = noise + chewing * (12.0 + 5.0 * np.sin(2 * np.pi * 1.3 * t))
        chews = np.cumsum(chewing) // max(1, int(fs * 0.8))
        with (root / "sensor.csv").open("w") as f:
            f.write(SENSOR_HEADER + "\n")
            for index in range(count):
                device_ms = start_ms + int(round(index * 1000.0 / fs))
                f.write(
                    f"{device_ms + 1000},{device_ms},{index + 1},{envelope[index]:.3f},10.000,4.000,"
                    f"{int(chewing[index])},{int(chews[index])},{72.0 if chewing[index] else 0.0:.3f},1500.000\n"
                )
        manifest = {
            "schema": 1,
            "id": "sensor-only",
            "source": "test",
            "started_at": "2026-01-01T00:00:00Z",
            "device_ip": "",
            "firmware": "test",
            "sensor_rate_hz": fs,
            "camera_fps": 0.0,
            "notes": "",
            "samples": count,
            "frames": 0,
            "duration_s": duration_s,
            "finished_at": "2026-01-01T00:00:30Z",
        }
        (root / "session.json").write_text(json.dumps(manifest, indent=2))
        return root

    return make


@pytest.fixture
def fused_session(sensor_factory):
    """A sensor-only session plus vision detections, already fused.

    All times are relative to the first sensor sample (device_ms 10 000).
    Chewing: 0.5-3.5 s and 10.5-13.5 s. Bites at 1.5 s and 11.5 s (confirmed), 6 s (no jaw
    activity) and -1 s (before the sensor starts).
    """
    from eater.workspace import fusion

    root = sensor_factory([(0.5, 3.5), (10.5, 13.5)], duration_s=30.0)
    rows = [
        {"frame": 1, "t": 1.5, "device_ms": 11_500, "bite": 1, "score": 0.8},
        {"frame": 2, "t": 6.0, "device_ms": 16_000, "bite": 1, "score": 0.6},
        {"frame": 3, "t": 11.5, "device_ms": 21_500, "bite": 1, "score": 0.9},
        {"frame": 4, "t": -1.0, "device_ms": 9_000, "bite": 1, "score": 0.5},
    ]
    pd.DataFrame(rows).to_csv(root / "pipeline" / "detections.csv", index=False)
    fusion.analyze_session(root)
    return root
