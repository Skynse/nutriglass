"""Camera/jaw fusion."""

from __future__ import annotations

import json

import pytest

from eater.workspace import fusion
from eater.workspace.server import _jsonable


def test_fusion_confirms_bites_with_jaw_activity(fused_session):
    out = json.loads((fused_session / "pipeline" / "fusion_summary.json").read_text())
    assert out["bites_camera"] == 4
    assert out["bites_fused"] == 2
    assert out["rejected"] == 2
    assert out["agreement"] == 0.5
    assert out["camera_duration_s"] == pytest.approx(12.5, abs=0.01)
    assert out["fused_duration_s"] == pytest.approx(10.0, abs=0.01)
    assert out["chewing_around_bite"] > 0.4

    rows = fusion.load_fusion(fused_session)
    assert len(rows) == 4
    confirmed = rows[rows["confirmed"].astype(int) == 1]["t"].tolist()
    assert confirmed == pytest.approx([1.5, 11.5], abs=0.01)


def test_fusion_requires_vision(fused_session):
    (fused_session / "pipeline" / "detections.csv").unlink()
    with pytest.raises(ValueError, match="vision"):
        fusion.analyze_session(fused_session)


def test_fusion_result_is_json_safe(fused_session):
    (fused_session / "pipeline" / "detections.csv").unlink()
    rows = [
        {"frame": 1, "t": 1.0, "device_ms": 11_000, "bite": 1, "score": 0.7},
        {"frame": 2, "t": 2.0, "device_ms": 21_000, "bite": 1, "score": 0.7},
    ]
    import pandas as pd

    pd.DataFrame(rows).to_csv(fused_session / "pipeline" / "detections.csv", index=False)
    result = fusion.analyze_session(fused_session)
    json.dumps(_jsonable(result), allow_nan=False)
    assert len(result["series"]["t"]) == len(result["series"]["jaw"])
    assert any(result["series"]["confirmed"])
