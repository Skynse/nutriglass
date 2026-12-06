#!/usr/bin/env python3
"""Creates a synthetic NutriGlass session so the app and pipeline can be tried without hardware.

    uv run --project backend python tools/make_demo_session.py
    uv run --project backend python tools/make_demo_session.py --duration 60
"""

from __future__ import annotations

import argparse
import sys
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "backend" / "src"))

from eater.workspace.demo import build_session  # noqa: E402


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--duration", type=float, default=45.0, help="session length in seconds")
    parser.add_argument("--fps", type=float, default=5.0, help="camera frames per second")
    parser.add_argument("--seed", type=int, default=7)
    parser.add_argument("--sessions", type=Path, default=ROOT / "sessions", help="sessions directory")
    parser.add_argument("--id", default=None, help="session id (default: demo-<timestamp>)")
    args = parser.parse_args()

    session_id = args.id or f"demo-{datetime.now().strftime('%Y%m%d-%H%M%S')}"
    path = build_session(args.sessions / session_id, duration_s=args.duration, fps=args.fps, seed=args.seed, session_id=session_id)
    print(path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
