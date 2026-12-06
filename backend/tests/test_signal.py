"""Jaw signal analysis."""

from __future__ import annotations

import json

from eater.workspace import signal
from eater.workspace.server import _jsonable


def test_signal_analysis_writes_outputs(demo_session):
    result = signal.analyze_session(demo_session)
    summary = result["summary"]

    assert summary["session"] == "demo-1"
    assert summary["samples"] == 600
    assert summary["peaks_total"] > 0
    assert summary["chewing_rate_cpm"] > 30.0
    assert summary["chew_runs"] >= 1
    assert summary["features_rows"] > 0

    series = result["series"]
    assert len(series["t"]) == len(series["envelope"]) == len(series["filtered"])
    assert len(series["t"]) == len(series["chewing"])
    assert len(series["t"]) <= 4000

    pipeline = demo_session / "pipeline"
    assert (pipeline / "signal.csv").exists()
    assert (pipeline / "chews.csv").exists()
    assert (pipeline / "features.csv").exists()
    assert (pipeline / "signal_summary.json").exists()

    # The sidecar's serialiser must be able to send this to the Rust app.
    json.dumps(_jsonable(result), allow_nan=False)


def test_signal_rejects_empty_sessions(sensor_factory, monkeypatch):
    root = sensor_factory([], duration_s=1.0)
    (root / "sensor.csv").write_text("host_ms,device_ms,seq,envelope\n")
    try:
        signal.analyze_session(root)
    except ValueError:
        return
    raise AssertionError("an empty sensor.csv should raise ValueError")


def test_signal_progress_and_cancel(demo_session):
    seen: list[float] = []
    result = signal.analyze_session(demo_session, progress=lambda pct, msg: seen.append(pct))
    assert seen and seen[-1] == 100.0
    assert result["summary"]["samples"] > 0

    class Stop:
        def __init__(self):
            self.calls = 0

        def __call__(self):
            self.calls += 1
            return self.calls > 0

    try:
        signal.analyze_session(demo_session, should_stop=Stop())
    except RuntimeError as exc:
        assert "cancelled" in str(exc)
        return
    raise AssertionError("a cancelled signal run should raise")
