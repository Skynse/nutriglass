//! A tiny HTTP client for the ESP32 device and the recording pollers.
//!
//! The device serves plain HTTP on the local network, so a blocking `TcpStream` client is enough
//! and avoids a large async runtime. Frame and sensor polling run on their own threads.

use ng_core::{
    parse_event_line, parse_sensor_line, CapturedFrame, DeviceStatus, SensorEvent, SensorSample,
    SessionWriter,
};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, thiserror::Error)]
pub enum NetError {
    #[error("http: {0}")]
    Http(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("device returned {0}")]
    Status(u16),
}

#[derive(Clone, Debug, Default)]
pub struct HttpResponse {
    pub code: u16,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }
}

/// How long a whole request may take before it is abandoned.
const REQUEST_DEADLINE: Duration = Duration::from_secs(15);
/// Individual socket reads use a short timeout so a slow server is retried, not failed.
const READ_SLICE: Duration = Duration::from_millis(250);

/// Fetches `path` from `host`, port 80 unless `host` carries one (`192.168.1.26:8080`). `host` may be
/// an IP or a hostname.
///
/// The device answers with `Connection: close`, so the body is framed by `Content-Length` when
/// present and by EOF otherwise. A read that times out is *not* an error: the ESP32 sometimes
/// needs a few seconds while its single HTTP task is busy with a camera capture, so reads are
/// retried until [`REQUEST_DEADLINE`].
pub fn http_get(host: &str, path: &str) -> Result<HttpResponse, NetError> {
    let (host, port) = split_port(host);
    http_get_port(host, port, path)
}

/// Splits an optional `:port` suffix off a host (IPv4 or hostname), defaulting to 80.
fn split_port(host: &str) -> (&str, u16) {
    let bare = host.trim().trim_start_matches("http://").trim_end_matches('/');
    match bare.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') => match port.parse() {
            Ok(port) => (name, port),
            Err(_) => (host, 80),
        },
        _ => (host, 80),
    }
}

fn http_get_port(host: &str, port: u16, path: &str) -> Result<HttpResponse, NetError> {
    let host = host.trim().trim_start_matches("http://").trim_end_matches('/');
    let host = host.split('/').next().unwrap_or(host);
    let addr = format!("{host}:{port}");
    let mut stream = TcpStream::connect_timeout(
        &addr
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| NetError::Http(format!("cannot resolve {host}")))?,
        Duration::from_secs(3),
    )?;
    stream.set_read_timeout(Some(READ_SLICE))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nUser-Agent: nutriglass\r\n\r\n"
    );
    write_request(&mut stream, request.as_bytes())?;

    let deadline = Instant::now() + REQUEST_DEADLINE;
    let raw = read_response(&mut stream, deadline)?;
    parse_response(&raw)
}

fn write_request(stream: &mut TcpStream, mut data: &[u8]) -> Result<(), NetError> {
    let deadline = Instant::now() + REQUEST_DEADLINE;
    while !data.is_empty() {
        if Instant::now() >= deadline {
            return Err(NetError::Http("timed out writing device request".into()));
        }
        match stream.write(data) {
            Ok(0) => return Err(NetError::Http("connection closed while writing".into())),
            Ok(n) => data = &data[n..],
            Err(e) if retryable(&e) => {}
            Err(e) => return Err(e.into()),
        }
    }
    stream.flush()?;
    Ok(())
}

fn retryable(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::Interrupted
    )
}

/// Reads headers, then exactly `Content-Length` body bytes (or until EOF).
fn read_response(stream: &mut impl Read, deadline: Instant) -> Result<Vec<u8>, NetError> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let mut header_end: Option<usize> = None;
    let mut body_len: Option<usize> = None;

    loop {
        if let Some(start) = header_end {
            let have = raw.len().saturating_sub(start + 4);
            if body_len.is_some_and(|len| have >= len) {
                break;
            }
        }
        if Instant::now() >= deadline {
            return Err(NetError::Http("device did not finish the response in time".into()));
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if header_end.is_none()
                    && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    header_end = Some(pos);
                    body_len = content_length(&raw[..pos]);
                }
            }
            Err(e) if retryable(&e) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(raw)
}

fn content_length(head: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(head).lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            value.trim().parse::<usize>().ok()
        } else {
            None
        }
    })
}

fn parse_response(raw: &[u8]) -> Result<HttpResponse, NetError> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| NetError::Http("missing header terminator".into()))?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status = lines.next().unwrap_or_default();
    let code: u16 = status
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let mut body = raw[split + 4..].to_vec();
    if let Some(len) = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
    {
        if body.len() < len {
            return Err(NetError::Http("truncated response body".into()));
        }
        body.truncate(len);
    }
    if code != 200 {
        return Err(NetError::Status(code));
    }
    Ok(HttpResponse { code, headers, body })
}

#[derive(Clone, Debug)]
pub struct DeviceClient {
    pub host: String,
}

impl DeviceClient {
    pub fn new(host: impl Into<String>) -> Self {
        Self { host: host.into() }
    }

    pub fn status(&self) -> Result<DeviceStatus, NetError> {
        let r = http_get(&self.host, "/status")?;
        Ok(serde_json::from_slice(&r.body)?)
    }

    pub fn capture(&self) -> Result<CapturedFrame, NetError> {
        let r = http_get(&self.host, "/capture")?;
        let device_ms = r.header("x-esp-ms").and_then(|v| v.parse().ok()).unwrap_or(0);
        let seq = r.header("x-seq").and_then(|v| v.parse().ok()).unwrap_or(0);
        Ok(CapturedFrame { jpeg: r.body, device_ms, seq })
    }

    /// Fetches sensor samples newer than `since`. Returns the samples and the new high-water seq.
    pub fn sensor_since(&self, since: u64) -> Result<(Vec<SensorSample>, u64), NetError> {
        let r = http_get(&self.host, &format!("/sensor?since={since}"))?;
        let text = String::from_utf8_lossy(&r.body);
        let mut out = Vec::new();
        let mut latest = since;
        for line in text.lines() {
            if let Some(mut s) = parse_sensor_line(line.trim()) {
                s.host_ms = ng_core::now_ms();
                latest = latest.max(s.seq);
                out.push(s);
            }
        }
        Ok((out, latest))
    }

    pub fn events_since(&self, since: u64) -> Result<(Vec<SensorEvent>, u64), NetError> {
        let r = http_get(&self.host, &format!("/events?since={since}"))?;
        let text = String::from_utf8_lossy(&r.body);
        let mut out = Vec::new();
        let mut latest = since;
        for line in text.lines() {
            if let Some(mut e) = parse_event_line(line.trim()) {
                e.host_ms = ng_core::now_ms();
                latest = latest.max(e.seq);
                out.push(e);
            }
        }
        Ok((out, latest))
    }
}

/// Events delivered to the UI while a device session is running.
#[derive(Debug)]
pub enum DeviceEvent {
    Status(DeviceStatus),
    Frame(CapturedFrame),
    Samples(Vec<SensorSample>),
    Events(Vec<SensorEvent>),
    Error(String),
    Stopped(Result<(), String>),
}

pub struct PollHandle {
    pub stop: Arc<AtomicBool>,
    pub events: mpsc::Receiver<DeviceEvent>,
    pub thread: JoinHandle<()>,
    pub session_root: Option<std::path::PathBuf>,
}

impl PollHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn check_clock(previous: u64, current: u64) -> Result<(), String> {
    if current < previous {
        return Err("device clock reset during recording; start a new session".into());
    }
    Ok(())
}

// A failed worker must stop its siblings before the coordinator joins them.
fn worker(stop: Arc<AtomicBool>, job: impl FnOnce() -> Result<(), String> + Send + 'static)
    -> JoinHandle<Result<(), String>>
{
    std::thread::spawn(move || {
        struct StopOnExit(Arc<AtomicBool>);
        impl Drop for StopOnExit {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _guard = StopOnExit(stop);
        job()
    })
}

/// Starts frame, sensor and status pollers. Recording is enabled when `writer` is supplied.
pub fn start_polling(
    host: String,
    fps: f32,
    sensor_hz: f32,
    writer: Option<SessionWriter>,
) -> PollHandle {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let session_root = writer.as_ref().map(|w| w.root().to_path_buf());
    let writer = Arc::new(Mutex::new(writer));
    let stop2 = stop.clone();
    let tx2 = tx.clone();
    let host2 = host.clone();
    let fps = fps.clamp(0.5, 30.0);
    let sensor_hz = sensor_hz.clamp(1.0, 50.0);
    let recording = session_root.is_some();
    let thread = std::thread::spawn(move || {
        // The first sensor poll can backfill ~41 seconds. Bound new recordings
        // to the device uptime observed at start, retaining raw counter values.
        let start_ms = if recording {
            match DeviceClient::new(host2.clone()).status() {
                Ok(status) if status.uptime_ms > 0 => status.uptime_ms,
                result => {
                    let message = result.err().map_or_else(|| "missing device uptime".to_string(), |e| e.to_string());
                    let _ = tx.send(DeviceEvent::Stopped(Err(format!("recording start: {message}"))));
                    return;
                }
            }
        } else { 0 };
        if let Some(w) = writer.lock().expect("new recording mutex").as_mut() {
            w.set_recording_start(start_ms);
        }
        let frame_tx = tx2.clone();
        let frame_host = host2.clone();
        let frame_stop = stop2.clone();
        let frame_writer = writer.clone();
        let frame_thread = worker(stop2.clone(), move || {
            let client = DeviceClient::new(frame_host);
            let period = Duration::from_secs_f32(1.0 / fps);
            let mut last_error = Instant::now() - Duration::from_secs(10);
            let mut consecutive_errors = 0u32;
            let mut last_frame = start_ms;
            while !frame_stop.load(Ordering::Relaxed) {
                let started = Instant::now();
                match client.capture() {
                    Ok(frame) => {
                        consecutive_errors = 0;
                        if let Some(w) = frame_writer.lock().map_err(|_| "writer lock failed")?.as_mut() {
                            check_clock(last_frame, frame.device_ms)?;
                            last_frame = frame.device_ms;
                            w.append_frame(&frame, ng_core::now_ms()).map_err(|e| format!("frame write: {e}"))?;
                        }
                        let _ = frame_tx.send(DeviceEvent::Frame(frame));
                    }
                    Err(e) => {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        if last_error.elapsed() > Duration::from_secs(3) {
                            let _ = frame_tx.send(DeviceEvent::Error(format!("frame: {e}")));
                            last_error = Instant::now();
                        }
                    }
                }
                let wait = period
                    .saturating_sub(started.elapsed())
                    .max(Duration::from_millis(300 * u64::from(consecutive_errors.min(5))));
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            Ok(())
        });

        let sensor_tx = tx2.clone();
        let sensor_host = host2.clone();
        let sensor_stop = stop2.clone();
        let sensor_writer = writer.clone();
        let sensor_thread = worker(stop2.clone(), move || {
            let client = DeviceClient::new(sensor_host);
            let period = Duration::from_secs_f32(1.0 / sensor_hz);
            let mut since = 0u64;
            let mut event_since = 0u64;
            let mut last_error = Instant::now() - Duration::from_secs(10);
            let mut consecutive_errors = 0u32;
            let mut next_events = Instant::now();
            while !sensor_stop.load(Ordering::Relaxed) {
                let started = Instant::now();
                match client.sensor_since(since) {
                    Ok((mut samples, latest)) => {
                        samples.retain(|s| s.device_ms >= start_ms);
                        consecutive_errors = 0;
                        since = latest.max(since);
                        if !samples.is_empty() {
                            if let Some(w) = sensor_writer.lock().map_err(|_| "writer lock failed")?.as_mut() {
                                for s in &samples {
                                    w.append_sample(s).map_err(|e| format!("sensor write: {e}"))?;
                                }
                            }
                            let _ = sensor_tx.send(DeviceEvent::Samples(samples));
                        }
                    }
                    Err(e) => {
                        consecutive_errors = consecutive_errors.saturating_add(1);
                        if last_error.elapsed() > Duration::from_secs(3) {
                            let _ = sensor_tx.send(DeviceEvent::Error(format!("sensor: {e}")));
                            last_error = Instant::now();
                        }
                    }
                }
                // Events are rare; polling them at the sample rate only loads the device's
                // single-threaded HTTP task.
                if Instant::now() >= next_events {
                    next_events = Instant::now() + Duration::from_secs(1);
                    if let Ok((mut events, latest)) = client.events_since(event_since) {
                        events.retain(|e| e.device_ms >= start_ms);
                        event_since = latest.max(event_since);
                        if !events.is_empty() {
                            if let Some(w) = sensor_writer.lock().map_err(|_| "writer lock failed")?.as_mut() {
                                for e in &events {
                                    w.append_event(e).map_err(|err| format!("event write: {err}"))?;
                                }
                            }
                            let _ = sensor_tx.send(DeviceEvent::Events(events));
                        }
                    }
                }
                let wait = period
                    .saturating_sub(started.elapsed())
                    .max(Duration::from_millis(300 * u64::from(consecutive_errors.min(5))));
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            Ok(())
        });

        let status_tx = tx2.clone();
        let status_host = host2.clone();
        let status_stop = stop2.clone();
        let status_thread = worker(stop2.clone(), move || {
            let client = DeviceClient::new(status_host);
            let mut last_uptime = start_ms;
            while !status_stop.load(Ordering::Relaxed) {
                if let Ok(status) = client.status() {
                    check_clock(last_uptime, status.uptime_ms)?;
                    last_uptime = status.uptime_ms;
                    let _ = status_tx.send(DeviceEvent::Status(status));
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            Ok(())
        });

        let mut result = Ok(());
        for worker in [frame_thread, sensor_thread, status_thread] {
            let outcome = worker.join().unwrap_or_else(|_| Err("recording worker panicked".into()));
            result = result.and(outcome);
        }
        let result = result.and_then(|()| {
            if let Some(w) = writer.lock().map_err(|_| "writer lock failed")?.as_mut() {
                w.finish().map_err(|e| format!("finalising recording: {e}"))?;
            }
            Ok(())
        });
        let _ = tx.send(DeviceEvent::Stopped(result));
    });

    PollHandle { stop, events: rx, thread, session_root }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Serves one canned response after `delay`, then closes the connection.
    fn serve_once(response: Vec<u8>, delay: Duration) -> (String, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            if let Ok((mut socket, _)) = listener.accept() {
                let mut scratch = [0u8; 1024];
                let _ = socket.read(&mut scratch);
                std::thread::sleep(delay);
                let _ = socket.write_all(&response);
                let _ = socket.flush();
            }
        });
        ("127.0.0.1".to_string(), port)
    }

    #[test]
    fn retries_a_timeout_mid_response_and_stops_at_content_length() {
        struct Fragments(std::vec::IntoIter<std::io::Result<&'static [u8]>>);
        impl Read for Fragments {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let chunk = self.0.next().expect("read beyond the declared body")?;
                buf[..chunk.len()].copy_from_slice(chunk);
                Ok(chunk.len())
            }
        }
        let parts: Vec<std::io::Result<&[u8]>> = vec![
            Ok(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Seq: 7\r\n\r"),
            Ok(b"\nhe"),
            Err(std::io::ErrorKind::TimedOut.into()),
            Err(std::io::ErrorKind::WouldBlock.into()),
            Ok(b"llo"),
        ];
        let raw = read_response(&mut Fragments(parts.into_iter()), Instant::now() + REQUEST_DEADLINE).unwrap();
        let response = parse_response(&raw).unwrap();
        assert_eq!(response.header("x-seq"), Some("7"));
        assert_eq!(response.body, b"hello");
    }

    #[test]
    fn handles_eof_and_error_status_without_content_length() {
        let read = |mut bytes: &[u8]| {
            let raw = read_response(&mut bytes, Instant::now() + REQUEST_DEADLINE)?;
            parse_response(&raw)
        };
        assert_eq!(read(b"HTTP/1.1 200 OK\r\n\r\nhello").unwrap().body, b"hello");
        assert!(matches!(read(b"HTTP/1.1 503 Service Unavailable\r\n\r\nno"), Err(NetError::Status(503))));
    }

    #[test]
    fn rejects_truncated_body() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort";
        assert!(parse_response(raw).is_err());
    }

    #[test]
    fn reboot_or_write_error_stops_polling() {
        assert!(check_clock(90000, 100).is_err());
        assert!(check_clock(90000, 90100).is_ok());
        let stop = Arc::new(AtomicBool::new(false));
        let task = worker(stop.clone(), || Err("disk full".into()));
        assert!(task.join().unwrap().is_err());
        assert!(stop.load(Ordering::Relaxed));
    }

    #[test]
    fn reads_a_content_length_response() {
        let body = b"{\"fw\":\"0.1.0\",\"proto\":1}";
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-Seq: 7\r\n\r\n", body.len()).into_bytes();
        response.extend_from_slice(body);
        assert_eq!(split_port("192.168.1.26"), ("192.168.1.26", 80));
        assert_eq!(split_port("localhost:8765"), ("localhost", 8765));
        let (host, port) = serve_once(response, Duration::ZERO);
        let parsed = http_get_port(&host, port, "/status").expect("response");
        assert_eq!(parsed.code, 200);
        assert_eq!(parsed.body, body);
        assert_eq!(parsed.header("X-Seq"), Some("7"));
    }

    #[test]
    fn retries_reads_that_exceed_the_socket_timeout() {
        // The old client failed with EAGAIN after 5 s; a 600 ms stall must simply be waited out.
        let body = b"S,1,2,3.0\n";
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
        response.extend_from_slice(body);
        let (host, port) = serve_once(response, Duration::from_millis(600));
        let parsed = http_get_port(&host, port, "/sensor?since=0").expect("response after a slow read");
        assert_eq!(parsed.body, body);
    }

    #[test]
    fn reads_an_eof_framed_body() {
        let (host, port) = serve_once(b"HTTP/1.1 200 OK\r\n\r\nhello".to_vec(), Duration::ZERO);
        let parsed = http_get_port(&host, port, "/").expect("response");
        assert_eq!(parsed.body, b"hello");
    }

    #[test]
    fn reports_non_200_status() {
        let (host, port) = serve_once(
            b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\n\r\nno".to_vec(),
            Duration::ZERO,
        );
        match http_get_port(&host, port, "/capture") {
            Err(NetError::Status(503)) => {}
            other => panic!("expected a 503 status error, got {other:?}"),
        }
    }
}
