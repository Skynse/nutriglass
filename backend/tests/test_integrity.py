"""Regression tests for recording integrity, stale outputs and missing evidence."""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

import numpy as np
import pandas as pd

from eater.workspace import behavior, fusion, server, sessions, vision
from eater.workspace.demo import build_session


class IntegrityTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = build_session(Path(temp.name) / "session", duration_s=6, fps=2)
        self.out = self.root / "pipeline"

    def candidate(self, bite=1):
        pd.DataFrame([{"device_ms": 15000, "bite": bite, "score": 0.9}]).to_csv(
            self.out / "detections.csv", index=False
        )

    def test_empty_fusion_is_readable(self):
        self.candidate(0)
        result = fusion.analyze_session(self.root)
        self.assertEqual(result["summary"]["bites_camera"], 0)
        self.assertIsNone(result["summary"]["agreement"])
        rows = fusion.load_fusion(self.root)
        self.assertTrue(rows.empty)
        self.assertIn("status", rows)
        self.assertTrue(behavior.compute_metrics(sessions.load_session(self.root))["metrics"]["quality"]["fusion"])

    def test_dropouts_cannot_confirm(self):
        self.candidate()
        sensor = pd.read_csv(self.root / "sensor.csv")
        sensor["chewing"] = 1
        for keep_one in (False, True):
            keep = (sensor.device_ms - 15000).abs() > 1000
            if keep_one:
                keep |= sensor.device_ms == 15000
            sensor[keep].to_csv(self.root / "sensor.csv", index=False)
            result = fusion.analyze_session(self.root)
            self.assertEqual(result["rows"][0]["status"], "insufficient_data")
            self.assertEqual(result["summary"]["insufficient_data"], 1)
            self.assertEqual(result["summary"]["rejected_scored"], 0)
            self.assertEqual(result["summary"]["bites_fused"], 0)
            self.assertIn("jaw_mean", result["rows"][0])

    def test_counter_baseline_and_duration(self):
        sensor = pd.read_csv(self.root / "sensor.csv")
        sensor["chews"] = 143 + (sensor.device_ms >= 15000).astype(int)
        sensor["chewing"] = 1
        sensor.to_csv(self.root / "sensor.csv", index=False)
        self.candidate()
        fusion.analyze_session(self.root)
        report = behavior.compute_metrics(sessions.load_session(self.root))
        self.assertEqual(report["metrics"]["chews_total"], 1)
        self.assertEqual(sessions.scan_session(self.root)["chews"], 1)
        self.assertEqual(report["chews_series"][0], 0)
        self.assertEqual(report["metrics"]["duration_source"], "chewing_bout_span")
        self.assertIsNone(report["metrics"]["confirmed_bite_span_s"])
        self.assertIsNone(report["metrics"]["bite_rate_per_min"])

    def test_legacy_device_history_before_camera(self):
        session = sessions.load_session(self.root)
        session.manifest["source"] = "device"
        session.sensor["chews"] = 123 + (session.sensor.device_ms >= 13000).astype(int)
        session.frames = session.frames[session.frames.device_ms >= 14000]
        self.assertEqual(sessions.session_chews(session).iloc[-1], 0)
        session.manifest["recording_start_device_ms"] = 12000
        self.assertEqual(sessions.session_chews(session).iloc[-1], 1)

    def test_unfinished_and_rebooted_device(self):
        manifest = self.root / "session.json"
        manifest.write_text(json.dumps({"source": "device", "finished_at": None}))
        with self.assertRaisesRegex(ValueError, "unfinished"):
            sessions.load_session(self.root)
        manifest.write_text(json.dumps({"source": "device", "finished_at": "2026-12-31"}))
        sensor = pd.read_csv(self.root / "sensor.csv")
        sensor.loc[100, "device_ms"] = 1
        sensor.to_csv(self.root / "sensor.csv", index=False)
        with self.assertRaisesRegex(ValueError, "clock"):
            sessions.load_session(self.root)

    def test_failed_vision_stops_pipeline_and_retires_prior_results(self):
        self.candidate()
        fusion.analyze_session(self.root)
        (self.out / "metrics.json").write_text('{"stale":true}')
        with (
            patch.object(vision, "_load_yolo", return_value=(None, "missing weights")),
            patch.object(vision, "_load_hands", return_value=(object(), None)),
            patch.object(fusion, "analyze_session") as downstream,
            patch.object(server, "emit"),
            self.assertRaisesRegex(RuntimeError, "vision failed"),
        ):
            server.run_pipeline({"path": str(self.root), "steps": ["vision", "fusion", "behavior"]})
        downstream.assert_not_called()
        for filename in ("detections.csv", "fusion.csv", "metrics.json"):
            self.assertFalse((self.out / filename).exists())
            self.assertTrue(list(self.out.glob(f".previous-*/{filename}")))

    def test_cancel_does_not_publish_partial_fusion(self):
        self.candidate()
        with self.assertRaisesRegex(RuntimeError, "cancelled"):
            fusion.analyze_session(self.root, should_stop=lambda: True)
        self.assertFalse((self.out / "fusion.csv").exists())

    def test_missing_hand_model(self):
        with (
            patch.object(vision, "_load_yolo", return_value=(object(), None)),
            patch.object(vision, "_load_hands", return_value=(None, "no hand model")),
            self.assertRaisesRegex(RuntimeError, "no hand model"),
        ):
            vision.analyze_session(self.root)
        self.assertFalse((self.out / "detections.csv").exists())

    def test_food_only_and_legacy_rule(self):
        model = Mock()
        boxes = SimpleNamespace(cls=np.array([0]), conf=np.array([0.9]), xyxy=np.array([[300, 300, 360, 360]]))
        model.predict.return_value = [SimpleNamespace(boxes=boxes)]
        hands = Mock()
        hands.detect.return_value = SimpleNamespace(hand_landmarks=[[SimpleNamespace(x=0.5, y=0.7)] * 21])
        with (
            patch.object(vision, "_load_yolo", return_value=(model, None)),
            patch.object(vision, "_load_hands", return_value=(hands, None)),
            patch.dict(sys.modules, {"mediapipe": Mock()}),
        ):
            for label, rule, expected in (("plate_empty", "food", 0), ("glass_full", "food", 0),
                                          ("food", "food", 1), ("glass_empty", "legacy_dish", 1)):
                model.names = {0: label}
                params = {"max_frames": 1, "annotate": False}
                if rule != "food":
                    params["bite_evidence"] = rule
                summary = vision.analyze_session(self.root, params)["summary"]
                self.assertEqual(summary["bite_evidence"], rule)
                self.assertEqual(summary["bites"], expected)
            model.predict.side_effect = RuntimeError("inference failed")
            with self.assertRaisesRegex(RuntimeError, "inference failed"):
                vision.analyze_session(self.root)
            self.assertFalse((self.out / "detections.csv").exists())
