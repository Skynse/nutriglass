//! Polls a real device at the app's rates and reports failures.
//!
//! `cargo run -p ng-net --example poll_check -- 192.168.1.26 45`
//!
//! Useful to check WiFi/HTTP health before blaming the UI: it starts the same frame, sensor,
//! event and status pollers the Device panel uses and prints a summary (and any error event).

use ng_net::{start_polling, DeviceEvent};
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "192.168.1.26".to_string());
    let seconds: f32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(30.0);
    let fps: f32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(5.0);
    let sensor_hz: f32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(8.0);

    println!("polling {host} for {seconds:.0}s at {fps} fps / {sensor_hz} Hz");
    let handle = start_polling(host, fps, sensor_hz, None);
    let deadline = Instant::now() + Duration::from_secs_f32(seconds);
    let (mut frames, mut samples, mut events, mut statuses, mut errors) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut last_error: Option<String> = None;

    while Instant::now() < deadline {
        match handle.events.recv_timeout(Duration::from_millis(250)) {
            Ok(DeviceEvent::Frame(_)) => frames += 1,
            Ok(DeviceEvent::Samples(batch)) => samples += batch.len() as u64,
            Ok(DeviceEvent::Events(_)) => events += 1,
            Ok(DeviceEvent::Status(_)) => statuses += 1,
            Ok(DeviceEvent::Error(error)) => {
                errors += 1;
                eprintln!("error: {error}");
                last_error = Some(error);
            }
            Ok(DeviceEvent::Stopped(result)) => {
                if let Err(e) = result {
                    errors += 1;
                    last_error = Some(e);
                }
                break;
            }
            Err(_) => {}
        }
    }
    handle.stop();
    std::thread::sleep(Duration::from_millis(400));

    println!(
        "frames={frames} samples={samples} event_batches={events} statuses={statuses} errors={errors}"
    );
    if let Some(error) = last_error {
        println!("last error: {error}");
    }
    if errors > 0 {
        std::process::exit(1);
    }
}
