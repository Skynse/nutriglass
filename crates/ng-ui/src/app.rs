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
}

/// The left-hand navigation destinations, in contract order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Connectivity,
    Device,
    Sessions,
    Signals,
    Vision,
    Fusion,
    Behavior,
    Pipeline,
    Console,
}

impl Tab {
    pub const ALL: [Tab; 9] = [
        Tab::Connectivity,
        Tab::Device,
        Tab::Sessions,
        Tab::Signals,
        Tab::Vision,
        Tab::Fusion,
        Tab::Behavior,
        Tab::Pipeline,
        Tab::Console,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Connectivity => "Connectivity",
            Tab::Device => "Device",
            Tab::Sessions => "Sessions",
            Tab::Signals => "Signals",
            Tab::Vision => "Vision",
            Tab::Fusion => "Fusion",
            Tab::Behavior => "Behavior",
            Tab::Pipeline => "Pipeline",
            Tab::Console => "Console",
        }
    }

    pub fn glyph(self) -> &'static str {
        use egui_phosphor::regular as icons;
        match self {
            Tab::Connectivity => icons::WIFI_HIGH,
            Tab::Device => icons::VIDEO_CAMERA,
            Tab::Sessions => icons::FOLDER_OPEN,
            Tab::Signals => icons::WAVEFORM,
            Tab::Vision => icons::EYE,
            Tab::Fusion => icons::GIT_MERGE,
            Tab::Behavior => icons::CHART_LINE,
            Tab::Pipeline => icons::PLAY_CIRCLE,
            Tab::Console => icons::TERMINAL,
        }
    }

    fn id(self) -> u8 {
        self as u8
    }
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
    pub path: PathBuf,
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

#[derive(Clone, Debug)]
pub struct PipelineSelection {
    pub signal: bool,
    pub vision: bool,
    pub fusion: bool,
    pub behavior: bool,
}

impl Default for PipelineSelection {
    fn default() -> Self {
        Self { signal: true, vision: true, fusion: true, behavior: true }
    }
}

impl PipelineSelection {
    pub fn get(&self, name: &str) -> bool {
        match name {
            "signal" => self.signal,
            "vision" => self.vision,
            "fusion" => self.fusion,
            "behavior" => self.behavior,
            _ => false,
        }
    }

    pub fn names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        for (name, enabled) in [
            ("signal", self.signal),
            ("vision", self.vision),
            ("fusion", self.fusion),
            ("behavior", self.behavior),
        ] {
            if enabled {
                names.push(name);
            }
        }
        names
    }
}

/// Whether a session has a sensor CSV worth analyzing. The header alone is not data.
pub fn session_has_sensor_data(session: &SessionRef) -> bool {
    // The CSV header alone is 75 bytes; anything larger has at least one sample row.
    std::fs::metadata(session.path.join("sensor.csv")).is_ok_and(|meta| meta.len() > 80)
}

/// The whole application.
pub struct NutriGlassApp {
    pub tab: Tab,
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
    pub pipeline_steps: PipelineSelection,
    pub console_auto_scroll: bool,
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
            tab: Tab::Connectivity,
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
            pipeline_steps: PipelineSelection::default(),
            console_auto_scroll: true,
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
        self.selected = Some(entry.session);
    }

    // --- background polling -------------------------------------------------------------------

    fn poll(&mut self, ctx: &egui::Context) {
        self.jobs.poll_sidecar();
        self.poll_sessions();
        self.poll_serial();
        self.poll_device();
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
                    self.connectivity.ports = ports;
                    self.connectivity.busy = false;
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
                }
                SerialEvent::WifiOk(ok) => {
                    self.connectivity.password.clear();
                    self.connectivity.note =
                        Some((true, format!("connected: ip={} rssi={} dBm", ok.ip, ok.rssi)));
                    self.log(Level::Info, format!("wifi connected: ip={} rssi={}", ok.ip, ok.rssi));
                    self.cfg.last_device_ip = ok.ip.clone();
                    if self.device.host.trim().is_empty() {
                        self.device.host = ok.ip;
                    }
                    self.save_config();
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
                ng_net::DeviceEvent::Stopped => self.on_stream_stopped(),
            }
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
        match SessionWriter::create(&ng_core::repo_root().join("sessions"), manifest) {
            Ok(writer) => {
                let id = writer.id().to_string();
                let root = writer.root().to_path_buf();
                self.start_stream(Some(writer));
                self.device.recording =
                    Some(Recording { id: id.clone(), root, started: Instant::now() });
                self.device.finished = None;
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
            Some(FinishedSession { id: recording.id, path: recording.root, duration_s });
        self.refresh_sessions();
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
        let steps = self.pipeline_steps.names();
        if steps.is_empty() {
            self.log(Level::Warn, "pipeline: select at least one step");
            return;
        }
        match self.jobs.start_pipeline(&session.path, &session.manifest.id, &steps) {
            Ok(()) => self.log(
                Level::Info,
                format!("pipeline: running {} on {}", steps.join(", "), session.manifest.id),
            ),
            Err(error) => self.log(Level::Error, format!("pipeline: {error}")),
        }
    }

    // --- shell --------------------------------------------------------------------------------

    fn sidecar_color(&self, t: &Tokens) -> egui::Color32 {
        if self.jobs.sidecar.is_none() {
            t.danger
        } else if self.jobs.sidecar_error.is_some() {
            t.warning
        } else if self.jobs.probe.state == RunState::Ok {
            t.success
        } else {
            t.accent
        }
    }

    fn sidecar_tooltip(&self) -> String {
        if let Some(error) = &self.jobs.sidecar_error {
            format!("Python sidecar: {error}")
        } else if self.jobs.probe.state == RunState::Ok {
            "Python sidecar ready".to_string()
        } else {
            "Python sidecar starting…".to_string()
        }
    }

    fn device_color(&self, t: &Tokens) -> egui::Color32 {
        if self.device.live.is_some() {
            t.success
        } else if self.device.last_error.is_some() {
            t.warning
        } else {
            t.text_faint
        }
    }

    fn device_tooltip(&self) -> String {
        if let Some(status) = &self.device.last_status {
            format!("device {} · fw {}", status.ip, status.fw)
        } else if self.device.live.is_some() {
            format!("polling {} (no status yet)", self.device.host)
        } else {
            "device not connected".to_string()
        }
    }

    fn titlebar(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        ui.horizontal(|ui| {
            ui.label(RichText::new("NutriGlass").font(theme::semibold(15.0)).color(t.text));
            ui.label(RichText::new("jaw-sensor + camera workspace").size(10.5).color(t.text_faint));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let glyph = if self.theme == ThemeKind::Dark {
                    egui_phosphor::regular::SUN
                } else {
                    egui_phosphor::regular::MOON
                };
                if ui
                    .add(egui::Button::new(theme::icon(glyph).size(15.0)).frame(false))
                    .on_hover_text("Toggle light/dark theme")
                    .clicked()
                {
                    self.theme = self.theme.toggled();
                    theme::apply(ui.ctx(), self.theme);
                }
                ui.add_space(6.0);
                widgets::status_dot(ui, self.sidecar_color(&t), "python", &self.sidecar_tooltip());
                ui.add_space(2.0);
                widgets::status_dot(ui, self.device_color(&t), "device", &self.device_tooltip());
            });
        });
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        widgets::section_header(ui, "Workspace");
        ui.add_space(2.0);
        let width = ui.available_width();
        for tab in Tab::ALL {
            let selected = self.tab == tab;
            let color = if selected { t.text } else { t.text_dim };
            let button = egui::Button::selectable(
                selected,
                theme::icon_label(tab.glyph(), tab.label(), 12.5, color),
            )
            .min_size(egui::vec2(width, 26.0));
            if ui.add(button).clicked() {
                self.tab = tab;
            }
        }
        ui.add_space(12.0);
        widgets::section_header(ui, "Sidecar");
        if self.jobs.sidecar.is_some() {
            ui.horizontal(|ui| {
                widgets::dot(ui, t.success);
                ui.label(RichText::new("connected").size(11.0).color(t.text_dim));
            });
            if self.jobs.probe.state == RunState::Ok {
                let python = self
                    .jobs
                    .probe
                    .result
                    .as_ref()
                    .and_then(|probe| probe.get("python"))
                    .and_then(|value| value.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                ui.label(RichText::new(format!("python {python}")).size(10.0).color(t.text_faint));
            }
        } else {
            ui.add(egui::Label::new(RichText::new("unavailable").size(11.0).color(t.danger)).wrap());
            let error = self.jobs.sidecar_error.clone();
            if let Some(error) = error {
                ui.add(egui::Label::new(RichText::new(error).size(10.0).color(t.text_faint)).wrap());
            }
            if ui.button("Retry").clicked() {
                self.jobs.retry_sidecar();
                self.log(Level::Info, "sidecar: retry requested");
            }
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let t = Tokens::get(ui.ctx());
        let recording = self
            .device
            .recording
            .as_ref()
            .map(|recording| (recording.id.clone(), recording.started.elapsed().as_secs_f32()));
        let selected = self.selected.as_ref().map(|session| session.manifest.id.clone());
        let last = self.jobs.console.last().map(|line| (line.level, line.message.clone()));
        let stopping = self.device.stopping;
        let sidecar_color = self.sidecar_color(&t);
        let sidecar_tip = self.sidecar_tooltip();
        let device_color = self.device_color(&t);
        let device_tip = self.device_tooltip();
        ui.horizontal(|ui| {
            if let Some((id, elapsed)) = recording {
                widgets::dot(ui, t.danger);
                ui.label(RichText::new(format!("REC  {id}")).color(t.danger).font(theme::semibold(11.0)));
                ui.label(
                    RichText::new(format!("·  {}", widgets::fmt_duration(elapsed)))
                        .size(10.5)
                        .color(t.text_dim),
                );
            } else if let Some(id) = selected {
                widgets::dot(ui, t.accent);
                ui.label(RichText::new(format!("session  {id}")).size(11.0).color(t.text_dim));
            } else {
                ui.label(RichText::new("no session selected").size(11.0).color(t.text_faint));
            }
            if stopping {
                ui.spinner();
                ui.label(RichText::new("finishing session…").size(10.5).color(t.text_dim));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((level, message)) = last {
                    let color = match level {
                        Level::Debug => t.text_faint,
                        Level::Info => t.text_dim,
                        Level::Warn => t.warning,
                        Level::Error => t.danger,
                    };
                    ui.add(
                        egui::Label::new(RichText::new(&message).size(10.5).color(color)).truncate(),
                    )
                    .on_hover_text(message);
                }
                widgets::status_dot(ui, sidecar_color, "python", &sidecar_tip);
                widgets::status_dot(ui, device_color, "device", &device_tip);
            });
        });
    }
}

impl eframe::App for NutriGlassApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let t = Tokens::get(&ctx);
        let chrome = egui::Frame::new().fill(t.chrome).inner_margin(egui::Margin::symmetric(8, 4));
        egui::Panel::top("titlebar").frame(chrome).show(ui, |ui| self.titlebar(ui));
        egui::Panel::bottom("status")
            .frame(egui::Frame::new().fill(t.chrome).inner_margin(egui::Margin::symmetric(8, 3)))
            .show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("nav")
            .resizable(true)
            .default_size(190.0)
            .min_size(150.0)
            .frame(egui::Frame::new().fill(t.chrome).inner_margin(egui::Margin::symmetric(8, 8)))
            .show(ui, |ui| self.nav(ui));

        let tab = self.tab;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(t.viewport)).show(ui, |ui| {
            if tab == Tab::Console {
                panels::padded(ui, |ui| panels::console::show(self, ui));
            } else {
                egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt(tab.id()).auto_shrink([false, false]).show(
                        ui,
                        |ui| panels::show(self, ui, tab),
                    );
                });
            }
        });
    }

    fn on_exit(&mut self) {
        self.stop_background_work();
    }
}

impl Drop for NutriGlassApp {
    fn drop(&mut self) {
        if let Some(live) = &self.device.live {
            live.request_stop();
        }
    }
}

impl NutriGlassApp {
    fn stop_background_work(&mut self) {
        if let Some(live) = &self.device.live {
            live.request_stop();
        }
        self.jobs.shutdown();
    }
}

/// The sessions directory, for the Sessions panel header.
pub fn sessions_dir() -> PathBuf {
    ng_core::repo_root().join("sessions")
}
