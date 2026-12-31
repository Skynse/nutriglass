"""The JSON-lines sidecar protocol, exercised as the Rust app runs it."""

from __future__ import annotations

import contextlib
import json
import os
import queue
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


class Sidecar:
    """A sidecar subprocess plus a line reader that keeps protocol order."""

    def __init__(self) -> None:
        env = os.environ.copy()
        env["NUTRIGLASS_ROOT"] = str(ROOT)
        self.proc = subprocess.Popen(
            [sys.executable, "-m", "eater.workspace", "--stdio"],
            cwd=ROOT,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        self.lines: queue.Queue[str] = queue.Queue()
        self.stderr: queue.Queue[str] = queue.Queue()
        threading.Thread(target=self._pump, args=(self.proc.stdout, self.lines), daemon=True).start()
        threading.Thread(target=self._pump, args=(self.proc.stderr, self.stderr), daemon=True).start()
        self.next_id = 1
        self.events: list[dict] = []

    @staticmethod
    def _pump(stream, sink: queue.Queue) -> None:
        for line in stream:
            sink.put(line)
        sink.put("")

    def send(self, method: str, params: dict | None = None) -> int:
        request_id = self.next_id
        self.next_id += 1
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps({"id": request_id, "method": method, "params": params or {}}) + "\n")
        self.proc.stdin.flush()
        return request_id

    def wait(self, request_id: int, timeout: float = 180.0) -> dict:
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            remaining = max(0.1, deadline - time.monotonic())
            try:
                line = self.lines.get(timeout=remaining)
            except queue.Empty:
                break
            if not line:
                break
            payload = json.loads(line)  # every stdout line must be valid JSON
            if payload.get("id") == request_id:
                return payload
            if "event" in payload:
                self.events.append(payload)
            else:
                raise AssertionError(f"unexpected response on stdout: {payload}")
        raise AssertionError(f"no response for id {request_id}")

    def close(self) -> None:
        try:
            request_id = self.send("shutdown")
            with contextlib.suppress(AssertionError):
                self.wait(request_id, timeout=10.0)
        finally:
            self.proc.kill()
            self.proc.wait(timeout=10)
            for pipe in (self.proc.stdin, self.proc.stdout, self.proc.stderr):
                if pipe is not None:
                    pipe.close()


@pytest.fixture
def sidecar():
    client = Sidecar()
    try:
        yield client
    finally:
        client.close()


def test_ping_and_probe(sidecar):
    pong = sidecar.wait(sidecar.send("ping"))
    assert pong["ok"] is True
    assert pong["result"]["pong"] is True

    probe = sidecar.wait(sidecar.send("probe"))
    assert probe["ok"] is True
    assert probe["result"]["repo_root"] == str(ROOT)
    assert probe["result"]["sessions_dir"].endswith("sessions")
    assert probe["result"]["python"].startswith("3.")


def test_lists_and_scans_sessions(sidecar, demo_session):
    listing = sidecar.wait(sidecar.send("sessions.list", {"base": str(demo_session.parent)}))
    assert listing["ok"] is True
    ids = [item["id"] for item in listing["result"]["sessions"]]
    assert "demo-1" in ids

    scanned = sidecar.wait(sidecar.send("session.scan", {"path": str(demo_session)}))
    assert scanned["ok"] is True
    assert scanned["result"]["samples"] == 600
    assert scanned["result"]["frames"] == 48


def test_pipeline_reports_progress(sidecar, demo_session):
    request_id = sidecar.send("pipeline.run", {"path": str(demo_session), "steps": ["signal", "behavior"]})
    response = sidecar.wait(request_id, timeout=240)
    assert response["ok"] is True, response
    steps = response["result"]["steps"]
    assert [step["name"] for step in steps] == ["signal", "behavior"]
    assert all(step["ok"] for step in steps)
    assert response["result"]["metrics"]["samples"] == 600

    progress = [event for event in sidecar.events if event.get("event") == "progress"]
    assert progress, "the pipeline should emit progress events"
    assert progress[-1]["pct"] == pytest.approx(100.0, abs=0.01)
    assert all(0.0 <= event["pct"] <= 100.0 for event in progress)


def test_unknown_method_and_missing_session(sidecar):
    bad = sidecar.wait(sidecar.send("nope.nope"))
    assert bad["ok"] is False and "unknown method" in bad["error"]

    missing = sidecar.wait(sidecar.send("session.scan", {"path": str(ROOT / "sessions" / "does-not-exist")}))
    assert missing["ok"] is False and "not found" in missing["error"]

    cancelled = sidecar.wait(sidecar.send("cancel", {"job": "nothing"}))
    assert cancelled["ok"] is True
    assert cancelled["result"]["cancelled"] is False
