//! End-to-end check of the Python sidecar from the Rust supervisor.
//!
//! It needs the backend virtualenv (`uv sync --project backend`). When that is missing the test
//! reports it and passes, so `cargo test` still works on a machine without the Python stack.

use ng_python::{Sidecar, SidecarEvent};
use serde_json::json;
use std::time::{Duration, Instant};

/// Waits for the response to `wanted`, ignoring progress/log traffic.
fn wait_for(sidecar: &Sidecar, wanted: u64, timeout: Duration) -> Result<serde_json::Value, String> {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match sidecar.events.recv_timeout(Duration::from_millis(250)) {
            Ok(SidecarEvent::Response { id, result }) if id == wanted => return Ok(result),
            Ok(SidecarEvent::Error { id, error }) if id == wanted => return Err(error),
            Ok(SidecarEvent::Exited(why)) => return Err(format!("sidecar exited: {why}")),
            Ok(_) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("sidecar channel closed".into());
            }
        }
    }
    Err(format!("no response for request {wanted}"))
}

#[test]
fn sidecar_answers_ping_and_probe() {
    let sidecar = match Sidecar::start() {
        Ok(sidecar) => sidecar,
        Err(err) => {
            eprintln!("skipping: python sidecar unavailable ({err})");
            return;
        }
    };

    let ping = sidecar.request("ping", json!({})).expect("send ping");
    let result = wait_for(&sidecar, ping, Duration::from_secs(60)).expect("ping response");
    assert_eq!(result["pong"], true);
    assert!(result["version"].is_string());

    let probe = sidecar.request("probe", json!({})).expect("send probe");
    let info = wait_for(&sidecar, probe, Duration::from_secs(60)).expect("probe response");
    let root = info["repo_root"].as_str().unwrap_or_default();
    assert!(root.ends_with("nutriglass"), "unexpected repo root: {root}");
    assert_eq!(info["sessions_dir"].as_str().map(|s| s.ends_with("sessions")), Some(true));
    assert!(info["python"].as_str().unwrap_or_default().starts_with('3'));
}
