# NutriGlass — handoff

## What this is
Interactive desktop workspace (Rust/egui) for analyzing meal-eating habits from an ESP32-S3 CAM:
- ESP32 records jaw-sensor data and serves camera frames over WiFi.
- Rust app provisions WiFi over USB serial, connects over HTTP, records sessions, runs the analysis pipeline through a Python sidecar.
- Python backend does signal/vision/fusion/behavior analysis.

**Status: all four layers are implemented and verified.** Backend 22 tests + ruff clean, Rust workspace
builds/tests/clippy clean (15 tests), firmware builds from scratch for esp32s3 (0 warnings). The board
at `/dev/ttyACM2` was exercised live: `/status`, `/capture`, `/sensor`, `/events` and the serial
provisioning commands all answered correctly. What has *not* been done is a full meal recording on
hardware with the final release binary plus a fresh flash of the final firmware image.

## Hardware decisions (locked)
- Board: Freenove FNK0085-style ESP32-S3 CAM, OV3660, 8 MB PSRAM, single USB-C native USB.
- Device currently enumerates as `303a:1001` → `/dev/ttyACM2` (the CH343 at `1a86:55d3` →
  `/dev/ttyACM0` is unrelated; ignore it). The device's IP was `192.168.1.26` on 2026-12-05.
- Firmware stack: **ESP-IDF v6.0.2** (not Arduino). ESP-IDF is at `~/esp/esp-idf`.
- No microSD, no UVC, no USB-UART adapter.
- WiFi carries `/capture` JPEG frames and `/sensor` samples.
- USB-C serial is used only for WiFi provisioning and flashing/console.
- Provisioning protocol: newline lines, `NG HELLO`, `NG WIFI SCAN`, `NG WIFI SET ssid=<pct> pass=<pct>`, `NG WIFI STATUS`, `NG WIFI CLEAR`, `NG STATUS`, `NG REBOOT`.
- Firmware saves credentials to NVS, connects without rebooting, returns `NG WIFI OK ip=… rssi=…`.
- HTTP API: `/status` JSON, `/capture` JPEG + `X-Esp-Ms`/`X-Seq`, `/sensor?since=N` CSV, `/events?since=N` CSV.
- Sensor task at 50 Hz on core 1 using the piezo/adaptive-noise/rhythm detector (ported verbatim from
  `research/arduino/hardware.ino`); HTTP/camera on core 0, camera on OV3660 VGA JPEG quality 12.
- Defaults: VGA JPEG quality ~12, 5 fps capture, 8 Hz host sensor polling (events at 1 Hz).

## Repo layout
```
Cargo.toml                  Rust workspace
crates/ng-core/             domain types, session CSV/JSON, config, percent helpers, repo_root
crates/ng-serial/           USB-serial provisioning client
crates/ng-net/              tiny HTTP client + pollers + recorder (+ examples/poll_check.rs)
crates/ng-python/           Python sidecar supervisor (JSON lines) + integration test
crates/ng-ui/               egui app: app shell, jobs, saved-results loader, widgets, 4 pages
backend/                    Python workspace backend (uv project)
  pyproject.toml
  src/eater/workspace/{__init__,sessions,signal,vision,fusion,behavior,server,demo}.py
  src/eater/workspace/__main__.py
  tests/                    22 tests (sessions, signal, vision, fusion, behavior, sidecar protocol)
hardware/firmware/          ESP-IDF v6.0.2 project (CMakeLists, sdkconfig.defaults, partitions.csv, main/)
assets/fonts/               Inter Regular/SemiBold + licence (shared design system with sim2tudio)
models/                     hand_landmarker.task (auto-downloaded on first vision run; gitignored)
docs/contracts.md           THE interface contract: HTTP API, serial protocol, session layout, sidecar JSON
research/                   ALL pre-existing non-Rust material (archived)
config/workspace.toml       runtime config (created on first save)
sessions/                   recorded sessions (gitignored; contains a demo session)
tools/make_demo_session.py  writes a synthetic session for demos/tests
```

## Implemented and verified

### Python backend (`backend/src/eater/workspace/`)
- `sessions.py` — discovery/loading; project root is the repo root (parent of `backend`), overridable
  with `NUTRIGLASS_ROOT`/`NUTRIGLASS_SESSIONS`.
- `signal.py` — band-pass filtering, adaptive peak detection, chew runs, window features, train/classify scaffolding.
- `vision.py` — Ultralytics YOLO (food/plate/glass) + MediaPipe **Tasks** `HandLandmarker` (the legacy
  `solutions` API is gone in MediaPipe 1.3), bite-candidate state machine at the mouth zone, annotated
  JPEGs, plate-progress proxy, `detections.csv`.
- `fusion.py` — aligns camera candidates with jaw activity on the device clock, confirms/rejects,
  camera-only vs fused metrics, `fusion.csv`.
- `behavior.py` — KPI metrics and four dark-palette PNG plots, `metrics.json`.
- `server.py` + `__main__.py` — JSON-lines stdio server, worker thread, progress events, cooperative
  cancel, stdout capture into `log` events, NaN-safe JSON. Methods: `ping`, `probe`, `sessions.list`,
  `session.scan`, `signal.analyze`, `vision.analyze`, `fusion.analyze`, `behavior.analyze`,
  `pipeline.run`, `cancel`, `shutdown`.
- `demo.py` — synthetic session generator (sensor trace with chewing bouts + 5 fps frames).

### Firmware (`hardware/firmware/`)
- `main/sensor.c` — ADC1_CH0 oneshot + calibration, 20 ms p2p windows (76 points, 250 µs apart, 8×
  oversample), exact port of the Arduino envelope/noise/rhythm detector.
- `main/camera.c` — esp32-camera 2.2.0, OV3660 VGA JPEG q12, lazy background probe.
- `main/wifi.c` — NVS creds (`ng`/`ssid`,`pass`), scan, non-blocking connect, bounded retries, events.
- `main/provision.c` — USB Serial/JTAG line protocol; atomic response lines via a mutex shared with
  `esp_log_set_vprintf`; password never logged.
- `main/http.c` — all endpoints, `Content-Length`, JPEG headers, PSRAM CSV buffers.
- `main/ng_state.c` — 2048-sample / 256-event ring buffers behind a mutex; 12-bit `xTaskDelayUntil` pacing.

### Rust + UI (`crates/`)
- `ng-core` — types, `SessionWriter`, config, `repo_root()` (marker: `Cargo.toml` + `crates/` +
  `backend/`, fallback to `NUTRIGLASS_ROOT` or the compile-time checkout).
- `ng-net` — HTTP client with `Content-Length` framing and a 15 s deadline that retries socket read
  timeouts instead of failing with `EAGAIN`; frame/sensor/event/status pollers with error backoff.
- `ng-serial` — Espressif-first port listing, hello/scan/set/clear/status.
- `ng-python` — spawns `uv run --project backend python -m eater.workspace --stdio`, correlates ids,
  forwards progress/log/exit.
- `ng-ui` — four pages, in workflow order:
  - **Record**: device link, participant/condition/notes, the record button and timer, operator
    markers (`markers.csv`), and the live camera, jaw signal (fixed 60 s window) and device readouts.
    Fits one screen with no scrolling.
  - **Sessions**: a filterable session list (participant, condition, analyzed/raw), one Analyze
    button (full pipeline), and views Overview / Jaw signal / Vision / Fusion / Behavior. The views
    draw only the saved outputs in `sessions/<id>/pipeline/` (`results.rs`), so what is shown is
    what is on disk. Stage parameters start from the values the saved results used; each stage can
    be re-run alone. Participant/condition/notes are editable and saved to `session.json`.
  - **Device**: USB port (USB devices only unless "show all"), WiFi provisioning, capture rates,
    `/status`, and the Python analysis environment.
  - **Log**: every app and sidecar message.
  Recording writes real sessions through `SessionWriter` + `start_polling`. All I/O is on worker
  threads; failures surface in the Log and the status bar.
- UI review without clicking: `NG_SNAPSHOT=<dir> [NG_SNAPSHOT_SESSION=<id>] [NG_SNAPSHOT_DEVICE=<host:port>]
  target/release/nutriglass` saves a PNG of every page and view, then quits. With a device it first
  records ~8 s with two markers.

## Verification commands
```sh
# Python
uv sync --project backend
uv run --project backend python -m pytest backend/tests -q      # 22 passed
uv run --project backend python -m ruff check backend/src backend/tests
uv run --project backend python -m eater.workspace --probe

# Rust
cargo test --workspace                                          # 15 passed (incl. sidecar integration)
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release -p ng-ui                                  # target/release/nutriglass

# Firmware (clean build from scratch)
mkdir -p /tmp/idfpy && ln -sf ~/.espressif/python_env/idf6.0_py3.12_env/bin/python3.12 /tmp/idfpy/python3
cd hardware/firmware
PATH=/tmp/idfpy:$PATH . ~/esp/esp-idf/export.sh
export IDF_COMPONENT_CACHE_PATH=$PWD/.component_cache
rm -rf build sdkconfig && idf.py set-target esp32s3 && idf.py build
idf.py -p /dev/ttyACM2 flash monitor

# Demo session without hardware
uv run --project backend python tools/make_demo_session.py --duration 45

# Device health from the terminal (no GUI)
cargo run -p ng-net --example poll_check -- 192.168.1.26 45
curl -s http://192.168.1.26/status
```

## Notes / risks
- `repo_root()` changed: the old version required a root `pyproject.toml`, which now lives in
  `backend/`. It finds the root from `Cargo.toml` + `crates/` + `backend/` instead.
- The Python hand model is not in git: `vision.py` downloads `models/hand_landmarker.task` once
  (official Google URL) and caches it; `NUTRIGLASS_HAND_MODEL` overrides the path.
- The old root `.venv` is orphaned; use `backend/.venv` (managed by uv).
- MediaPipe 1.3 dropped `mediapipe.solutions`; only the Tasks API is used. Missing models/deps produce
  a summary with `available: false` and notes instead of crashing.
- YOLO runs on CPU (~0.25–0.3 s/frame at VGA); a 45 s session at 5 fps takes ~1–2 min for the vision stage.
- First poll after connecting backfills the device ring (up to 2048 samples ≈ 40 s) into the session;
  timestamps come from `device_ms`, so analysis remains correct.
- Do not store WiFi passwords in app config; device NVS only. Logs are redacted (the firmware never
  logs the password).
- `sessions/demo-e2e` is a generated demo session; delete it or regenerate with
  `tools/make_demo_session.py`.
- The device's HTTP server is single-threaded with 4 sockets: keep the polling rates as configured
  (5 fps frames, 8 Hz sensor, 1 Hz events/status). The app backs off on errors.
- The release binary embeds the Inter/Phosphor fonts and the Phosphor icon set via `egui-phosphor`.
