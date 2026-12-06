"""Behaviour metrics and plots."""

from __future__ import annotations

import json

import pytest

from eater.workspace import behavior
from eater.workspace.server import _jsonable


def test_behavior_metrics_and_plots(fused_session):
    result = behavior.analyze_session(fused_session)
    metrics = result["metrics"]

    assert metrics["session"] == "sensor-only"
    assert metrics["bites_fused"] == 2
    assert metrics["meal_start_s"] == pytest.approx(1.5, abs=0.01)
    assert metrics["meal_end_s"] == pytest.approx(11.5, abs=0.01)
    assert metrics["meal_duration_s"] == pytest.approx(10.0, abs=0.01)
    assert metrics["chewing_bouts"] == 2
    assert metrics["active_chewing_s"] == pytest.approx(6.0, abs=0.3)
    assert metrics["bites_camera"] == 4
    assert metrics["quality"]["fusion"] is True

    plots = result["plots"]
    for kind in ("timeline", "bite_intervals", "chew_rate", "cumulative"):
        path = fused_session / "pipeline" / f"behavior_{kind}.png"
        assert path.exists() and path.stat().st_size > 1000
        assert plots[kind] == str(path)

    payload = json.loads((fused_session / "pipeline" / "metrics.json").read_text())
    assert payload["bites_fused"] == 2
    json.dumps(_jsonable(result), allow_nan=False)


def test_behavior_without_vision_falls_back_to_sensor(sensor_factory):
    root = sensor_factory([(3.0, 6.0)], duration_s=10.0)
    metrics = behavior.analyze_session(root)["metrics"]
    assert metrics["quality"]["vision"] is False
    assert metrics["bites_fused"] == 0
    assert metrics["meal_start_s"] == pytest.approx(3.0, abs=0.05)
    assert metrics["meal_end_s"] == pytest.approx(6.0, abs=0.05)


def test_behavior_rejects_empty_sessions(sensor_factory):
    root = sensor_factory([], duration_s=1.0)
    (root / "sensor.csv").write_text("host_ms,device_ms,seq,envelope\n")
    with pytest.raises(ValueError):
        behavior.analyze_session(root)
