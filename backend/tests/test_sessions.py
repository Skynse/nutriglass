"""Session discovery and metadata."""

from __future__ import annotations

import json

import pytest

from eater.workspace import sessions
from eater.workspace.sessions import list_sessions, load_session, scan_session


def test_project_root_is_the_repo_root():
    assert sessions.project_root().name == "nutriglass"
    assert (sessions.project_root() / "backend" / "pyproject.toml").exists()
    assert sessions.sessions_dir().name == "sessions"


def test_scan_demo_session(demo_session):
    info = scan_session(demo_session)
    assert info["id"] == "demo-1"
    assert info["samples"] == 600
    assert info["frames"] == 48
    assert info["duration_s"] == pytest.approx(11.98, abs=0.1)
    assert info["sensor_rate_hz"] == pytest.approx(50.0, abs=0.5)
    assert 0.0 < info["chewing_fraction"] < 1.0
    # Pipeline flags depend on test order (the demo session is shared), so only check the type.
    assert isinstance(info["has_signal"], bool)
    assert info["preview"] and info["preview"].endswith(".jpg")


def test_list_sessions_finds_the_demo(demo_session):
    found = list_sessions(demo_session.parent)
    ids = [item["id"] for item in found]
    assert "demo-1" in ids
    entry = next(item for item in found if item["id"] == "demo-1")
    assert entry["has_sensor"] and entry["has_frames"]
    assert entry["manifest"]["schema"] == 1


def test_load_session_tolerates_missing_frames(sensor_factory):
    root = sensor_factory([(2.0, 3.0)], duration_s=5.0)
    data = load_session(root)
    assert len(data.sensor) == 250
    assert data.frames.empty
    # The manifest is preserved even when there are no pipeline outputs.
    assert data.manifest["id"] == "sensor-only"
    assert data.duration_s == pytest.approx(4.98, abs=0.05)


def test_missing_session_raises(tmp_path):
    with pytest.raises(FileNotFoundError):
        load_session(tmp_path / "nope")


def test_scan_is_json_safe(demo_session):
    info = scan_session(demo_session)
    json.dumps(info, allow_nan=False)
