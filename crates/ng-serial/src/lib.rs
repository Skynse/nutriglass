//! USB-serial WiFi provisioning for the ESP32.
//!
//! The ESP32 keeps its native USB Serial/JTAG port available while the camera and WiFi run, so
//! the desktop app can send credentials over a short line protocol without rebooting the board.

use ng_core::{parse_kv, percent_encode};
use serialport::{SerialPort, SerialPortInfo, SerialPortType};
use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct PortEntry {
    pub name: String,
    pub label: String,
    pub espressif: bool,
    /// USB serial number: stable across re-enumeration, unlike the `/dev/ttyACM*` name.
    pub serial: Option<String>,
}

/// Lists serial ports, marking Espressif USB devices (VID 0x303A).
pub fn list_ports() -> Vec<PortEntry> {
    let ports = serialport::available_ports().unwrap_or_default();
    let mut out: Vec<PortEntry> = ports
        .into_iter()
        .map(|p: SerialPortInfo| match &p.port_type {
            SerialPortType::UsbPort(usb) => {
                let label = match (&usb.product, &usb.serial_number) {
                    (Some(product), Some(serial)) => format!("{product}  {serial}"),
                    (Some(product), None) => product.clone(),
                    _ => p.port_name.clone(),
                };
                PortEntry {
                    name: p.port_name,
                    label,
                    espressif: usb.vid == 0x303a,
                    serial: usb.serial_number.clone(),
                }
            }
            _ => PortEntry { name: p.port_name.clone(), label: p.port_name, espressif: false, serial: None },
        })
        .collect();
    out.sort_by_key(|p| (!p.espressif, p.name.clone()));
    out
}

/// Where a previously chosen port is now. The ESP32's native USB re-enumerates on every reset or
/// flash and may come back under a new `/dev/ttyACM*` name, so it is followed by USB serial
/// number, then by being the only Espressif device present.
pub fn resolve_port<'a>(ports: &'a [PortEntry], name: &str, serial: Option<&str>) -> Option<&'a PortEntry> {
    if let Some(port) = ports.iter().find(|p| p.name == name) {
        return Some(port);
    }
    if let Some(serial) = serial
        && let Some(port) = ports.iter().find(|p| p.serial.as_deref() == Some(serial))
    {
        return Some(port);
    }
    let mut espressif = ports.iter().filter(|p| p.espressif);
    match (espressif.next(), espressif.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SerialError {
    #[error("serial: {0}")]
    Serial(#[from] serialport::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("timed out waiting for {0}")]
    Timeout(String),
    #[error("device error: {0}")]
    Device(String),
    #[error("protocol: {0}")]
    Protocol(String),
}

pub struct Provisioner {
    port: Box<dyn SerialPort>,
    buf: Vec<u8>,
    pub port_name: String,
}

#[derive(Clone, Debug, Default)]
pub struct WifiScan {
    pub ssid: String,
    pub rssi: i32,
    pub secure: bool,
}

#[derive(Clone, Debug, Default)]
pub struct WifiOk {
    pub ip: String,
    pub rssi: i32,
}

impl Provisioner {
    /// Opens a port at 115200. USB Serial/JTAG ignores the baud, but the value is harmless.
    pub fn open(name: &str) -> Result<Self, SerialError> {
        let port = serialport::new(name, 115_200)
            .timeout(Duration::from_millis(120))
            .open()?;
        Ok(Self { port, buf: Vec::new(), port_name: name.to_string() })
    }

    fn send(&mut self, line: &str) -> Result<(), SerialError> {
        self.port.write_all(line.as_bytes())?;
        self.port.write_all(b"\n")?;
        self.port.flush()?;
        Ok(())
    }

    fn read_line(&mut self, deadline: Instant) -> Result<Option<String>, SerialError> {
        loop {
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
                while line.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
                    line.pop();
                }
                return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let mut tmp = [0u8; 512];
            match self.port.read(&mut tmp) {
                Ok(0) => std::thread::sleep(Duration::from_millis(10)),
                Ok(n) => self.buf.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == ErrorKind::TimedOut => {}
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn wait_prefix(&mut self, prefix: &str, timeout: Duration) -> Result<String, SerialError> {
        let deadline = Instant::now() + timeout;
        while let Some(line) = self.read_line(deadline)? {
            if line.starts_with(prefix) {
                return Ok(line);
            }
            if line.starts_with("NG ERROR") || line.starts_with("NG WIFI ERR") {
                return Err(SerialError::Device(line));
            }
        }
        Err(SerialError::Timeout(prefix.to_string()))
    }

    /// Sends `NG HELLO` and returns the device's identity line.
    pub fn hello(&mut self) -> Result<String, SerialError> {
        self.send("NG HELLO")?;
        self.wait_prefix("NG HELLO", Duration::from_secs(3))
    }

    /// Scans visible WiFi networks.
    pub fn scan(&mut self) -> Result<Vec<WifiScan>, SerialError> {
        self.send("NG WIFI SCAN")?;
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut out = Vec::new();
        while let Some(line) = self.read_line(deadline)? {
            if line.starts_with("NG NET") {
                let rest = line.trim_start_matches("NG NET").trim();
                let kv = parse_kv(rest);
                out.push(WifiScan {
                    ssid: kv.get("ssid").cloned().unwrap_or_default(),
                    rssi: kv.get("rssi").and_then(|v| v.parse().ok()).unwrap_or(-100),
                    secure: kv.get("secure").map(|v| v == "1").unwrap_or(true),
                });
            } else if line.starts_with("NG SCAN END") {
                return Ok(out);
            } else if line.starts_with("NG WIFI ERR") || line.starts_with("NG ERROR") {
                return Err(SerialError::Device(line));
            }
        }
        // A scan that times out still returns whatever it found; the caller shows a warning.
        if out.is_empty() {
            Err(SerialError::Timeout("NG SCAN END".into()))
        } else {
            Ok(out)
        }
    }

    /// Saves credentials on the device and waits for the connection result.
    /// `progress` is called for intermediate `NG WIFI PROGRESS` lines.
    pub fn set_wifi(
        &mut self,
        ssid: &str,
        password: &str,
        mut progress: impl FnMut(&str),
    ) -> Result<WifiOk, SerialError> {
        let cmd = format!(
            "NG WIFI SET ssid={} pass={}",
            percent_encode(ssid),
            percent_encode(password)
        );
        self.send(&cmd)?;
        let deadline = Instant::now() + Duration::from_secs(30);
        while let Some(line) = self.read_line(deadline)? {
            if line.starts_with("NG WIFI PROGRESS") {
                progress(line.trim_start_matches("NG WIFI PROGRESS").trim());
            } else if line.starts_with("NG WIFI OK") {
                let kv = parse_kv(line.trim_start_matches("NG WIFI OK").trim());
                return Ok(WifiOk {
                    ip: kv.get("ip").cloned().unwrap_or_default(),
                    rssi: kv.get("rssi").and_then(|v| v.parse().ok()).unwrap_or(0),
                });
            } else if line.starts_with("NG WIFI ERR") {
                return Err(SerialError::Device(line));
            }
        }
        Err(SerialError::Timeout("NG WIFI OK".into()))
    }

    /// Erases saved credentials and disconnects.
    pub fn clear(&mut self) -> Result<(), SerialError> {
        self.send("NG WIFI CLEAR")?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Some(line) = self.read_line(deadline)? {
            if line.starts_with("NG WIFI CLEAR OK") || line.starts_with("NG OK") {
                return Ok(());
            }
            if line.starts_with("NG WIFI ERR") || line.starts_with("NG ERROR") {
                return Err(SerialError::Device(line));
            }
        }
        Err(SerialError::Timeout("NG WIFI CLEAR OK".into()))
    }

    /// Reads the device's current WiFi/network state.
    pub fn wifi_status(&mut self) -> Result<String, SerialError> {
        self.send("NG WIFI STATUS")?;
        self.wait_prefix("NG WIFI STATUS", Duration::from_secs(5))
    }

    /// Reads the current sensor state.
    pub fn status(&mut self) -> Result<String, SerialError> {
        self.send("NG STATUS")?;
        self.wait_prefix("NG STATE", Duration::from_secs(5))
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    fn port(name: &str, espressif: bool, serial: &str) -> PortEntry {
        PortEntry { name: name.into(), label: String::new(), espressif, serial: Some(serial.into()) }
    }

    #[test]
    fn follows_the_board_to_its_new_name() {
        let ports = [port("/dev/ttyACM0", false, "CH343"), port("/dev/ttyACM2", true, "28:84")];
        assert_eq!(resolve_port(&ports, "/dev/ttyACM1", Some("28:84")).unwrap().name, "/dev/ttyACM2");
        assert_eq!(resolve_port(&ports, "/dev/ttyACM1", None).unwrap().name, "/dev/ttyACM2");
        assert_eq!(resolve_port(&ports, "/dev/ttyACM0", None).unwrap().name, "/dev/ttyACM0");
        assert!(resolve_port(&ports[..1], "/dev/ttyACM1", Some("28:84")).is_none());
    }
}
