"""Synthetic sessions for demos and tests.

``build_session`` writes a complete, realistic session directory: a 50 Hz jaw trace with chewing
bouts around bite times, matching events, and 5 fps JPEG frames with a plate whose food shrinks.
It is what the UI's "Add demo session" button and the backend tests use, so the whole pipeline can
be exercised without an ESP32.
"""

from __future__ import annotations

import json
from datetime import UTC, datetime
from pathlib import Path

import numpy as np

SENSOR_HEADER = "host_ms,device_ms,seq,envelope,threshold,noise,chewing,chews,rate_cpm,bias"
EVENT_HEADER = "host_ms,device_ms,seq,event,value"
FRAME_HEADER = "seq,device_ms,host_ms,file,bytes"


def _frame(width: int, height: int, progress: float, t: float, seq: int):
    """A dark plate scene; the food disc shrinks with `progress` (1 = full, 0 = empty)."""
    import cv2

    image = np.full((height, width, 3), 18, np.uint8)
    cv2.rectangle(image, (0, 0), (width, height), (26, 28, 33), -1)
    centre = (width // 2, int(height * 0.62))
    cv2.ellipse(image, centre, (int(width * 0.34), int(height * 0.16)), 0, 0, 360, (200, 205, 214), -1)
    cv2.ellipse(image, centre, (int(width * 0.30), int(height * 0.13)), 0, 0, 360, (150, 156, 166), 2)
    food_radius = int(width * 0.20 * max(progress, 0.04))
    if food_radius > 1:
        cv2.circle(image, (centre[0], centre[1] - int(height * 0.02)), food_radius, (60, 120, 190), -1)
        cv2.circle(
            image,
            (centre[0] - food_radius // 3, centre[1] - food_radius // 2),
            max(2, food_radius // 4),
            (90, 160, 220),
            -1,
        )
    # A hand blob reaching towards the upper (mouth) region every few seconds.
    hand_x = int(width * (0.5 + 0.22 * np.sin(t * 0.9)))
    hand_y = int(height * (0.36 + 0.10 * np.sin(t * 1.7)))
    cv2.ellipse(image, (hand_x, hand_y), (int(width * 0.09), int(height * 0.07)), 12, 0, 360, (110, 140, 180), -1)
    cv2.rectangle(image, (0, 0), (width, 24), (10, 11, 13), -1)
    cv2.putText(image, f"DEMO  t={t:5.1f}s  plate={progress:4.0%}", (8, 17), 0, 0.45, (236, 231, 228), 1)
    cv2.putText(image, f"frame {seq}", (width - 90, height - 10), 0, 0.4, (120, 126, 138), 1)
    return image


def build_session(
    out_dir: str | Path,
    duration_s: float = 45.0,
    fps: float = 5.0,
    sensor_hz: float = 50.0,
    seed: int = 7,
    session_id: str | None = None,
) -> Path:
    """Writes a synthetic session and returns its directory."""
    import cv2

    root = Path(out_dir)
    root.mkdir(parents=True, exist_ok=True)
    (root / "frames").mkdir(exist_ok=True)
    (root / "pipeline").mkdir(exist_ok=True)
    rng = np.random.default_rng(seed)
    session_id = session_id or f"demo-{datetime.now().strftime('%Y%m%d-%H%M%S')}"

    # Bites spread across the meal, plus a chewing bout after each one.
    bite_times = np.linspace(2.5, max(3.0, duration_s - 4.0), 8)
    chewing = np.zeros(int(duration_s * sensor_hz), bool)
    t = np.arange(chewing.size) / sensor_hz
    for bite in bite_times:
        chewing |= (t >= bite) & (t <= bite + 2.6)

    noise = 4.0 + 0.4 * rng.standard_normal(chewing.size)
    carrier = np.sin(2 * np.pi * 1.25 * t)
    envelope = noise + chewing * (11.0 + 5.0 * carrier) + 0.8 * rng.standard_normal(chewing.size)
    envelope = np.maximum(envelope, 0.2)
    threshold = noise + 6.0
    bias = np.full(chewing.size, 1500.0)

    events = []
    event_seq = 0
    last_chew_t = -1.0
    for index in range(1, chewing.size):
        if chewing[index] and not chewing[index - 1]:
            events.append((t[index], "chew.start", 0.0))
        if not chewing[index] and chewing[index - 1]:
            events.append((t[index], "chew.stop", 0.0))
    # Chews are carrier crests while chewing.
    rising = chewing & (carrier > 0.0) & (np.roll(carrier, 1) <= 0.0)
    for _counter, index in enumerate(np.nonzero(rising)[0], start=1):
        gap = t[index] - last_chew_t if last_chew_t > 0 else 0.8
        last_chew_t = t[index]
        events.append((t[index], "chew", round(60.0 / gap, 1) if gap > 0.05 else 72.0))
    start_ms = 12_000
    host_offset = 5_000
    with (root / "sensor.csv").open("w") as f:
        f.write(SENSOR_HEADER + "\n")
        chew_count = 0
        for index in range(chewing.size):
            device_ms = start_ms + int(round(index * 1000.0 / sensor_hz))
            if chewing[index] and index > 0 and rising[index]:
                chew_count += 1
            current_rate = 72.0 if chewing[index] else 0.0
            f.write(
                f"{device_ms + host_offset},{device_ms},{index + 1},"
                f"{envelope[index]:.3f},{threshold[index]:.3f},{noise[index]:.3f},"
                f"{int(chewing[index])},{chew_count},{current_rate:.3f},{bias[index]:.3f}\n"
            )

    events.sort(key=lambda e: e[0])
    with (root / "events.csv").open("w") as f:
        f.write(EVENT_HEADER + "\n")
        for moment, event, value in events:
            device_ms = start_ms + int(round(moment * 1000.0))
            f.write(f"{device_ms + host_offset},{device_ms},{event_seq},{event},{value}\n")
            event_seq += 1

    frame_count = max(1, int(round(duration_s * fps)))
    width, height = 640, 480
    with (root / "frames.csv").open("w") as f:
        f.write(FRAME_HEADER + "\n")
        for index in range(frame_count):
            moment = index / fps
            device_ms = start_ms + int(moment * 1000.0)
            progress = float(np.clip(1.0 - moment / max(duration_s, 1.0), 0.0, 1.0))
            image = _frame(width, height, progress, moment, index + 1)
            name = f"frame_{index + 1:06}_{device_ms}.jpg"
            path = root / "frames" / name
            cv2.imwrite(str(path), image, [int(cv2.IMWRITE_JPEG_QUALITY), 82])
            f.write(f"{index + 1},{device_ms},{device_ms + host_offset},{name},{path.stat().st_size}\n")

    manifest = {
        "schema": 1,
        "id": session_id,
        "source": "demo",
        "started_at": datetime.now(UTC).isoformat(),
        "device_ip": "",
        "firmware": "demo",
        "sensor_rate_hz": sensor_hz,
        "camera_fps": fps,
        "notes": "synthetic session generated by eater.workspace.demo",
        "samples": int(chewing.size),
        "frames": int(frame_count),
        "duration_s": round(duration_s, 2),
        "finished_at": datetime.now(UTC).isoformat(),
    }
    (root / "session.json").write_text(json.dumps(manifest, indent=2))
    return root
