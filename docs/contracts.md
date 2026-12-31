# NutriGlass interface contracts

Three independent pieces are built against these contracts: the ESP-IDF firmware
(`hardware/firmware`), the Python analysis backend (`backend`), and the egui app (`crates/ng-ui`).
Nothing in this file may change without updating every side.

## 1. HTTP API served by the ESP32

Base URL `http://<device-ip>/` (the app also accepts `<host>:<port>`, for test servers). Plain HTTP/1.1, `Connection: close` per request (the Rust
client in `ng-net` sends exactly that). All responses must be complete (no chunked encoding)
and set `Content-Length`.

### `GET /status`

`application/json`, one object:

| field | type | meaning |
|---|---|---|
| `fw` | string | firmware version, e.g. `"0.1.0"` |
| `proto` | int | protocol version, currently `1` |
| `ip` | string | dotted IPv4, `""` when not connected |
| `rssi` | int | dBm, `0` when not connected |
| `uptime_ms` | int | milliseconds since boot |
| `sensor_hz` | float | configured sensor rate, `50.0` |
| `camera` | string | sensor name, e.g. `"OV3660"` or `"none"` |
| `chewing` | bool | current rhythm state |
| `chews` | int | total chews since boot |
| `rate_cpm` | float | current chew rate, 0 when unknown |
| `frames` | int | JPEG frames served since boot |
| `heap` | int | free internal heap bytes |
| `psram_free` | int | free PSRAM bytes, `0` if absent |

The Rust `ng_core::DeviceStatus` deserializes this with `#[serde(default)]`, so missing fields are
tolerated, but names must match exactly.

### `GET /capture`

One JPEG (`Content-Type: image/jpeg`), VGA, quality 12. Headers:

- `X-Esp-Ms: <uint64>` — device uptime in ms after retrieving the frame, not calibrated exposure time
- `X-Seq: <uint64>` — monotonically increasing frame counter

`ng-net` parses both headers by exact (case-insensitive) name.

### `GET /sensor?since=N`

`text/plain`, one line per sample with `seq > N`, oldest first, at most one ring buffer's worth
(2048 samples). Newlines are `\n`.

```
S,<seq>,<device_ms>,<envelope>,<threshold>,<noise>,<chewing 0|1>,<chews>,<rate_cpm>,<bias>
```

`envelope`, `threshold`, `noise`, `bias` are millivolts (float, 1 decimal is enough).
`chews` is cumulative since boot. No header line, no trailing comma.

### `GET /events?since=N`

`text/plain`, one line per event with `seq > N`, oldest first:

```
E,<seq>,<device_ms>,<event>,<value>
```

`event` is one of `chew.start`, `chew.stop`, `chew`. `value` is the instantaneous rate (cpm) for
`chew`, elapsed ms since the bout started for `chew.stop`, `0` for `chew.start`. Event text must
not contain commas.

### `GET /stream` (optional, not implemented in v1)

Reserved. The app does not use it.

## 2. USB serial provisioning protocol (USB Serial/JTAG)

Newline-terminated ASCII lines both ways. Commands start with `NG `. Unknown commands answer
`NG ERROR unknown command`. Every response is one or more lines; the app reads until it sees the
terminal line for the command.

| request | response |
|---|---|
| `NG HELLO` | `NG HELLO fw=0.1.0 proto=1 mac=<pct-encoded>` |
| `NG WIFI SCAN` | zero or more `NG NET ssid=<pct> rssi=<int> secure=<0\|1>`, then `NG SCAN END`; on failure `NG WIFI ERR <text>` |
| `NG WIFI SET ssid=<pct> pass=<pct>` | optional `NG WIFI PROGRESS <text>`, then `NG WIFI OK ip=<ip> rssi=<int>` or `NG WIFI ERR <text>` |
| `NG WIFI STATUS` | `NG WIFI STATUS ssid=<pct> ip=<ip> rssi=<int> state=<connected\|connecting\|idle\|failed>` |
| `NG WIFI CLEAR` | `NG WIFI CLEAR OK` |
| `NG STATUS` | `NG STATE chewing=<0\|1> chews=<int> rate_cpm=<float> envelope=<float> noise=<float> threshold=<float> ip=<ip>` |
| `NG REBOOT` | `NG OK rebooting`, then the board restarts |

`<pct>` is percent-encoding over the UTF-8 bytes; implement `%XX` for every byte outside
`A-Za-z0-9-._~` (same rule as `ng_core::percent_encode`). Decoding must accept `%XX` and treat
invalid escapes literally.

Credentials are stored in NVS (`ng` namespace, keys `ssid`, `pass`) and never logged. The
connection attempt happens without rebooting.

## 3. Recorded session directory

One directory per session under `sessions/<id>/`:

```
session.json     SessionManifest (schema 1)
sensor.csv       header: host_ms,device_ms,seq,envelope,threshold,noise,chewing,chews,rate_cpm,bias
events.csv       header: host_ms,device_ms,seq,event,value
frames.csv       header: seq,device_ms,host_ms,file,bytes
frames/          JPEGs named frame_<seq:06>_<device_ms>.jpg
markers.csv      optional; header: host_ms,device_ms,t_s,label (operator markers)
pipeline/        created by the app; all analysis outputs go here
```

`device_ms` is the device clock and is the timeline used across sensor.csv and frames.csv.

`session.json` carries the operator's `participant`, `condition` and `notes` (strings, possibly
empty; older sessions without the first two read as empty). The app writes them at the start of a
recording and may rewrite only these three keys afterwards, keeping every other key.

`markers.csv` rows are placed by the operator while recording: `host_ms` is on the same clock as
sensor.csv's `host_ms`, `device_ms` is the newest device sample seen at that moment (0 if none),
`t_s` is seconds since the recording started, and `label` is CSV-quoted when it contains a comma or
quote. On analysis timelines a marker sits at `(device_ms - first sensor device_ms) / 1000`.
Python reads only the columns it needs and tolerates missing optional columns.

## 4. Sidecar JSON-lines protocol

`uv run python -m eater.workspace --stdio` reads one JSON object per line on stdin and writes one
JSON object per line on stdout. Nothing else may be written to stdout (model libraries that print
are redirected into `log` events).

Request: `{"id": <int>, "method": "<name>", "params": { ... }}`

Response, either:

```
{"id": <int>, "ok": true, "result": <object>}
{"id": <int>, "ok": false, "error": "<message>"}
```

Unsolicited events (allowed at any time, interleaved with responses):

```
{"event": "progress", "job": "<job>", "pct": <0..100>, "message": "<text>"}
{"event": "log", "level": "info|warn|error|debug", "message": "<text>"}
```

`id` is echoed unchanged; requests are executed on a worker thread so progress can stream while a
job runs. `cancel` must remain responsive during a job.

### Methods

- `ping` → `{"pong": true, "version": "0.1.0"}`
- `probe` → `{"python": "3.13.x", "numpy": "...", "cv2": bool, "ultralytics": bool,
  "mediapipe": bool, "yolo_weights": "<abs path>", "yolo_exists": bool,
  "sessions_dir": "<abs path>", "repo_root": "<abs path>"}`
- `sessions.list` `{}` → `{"sessions": [ <scan_session>, ... ]}` newest first
- `session.scan` `{"path": "<abs>"}` → scan_session object:
  `{"id", "path", "manifest", "samples", "frames", "duration_s", "sensor_rate_hz",
    "chews", "chewing_fraction", "preview", "has_signal", "has_vision", "has_fusion",
    "has_behavior"}`
- `signal.analyze` `{"path": "<abs>", "params": {...}}` → `{"summary": {...},
  "series": {"t": [...], "envelope": [...], "filtered": [...], "threshold": [...],
  "noise": [...], "chewing": [...]}, "peaks": [{"t": f}], "runs": [{"start": f, "end": f}]}`
- `vision.analyze` `{"path": "<abs>", "params": {"stride", "max_frames", "yolo", "conf",
  "annotate"}}` → `{"summary": {"frames_processed", "bites", "hands_seen", "food_frames",
  "annotated": [...abs paths...], "detections_csv": "<abs>", "summary_json": "<abs>"},
  "detections": [...], "preview": "<abs>"}` where each detection is
  `{"frame", "t", "device_ms", "bite", "score", "hand": [x0,y0,x1,y1]|null,
  "food": [x0,y0,x1,y1]|null, "mouth": [x0,y0,x1,y1]|null, "fill": float|null}`
- `fusion.analyze` `{"path": "<abs>", "params": {"window_s", "accept"}}` → `{"summary":
  {"bites_camera", "bites_fused", "confirmed", "rejected", "agreement", "camera_duration_s",
  "fused_duration_s", "chewing_around_bite"}, "series": {"t": [...], "bite": [...],
  "jaw": [...], "confirmed": [...]}, "rows": [<first 5000 rows>]}`
- `behavior.analyze` `{"path": "<abs>", "params": {}}` → `{"metrics": {...},
  "plots": {"timeline": "<abs png>", "bite_intervals": ..., "chew_rate": ...,
  "cumulative": ...}, "metrics_json": "<abs>"}`
- `pipeline.run` `{"path": "<abs>", "steps": ["signal","vision","fusion","behavior"]}` →
  `{"steps": [{"name": "signal", "ok": true, "summary": {...}}, ...], "metrics": {...}|null}`
- `cancel` `{"job": "<name>"}` → `{"cancelled": true}`
- `shutdown` → `{"ok": true}` and the process exits

Job names used in progress/cancel: `signal`, `vision`, `fusion`, `behavior`, `pipeline`.

## 5. egui app

Tabs in a left side panel, in this order: **Connectivity, Device, Sessions, Signals, Vision,
Fusion, Behavior, Pipeline, Console**. The app must keep working when the device, the Python
sidecar, or the model weights are missing: show the error in the panel/Console, never panic.

- Connectivity: serial port list with Espressif devices first, Hello, Scan, SSID/password, Set
  WiFi (progress lines), Clear, WiFi status.
- Device: host/IP field, Connect, status readout, live JPEG preview, live sensor plot, Record
  start/stop writing a real session via `ng_net::start_polling`.
- Sessions: list sessions on disk, select one, show manifest summary and first frame.
- Signals/Vision/Fusion/Behavior: run the matching sidecar method on the selected session, show
  progress, summary and plots/images. Tolerate missing `pipeline/` outputs.
- Pipeline: run `pipeline.run` and show per-step results.
- Console: every sidecar log/progress/error line, with a clear button and a copy-friendly selectable
  text area.

## Recording and analysis integrity

A new device session records `recording_start_device_ms` from the start status
poll. Rows older than that boundary are excluded from the recording. Raw
`chews` remains the boot counter. Reports use increments after the initial
sample. Older device recordings use the last sample before the first frame
when possible to reduce the effect of ring-buffer history. An unfinished
device manifest has no `finished_at` and must be inspected before analysis.
Writer errors and observed clock resets stop recording without a success event.

The signal summary reports all motion peaks in `peaks_total` and only peaks
inside firmware chewing bouts in `chew_peaks`. The cadence and interval
statistics use pairs from the same uninterrupted bout. Without such a pair,
`chewing_rate_cpm` and interval statistics are null. `chew_intervals` counts
the pairs. `sensor_gaps` counts breaks in sequence or gaps longer than three
median sample periods. Filtering and feature windows restart at each break.
These offline peaks are separate from the cumulative firmware chew counter.

A failed or cancelled pipeline returns a sidecar error and stops downstream
stages. Before rerunning vision, fusion or behavior the affected derived files
are moved under `pipeline/.previous-*/` for recovery. These folders may include
annotated images and are subject to the recording's retention policy.

Vision requires both models. Set `bite_evidence` to `food` (default) or
`legacy_dish` to reproduce the broader rule. The provisional default fusion
`min_coverage` is 0.80 of the full two-sided window. Use the per-row
`status` (confirmed, rejected, insufficient_data), `coverage`, and `jaw_mean`.
Legacy `rejected` includes missing evidence. Use `rejected_scored` for scored
negatives. A zero-candidate fusion CSV has a header and no data rows.
`duration_source` identifies confirmed_bite_span, chewing_bout_span or
unavailable. Only two or more confirmed bites produce `confirmed_bite_span_s`.
