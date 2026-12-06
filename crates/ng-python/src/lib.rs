//! Supervisor for the Python analysis sidecar.
//!
//! Rust spawns `uv run python -m eater.workspace --stdio`; requests and results are JSON lines,
//! and long jobs report progress on the same stream.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub enum SidecarEvent {
    Response { id: u64, result: Value },
    Error { id: u64, error: String },
    Progress { job: String, pct: f32, message: String },
    Log { level: String, message: String },
    Exited(String),
}

pub struct Sidecar {
    tx: mpsc::Sender<Value>,
    pub events: mpsc::Receiver<SidecarEvent>,
    next_id: Arc<AtomicU64>,
    child: Child,
}

impl Sidecar {
    /// Starts the sidecar from the repository root. The child's stderr becomes log events.
    pub fn start() -> Result<Self, String> {
        let root = ng_core::repo_root();
        let mut child = Command::new("uv")
            .args([
                "run",
                "--project",
                "backend",
                "python",
                "-m",
                "eater.workspace",
                "--stdio",
            ])
            .current_dir(&root)
            // An inherited VIRTUAL_ENV pointing at a different project makes uv refuse to run.
            .env_remove("VIRTUAL_ENV")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start python sidecar: {e}"))?;

        let mut stdin = child.stdin.take().ok_or("sidecar stdin missing")?;
        let stdout = child.stdout.take().ok_or("sidecar stdout missing")?;
        let stderr = child.stderr.take().ok_or("sidecar stderr missing")?;
        let (tx, rx) = mpsc::channel::<Value>();
        let (ev_tx, ev_rx) = mpsc::channel::<SidecarEvent>();

        std::thread::spawn(move || {
            while let Ok(value) = rx.recv() {
                if writeln!(stdin, "{value}").is_err() || stdin.flush().is_err() {
                    break;
                }
            }
        });

        let ev_tx2 = ev_tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(value) = serde_json::from_str::<Value>(&line) else {
                    let _ = ev_tx2.send(SidecarEvent::Log {
                        level: "warn".into(),
                        message: format!("sidecar non-json: {line}"),
                    });
                    continue;
                };
                if let Some(id) = value.get("id").and_then(Value::as_u64) {
                    if value.get("ok").and_then(Value::as_bool).unwrap_or(false) {
                        let _ = ev_tx2.send(SidecarEvent::Response {
                            id,
                            result: value.get("result").cloned().unwrap_or(Value::Null),
                        });
                    } else {
                        let _ = ev_tx2.send(SidecarEvent::Error {
                            id,
                            error: value
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown sidecar error")
                                .to_string(),
                        });
                    }
                } else if value.get("event").and_then(Value::as_str) == Some("progress") {
                    let _ = ev_tx2.send(SidecarEvent::Progress {
                        job: value.get("job").and_then(Value::as_str).unwrap_or("job").to_string(),
                        pct: value.get("pct").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                        message: value.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
                    });
                } else if value.get("event").and_then(Value::as_str) == Some("log") {
                    let _ = ev_tx2.send(SidecarEvent::Log {
                        level: value.get("level").and_then(Value::as_str).unwrap_or("info").to_string(),
                        message: value.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
                    });
                }
            }
            let _ = ev_tx2.send(SidecarEvent::Exited("sidecar stdout closed".into()));
        });

        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = ev_tx.send(SidecarEvent::Log { level: "python".into(), message: line });
            }
        });

        Ok(Self { tx, events: ev_rx, next_id: Arc::new(AtomicU64::new(1)), child })
    }

    /// Sends a request and returns its id. The matching response arrives on `events`.
    pub fn request(&self, method: &str, params: Value) -> Result<u64, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let value = json!({"id": id, "method": method, "params": params});
        self.tx.send(value).map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn cancel(&self, job: &str) -> Result<u64, String> {
        self.request("cancel", json!({"job": job}))
    }

    pub fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        self.shutdown();
    }
}
