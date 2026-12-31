"""JSON-lines sidecar server.

Protocol (see ``docs/contracts.md`` section 4): one JSON object per line on stdin, one per line on
stdout. Requests are executed on a worker thread so progress and ``cancel`` stay responsive, and
anything a model library prints is redirected into ``log`` events instead of corrupting the stream.
"""

from __future__ import annotations

import contextlib
import importlib
import json
import os
import sys
import threading
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

# Responses bypass the per-job stdout redirection below.
OUT = sys.__stdout__
_write_lock = threading.Lock()
JOBS = ("signal", "vision", "fusion", "behavior", "pipeline")
JOB_DESCRIPTIONS = {
    "signal": "jaw signal analysis",
    "vision": "camera bite detection",
    "fusion": "camera + jaw fusion",
    "behavior": "behaviour metrics",
    "pipeline": "full pipeline",
}


# --------------------------------------------------------------------------------------------------
# output helpers


def _jsonable(value):
    """Recursively converts numpy/paths and drops non-finite floats (serde_json rejects NaN)."""
    if isinstance(value, dict):
        return {str(k): _jsonable(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_jsonable(v) for v in value]
    if isinstance(value, (np.integer,)):
        return int(value)
    if isinstance(value, (np.floating,)):
        value = float(value)
    if isinstance(value, float):
        return value if np.isfinite(value) else None
    if isinstance(value, (np.bool_,)):
        return bool(value)
    if isinstance(value, Path):
        return str(value)
    if isinstance(value, (set, frozenset)):
        return [_jsonable(v) for v in value]
    return value


def emit(payload: dict) -> None:
    line = json.dumps(_jsonable(payload), ensure_ascii=False)
    with _write_lock:
        OUT.write(line + "\n")
        OUT.flush()


class _StdoutToLogs(contextlib.AbstractContextManager):
    """Turns prints from model libraries into protocol log events, a line at a time."""

    def __init__(self) -> None:
        self._buffer = ""

    def write(self, text: str) -> int:
        self._buffer += text
        while "\n" in self._buffer:
            line, self._buffer = self._buffer.split("\n", 1)
            line = line.strip()
            if line:
                emit({"event": "log", "level": "info", "message": line[:2000]})
        return len(text)

    def flush(self) -> None:
        if self._buffer.strip():
            emit({"event": "log", "level": "info", "message": self._buffer.strip()[:2000]})
        self._buffer = ""

    def __exit__(self, *exc) -> None:
        self.flush()


# --------------------------------------------------------------------------------------------------
# jobs


class JobRegistry:
    def __init__(self) -> None:
        self._events: dict[str, threading.Event] = {}
        self._lock = threading.Lock()
        self._last_emit: dict[str, float] = {}

    def begin(self, job: str) -> threading.Event:
        event = threading.Event()
        with self._lock:
            self._events[job] = event
            self._last_emit[job] = 0.0
        return event

    def cancel(self, job: str) -> bool:
        with self._lock:
            event = self._events.get(job)
        if event is None:
            return False
        event.set()
        return True

    def cancelled(self, job: str) -> bool:
        with self._lock:
            event = self._events.get(job)
        return bool(event and event.is_set())

    def progress(self, job: str):
        def report(pct: float, message: str) -> None:
            now = time.monotonic()
            with self._lock:
                last = self._last_emit.get(job, 0.0)
            if now - last < 0.12 and pct < 100.0:
                return
            with self._lock:
                self._last_emit[job] = now
            emit(
                {
                    "event": "progress",
                    "job": job,
                    "pct": round(float(min(max(pct, 0.0), 100.0)), 1),
                    "message": str(message)[:500],
                }
            )

        return report


JOBS_REGISTRY = JobRegistry()


# --------------------------------------------------------------------------------------------------
# handlers


def _sessions_module():
    return importlib.import_module("eater.workspace.sessions")


def _params(params: dict, key: str) -> dict:
    value = params.get(key)
    return value if isinstance(value, dict) else {}


def _session_path(params: dict) -> Path:
    raw = params.get("path")
    if not raw:
        raise ValueError("missing session path")
    sessions = _sessions_module()
    path = Path(str(raw)).expanduser()
    if not path.is_absolute():
        # Accept a bare session id, a path relative to the sessions dir, or a repo-relative path.
        for candidate in (sessions.sessions_dir() / path, sessions.project_root() / path, Path.cwd() / path):
            if candidate.exists():
                return candidate.resolve()
        path = sessions.sessions_dir() / path
    if not path.exists():
        raise FileNotFoundError(f"session not found: {path}")
    return path


def job_runner(job: str):
    """Creates the per-run (progress, should_stop) pair for a stage."""
    event = JOBS_REGISTRY.begin(job)
    return JOBS_REGISTRY.progress(job), (lambda: event.is_set())


def run_stage(job: str, params: dict):
    path = _session_path(params)
    progress, should_stop = job_runner(job)
    if job == "signal":
        module = importlib.import_module("eater.workspace.signal")
        return module.analyze_session(path, _params(params, "params"), progress=progress, should_stop=should_stop)
    if job == "vision":
        module = importlib.import_module("eater.workspace.vision")
        return module.analyze_session(path, _params(params, "params"), progress=progress, should_stop=should_stop)
    if job == "fusion":
        module = importlib.import_module("eater.workspace.fusion")
        return module.analyze_session(path, _params(params, "params"), progress=progress, should_stop=should_stop)
    if job == "behavior":
        module = importlib.import_module("eater.workspace.behavior")
        return module.analyze_session(path, _params(params, "params"), progress=progress, should_stop=should_stop)
    raise ValueError(f"unknown stage {job}")


STAGE_ORDER = ("signal", "vision", "fusion", "behavior")


def run_pipeline(params: dict) -> dict:
    path = _session_path(params)
    requested = params.get("steps") or list(STAGE_ORDER)
    steps = [str(s) for s in requested if str(s) in STAGE_ORDER]
    if not steps or len(steps) != len(requested):
        raise ValueError(f"invalid steps in {requested!r}")
    if steps != [name for name in STAGE_ORDER if name in steps]:
        raise ValueError("pipeline steps must be unique and in dependency order")
    progress, should_stop = job_runner("pipeline")
    total = len(steps)
    results = []
    metrics = None
    for index, step in enumerate(steps):
        if should_stop():
            raise RuntimeError("pipeline cancelled")

        def stage_progress(pct: float, message: str, _index=index, _step=step) -> None:
            progress((_index + pct / 100.0) * 100.0 / total, f"{_step}: {message}")

        stage_event = JOBS_REGISTRY.begin(step)

        def stage_stop(event=stage_event):
            return should_stop() or event.is_set()

        try:
            module = importlib.import_module(f"eater.workspace.{step}")
            result = module.analyze_session(
                path, _params(params, "params"), progress=stage_progress, should_stop=stage_stop
            )
            if step == "behavior":
                metrics = result.get("metrics")
            summary = result.get("summary") if isinstance(result, dict) else None
            if step == "behavior" and isinstance(result, dict):
                summary = result.get("metrics")
            results.append({"name": step, "ok": True, "summary": _compact(summary)})
        except Exception as exc:
            raise RuntimeError(f"{step} failed: {exc}") from exc
        if stage_stop():
            raise RuntimeError(f"{step} cancelled")
    progress(100.0, "pipeline finished")
    return {"steps": results, "metrics": metrics, "path": str(path)}


def _compact(value, limit: int = 40):
    """Keeps step summaries small enough for the UI."""
    if isinstance(value, dict):
        out = {}
        for key, item in list(value.items())[:limit]:
            if isinstance(item, (dict, list)):
                if len(item) > limit:
                    out[key] = f"<{len(item)} items>"
                else:
                    out[key] = _compact(item, limit)
            else:
                out[key] = _jsonable(item)
        return out
    if isinstance(value, list):
        return [_compact(v, limit) for v in value[:limit]]
    return _jsonable(value)


def handle_immediate(method: str, params: dict):
    if method == "cancel":
        job = str(params.get("job") or "")
        return {"cancelled": JOBS_REGISTRY.cancel(job), "job": job}
    if method == "ping":
        from . import __version__

        return {"pong": True, "version": __version__}
    if method == "probe":
        vision = importlib.import_module("eater.workspace.vision")
        sessions = _sessions_module()
        from . import __version__

        info = vision.probe()
        info.update(
            {
                "version": __version__,
                "python": sys.version.split()[0],
                "sessions_dir": str(sessions.sessions_dir()),
                "repo_root": str(sessions.project_root()),
                "numpy": np.__version__,
            }
        )
        return info
    if method == "sessions.list":
        sessions = _sessions_module()
        base = params.get("base")
        return {"sessions": sessions.list_sessions(Path(base) if base else None)}
    if method == "session.scan":
        sessions = _sessions_module()
        return sessions.scan_session(_session_path(params))
    raise KeyError(f"unknown method {method}")


def handle_job(method: str, params: dict):
    if method in ("signal.analyze", "vision.analyze", "fusion.analyze", "behavior.analyze"):
        job = method.split(".")[0]
        return run_stage(job, params)
    if method == "pipeline.run":
        return run_pipeline(params)
    raise KeyError(f"unknown method {method}")


# --------------------------------------------------------------------------------------------------
# server loop


class Server:
    def __init__(self, stdin=None, exit_on_shutdown: bool = True) -> None:
        self.stdin = stdin or sys.stdin
        self.exit_on_shutdown = exit_on_shutdown
        self.executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="ng-job")

    def _respond(self, request_id, payload: dict) -> None:
        if request_id is not None:
            emit({"id": request_id, **payload})

    def _fail(self, request_id, message: str) -> None:
        emit({"event": "log", "level": "error", "message": message})
        self._respond(request_id, {"ok": False, "error": message})

    def _execute(self, request_id, method: str, params: dict) -> None:
        try:
            with contextlib.redirect_stdout(_StdoutToLogs()):
                result = handle_job(method, params)
            self._respond(request_id, {"ok": True, "result": result})
        except Exception as exc:
            traceback.print_exc(file=sys.stderr)
            self._fail(request_id, f"{type(exc).__name__}: {exc}")

    def serve(self) -> int:
        emit(
            {
                "event": "log",
                "level": "info",
                "message": f"sidecar ready (python {sys.version.split()[0]})",
            }
        )
        for line in self.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                request = json.loads(line)
            except json.JSONDecodeError as exc:
                emit({"event": "log", "level": "warn", "message": f"bad json from host: {exc}"})
                continue
            if not isinstance(request, dict):
                continue
            request_id = request.get("id")
            method = str(request.get("method") or "")
            params = request.get("params") if isinstance(request.get("params"), dict) else {}
            if not method:
                self._fail(request_id, "missing method")
                continue
            if method == "shutdown":
                self._respond(request_id, {"ok": True, "result": {"ok": True}})
                emit({"event": "log", "level": "info", "message": "shutting down"})
                break
            if method in ("cancel", "ping", "probe", "sessions.list", "session.scan"):
                try:
                    result = handle_immediate(method, params)
                    self._respond(request_id, {"ok": True, "result": result})
                except Exception as exc:
                    self._fail(request_id, f"{type(exc).__name__}: {exc}")
                continue
            self.executor.submit(self._execute, request_id, method, params)

        # Do not wait for an in-flight model run: the app asked us to stop.
        self.executor.shutdown(wait=False, cancel_futures=True)
        OUT.flush()
        if self.exit_on_shutdown:
            # Never wait for an in-flight model run at interpreter shutdown.
            os._exit(0)
        return 0


def main(argv: list[str] | None = None) -> int:
    import argparse

    from . import __version__

    parser = argparse.ArgumentParser(prog="eater.workspace", description="NutriGlass analysis sidecar")
    parser.add_argument("--stdio", action="store_true", help="serve the JSON-lines protocol (default)")
    parser.add_argument("--probe", action="store_true", help="print dependency/model availability as JSON")
    parser.add_argument("--version", action="store_true", help="print the version")
    args = parser.parse_args(argv)

    if args.version:
        print(__version__)
        return 0
    if args.probe:
        print(json.dumps(_jsonable(handle_immediate("probe", {})), indent=2))
        return 0
    return Server().serve()


if __name__ == "__main__":
    raise SystemExit(main())
