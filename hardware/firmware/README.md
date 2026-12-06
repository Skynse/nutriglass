# NutriGlass firmware (ESP32-S3-CAM)

ESP-IDF firmware for the Freenove FNK0085-style ESP32-S3-CAM board: a 50 Hz
piezo jaw-sensor sampler with the chewing/rhythm detector ported from
`research/arduino/hardware.ino`, an OV3660 JPEG camera, WiFi provisioning over
the native USB Serial/JTAG port and the HTTP API in `docs/contracts.md`.

- Target: **ESP32-S3** @ 240 MHz, 8 MB QIO flash, 8 MB **octal** PSRAM @ 80 MHz
- Stack: **ESP-IDF v6.0.2**, FreeRTOS **1000 Hz** tick
- Camera driver: **`espressif/esp32-camera` 2.2.0** (pinned in `main/idf_component.yml`)
- Partition table: 24 KB NVS, 4 KB phy_init, 3 MB factory app, 1 MB unused SPIFFS
- No OTA, no SD card

## Pin map

| Signal | GPIO | Notes |
|---|---:|---|
| Piezo sensor | **1** | ADC1 channel 0, 12 dB attenuation, mid-rail biased (3V3–R–GPIO1–R–GND, piezo GPIO1–GND) |
| Camera XCLK | 15 | LEDC timer 0 / channel 0, 20 MHz |
| Camera SIOD (SDA) | 4 | SCCB |
| Camera SIOC (SCL) | 5 | SCCB |
| Camera Y9 / D7 | 16 | |
| Camera Y8 / D6 | 17 | |
| Camera Y7 / D5 | 18 | |
| Camera Y6 / D4 | 12 | |
| Camera Y5 / D3 | 10 | |
| Camera Y4 / D2 | 8 | |
| Camera Y3 / D1 | 9 | |
| Camera Y2 / D0 | 11 | |
| Camera VSYNC | 6 | |
| Camera HREF | 7 | |
| Camera PCLK | 13 | |
| Camera PWDN / RESET | — | not connected (`-1`) |
| USB | 19/20 | native USB Serial/JTAG (console + provisioning) |

GPIO1 is not used by the camera. ADC2 is never touched because it is shared
with the WiFi radio.

## Build

```sh
# ESP-IDF v6.0.2 at ~/esp/esp-idf; this avoids a python3.13 shebang mismatch
mkdir -p /tmp/idfpy
ln -sf ~/.espressif/python_env/idf6.0_py3.12_env/bin/python3.12 /tmp/idfpy/python3
cd hardware/firmware
PATH=/tmp/idfpy:$PATH . ~/esp/esp-idf/export.sh

idf.py set-target esp32s3
idf.py build
```

If `~/.cache/Espressif` is not writable (sandboxed CI), point the component
manager cache into the build tree first:

```sh
export IDF_COMPONENT_CACHE_PATH=$PWD/.component_cache
```

Expected output ends with `Project build complete` and an
`nutriglass.bin binary size ...` line; the 3 MB factory partition leaves plenty
of free space.

## Flash

The board exposes **only** the native USB-C port (`303a:1001`, usually
`/dev/ttyACM0` or `/dev/ttyACM1`), so use USB Serial/JTAG flashing:

```sh
idf.py -p /dev/ttyACM1 flash monitor
```

- No external USB-UART adapter is needed or supported by this build.
- If the port is missing, hold **BOOT**, tap **RESET**, release **BOOT**.
- `idf.py monitor` is the console; `Ctrl+]` exits. The same port carries the
  `NG ...` provisioning protocol, so the desktop app must not hold the port open
  while monitoring.
- Exit the monitor before letting the app provision WiFi.

A full erase (also wipes saved WiFi credentials) is:

```sh
idf.py -p /dev/ttyACM1 erase-flash && idf.py -p /dev/ttyACM1 flash
```

## Behaviour

### Sensor task

Core 1, priority 6, 20 ms window (50 Hz). Each window takes 76 points 250 µs
apart; every point is the mean of 8 `adc_oneshot` reads converted to millivolts
with curve-fitting calibration (12 dB attenuation). The window value is
`max - min`; `bias` is a slow (alpha 0.02) low-pass of the mean voltage.

The detector is the Arduino sketch unchanged: envelope follower (attack 0.5,
release 0.15), noise floor (fall 0.05 / rise 0.0005, frozen while a pulse is
high), on-threshold `noise + max(6 mV, 0.25*noise)`, off-threshold halfway,
250 ms refractory, 250–2000 ms rhythm gate, 2 pulses to start a bout and
3000 ms without a pulse to stop it. The noise floor is seeded from 50 relaxed
windows (~1 s) at task start, like `setup()` in the sketch.

The task deliberately leaves ~1 ms of each 20 ms period idle so IDLE1 (and the
task watchdog) still runs; the window is 19 ms of sampling rather than a full
20 ms busy loop.

### Camera

Initialised lazily in a background probe ~1.5 s after boot, never on the boot
path. If the probe fails, `/capture` retries at most 5 times with a 10 s
backoff and then answers `503 application/json`. Initialisation tries 20 MHz
XCLK first and falls back to 24 MHz; VGA, JPEG quality 12, two PSRAM frame
buffers. There is no sensor `set_framerate` API in esp32-camera 2.2.0, so the
~5 fps target comes from `fb_count = 2` + 20 MHz XCLK (the host polls at 8 Hz
anyway).

### WiFi

Credentials live in NVS namespace `ng`, keys `ssid` and `pass`; they are never
logged. On boot the device connects to saved credentials without rebooting.
Drops trigger up to 5 reconnects with 1/2/4/8/16 s backoff, then the state
becomes `failed`. `NG WIFI SET` validates, stores, reconnects and waits up to
20 s for `IP_EVENT_STA_GOT_IP`. `NG WIFI CLEAR` erases the keys and disconnects.

### Tasks / cores

| Task | Core | Priority | Stack |
|---|---:|---:|---:|
| sensor | 1 | 6 | 4096 |
| HTTP server | 0 | 5 (IDF default) | 8192 |
| provisioning | 0 | 4 | 6144 |
| camera probe | 0 | 3 | 6144 |

## HTTP API (port 80)

Every response has `Content-Length` and `Connection: close`; nothing is
chunked.

| Endpoint | Response |
|---|---|
| `GET /` | short `text/plain` endpoint list |
| `GET /status` | JSON object, fields exactly as `docs/contracts.md` §1 |
| `GET /capture` | one VGA JPEG, `X-Esp-Ms` and `X-Seq` headers; `503` JSON if no camera |
| `GET /sensor?since=N` | `text/plain` `S,seq,device_ms,envelope,threshold,noise,chewing,chews,rate_cpm,bias` lines |
| `GET /events?since=N` | `text/plain` `E,seq,device_ms,event,value` lines |

`since` missing or non-numeric is treated as `0`. At most the ring is returned
(2048 samples / 256 events), oldest first. CSV bodies are built in PSRAM.

## Serial provisioning (USB Serial/JTAG)

Newline-terminated ASCII; commands are case-sensitive. Each response line is
assembled in memory and written with one USB write under a mutex, so lines are
never interleaved with logs. Values are percent-encoded exactly like
`ng_core::percent_encode` (unreserved `A-Za-z0-9-._~`, everything else `%XX`).

| Request | Response |
|---|---|
| `NG HELLO` | `NG HELLO fw=0.1.0 proto=1 mac=<pct>` (`%3A` between octets) |
| `NG WIFI SCAN` | `NG NET ssid=<pct> rssi=<int> secure=<0\|1>` lines (strongest first), then `NG SCAN END`; `NG WIFI ERR ...` on failure |
| `NG WIFI SET ssid=<pct> pass=<pct>` | `NG WIFI PROGRESS connecting`, then `NG WIFI OK ip=<ip> rssi=<int>` or `NG WIFI ERR <text>` |
| `NG WIFI STATUS` | `NG WIFI STATUS ssid=<pct> ip=<ip> rssi=<int> state=<connected\|connecting\|idle\|failed>` |
| `NG WIFI CLEAR` | `NG WIFI CLEAR OK` |
| `NG STATUS` | `NG STATE chewing=<0\|1> chews=<int> rate_cpm=<float> envelope=<float> noise=<float> threshold=<float> ip=<ip>` |
| `NG REBOOT` | `NG OK rebooting`, then restart |
| anything else | `NG ERROR unknown command` |

An `NG WIFI SET` connection attempt can take up to 20 s; the host should keep
reading until it sees `NG WIFI OK` / `NG WIFI ERR`.

## Contract notes for the Rust app / Python backend

- The CSV field order and the `S,` / `E,` prefixes are exactly as
  `docs/contracts.md`; `ng-core::parse_sensor_line` and `parse_event_line` parse
  the output as-is.
- `chew.stop` value is the **bout duration in milliseconds**
  (`last pulse - bout start`), matching the Arduino sketch's stop timing. It is
  printed without decimals; `chew` values are cpm with one decimal,
  `chew.start` is `0`.
- `/status` returns `"camera":"none"` until the background probe succeeds.
- `/status` `heap` is free **internal** heap bytes; `psram_free` is free PSRAM
  (`0` if PSRAM is absent).
- `X-Seq` starts at 1 and counts frames served since boot.
- The device serves plain HTTP/1.1 on port 80; there is no TLS and no mDNS.

## Source layout

```
main/main.c        boot: NVS, state, WiFi, HTTP, sensor, provisioning, camera probe
main/ng_state.*    sample/event rings + status counters (single mutex, PSRAM)
main/ng_util.*     percent codec, JSON escape, PSRAM-first malloc
main/sensor.*      ADC + ported chewing detector (core 1)
main/camera.*      lazy esp_camera init + frame acquire/release mutex
main/wifi.*        NVS credentials, reconnect policy, scanning
main/provision.*   USB Serial/JTAG line protocol
main/http.*        esp_http_server handlers
```
