//! Background work: the serial provisioning worker, the Python sidecar request tracker and the
//! session scan worker. Nothing in here touches the UI thread directly; results arrive on channels
//! that the app drains once per frame.

use crate::app::SessionEntry;
use ng_core::{SessionManifest, SessionWriter};
use ng_net::{self, DeviceEvent, PollHandle};
use ng_python::{Sidecar, SidecarEvent};
use ng_serial::{PortEntry, Provisioner, WifiOk, WifiScan};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How serious a console line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }

    fn from_sidecar(level: &str) -> Self {
        match level {
            "warn" | "warning" => Level::Warn,
            "error" => Level::Error,
            "debug" | "python" => Level::Debug,
            _ => Level::Info,
        }
    }
}

#[derive(Clone, Debug)]
pub struct LogLine {
    pub at: String,
    pub level: Level,
    pub message: String,
}

/// An append-only, bounded console log.
#[derive(Default)]
pub struct ConsoleLog {
    lines: VecDeque<LogLine>,
}

impl ConsoleLog {
    pub const CAP: usize = 2000;

    pub fn push(&mut self, level: Level, message: impl Into<String>) {
        let at = chrono::Local::now().format("%H:%M:%S").to_string();
        self.lines.push_back(LogLine { at, level, message: message.into() });
        while self.lines.len() > Self::CAP {
            self.lines.pop_front();
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    pub fn iter(&self) -> impl Iterator<Item = &LogLine> {
        self.lines.iter()
    }

    pub fn last(&self) -> Option<&LogLine> {
        self.lines.back()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// The state of one sidecar job.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RunState {
    #[default]
    Idle,
    Running,
    Ok,
    Error,
}

/// Which sidecar request an id belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Probe,
    Signal,
    Vision,
    Fusion,
    Behavior,
    Pipeline,
    Cancel,
}

impl JobKind {
    pub fn label(self) -> &'static str {
        match self {
            JobKind::Probe => "probe",
            JobKind::Signal => "signals",
            JobKind::Vision => "vision",
            JobKind::Fusion => "fusion",
            JobKind::Behavior => "behavior",
            JobKind::Pipeline => "pipeline",
            JobKind::Cancel => "cancel",
        }
    }

    /// The sidecar method for analysis jobs.
    pub fn method(self) -> Option<&'static str> {
        match self {
            JobKind::Signal => Some("signal.analyze"),
            JobKind::Vision => Some("vision.analyze"),
            JobKind::Fusion => Some("fusion.analyze"),
            JobKind::Behavior => Some("behavior.analyze"),
            JobKind::Pipeline => Some("pipeline.run"),
            JobKind::Probe | JobKind::Cancel => None,
        }
    }

    fn for_job_name(name: &str) -> Option<Self> {
        match name {
            "signal" => Some(JobKind::Signal),
            "vision" => Some(JobKind::Vision),
            "fusion" => Some(JobKind::Fusion),
            "behavior" => Some(JobKind::Behavior),
            "pipeline" => Some(JobKind::Pipeline),
            _ => None,
        }
    }
}

/// Progress and result of one sidecar analysis.
pub struct Analysis {
    pub state: RunState,
    pub progress: f32,
    pub message: String,
    pub error: Option<String>,
    pub result: Option<Value>,
    pub session_id: Option<String>,
    started: Option<Instant>,
}

impl Analysis {
    pub fn new() -> Self {
        Self {
            state: RunState::Idle,
            progress: 0.0,
            message: String::new(),
            error: None,
            result: None,
            session_id: None,
            started: None,
        }
    }

    pub fn running(&self) -> bool {
        self.state == RunState::Running
    }

    pub fn elapsed_s(&self) -> f32 {
        self.started.map_or(0.0, |started| started.elapsed().as_secs_f32())
    }

    fn begin(&mut self, session_id: Option<String>) {
        self.state = RunState::Running;
        self.progress = 0.0;
        self.message.clear();
        self.error = None;
        self.result = None;
        self.session_id = session_id;
        self.started = Some(Instant::now());
    }

    fn apply_result(&mut self, result: Value) {
        self.result = Some(result);
        self.state = RunState::Ok;
        self.progress = 100.0;
        self.message.clear();
        self.error = None;
    }

    fn fail(&mut self, message: impl Into<String>) {
        self.state = RunState::Error;
        self.error = Some(message.into());
        self.message.clear();
        self.result = None;
        self.session_id = None;
        self.started = None;
    }

}

/// A command for the serial thread.
enum SerialCmd {
    RefreshPorts,
    Run { port: String, action: SerialAction },
}

/// What to ask of the provisioner.
pub enum SerialAction {
    Hello,
    Scan,
    WifiStatus,
    Clear,
    SetWifi { ssid: String, password: String },
}

/// Results from the serial thread.
#[derive(Debug)]
pub enum SerialEvent {
    Ports(Vec<PortEntry>),
    Hello(String),
    Scanned(Vec<WifiScan>),
    WifiStatus(String),
    WifiOk(WifiOk),
    Cleared,
    Progress(String),
    /// The chosen port vanished and the board was found again under another name.
    Moved { from: String, to: String },
    Error(String),
    Done,
}

/// Owns the [`Provisioner`] on its own thread so opening ports and waiting for the device never
/// blocks the UI.
pub struct SerialWorker {
    pub events: Receiver<SerialEvent>,
    commands: Sender<SerialCmd>,
    _thread: std::thread::JoinHandle<()>,
}

impl SerialWorker {
    fn spawn() -> Self {
        let (command_tx, command_rx) = mpsc::channel::<SerialCmd>();
        let (event_tx, event_rx) = mpsc::channel::<SerialEvent>();
        let thread = std::thread::spawn(move || serial_loop(&command_rx, &event_tx));
        Self { events: event_rx, commands: command_tx, _thread: thread }
    }

    pub fn refresh_ports(&self) {
        let _ = self.commands.send(SerialCmd::RefreshPorts);
    }

    pub fn run(&self, port: &str, action: SerialAction) {
        let _ = self.commands.send(SerialCmd::Run { port: port.to_string(), action });
    }
}

fn serial_loop(commands: &Receiver<SerialCmd>, events: &Sender<SerialEvent>) {
    // The port is opened per command and closed after it: a handle kept open goes dead when the
    // board re-enumerates (every reset or flash), and an open handle also locks idf.py out.
    let mut known: Vec<ng_serial::PortEntry> = Vec::new();
    let mut last_serial: Option<String> = None;
    let publish = |known: &mut Vec<ng_serial::PortEntry>, force: bool| {
        let ports = ng_serial::list_ports();
        let names = |list: &[ng_serial::PortEntry]| list.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        if force || names(&ports) != names(known) {
            *known = ports.clone();
            let _ = events.send(SerialEvent::Ports(ports));
        }
    };
    loop {
        let command = match commands.recv_timeout(Duration::from_secs(2)) {
            Ok(command) => command,
            // Hotplug: re-list every 2 s and publish only when the set of ports changed.
            Err(mpsc::RecvTimeoutError::Timeout) => {
                publish(&mut known, false);
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        match command {
            SerialCmd::RefreshPorts => publish(&mut known, true),
            SerialCmd::Run { port, action } => {
                publish(&mut known, false);
                let Some(target) = ng_serial::resolve_port(&known, &port, last_serial.as_deref()).cloned() else {
                    let _ = events.send(SerialEvent::Error(format!(
                        "{port} is gone and no ESP32 is attached; check the USB cable"
                    )));
                    let _ = events.send(SerialEvent::Done);
                    continue;
                };
                if target.name != port {
                    let _ = events.send(SerialEvent::Moved { from: port.clone(), to: target.name.clone() });
                }
                if target.espressif {
                    last_serial = target.serial.clone();
                }
                match Provisioner::open(&target.name) {
                    Ok(mut open) => {
                        if let Err(error) = run_action(&mut open, action, events) {
                            let _ = events.send(SerialEvent::Error(error));
                        }
                    }
                    Err(error) => {
                        let _ = events.send(SerialEvent::Error(format!("cannot open {}: {error}", target.name)));
                    }
                }
                let _ = events.send(SerialEvent::Done);
            }
        }
    }
}

fn run_action(open: &mut Provisioner, action: SerialAction, events: &Sender<SerialEvent>) -> Result<(), String> {
    match action {
        SerialAction::Hello => {
            let line = open.hello().map_err(|e| e.to_string())?;
            let _ = events.send(SerialEvent::Hello(line));
        }
        SerialAction::Scan => {
            let networks = open.scan().map_err(|e| format!("scan failed: {e}"))?;
            let _ = events.send(SerialEvent::Scanned(networks));
        }
        SerialAction::WifiStatus => {
            let line = open.wifi_status().map_err(|e| e.to_string())?;
            let _ = events.send(SerialEvent::WifiStatus(line));
        }
        SerialAction::Clear => {
            open.clear().map_err(|e| e.to_string())?;
            let _ = events.send(SerialEvent::Cleared);
        }
        SerialAction::SetWifi { ssid, password } => {
            let mut progress = |line: &str| {
                let _ = events.send(SerialEvent::Progress(line.to_string()));
            };
            let result = open.set_wifi(&ssid, &password, &mut progress).map_err(|e| e.to_string())?;
            let _ = events.send(SerialEvent::WifiOk(result));
        }
    }
    Ok(())
}

/// A running device poller. Dropping the receiver makes the poller stop on its next loop.
pub struct LiveStream {
    stop: Arc<std::sync::atomic::AtomicBool>,
    pub events: Receiver<DeviceEvent>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LiveStream {
    pub fn start(host: String, fps: f32, sensor_hz: f32, writer: Option<SessionWriter>) -> Self {
        let handle = ng_net::start_polling(host, fps, sensor_hz, writer);
        let PollHandle { stop, events, thread, session_root: _ } = handle;
        // Keep the join handle so application exit cannot abandon buffered writes.
        Self { stop, events, thread: Some(thread) }
    }

    pub fn stop_and_wait(&mut self) {
        self.request_stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for LiveStream {
    fn drop(&mut self) {
        self.request_stop();
        // Replacing a preview should not block the UI.
        if let Some(thread) = self.thread.take() {
            std::thread::spawn(move || { let _ = thread.join(); });
        }
    }
}

/// Everything the background layer owns.
pub struct Jobs {
    pub console: ConsoleLog,
    pub serial: SerialWorker,
    pub sidecar: Option<Sidecar>,
    pub sidecar_error: Option<String>,
    pub probe: Analysis,
    pub signal: Analysis,
    pub vision: Analysis,
    pub fusion: Analysis,
    pub behavior: Analysis,
    pub pipeline: Analysis,
    pending: BTreeMap<u64, JobKind>,
    /// Bumped whenever an analysis finishes (ok or failed), so views can reload outputs from disk.
    pub completed: u64,
    scan_rx: Option<Receiver<Result<Vec<SessionEntry>, String>>>,
}

impl Default for Jobs {
    fn default() -> Self {
        Self::new()
    }
}

impl Jobs {
    pub fn new() -> Self {
        let serial = SerialWorker::spawn();
        serial.refresh_ports();
        Self {
            console: ConsoleLog::default(),
            serial,
            sidecar: None,
            sidecar_error: None,
            probe: Analysis::new(),
            signal: Analysis::new(),
            vision: Analysis::new(),
            fusion: Analysis::new(),
            behavior: Analysis::new(),
            pipeline: Analysis::new(),
            pending: BTreeMap::new(),
            completed: 0,
            scan_rx: None,
        }
    }

    pub fn log(&mut self, level: Level, message: impl Into<String>) {
        self.console.push(level, message);
    }

    pub fn sidecar_message(&self) -> String {
        self.sidecar_error.clone().unwrap_or_else(|| "Python sidecar unavailable".to_string())
    }

    /// Starts the sidecar if it is not running and asks it for a model probe.
    pub fn start_sidecar(&mut self) {
        if self.sidecar.is_some() {
            return;
        }
        match Sidecar::start() {
            Ok(sidecar) => {
                self.sidecar = Some(sidecar);
                self.sidecar_error = None;
                self.probe = Analysis::new();
                self.log(Level::Info, "python sidecar: starting");
                self.probe_models();
            }
            Err(error) => {
                self.sidecar_error = Some(error.clone());
                self.probe.fail(error.clone());
                self.log(Level::Error, format!("Python sidecar unavailable: {error}"));
            }
        }
    }

    /// Restarts the sidecar after it failed to start or exited.
    pub fn retry_sidecar(&mut self) {
        if self.sidecar.is_some() {
            return;
        }
        self.sidecar_error = None;
        self.probe = Analysis::new();
        self.start_sidecar();
    }

    /// Asks the running sidecar for the model/environment probe.
    pub fn probe_models(&mut self) {
        if self.probe.running() {
            return;
        }
        let Some(sidecar) = self.sidecar.as_ref() else {
            self.probe.fail(self.sidecar_message());
            return;
        };
        match sidecar.request("probe", json!({})) {
            Ok(id) => {
                self.probe.begin(None);
                self.pending.insert(id, JobKind::Probe);
            }
            Err(error) => self.probe.fail(error),
        }
    }

    /// Runs an analysis method for `path` on the sidecar.
    pub fn start_analysis(
        &mut self,
        kind: JobKind,
        path: &Path,
        session_id: &str,
        params: Value,
    ) -> Result<(), String> {
        if self.analysis(kind).is_some_and(Analysis::running) {
            return Err(format!("{} is already running", kind.label()));
        }
        let Some(method) = kind.method() else {
            return Err(format!("{} is not an analysis job", kind.label()));
        };
        let Some(sidecar) = self.sidecar.as_ref() else {
            let message = self.sidecar_message();
            if let Some(analysis) = self.analysis_mut(kind) {
                analysis.fail(message.clone());
            }
            return Err(message);
        };
        let body = json!({"path": path.to_string_lossy(), "params": params});
        let id = match sidecar.request(method, body) {
            Ok(id) => id,
            Err(error) => {
                if let Some(analysis) = self.analysis_mut(kind) {
                    analysis.fail(error.clone());
                }
                return Err(error);
            }
        };
        if let Some(analysis) = self.analysis_mut(kind) {
            analysis.begin(Some(session_id.to_string()));
        }
        self.pending.insert(id, kind);
        Ok(())
    }

    /// Runs `pipeline.run`; unlike the analysis methods the step list sits at the top level.
    pub fn start_pipeline(&mut self, path: &Path, session_id: &str, steps: &[&str]) -> Result<(), String> {
        if self.pipeline.running() {
            return Err("the pipeline is already running".to_string());
        }
        let Some(sidecar) = self.sidecar.as_ref() else {
            let message = self.sidecar_message();
            self.pipeline.fail(message.clone());
            return Err(message);
        };
        let body = json!({"path": path.to_string_lossy(), "steps": steps});
        let id = match sidecar.request("pipeline.run", body) {
            Ok(id) => id,
            Err(error) => {
                self.pipeline.fail(error.clone());
                return Err(error);
            }
        };
        self.pipeline.begin(Some(session_id.to_string()));
        self.pending.insert(id, JobKind::Pipeline);
        Ok(())
    }

    /// Asks the sidecar to cancel a running job.
    pub fn cancel(&mut self, job: &str) {
        let Some(sidecar) = self.sidecar.as_ref() else {
            self.log(Level::Warn, format!("cancel: {job} (sidecar is not running)"));
            return;
        };
        match sidecar.cancel(job) {
            Ok(id) => {
                self.pending.insert(id, JobKind::Cancel);
                self.log(Level::Info, format!("{job}: cancellation requested"));
            }
            Err(error) => self.log(Level::Error, format!("cancel {job}: {error}")),
        }
    }

    pub fn analysis(&self, kind: JobKind) -> Option<&Analysis> {
        match kind {
            JobKind::Probe => Some(&self.probe),
            JobKind::Signal => Some(&self.signal),
            JobKind::Vision => Some(&self.vision),
            JobKind::Fusion => Some(&self.fusion),
            JobKind::Behavior => Some(&self.behavior),
            JobKind::Pipeline => Some(&self.pipeline),
            JobKind::Cancel => None,
        }
    }

    pub fn analysis_mut(&mut self, kind: JobKind) -> Option<&mut Analysis> {
        match kind {
            JobKind::Probe => Some(&mut self.probe),
            JobKind::Signal => Some(&mut self.signal),
            JobKind::Vision => Some(&mut self.vision),
            JobKind::Fusion => Some(&mut self.fusion),
            JobKind::Behavior => Some(&mut self.behavior),
            JobKind::Pipeline => Some(&mut self.pipeline),
            JobKind::Cancel => None,
        }
    }

    pub fn any_running(&self) -> bool {
        self.probe.running()
            || self.signal.running()
            || self.vision.running()
            || self.fusion.running()
            || self.behavior.running()
            || self.pipeline.running()
    }

    /// Drains sidecar events. Log/progress lines go into the console.
    pub fn poll_sidecar(&mut self) {
        let mut events = Vec::new();
        if let Some(sidecar) = &self.sidecar {
            while let Ok(event) = sidecar.events.try_recv() {
                events.push(event);
            }
        }
        for event in events {
            match event {
                SidecarEvent::Response { id, result } => self.on_response(id, result),
                SidecarEvent::Error { id, error } => self.on_response_error(id, error),
                SidecarEvent::Progress { job, pct, message } => self.on_progress(&job, pct, message),
                SidecarEvent::Log { level, message } => {
                    self.log(Level::from_sidecar(&level), message);
                }
                SidecarEvent::Exited(reason) => self.on_exited(reason),
            }
        }
    }

    fn on_response(&mut self, id: u64, result: Value) {
        let Some(kind) = self.pending.remove(&id) else {
            self.log(Level::Debug, format!("sidecar: response {id} with no pending request"));
            return;
        };
        match kind {
            JobKind::Probe => {
                if let Some(analysis) = self.analysis_mut(kind) {
                    analysis.apply_result(result.clone());
                }
                let python = result.get("python").and_then(Value::as_str).unwrap_or("unknown");
                self.log(Level::Info, format!("python sidecar ready (python {python})"));
                if result.get("ultralytics").and_then(Value::as_bool) != Some(true) {
                    self.log(Level::Warn, "vision: ultralytics is not installed");
                }
                if result.get("mediapipe").and_then(Value::as_bool) != Some(true) {
                    self.log(Level::Warn, "vision: mediapipe is not installed");
                }
            }
            JobKind::Cancel => self.log(Level::Info, "sidecar: cancellation accepted"),
            _ => {
                let elapsed = if let Some(analysis) = self.analysis_mut(kind) {
                    analysis.apply_result(result);
                    analysis.elapsed_s()
                } else {
                    0.0
                };
                self.completed += 1;
                self.log(Level::Info, format!("{}: finished in {elapsed:.1}s", kind.label()));
            }
        }
    }

    fn on_response_error(&mut self, id: u64, error: String) {
        let Some(kind) = self.pending.remove(&id) else {
            self.log(Level::Debug, format!("sidecar: error for unknown request {id}: {error}"));
            return;
        };
        if kind == JobKind::Probe {
            self.sidecar_error = Some(format!("sidecar probe failed: {error}"));
        }
        if let Some(analysis) = self.analysis_mut(kind) {
            analysis.fail(error.clone());
        }
        self.completed += 1;
        self.log(Level::Error, format!("{}: {error}", kind.label()));
    }

    fn on_progress(&mut self, job: &str, pct: f32, message: String) {
        let Some(kind) = JobKind::for_job_name(job) else {
            return;
        };
        let changed = self.analysis_mut(kind).is_some_and(|analysis| {
            if !analysis.running() {
                return false;
            }
            let changed = analysis.message != message;
            analysis.progress = pct.clamp(0.0, 100.0);
            analysis.message = message.clone();
            changed
        });
        if changed && !message.is_empty() {
            self.log(Level::Info, format!("{job}: {message}"));
        }
    }

    fn on_exited(&mut self, reason: String) {
        self.sidecar = None;
        self.pending.clear();
        let message = format!("Python sidecar exited: {reason}");
        self.sidecar_error = Some(message.clone());
        for analysis in [
            &mut self.probe,
            &mut self.signal,
            &mut self.vision,
            &mut self.fusion,
            &mut self.behavior,
            &mut self.pipeline,
        ] {
            if analysis.running() {
                analysis.fail(message.clone());
            }
        }
        self.log(Level::Error, message);
    }

    /// Stops the sidecar process (called on app exit).
    pub fn shutdown(&mut self) {
        if let Some(mut sidecar) = self.sidecar.take() {
            sidecar.shutdown();
        }
        self.pending.clear();
    }

    /// Starts a background scan of `sessions/`.
    pub fn start_session_scan(&mut self) {
        if self.scan_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(scan_sessions(&crate::app::sessions_dir()));
        });
        self.scan_rx = Some(rx);
    }

    /// The scan result, once the worker finishes.
    pub fn poll_scan(&mut self) -> Option<Result<Vec<SessionEntry>, String>> {
        let result = self.scan_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if result.is_some() {
            self.scan_rx = None;
        }
        result
    }
}

fn scan_sessions(directory: &Path) -> Result<Vec<SessionEntry>, String> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        // The ignored sessions folder does not exist until the first recording.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", directory.display())),
    };
    let mut sessions = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path.join("session.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<SessionManifest>(&text) else {
            continue;
        };
        let preview = first_frame(&path);
        let analyzed = path.join("pipeline/metrics.json").exists() || path.join("pipeline/signal_summary.json").exists();
        sessions.push(SessionEntry { session: crate::app::SessionRef { path, manifest }, preview, analyzed });
    }
    // Newest first: ids are timestamp based, and started_at breaks ties.
    sessions.sort_by(|a, b| {
        b.session
            .manifest
            .started_at
            .cmp(&a.session.manifest.started_at)
            .then_with(|| b.session.manifest.id.cmp(&a.session.manifest.id))
    });
    Ok(sessions)
}

fn first_frame(root: &Path) -> Option<PathBuf> {
    let mut frames: Vec<PathBuf> = std::fs::read_dir(root.join("frames"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|ext| ext.to_str()).map(str::to_ascii_lowercase).as_deref(),
                Some("jpg" | "jpeg" | "png")
            )
        })
        .collect();
    frames.sort();
    frames.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::scan_sessions;

    #[test]
    fn fresh_checkout_has_no_sessions_but_invalid_paths_still_fail() {
        let base = std::env::temp_dir().join(format!("ng-scan-{}-{}", std::process::id(), ng_core::now_ms()));
        std::fs::create_dir(&base).unwrap();
        let path = base.join("sessions");
        assert!(scan_sessions(&path).unwrap().is_empty());
        assert!(!path.exists());
        std::fs::write(&path, b"file instead of directory").unwrap();
        assert!(scan_sessions(&path).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(base).unwrap();
    }
}
