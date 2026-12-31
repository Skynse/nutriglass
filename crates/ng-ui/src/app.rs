//! The application state and the frame loop: title bar, navigation rail, status bar and the active
//! panel. Every frame drains the background channels first, then draws, then asks for another frame
//! while work is in flight.

use crate::image_cache::ImageCache;
use crate::jobs::{JobKind, Jobs, Level, LiveStream, RunState, SerialEvent, SerialAction};
use crate::panels;
use crate::ui::theme::{self, ThemeKind, Tokens};
use crate::widgets;
use egui::RichText;
use ng_core::{Config, DeviceStatus, SensorSample, SessionManifest, SessionWriter};
use ng_serial::{PortEntry, WifiScan};
use serde_json::json;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A session on disk, as selected across the analysis panels.
#[derive(Clone, Debug)]
pub struct SessionRef {
    pub path: PathBuf,
    pub manifest: SessionManifest,
}

/// A session row plus its first frame, produced by the scan worker.
#[derive(Clone, Debug)]
pub struct SessionEntry {
    pub session: SessionRef,
    pub preview: Option<PathBuf>,
    /// Whether the pipeline has saved output for this session.
    pub analyzed: bool,
}

/// The top-level pages, in workflow order: set up the device, record, review, and the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Record,
    Sessions,
    Device,
    Log,
}

impl Page {
    pub const ALL: [Page; 4] = [Page::Record, Page::Sessions, Page::Device, Page::Log];

    pub fn label(self) -> &'static str {
        match self {
            Page::Record => "Record",
            Page::Sessions => "Sessions",
            Page::Device => "Device",
            Page::Log => "Log",
        }
    }
}

/// The analysis views inside a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReviewView {
    #[default]
    Overview,
    Signal,
    Vision,
    Fusion,
    Behavior,
}

impl ReviewView {
    pub const ALL: [ReviewView; 5] =
        [ReviewView::Overview, ReviewView::Signal, ReviewView::Vision, ReviewView::Fusion, ReviewView::Behavior];

    pub fn label(self) -> &'static str {
        match self {
            ReviewView::Overview => "Overview",
            ReviewView::Signal => "Jaw signal",
            ReviewView::Vision => "Vision",
            ReviewView::Fusion => "Fusion",
            ReviewView::Behavior => "Behavior",
        }
    }
}

/// What the operator types before and during a recording.
#[derive(Default)]
pub struct RecordForm {
    pub participant: String,
    pub condition: String,
    pub notes: String,
    pub marker_label: String,
}

/// The session page: which view is open, the saved results and the metadata being edited.
#[derive(Default)]
pub struct ReviewState {
    pub view: ReviewView,
    pub results: Option<crate::results::SessionResults>,
    pub loaded_for: Option<String>,
    pub seen_completed: u64,
    pub participant: String,
    pub condition: String,
    pub notes: String,
    pub dirty: bool,
    pub filter: String,
}

/// Connectivity panel state: the port list, the credentials being typed and the last replies.
#[derive(Default)]
pub struct ConnectivityState {
    pub ports: Vec<PortEntry>,
    pub selected: Option<String>,
    pub ssid: String,
    pub password: String,
    pub busy: bool,
    pub scan: Vec<WifiScan>,
    pub progress: Vec<String>,
    pub status_line: Option<String>,
    pub note: Option<(bool, String)>,
    pub show_all_ports: bool,
    /// Whether the board has been asked for its address since it (re)appeared on USB.
    pub asked_ip: bool,
}

#[derive(Clone, Debug)]
pub struct Recording {
    pub id: String,
    pub root: PathBuf,
    pub started: Instant,
}

#[derive(Clone, Debug)]
pub struct FinishedSession {
    pub id: String,
    pub duration_s: f32,
}

/// Device panel state: the live stream, its latest frame/status and the recording in progress.
#[derive(Default)]
pub struct DeviceState {
    pub host: String,
    pub live: Option<LiveStream>,
    pub last_status: Option<DeviceStatus>,
    pub last_error: Option<String>,
    pub samples: Vec<SensorSample>,
    pub latest_frame: Option<(u64, Vec<u8>)>,
    pub frame_times: VecDeque<Instant>,
    pub fps: f32,
    pub recording: Option<Recording>,
    pub stopping: bool,
    pub finished: Option<FinishedSession>,
    /// Markers placed during the current (or last) recording.
    pub markers: Vec<ng_core::Marker>,
}

#[derive(Default)]
pub struct SessionsState {
    pub entries: Vec<SessionEntry>,
    pub preview: Option<PathBuf>,
    pub loading: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SignalParams {
    pub prominence: f32,
}

impl Default for SignalParams {
    fn default() -> Self {
        Self { prominence: 3.0 }
    }
}

#[derive(Clone, Debug)]
pub struct VisionParams {
    pub stride: u32,
    pub max_frames: u32,
    pub conf: f32,
    pub yolo: bool,
    pub annotate: bool,
}

impl Default for VisionParams {
    fn default() -> Self {
        Self { stride: 3, max_frames: 200, conf: 0.25, yolo: true, annotate: true }
    }
}

#[derive(Clone, Debug)]
pub struct FusionParams {
    pub window_s: f32,
    pub accept: f32,
}

impl Default for FusionParams {
    fn default() -> Self {
        Self { window_s: 2.0, accept: 0.35 }
    }
}

/// Whether a session has a sensor CSV worth analyzing. The header alone is not data.
pub fn session_has_sensor_data(session: &SessionRef) -> bool {
    // The CSV header alone is 75 bytes; anything larger has at least one sample row.
    std::fs::metadata(session.path.join("sensor.csv")).is_ok_and(|meta| meta.len() > 80)
}

/// The whole application.
pub struct NutriGlassApp {
    pub page: Page,
    pub theme: ThemeKind,
    pub cfg: Config,
    pub jobs: Jobs,
    pub images: ImageCache,
    pub connectivity: ConnectivityState,
    pub device: DeviceState,
    pub sessions: SessionsState,
    pub selected: Option<SessionRef>,
    pub signal_params: SignalParams,
    pub vision_params: VisionParams,
    pub fusion_params: FusionParams,
    pub form: RecordForm,
    pub review: ReviewState,
    pub console_auto_scroll: bool,
    snapshot: Option<crate::snapshot::Snapshot>,
}

impl NutriGlassApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let theme = ThemeKind::Dark;
        theme::apply(&cc.egui_ctx, theme);

        let cfg = Config::load();
        let mut jobs = Jobs::new();
        jobs.start_sidecar();

        let connectivity = ConnectivityState { ssid: cfg.last_ssid.clone(), ..Default::default() };
        let device = DeviceState { host: cfg.last_device_ip.clone(), ..Default::default() };
        let fusion_params = FusionParams { accept: cfg.chew_accept_threshold, ..Default::default() };

        let mut app = Self {
            page: Page::Record,
            theme,
            cfg,
            jobs,
            images: ImageCache::default(),
            connectivity,
            device,
            sessions: SessionsState::default(),
            selected: None,
            signal_params: SignalParams::default(),
            vision_params: VisionParams::default(),
            fusion_params,
            form: RecordForm::default(),
            review: ReviewState::default(),
            console_auto_scroll: true,
            snapshot: crate::snapshot::Snapshot::from_env(),
        };
        app.log(
            Level::Info,
            format!("NutriGlass {} · repo {}", env!("CARGO_PKG_VERSION"), ng_core::repo_root().display()),
        );
        app.refresh_sessions();
        app
    }

    pub fn log(&mut self, level: Level, message: impl Into<String>) {
        let message = message.into();
        eprintln!("nutriglass: {message}");
        self.jobs.log(level, message);
    }

    pub fn save_config(&mut self) {
        if let Err(error) = self.cfg.save() {
            self.log(Level::Error, format!("config: cannot save {}: {error}", Config::path().display()));
        }
    }

    pub fn refresh_sessions(&mut self) {
        if self.sessions.loading {
            return;
        }
        self.sessions.loading = true;
        self.sessions.error = None;
        self.jobs.start_session_scan();
    }

    pub fn select_session(&mut self, entry: SessionEntry) {
        if self.selected.as_ref().is_some_and(|current| current.manifest.id == entry.session.manifest.id) {
            return;
        }
        self.log(Level::Info, format!("sessions: selected {}", entry.session.manifest.id));
        self.sessions.preview = entry.preview;
        let manifest = &entry.session.manifest;
        self.review.participant = manifest.participant.clone();
        self.review.condition = manifest.condition.clone();
        self.review.notes = manifest.notes.clone();
        self.review.dirty = false;
        self.selected = Some(entry.session);
        self.reload_results();
    }

    /// Re-reads the selected session's saved analysis outputs.
    pub fn reload_results(&mut self) {
        match self.selected.clone() {
            Some(session) => {
                let results = crate::results::SessionResults::load(&session.path);
                for error in &results.errors {
                    self.jobs.log(Level::Warn, format!("results: {error}"));
                }
                let new_session = self.review.loaded_for.as_deref() != Some(session.manifest.id.as_str());
                if new_session {
                    self.adopt_saved_params(&results);
                }
                self.review.loaded_for = Some(session.manifest.id.clone());
                let analyzed = results.analyzed();
                for entry in &mut self.sessions.entries {
                    if entry.session.manifest.id == session.manifest.id {
                        entry.analyzed = analyzed;
                    }
                }
                self.review.results = Some(results);
            }
            None => {
                self.review.results = None;
                self.review.loaded_for = None;
            }
        }
    }

    /// Starts the stage parameters from the values the saved results were produced with, so a re-run
    /// changes only what the operator deliberately changes.
    fn adopt_saved_params(&mut self, results: &crate::results::SessionResults) {
        let get = |summary: &Option<serde_json::Value>, key: &str| {
            summary.as_ref().and_then(|s| s.get(key)).and_then(serde_json::Value::as_f64)
        };
        if let Some(window) = get(&results.fusion_summary, "window_s") {
            self.fusion_params.window_s = window as f32;
        }
        if let Some(accept) = get(&results.fusion_summary, "accept") {
            self.fusion_params.accept = accept as f32;
        }
        if let Some(stride) = get(&results.vision_summary, "stride") {
            self.vision_params.stride = stride.max(1.0) as u32;
        }
        if let Some(conf) = get(&results.vision_summary, "conf") {
            self.vision_params.conf = conf as f32;
        }
        if let Some(prominence) = get(&results.signal_summary, "prominence") {
            self.signal_params.prominence = prominence as f32;
        }
    }

    /// Writes the edited participant, condition and notes into the selected session's manifest.
    pub fn save_session_notes(&mut self) {
        let Some(session) = self.selected.clone() else {
            return;
        };
        let (participant, condition, notes) =
            (self.review.participant.trim().to_string(), self.review.condition.trim().to_string(), self.review.notes.clone());
        match ng_core::update_session_notes(&session.path, &participant, &condition, &notes) {
            Ok(()) => {
                self.review.dirty = false;
                if let Some(selected) = &mut self.selected {
                    selected.manifest.participant = participant.clone();
                    selected.manifest.condition = condition.clone();
                    selected.manifest.notes = notes.clone();
                }
                for entry in &mut self.sessions.entries {
                    if entry.session.manifest.id == session.manifest.id {
                        entry.session.manifest.participant = participant.clone();
                        entry.session.manifest.condition = condition.clone();
                        entry.session.manifest.notes = notes.clone();
                    }
                }
                self.log(Level::Info, format!("sessions: saved notes for {}", session.manifest.id));
            }
            Err(error) => self.log(Level::Error, format!("sessions: cannot save notes: {error}")),
        }
    }

    // --- background polling -------------------------------------------------------------------

    fn poll(&mut self, ctx: &egui::Context) {
        self.jobs.poll_sidecar();
        self.poll_sessions();
        self.poll_serial();
        self.poll_device();
        if self.jobs.completed != self.review.seen_completed {
            self.review.seen_completed = self.jobs.completed;
            self.reload_results();
        }
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn busy(&self) -> bool {
        self.jobs.any_running()
            || self.device.live.is_some()
            || self.sessions.loading
            || self.connectivity.busy
            || self.device.stopping
    }

    fn poll_sessions(&mut self) {
        let Some(result) = self.jobs.poll_scan() else {
            return;
        };
        self.sessions.loading = false;
        match result {
            Ok(entries) => {
                self.sessions.entries = entries;
                let selected_id = self.selected.as_ref().map(|session| session.manifest.id.clone());
                if let Some(id) = selected_id {
                    let preview = self
                        .sessions
                        .entries
                        .iter()
                        .find(|entry| entry.session.manifest.id == id)
                        .and_then(|entry| entry.preview.clone());
                    if preview.is_some() {
                        self.sessions.preview = preview;
                    } else if !self.sessions.entries.iter().any(|entry| entry.session.manifest.id == id) {
                        self.selected = None;
                        self.sessions.preview = None;
                    }
                }
            }
            Err(error) => {
                self.sessions.error = Some(error.clone());
                self.log(Level::Error, format!("sessions: {error}"));
            }
        }
    }

    fn poll_serial(&mut self) {
        let mut events = Vec::new();
        while let Ok(event) = self.jobs.serial.events.try_recv() {
            events.push(event);
        }
        for event in events {
            match event {
                SerialEvent::Ports(ports) => {
                    let keep = self
                        .connectivity
                        .selected
                        .as_ref()
                        .is_some_and(|name| ports.iter().any(|port| &port.name == name));
                    if !keep {
                        self.connectivity.selected = ports.first().map(|port| port.name.clone());
                    }
                    let board = ports.iter().find(|port| port.espressif).map(|port| port.name.clone());
                    self.connectivity.ports = ports;
                    self.connectivity.busy = false;
                    // A board that appears on USB is asked for its WiFi address once, so the live
                    // view can start without typing an IP.
                    match board {
                        Some(name) if !self.connectivity.asked_ip && self.device.live.is_none() => {
                            self.connectivity.asked_ip = true;
                            self.connectivity.selected = Some(name.clone());
                            self.log(Level::Info, format!("serial: ESP32 on {name}; asking for its WiFi address"));
                            self.jobs.serial.run(&name, SerialAction::WifiStatus);
                        }
                        None => self.connectivity.asked_ip = false,
                        _ => {}
                    }
                }
                SerialEvent::Hello(line) => {
                    self.connectivity.note = Some((true, "device replied to NG HELLO".to_string()));
                    self.connectivity.status_line = Some(line.clone());
                    self.log(Level::Info, format!("serial: {line}"));
                }
                SerialEvent::Scanned(networks) => {
                    if networks.is_empty() {
                        self.connectivity.note = Some((false, "scan finished with no networks".to_string()));
                    } else {
                        self.connectivity.note =
                            Some((true, format!("scan found {} network(s)", networks.len())));
                    }
                    self.connectivity.scan = networks;
                }
                SerialEvent::WifiStatus(line) => {
                    self.connectivity.status_line = Some(line.clone());
                    self.log(Level::Info, format!("wifi status: {line}"));
                    // A board that already has an address can be previewed straight away.
                    let fields = ng_core::parse_kv(&line);
                    if let Some(ip) = fields.get("ip").filter(|ip| !ip.is_empty()).cloned() {
                        self.adopt_device_ip(ip);
                    }
                }
                SerialEvent::Moved { from, to } => {
                    self.connectivity.selected = Some(to.clone());
                    self.log(Level::Info, format!("serial: the board moved from {from} to {to}"));
                }
                SerialEvent::WifiOk(ok) => {
                    self.connectivity.password.clear();
                    self.connectivity.note =
                        Some((true, format!("connected: ip={} rssi={} dBm", ok.ip, ok.rssi)));
                    self.log(Level::Info, format!("wifi connected: ip={} rssi={}", ok.ip, ok.rssi));
                    self.adopt_device_ip(ok.ip);
                }
                SerialEvent::Cleared => {
                    self.connectivity.note = Some((true, "saved credentials cleared".to_string()));
                    self.connectivity.status_line = None;
                    self.log(Level::Info, "wifi: saved credentials cleared");
                }
                SerialEvent::Progress(line) => {
                    self.connectivity.progress.push(line.clone());
                    if self.connectivity.progress.len() > 40 {
                        self.connectivity.progress.remove(0);
                    }
                    self.log(Level::Info, format!("NG WIFI PROGRESS {line}"));
                }
                SerialEvent::Error(error) => {
                    self.connectivity.note = Some((false, error.clone()));
                    self.log(Level::Error, format!("serial: {error}"));
                }
                SerialEvent::Done => {
                    self.connectivity.busy = false;
                }
            }
        }
    }

    fn poll_device(&mut self) {
        let mut events = Vec::new();
        if let Some(live) = &self.device.live {
            while let Ok(event) = live.events.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            match event {
                ng_net::DeviceEvent::Status(status) => {
                    self.device.last_status = Some(status);
                    self.device.last_error = None;
                }
                ng_net::DeviceEvent::Frame(frame) => {
                    let now = Instant::now();
                    self.device.frame_times.push_back(now);
                    while self.device.frame_times.len() > 30 {
                        self.device.frame_times.pop_front();
                    }
                    if let (Some(first), Some(last)) =
                        (self.device.frame_times.front(), self.device.frame_times.back())
                    {
                        let elapsed = last.saturating_duration_since(*first).as_secs_f32();
                        let count = self.device.frame_times.len();
                        self.device.fps =
                            if elapsed > 0.0 && count > 1 { (count - 1) as f32 / elapsed } else { 0.0 };
                    }
                    self.device.latest_frame = Some((frame.seq, frame.jpeg));
                }
                ng_net::DeviceEvent::Samples(samples) => {
                    self.device.samples.extend(samples);
                    if let Some(newest) = self.device.samples.last().map(|sample| sample.device_ms) {
                        let cutoff = newest.saturating_sub(60_000);
                        if self.device.samples.first().is_some_and(|sample| sample.device_ms < cutoff) {
                            self.device.samples.retain(|sample| sample.device_ms >= cutoff);
                        }
                    }
                }
                ng_net::DeviceEvent::Events(_) => {}
                ng_net::DeviceEvent::Error(message) => {
                    self.device.last_error = Some(message.clone());
                    self.log(Level::Warn, message);
                }
                ng_net::DeviceEvent::Stopped(Ok(())) => self.on_stream_stopped(),
                ng_net::DeviceEvent::Stopped(Err(error)) => {
                    self.device.live = None;
                    self.device.stopping = false;
                    self.device.recording = None;
                    self.device.finished = None;
                    self.device.last_error = Some(error.clone());
                    self.log(Level::Error, format!("stream failed, check incomplete recording: {error}"));
                    self.refresh_sessions();
                }
            }
        }
    }

    /// Takes the address the board reported over USB: remember it, and start the live view if
    /// nothing is streaming yet, so the camera and jaw signal show up without a recording.
    fn adopt_device_ip(&mut self, ip: String) {
        if self.device.recording.is_some() {
            return;
        }
        let changed = self.device.host.trim() != ip;
        if changed && self.device.live.is_some() {
            self.log(Level::Warn, format!("device: the board is now at {ip}; reconnect to follow it"));
            return;
        }
        self.device.host = ip.clone();
        if self.cfg.last_device_ip != ip {
            self.cfg.last_device_ip = ip;
            self.save_config();
        }
        if self.device.live.is_none() && !self.device.stopping {
            self.connect_device();
        }
    }

    // --- device lifecycle ---------------------------------------------------------------------

    fn start_stream(&mut self, writer: Option<SessionWriter>) {
        if let Some(previous) = self.device.live.take() {
            previous.request_stop();
        }
        let host = self.device.host.trim().to_string();
        self.device.samples.clear();
        self.device.frame_times.clear();
        self.device.fps = 0.0;
        self.device.latest_frame = None;
        self.device.stopping = false;
        self.device.live =
            Some(LiveStream::start(host, self.cfg.camera_fps, self.cfg.sensor_poll_hz, writer));
    }

    pub fn connect_device(&mut self) {
        if self.device.live.is_some() {
            return;
        }
        let host = self.device.host.trim().to_string();
        if host.is_empty() {
            self.log(Level::Warn, "device: enter a host or IP first");
            return;
        }
        self.cfg.last_device_ip = host.clone();
        self.save_config();
        self.device.last_error = None;
        self.device.last_status = None;
        self.start_stream(None);
        self.log(Level::Info, format!("device: polling {host}"));
    }

    pub fn disconnect_device(&mut self) {
        if self.device.recording.is_some() {
            self.log(Level::Warn, "device: stop the recording before disconnecting");
            return;
        }
        if self.device.live.is_none() {
            return;
        }
        if let Some(live) = &self.device.live {
            live.request_stop();
        }
        self.device.stopping = true;
        self.log(Level::Info, "device: disconnecting");
    }

    pub fn start_recording(&mut self) {
        if self.device.recording.is_some() {
            return;
        }
        let host = self.device.host.trim().to_string();
        if host.is_empty() {
            self.log(Level::Warn, "recording: enter the device host first");
            return;
        }
        let mut manifest = SessionManifest::new("device", host.clone());
        if let Some(status) = &self.device.last_status {
            manifest.firmware = status.fw.clone();
            if status.sensor_hz > 0.0 {
                manifest.sensor_rate_hz = status.sensor_hz;
            }
        }
        manifest.camera_fps = self.cfg.camera_fps;
        manifest.participant = self.form.participant.trim().to_string();
        manifest.condition = self.form.condition.trim().to_string();
        manifest.notes = self.form.notes.clone();
        match SessionWriter::create(&ng_core::repo_root().join("sessions"), manifest) {
            Ok(writer) => {
                let id = writer.id().to_string();
                let root = writer.root().to_path_buf();
                self.start_stream(Some(writer));
                self.device.recording =
                    Some(Recording { id: id.clone(), root, started: Instant::now() });
                self.device.finished = None;
                self.device.markers.clear();
                self.cfg.last_device_ip = host;
                self.save_config();
                self.log(Level::Info, format!("recording: started session {id}"));
            }
            Err(error) => self.log(Level::Error, format!("recording: cannot create session: {error}")),
        }
    }

    pub fn stop_recording(&mut self) {
        if self.device.recording.is_none() || self.device.stopping {
            return;
        }
        if let Some(live) = &self.device.live {
            live.request_stop();
        }
        self.device.stopping = true;
        self.log(Level::Info, "recording: stopping and flushing");
    }

    fn on_stream_stopped(&mut self) {
        self.device.live = None;
        self.device.stopping = false;
        if self.device.recording.is_some() {
            self.finish_recording();
        } else {
            self.log(Level::Info, "device: stopped");
        }
    }

    fn finish_recording(&mut self) {
        let Some(recording) = self.device.recording.take() else {
            return;
        };
        let duration_s = recording.started.elapsed().as_secs_f32();
        self.log(
            Level::Info,
            format!(
                "recording: saved {} ({:.1}s) at {}",
                recording.id,
                duration_s,
                recording.root.display()
            ),
        );
        self.device.finished =
            Some(FinishedSession { id: recording.id, duration_s });
        self.refresh_sessions();
    }

    /// Places an operator marker in the running recording (`markers.csv`).
    pub fn add_marker(&mut self, label: &str) {
        let Some(recording) = self.device.recording.clone() else {
            return;
        };
        let label = label.trim();
        if label.is_empty() {
            return;
        }
        let marker = ng_core::Marker {
            host_ms: ng_core::now_ms(),
            device_ms: self.device.samples.last().map_or(0, |sample| sample.device_ms),
            t_s: recording.started.elapsed().as_secs_f32(),
            label: label.to_string(),
        };
        match ng_core::append_marker(&recording.root, &marker) {
            Ok(()) => {
                self.log(Level::Info, format!("marker: {} at {:.1}s", marker.label, marker.t_s));
                self.device.markers.push(marker);
            }
            Err(error) => self.log(Level::Error, format!("marker: cannot write markers.csv: {error}")),
        }
    }

    // --- serial commands ----------------------------------------------------------------------

    pub fn send_serial(&mut self, action: SerialAction, label: &str) {
        let Some(port) = self.connectivity.selected.clone() else {
            self.connectivity.note = Some((false, "No serial port selected.".to_string()));
            return;
        };
        self.connectivity.busy = true;
        self.connectivity.note = Some((true, format!("{label}…")));
        self.jobs.serial.run(&port, action);
    }

    pub fn set_wifi(&mut self) {
        let ssid = self.connectivity.ssid.trim().to_string();
        if ssid.is_empty() {
            self.connectivity.note = Some((false, "Enter the network name (SSID).".to_string()));
            return;
        }
        if self.connectivity.selected.is_none() {
            self.connectivity.note = Some((false, "Select the ESP32 serial port first.".to_string()));
            return;
        }
        // The SSID is remembered; the password only ever travels to the device.
        self.cfg.last_ssid = ssid.clone();
        self.save_config();
        self.connectivity.progress.clear();
        let password = self.connectivity.password.clone();
        self.send_serial(SerialAction::SetWifi { ssid: ssid.clone(), password }, &format!("joining {ssid}"));
    }

    // --- analysis -----------------------------------------------------------------------------

    pub fn run_signal(&mut self) {
        let Some(session) = self.selected.clone() else {
            self.log(Level::Warn, "signals: select a session first");
            return;
        };
        if !session_has_sensor_data(&session) {
            self.log(
                Level::Error,
                format!(
                    "signals: session {} has no sensor data (sensor.csv missing or empty)",
                    session.manifest.id
                ),
            );
            return;
        }
        let params = json!({ "prominence": self.signal_params.prominence });
        match self.jobs.start_analysis(JobKind::Signal, &session.path, &session.manifest.id, params) {
            Ok(()) => self.log(Level::Info, format!("signals: analyzing {}", session.manifest.id)),
            Err(error) => self.log(Level::Error, format!("signals: {error}")),
        }
    }

    pub fn run_vision(&mut self) {
        let Some(session) = self.selected.clone() else {
            self.log(Level::Warn, "vision: select a session first");
            return;
        };
        let params = json!({
            "stride": self.vision_params.stride,
            "max_frames": self.vision_params.max_frames,
            "yolo": self.vision_params.yolo,
            "conf": self.vision_params.conf,
            "annotate": self.vision_params.annotate,
        });
        match self.jobs.start_analysis(JobKind::Vision, &session.path, &session.manifest.id, params) {
            Ok(()) => self.log(Level::Info, format!("vision: analyzing {}", session.manifest.id)),
            Err(error) => self.log(Level::Error, format!("vision: {error}")),
        }
    }

    pub fn run_fusion(&mut self) {
        let Some(session) = self.selected.clone() else {
            self.log(Level::Warn, "fusion: select a session first");
            return;
        };
        let params =
            json!({ "window_s": self.fusion_params.window_s, "accept": self.fusion_params.accept });
        match self.jobs.start_analysis(JobKind::Fusion, &session.path, &session.manifest.id, params) {
            Ok(()) => self.log(Level::Info, format!("fusion: analyzing {}", session.manifest.id)),
            Err(error) => self.log(Level::Error, format!("fusion: {error}")),
        }
    }

    pub fn run_behavior(&mut self) {
        let Some(session) = self.selected.clone() else {
            self.log(Level::Warn, "behavior: select a session first");
            return;
        };
        match self.jobs.start_analysis(
            JobKind::Behavior,
            &session.path,
            &session.manifest.id,
            json!({}),
        ) {
            Ok(()) => self.log(Level::Info, format!("behavior: analyzing {}", session.manifest.id)),
            Err(error) => self.log(Level::Error, format!("behavior: {error}")),
        }
    }

    pub fn run_pipeline(&mut self) {
        let Some(session) = self.selected.clone() else {
            self.log(Level::Warn, "pipeline: select a session first");
            return;
        };
        let steps = ["signal", "vision", "fusion", "behavior"];
        match self.jobs.start_pipeline(&session.path, &session.manifest.id, &steps) {
            Ok(()) => self.log(
                Level::Info,
                format!("pipeline: running {} on {}", steps.join(", "), session.manifest.id),
            ),
            Err(error) => self.log(Level::Error, format!("pipeline: {error}")),
        }
    }

    // --- shell --------------------------------------------------------------------------------

    fn sidecar_state(&self, t: &Tokens) -> (egui::Color32, &'static str, String) {
        if self.jobs.sidecar.is_none() {
            (t.danger, "analysis offline", self.jobs.sidecar_message())
        } else if let Some(error) = &self.jobs.sidecar_error {
            (t.warning, "analysis degraded", error.clone())
        } else if self.jobs.probe.state == RunState::Ok {
            let python = self
                .jobs
                .probe
                .result
                .as_ref()
                .and_then(|probe| probe.get("python"))
                .and_then(|value| value.as_str())
                .unwrap_or("?")
                .to_string();
            (t.success, "analysis ready", format!("Python sidecar ready (python {python})"))
        } else {
            (t.text_faint, "analysis starting", "Python sidecar starting".to_string())
        }
    }

    fn device_state(&self, t: &Tokens) -> (egui::Color32, String, String) {
        if self.device.live.is_some() {
            let tip = match &self.device.last_status {
                Some(status) => format!("{} · fw {} · {} dBm", status.ip, status.fw, status.rssi),
                None => format!("polling {} (no status yet)", self.device.host),
            };
            if self.device.last_error.is_some() {
                (t.warning, format!("device {}", self.device.host.trim()), tip)
            } else {
                (t.success, format!("device {}", self.device.host.trim()), tip)
            }
        } else {
            (t.text_faint, "device offline".to_string(), "Not connected. Connect on the Record page.".to_string())
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        let bottom = ui.max_rect().bottom() + 6.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new("NutriGlass").font(theme::semibold(14.0)).color(t.text));
            ui.add_space(28.0);
            ui.spacing_mut().item_spacing.x = 22.0;
            for page in Page::ALL {
                if widgets::page_tab(ui, self.page == page, page.label(), bottom).clicked() {
                    self.page = page;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let glyph = if self.theme == ThemeKind::Dark {
                    egui_phosphor::regular::SUN
                } else {
                    egui_phosphor::regular::MOON
                };
                if ui
                    .add(egui::Button::new(theme::icon(glyph).size(14.0).color(t.text_dim)).frame(false))
                    .on_hover_text("Toggle light/dark theme")
                    .clicked()
                {
                    self.theme = self.theme.toggled();
                    theme::apply(ui.ctx(), self.theme);
                }
                ui.add_space(10.0);
                let (color, label, tip) = self.sidecar_state(&t);
                widgets::status_dot(ui, color, label, &tip);
                ui.add_space(10.0);
                let (color, label, tip) = self.device_state(&t);
                widgets::status_dot(ui, color, &label, &tip);
                if let Some(recording) = &self.device.recording {
                    ui.add_space(14.0);
                    let elapsed = recording.started.elapsed().as_secs_f32();
                    let text = format!("REC {}", widgets::fmt_clock(elapsed));
                    let chip = egui::Button::new(RichText::new(text).font(egui::FontId::monospace(12.0)).color(t.danger))
                        .fill(t.danger.gamma_multiply(0.12))
                        .stroke(egui::Stroke::new(1.0, t.danger.gamma_multiply(0.5)));
                    if ui.add(chip).on_hover_text(format!("Recording {} — click to open", recording.id)).clicked() {
                        self.page = Page::Record;
                    }
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        let last = self.jobs.console.last().map(|line| (line.level, line.at.clone(), line.message.clone()));
        ui.horizontal(|ui| {
            if let Some((level, at, message)) = last {
                let color = match level {
                    Level::Debug | Level::Info => t.text_faint,
                    Level::Warn => t.warning,
                    Level::Error => t.danger,
                };
                let response = ui
                    .add(
                        egui::Label::new(RichText::new(format!("{at}  {message}")).size(10.5).color(color))
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                    .on_hover_text("Open the log");
                if response.clicked() {
                    self.page = Page::Log;
                }
            }
        });
    }
}

impl eframe::App for NutriGlassApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        self.drive_snapshot(&ctx);
        let t = Tokens::get(&ctx);
        let chrome = egui::Frame::new()
            .fill(t.chrome)
            .inner_margin(egui::Margin { left: 14, right: 12, top: 6, bottom: 6 })
            .stroke(egui::Stroke::NONE);
        egui::Panel::top("top-bar").frame(chrome).show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status-bar")
            .frame(egui::Frame::new().fill(t.chrome).inner_margin(egui::Margin::symmetric(14, 3)))
            .show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(t.viewport)).show(ui, |ui| {
            panels::show(self, ui);
        });
    }

    fn on_exit(&mut self) {
        self.stop_background_work();
    }
}

impl Drop for NutriGlassApp {
    fn drop(&mut self) {
        if let Some(live) = &mut self.device.live {
            live.stop_and_wait();
        }
    }
}

impl NutriGlassApp {
    /// The snapshot tour: every page, and every view of the session page.
    fn tour() -> Vec<(Page, ReviewView, String)> {
        let mut stops = vec![(Page::Record, ReviewView::Overview, "record".to_string())];
        for view in ReviewView::ALL {
            stops.push((Page::Sessions, view, format!("sessions-{}", view.label().replace(' ', "-"))));
        }
        stops.push((Page::Device, ReviewView::Overview, "device".to_string()));
        stops.push((Page::Log, ReviewView::Overview, "log".to_string()));
        stops
    }

    fn drive_snapshot(&mut self, ctx: &egui::Context) {
        let Some(want) = self.snapshot.as_ref().map(|snapshot| snapshot.session.clone()) else {
            return;
        };
        if let Some(id) = want
            && let Some(entry) = self.sessions.entries.iter().find(|entry| entry.session.manifest.id == id).cloned()
        {
            self.select_session(entry);
            if let Some(snapshot) = &mut self.snapshot {
                snapshot.session = None;
            }
        }
        if !self.drive_script(ctx) {
            return;
        }
        let tour = Self::tour();
        let names: Vec<&str> = tour.iter().map(|(_, _, name)| name.as_str()).collect();
        let Some(snapshot) = &mut self.snapshot else {
            return;
        };
        match snapshot.step(ctx, &names) {
            crate::snapshot::Step::Show(index) => {
                self.page = tour[index].0;
                self.review.view = tour[index].1;
            }
            crate::snapshot::Step::Done => {
                // A scripted recording is stopped and flushed before quitting.
                if self.device.recording.is_some() {
                    self.stop_recording();
                } else if self.device.live.is_some() && !self.device.stopping {
                    self.disconnect_device();
                } else if self.device.live.is_none() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                ctx.request_repaint();
            }
        }
    }

    /// The scripted recording of a snapshot run. Returns true once the tour may proceed.
    fn drive_script(&mut self, ctx: &egui::Context) -> bool {
        let Some(snapshot) = &mut self.snapshot else {
            return true;
        };
        let Some(host) = snapshot.device.clone() else {
            return true;
        };
        ctx.request_repaint();
        let since = snapshot.script_at.map_or(0.0, |at| at.elapsed().as_secs_f32());
        match snapshot.script {
            0 => {
                snapshot.script = 1;
                self.device.host = host;
                self.connect_device();
            }
            1 if self.device.samples.len() > 50 && self.device.latest_frame.is_some() => {
                snapshot.script = 2;
                snapshot.script_at = Some(Instant::now());
                self.form.participant = "P07".into();
                self.form.condition = "baseline".into();
                self.start_recording();
            }
            2 if since > 2.0 => {
                snapshot.script = 3;
                self.add_marker("meal start");
            }
            3 if since > 5.0 => {
                snapshot.script = 4;
                self.add_marker("spoon dropped, resumed");
            }
            4 if since > 8.0 => {
                snapshot.script = 5;
                return true;
            }
            5 => return true,
            _ => {}
        }
        self.page = Page::Record;
        false
    }

    fn stop_background_work(&mut self) {
        if let Some(live) = &mut self.device.live {
            live.stop_and_wait();
        }
        self.poll_device();
        self.jobs.shutdown();
    }
}

/// The sessions directory, for the Sessions panel header.
pub fn sessions_dir() -> PathBuf {
    ng_core::repo_root().join("sessions")
}
