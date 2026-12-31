//! Shared domain types for the NutriGlass workspace: device data, sessions and configuration.
//!
//! Nothing here depends on a UI, the network or a serial port, so the parsing and session
//! rules can be tested without hardware.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "nutriglass";
pub const PROTOCOL_VERSION: u32 = 1;

/// One 50 Hz jaw-sensor sample as stored in `sensor.csv`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SensorSample {
    pub host_ms: u64,
    pub device_ms: u64,
    pub seq: u64,
    pub envelope: f32,
    pub threshold: f32,
    pub noise: f32,
    pub chewing: bool,
    pub chews: u32,
    pub rate_cpm: f32,
    pub bias: f32,
}

/// One chew start/stop/chew event.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SensorEvent {
    pub host_ms: u64,
    pub device_ms: u64,
    pub seq: u64,
    pub event: String,
    pub value: f32,
}

/// The device's `/status` payload.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceStatus {
    pub fw: String,
    pub proto: u32,
    pub ip: String,
    pub rssi: i32,
    pub uptime_ms: u64,
    pub sensor_hz: f32,
    pub camera: String,
    pub chewing: bool,
    pub chews: u32,
    pub rate_cpm: f32,
    pub frames: u64,
    pub heap: u32,
    pub psram_free: u32,
}

/// A captured JPEG frame and its device timestamp.
#[derive(Clone, Debug, Default)]
pub struct CapturedFrame {
    pub jpeg: Vec<u8>,
    pub device_ms: u64,
    pub seq: u64,
}

/// What is written to `session.json`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionManifest {
    pub schema: u32,
    pub id: String,
    pub source: String,
    pub started_at: String,
    pub device_ip: String,
    pub firmware: String,
    pub sensor_rate_hz: f32,
    pub camera_fps: f32,
    pub notes: String,
    /// Participant / subject identifier entered by the operator.
    #[serde(default)]
    pub participant: String,
    /// Experimental condition label.
    #[serde(default)]
    pub condition: String,
    #[serde(default)]
    pub samples: u64,
    #[serde(default)]
    pub frames: u64,
    #[serde(default)]
    pub duration_s: f32,
    #[serde(default)]
    pub finished_at: Option<String>,
    /// Lower bound excluding pre-recording ring-buffer history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_start_device_ms: Option<u64>,
}

impl SessionManifest {
    pub fn new(source: impl Into<String>, device_ip: impl Into<String>) -> Self {
        let now = SystemTime::now();
        Self {
            schema: 1,
            id: timestamp_id(now),
            source: source.into(),
            started_at: rfc3339(now),
            device_ip: device_ip.into(),
            firmware: String::new(),
            sensor_rate_hz: 50.0,
            camera_fps: 5.0,
            notes: String::new(),
            participant: String::new(),
            condition: String::new(),
            samples: 0,
            frames: 0,
            duration_s: 0.0,
            finished_at: None,
            recording_start_device_ms: None,
        }
    }
}

/// An open session writer. Appends rows as data arrives and finalises the manifest on explicit success.
pub struct SessionWriter {
    pub root: PathBuf,
    manifest: SessionManifest,
    sensor: BufWriter<File>,
    events: BufWriter<File>,
    frames: BufWriter<File>,
    started_ms: u64,
    rows: u64,
    frames_written: u64,
}

impl SessionWriter {
    /// Creates the session directory and CSV headers under `sessions/`.
    pub fn create(base: &Path, mut manifest: SessionManifest) -> Result<Self, CoreError> {
        let root = base.join(&manifest.id);
        // Never truncate an earlier recording with the same second-resolution ID.
        fs::create_dir_all(base)?;
        fs::create_dir(&root)?;
        fs::create_dir(root.join("frames"))?;
        fs::create_dir_all(root.join("pipeline"))?;
        manifest.started_at = rfc3339(SystemTime::now());
        manifest.finished_at = None;
        manifest.recording_start_device_ms = None;
        let sensor = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(root.join("sensor.csv"))?;
        let events = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(root.join("events.csv"))?;
        let frames = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(root.join("frames.csv"))?;
        let mut writer = Self {
            root,
            manifest,
            sensor: BufWriter::new(sensor),
            events: BufWriter::new(events),
            frames: BufWriter::new(frames),
            started_ms: now_ms(),
            rows: 0,
            frames_written: 0,
        };
        writer
            .sensor
            .write_all(b"host_ms,device_ms,seq,envelope,threshold,noise,chewing,chews,rate_cpm,bias\n")?;
        writer.events.write_all(b"host_ms,device_ms,seq,event,value\n")?;
        writer.frames.write_all(b"seq,device_ms,host_ms,file,bytes\n")?;
        writer.write_manifest()?;
        Ok(writer)
    }

    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn set_recording_start(&mut self, start_ms: u64) {
        self.manifest.recording_start_device_ms = Some(start_ms);
    }

    pub fn append_sample(&mut self, s: &SensorSample) -> Result<(), CoreError> {
        writeln!(
            self.sensor,
            "{},{},{},{:.3},{:.3},{:.3},{},{},{:.3},{:.3}",
            s.host_ms,
            s.device_ms,
            s.seq,
            s.envelope,
            s.threshold,
            s.noise,
            u8::from(s.chewing),
            s.chews,
            s.rate_cpm,
            s.bias
        )?;
        self.rows += 1;
        if self.rows.is_multiple_of(100) {
            self.sensor.flush()?;
        }
        Ok(())
    }

    pub fn append_event(&mut self, e: &SensorEvent) -> Result<(), CoreError> {
        writeln!(
            self.events,
            "{},{},{},{},{}",
            e.host_ms,
            e.device_ms,
            e.seq,
            csv_escape(&e.event),
            e.value
        )?;
        Ok(())
    }

    /// Writes one JPEG file and its index row.
    pub fn append_frame(&mut self, f: &CapturedFrame, host_ms: u64) -> Result<PathBuf, CoreError> {
        let file = format!("frame_{:06}_{}.jpg", f.seq, f.device_ms);
        let path = self.root.join("frames").join(&file);
        fs::write(&path, &f.jpeg)?;
        writeln!(self.frames, "{},{},{},{},{}", f.seq, f.device_ms, host_ms, file, f.jpeg.len())?;
        self.frames_written += 1;
        if self.frames_written.is_multiple_of(25) {
            self.frames.flush()?;
        }
        Ok(path)
    }

    fn write_manifest(&self) -> Result<(), CoreError> {
        let tmp = self.root.join("session.json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&self.manifest)?)?;
        fs::rename(tmp, self.root.join("session.json"))?;
        Ok(())
    }

    /// Flushes buffers and marks the session finished.
    pub fn finish(&mut self) -> Result<(), CoreError> {
        self.sensor.flush()?;
        self.events.flush()?;
        self.frames.flush()?;
        if self.rows == 0 || self.frames_written == 0 {
            return Err(std::io::Error::other("incomplete recording: missing sensor or camera data").into());
        }
        self.manifest.samples = self.rows;
        self.manifest.frames = self.frames_written;
        self.manifest.duration_s = (now_ms().saturating_sub(self.started_ms)) as f32 / 1000.0;
        self.manifest.finished_at = Some(rfc3339(SystemTime::now()));
        self.write_manifest()?;
        Ok(())
    }
}

// An interrupted writer leaves finished_at unset. Only finish() commits a recording.

/// An operator annotation made during a recording, stored in `markers.csv`.
///
/// `host_ms` is on the same clock as the `host_ms` column of `sensor.csv`; `device_ms` is the newest
/// device timestamp seen when the marker was placed (0 if none yet); `t_s` is seconds since the
/// recording started.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub host_ms: u64,
    pub device_ms: u64,
    pub t_s: f32,
    pub label: String,
}

pub const MARKERS_HEADER: &str = "host_ms,device_ms,t_s,label\n";

/// Appends one marker to `<session>/markers.csv`, writing the header for a new file.
pub fn append_marker(session: &Path, marker: &Marker) -> Result<(), CoreError> {
    let path = session.join("markers.csv");
    let fresh = !path.exists();
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if fresh {
        file.write_all(MARKERS_HEADER.as_bytes())?;
    }
    writeln!(file, "{},{},{:.3},{}", marker.host_ms, marker.device_ms, marker.t_s, csv_escape(&marker.label.replace(['\n', '\r'], " ")))?;
    Ok(())
}

/// Reads `<session>/markers.csv`; a missing file is an empty list.
pub fn read_markers(session: &Path) -> Vec<Marker> {
    let Ok(text) = fs::read_to_string(session.join("markers.csv")) else {
        return Vec::new();
    };
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.splitn(4, ',');
            let host_ms = parts.next()?.trim().parse().ok()?;
            let device_ms = parts.next()?.trim().parse().ok()?;
            let t_s = parts.next()?.trim().parse().ok()?;
            let label = csv_unescape(parts.next().unwrap_or(""));
            Some(Marker { host_ms, device_ms, t_s, label })
        })
        .collect()
}

/// Rewrites the operator-editable fields of `<session>/session.json`, keeping every other key.
pub fn update_session_notes(
    session: &Path,
    participant: &str,
    condition: &str,
    notes: &str,
) -> Result<(), CoreError> {
    let path = session.join("session.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    if let Some(map) = value.as_object_mut() {
        map.insert("participant".into(), participant.into());
        map.insert("condition".into(), condition.into());
        map.insert("notes".into(), notes.into());
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(&value)?)?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn csv_unescape(field: &str) -> String {
    let field = field.trim();
    match field.strip_prefix('"').and_then(|inner| inner.strip_suffix('"')) {
        Some(inner) => inner.replace("\"\"", "\""),
        None => field.to_string(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("toml: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("toml: {0}")]
    TomlSer(#[from] toml::ser::Error),
}

/// Workspace configuration, kept in `config/workspace.toml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub yolo_weights: String,
    pub food_classes: Vec<String>,
    pub camera_fps: f32,
    pub sensor_poll_hz: f32,
    pub mouth_zone: [f32; 4],
    pub chew_accept_threshold: f32,
    pub last_device_ip: String,
    pub last_ssid: String,
    pub python: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            yolo_weights: "research/training/runs/detect/unified-1-runpod/weights/best.pt".into(),
            food_classes: vec!["food".into(), "plate_empty".into(), "glass_full".into(), "glass_empty".into()],
            camera_fps: 5.0,
            sensor_poll_hz: 8.0,
            mouth_zone: [0.30, 0.52, 0.70, 1.0],
            chew_accept_threshold: 0.35,
            last_device_ip: String::new(),
            last_ssid: String::new(),
            python: "uv run --project backend python -m eater.workspace --stdio".into(),
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        repo_root().join("config/workspace.toml")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let Ok(text) = fs::read_to_string(&path) else {
            return Self::default();
        };
        toml::from_str(&text).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), CoreError> {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }
}

/// The repository root: walk up from the current directory looking for the workspace layout.
///
/// The Python project lives in `backend/`, so the root is marked by `Cargo.toml` together with the
/// `crates/` and `backend/` directories rather than by a root `pyproject.toml`.
pub fn repo_root() -> PathBuf {
    if let Ok(explicit) = std::env::var("NUTRIGLASS_ROOT")
        && !explicit.is_empty()
    {
        return PathBuf::from(explicit);
    }
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    loop {
        if is_root(&dir) {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    // Running the binary from somewhere unrelated (e.g. a launcher): fall back to the checkout
    // this crate was compiled from.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    })
}

fn is_root(dir: &Path) -> bool {
    dir.join("Cargo.toml").exists() && dir.join("crates").is_dir() && dir.join("backend").is_dir()
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn timestamp_id(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_else(|| chrono::DateTime::from_timestamp(0, 0).unwrap())
        .format("%Y%m%d-%H%M%S")
        .to_string()
}

pub fn rfc3339(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_else(|| chrono::DateTime::from_timestamp(0, 0).unwrap())
        .to_rfc3339()
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Percent-encodes everything except unreserved characters.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Decodes `%XX` sequences. Invalid escapes are kept literally.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Splits `key=value key2=value2` command arguments.
pub fn parse_kv(s: &str) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    for part in s.split_whitespace() {
        if let Some((k, v)) = part.split_once('=') {
            out.insert(k.to_string(), percent_decode(v));
        }
    }
    out
}

/// Parses a `S,...` sensor line from the device.
pub fn parse_sensor_line(line: &str) -> Option<SensorSample> {
    let mut it = line.strip_prefix("S,")?.split(',');
    let seq = it.next()?.parse().ok()?;
    let device_ms = it.next()?.parse().ok()?;
    let envelope = it.next()?.parse().ok()?;
    let threshold = it.next()?.parse().ok()?;
    let noise = it.next()?.parse().ok()?;
    let chewing = it.next()? == "1";
    let chews = it.next()?.parse().ok()?;
    let rate_cpm = it.next()?.parse().ok()?;
    let bias = it.next().unwrap_or("0").parse().unwrap_or(0.0);
    Some(SensorSample {
        host_ms: 0,
        device_ms,
        seq,
        envelope,
        threshold,
        noise,
        chewing,
        chews,
        rate_cpm,
        bias,
    })
}

/// Parses an `E,...` event line from the device.
pub fn parse_event_line(line: &str) -> Option<SensorEvent> {
    let mut it = line.strip_prefix("E,")?.split(',');
    let seq = it.next()?.parse().ok()?;
    let device_ms = it.next()?.parse().ok()?;
    let event = it.next()?.to_string();
    let value = it.next().unwrap_or("0").parse().unwrap_or(0.0);
    Some(SensorEvent { host_ms: 0, device_ms, seq, event, value })
}

#[cfg(test)]
mod tests {
    #[test]
    fn markers_roundtrip_with_commas_and_quotes() {
        let dir = std::env::temp_dir().join(format!("ng-markers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let _ = std::fs::remove_file(dir.join("markers.csv"));
        let first = super::Marker { host_ms: 10, device_ms: 5, t_s: 1.5, label: "meal start".into() };
        let second = super::Marker { host_ms: 20, device_ms: 9, t_s: 3.25, label: "spill, \"left\" side".into() };
        super::append_marker(&dir, &first).unwrap();
        super::append_marker(&dir, &second).unwrap();
        assert_eq!(super::read_markers(&dir), vec![first, second]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use super::*;

    #[test]
    fn unfinished_session_is_not_committed_or_reused() {
        let base = std::env::temp_dir().join(format!("ng-recording-{}-{}", std::process::id(), now_ms()));
        let manifest = SessionManifest::new("device", String::new());
        let root = base.join(&manifest.id);
        let mut writer = SessionWriter::create(&base, manifest.clone()).unwrap();
        writer.append_sample(&SensorSample::default()).unwrap();
        assert!(writer.finish().is_err());
        drop(writer);
        let before = fs::read(root.join("sensor.csv")).unwrap();
        assert!(SessionWriter::create(&base, manifest).is_err());
        assert_eq!(before, fs::read(root.join("sensor.csv")).unwrap());
        let saved: SessionManifest = serde_json::from_slice(&fs::read(root.join("session.json")).unwrap()).unwrap();
        assert!(saved.finished_at.is_none());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn percent_roundtrip() {
        let s = "Home Wifi % ! ü";
        assert_eq!(percent_decode(&percent_encode(s)), s);
    }

    #[test]
    fn parses_sensor_line() {
        let s = parse_sensor_line("S,42,1234,88.5,12.0,4.2,1,7,72.5,1500").unwrap();
        assert_eq!(s.seq, 42);
        assert_eq!(s.device_ms, 1234);
        assert!(s.chewing);
        assert_eq!(s.chews, 7);
        assert!((s.rate_cpm - 72.5).abs() < 1e-6);
    }

    #[test]
    fn parses_kv() {
        let kv = parse_kv("ssid=Home%20Net pass=s3cret%21");
        assert_eq!(kv["ssid"], "Home Net");
        assert_eq!(kv["pass"], "s3cret!");
    }

    #[test]
    fn finds_the_repo_root_from_a_crate_directory() {
        let root = repo_root();
        assert!(root.join("crates").is_dir(), "root was {root:?}");
        assert!(root.join("backend/pyproject.toml").exists(), "root was {root:?}");
        assert!(Config::path().ends_with("config/workspace.toml"));
    }
}
