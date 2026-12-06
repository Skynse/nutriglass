"""Vision stage: YOLO + MediaPipe + bite candidates."""

from __future__ import annotations

import json

import pytest

from eater.workspace import vision
from eater.workspace.server import _jsonable


def test_probe_reports_dependencies():
    info = vision.probe()
    assert info["repo_root"].endswith("nutriglass")
    assert info["sessions_dir"].endswith("sessions")
    assert info["yolo_weights"].endswith("best.pt")
    for key in ("cv2", "ultralytics", "mediapipe", "torch"):
        assert isinstance(info[key], bool)
    for key in ("yolo_exists", "hand_model_exists"):
        assert isinstance(info[key], bool)


def test_analyze_writes_detections_and_annotations(demo_session):
    info = vision.probe()
    missing = [key for key in ("ultralytics", "mediapipe", "cv2") if not info[key]]
    if missing:
        pytest.skip(f"missing optional vision dependencies: {missing}")
    if not (info["yolo_exists"] and info["hand_model_exists"]):
        pytest.skip("model weights or hand landmarker model not present")

    result = vision.analyze_session(demo_session, {"stride": 4, "max_frames": 5, "annotate": True})
    summary = result["summary"]

    assert summary["frames_processed"] == 5
    assert summary["frames_total"] == 48
    assert summary["yolo"] is True
    assert summary["hands"] is True
    assert summary["detections_csv"].endswith("detections.csv")
    assert len(result["detections"]) == 5

    pipeline = demo_session / "pipeline"
    assert (pipeline / "detections.csv").exists()
    assert (pipeline / "vision_summary.json").exists()
    assert len(summary["annotated"]) == 5
    for path in summary["annotated"]:
        assert (pipeline / "annotated") in __import__("pathlib").Path(path).parents
        assert __import__("pathlib").Path(path).exists()

    detection = result["detections"][0]
    for key in ("frame", "t", "device_ms", "bite", "score", "hand", "food", "mouth", "fill"):
        assert key in detection

    json.dumps(_jsonable(result), allow_nan=False)


def test_vision_requires_frames(sensor_factory):
    root = sensor_factory([(1.0, 2.0)], duration_s=3.0)
    with pytest.raises(ValueError, match="frames"):
        vision.analyze_session(root, {"max_frames": 1})
