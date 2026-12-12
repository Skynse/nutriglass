//! Device: one-time setup. USB provisioning of the ESP32's WiFi on the left; capture rates, the
//! device's own status and the analysis environment on the right. The WiFi password only ever goes
//! over the serial wire; it is never logged or saved.

use crate::app::NutriGlassApp;
use crate::jobs::{Level, SerialAction};
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui::RichText;
use egui_phosphor::regular as icons;
use serde_json::Value;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        super::padded(ui, |ui| {
            ui.set_max_width(1100.0);
            ui.columns(2, |cols| {
                usb_section(app, &mut cols[0], &t);
                wifi_section(app, &mut cols[0], &t);
                capture_section(app, &mut cols[1], &t);
                status_section(app, &mut cols[1], &t);
                environment_section(app, &mut cols[1], &t);
            });
        });
    });
}

/// USB ports worth showing: real USB devices, unless the operator asks for everything.
fn visible_ports(app: &NutriGlassApp) -> Vec<ng_serial::PortEntry> {
    app.connectivity
        .ports
        .iter()
        .filter(|port| {
            app.connectivity.show_all_ports
                || port.espressif
                || port.name.contains("ACM")
                || port.name.contains("USB")
                || port.name.contains("usbmodem")
                || port.name.starts_with("COM")
        })
        .cloned()
        .collect()
}

fn usb_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, _t: &Tokens) {
    widgets::section(ui, "1 · USB connection", |ui| {
        let ports = visible_ports(app);
        ui.horizontal(|ui| {
            let current = app.connectivity.selected.clone().unwrap_or_default();
            let shown = ports
                .iter()
                .find(|port| port.name == current)
                .map_or_else(|| if current.is_empty() { "No port".to_string() } else { current.clone() }, port_label);
            egui::ComboBox::from_id_salt("serial-port").width(ui.available_width() - 40.0).selected_text(shown).show_ui(
                ui,
                |ui| {
                    for port in &ports {
                        ui.selectable_value(&mut app.connectivity.selected, Some(port.name.clone()), port_label(port));
                    }
                },
            );
            if app.connectivity.busy {
                ui.spinner();
            } else if ui
                .add(egui::Button::new(theme::icon(icons::ARROW_CLOCKWISE).size(13.0)).frame(false))
                .on_hover_text("Rescan serial ports")
                .clicked()
            {
                app.connectivity.busy = true;
                app.jobs.serial.refresh_ports();
            }
        });
        let hidden = app.connectivity.ports.len() - ports.len();
        if hidden > 0 || app.connectivity.show_all_ports {
            ui.checkbox(&mut app.connectivity.show_all_ports, format!("Show all ports ({hidden} hidden)"));
        }
        if ports.is_empty() {
            widgets::hint(ui, "No USB serial device found. Plug the ESP32-S3 in over USB-C and rescan.");
        }
        let ready = app.connectivity.selected.is_some() && !app.connectivity.busy;
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, egui::Button::new("Check device")).on_hover_text("Send NG HELLO").clicked() {
                app.send_serial(SerialAction::Hello, "sending NG HELLO");
            }
            if ui.add_enabled(ready, egui::Button::new("WiFi status")).clicked() {
                app.send_serial(SerialAction::WifiStatus, "reading WiFi status");
            }
        });
        if let Some(line) = app.connectivity.status_line.clone() {
            ui.add_space(2.0);
            widgets::selectable_line(ui, line);
        }
    });
}

fn port_label(port: &ng_serial::PortEntry) -> String {
    if port.espressif {
        format!("{}  ·  ESP32", port.name)
    } else if port.label.is_empty() || port.label == port.name {
        port.name.clone()
    } else {
        format!("{}  ·  {}", port.name, port.label)
    }
}

fn wifi_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    widgets::section(ui, "2 · WiFi", |ui| {
        let ready = app.connectivity.selected.is_some() && !app.connectivity.busy;
        let width = ui.available_width() - 90.0;
        widgets::form(ui, "wifi", |ui| {
            widgets::form_label(ui, "Network");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut app.connectivity.ssid).hint_text("SSID").desired_width(width - 64.0));
                if ui.add_enabled(ready, egui::Button::new("Scan")).clicked() {
                    app.send_serial(SerialAction::Scan, "scanning WiFi");
                }
            });
            ui.end_row();
            widgets::form_label(ui, "Password");
            ui.add(
                egui::TextEdit::singleline(&mut app.connectivity.password)
                    .password(true)
                    .hint_text("sent to the device only")
                    .desired_width(width),
            );
            ui.end_row();
        });
        if !app.connectivity.scan.is_empty() {
            ui.add_space(4.0);
            let networks = app.connectivity.scan.clone();
            egui::Frame::new().fill(t.field).corner_radius(t.radius_sm).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("networks").max_height(140.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for network in &networks {
                        ui.horizontal(|ui| {
                            let selected = app.connectivity.ssid == network.ssid;
                            if ui.selectable_label(selected, &network.ssid).clicked() {
                                app.connectivity.ssid = network.ssid.clone();
                                app.cfg.last_ssid = network.ssid.clone();
                                app.save_config();
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(if network.secure { "WPA" } else { "open" }).size(10.5).color(t.text_faint));
                                ui.label(
                                    RichText::new(format!("{} dBm", network.rssi)).monospace().size(11.0).color(rssi_color(t, network.rssi)),
                                );
                            });
                        });
                    }
                });
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let can_join = ready && !app.connectivity.ssid.trim().is_empty();
            if ui.add_enabled(can_join, egui::Button::new("Join network").fill(t.accent_soft)).clicked() {
                app.set_wifi();
            }
            if ui
                .add_enabled(ready, egui::Button::new(RichText::new("Forget saved network").color(t.text_dim)).frame(false))
                .clicked()
            {
                app.send_serial(SerialAction::Clear, "clearing credentials");
            }
        });
        if let Some((ok, note)) = app.connectivity.note.clone() {
            ui.add(egui::Label::new(RichText::new(note).size(11.5).color(if ok { t.accent_text } else { t.danger })).wrap());
        }
        if !app.connectivity.progress.is_empty() {
            egui::CollapsingHeader::new(RichText::new("Join progress").size(11.0).color(t.text_dim))
                .id_salt("wifi-progress")
                .show(ui, |ui| {
                    for line in &app.connectivity.progress {
                        widgets::selectable_line(ui, line.clone());
                    }
                });
        }
    });
}

fn capture_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, _t: &Tokens) {
    widgets::section(ui, "Capture rates", |ui| {
        let mut changed = false;
        ui.add_enabled_ui(app.device.recording.is_none(), |ui| {
            widgets::form(ui, "rates", |ui| {
                widgets::form_label(ui, "Camera");
                changed |= ui
                    .add(egui::DragValue::new(&mut app.cfg.camera_fps).speed(0.1).range(0.5..=30.0).max_decimals(1).suffix(" fps"))
                    .changed();
                ui.end_row();
                widgets::form_label(ui, "Sensor poll");
                changed |= ui
                    .add(egui::DragValue::new(&mut app.cfg.sensor_poll_hz).speed(0.2).range(1.0..=50.0).max_decimals(1).suffix(" Hz"))
                    .changed();
                ui.end_row();
            });
        });
        if changed {
            app.save_config();
        }
        widgets::hint(ui, "Applies to the next connection. The device samples the jaw at 50 Hz regardless.");
    });
}

fn status_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, _t: &Tokens) {
    widgets::section(ui, "Device status", |ui| {
        let Some(status) = app.device.last_status.clone() else {
            widgets::hint(ui, "Connect on the Record page to read the device's status.");
            return;
        };
        widgets::kv_table(ui, "device-status", [
            ("Firmware", format!("{} (protocol {})", status.fw, status.proto)),
            ("Address", format!("{} · {} dBm", super::or_dash(&status.ip), status.rssi)),
            ("Uptime", widgets::fmt_uptime(status.uptime_ms)),
            ("Sensor", format!("{:.1} Hz", status.sensor_hz)),
            ("Camera", super::or_dash(&status.camera)),
            ("Frames served", status.frames.to_string()),
            ("Memory free", format!("{} heap · {} PSRAM", widgets::fmt_bytes(u64::from(status.heap)), widgets::fmt_bytes(u64::from(status.psram_free)))),
        ]);
        if app.device.live.is_none() {
            widgets::hint(ui, "Last known values; not connected now.");
        }
    });
}

fn environment_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    widgets::section(ui, "Analysis environment", |ui| {
        if !super::sidecar_gate(app, ui) {
            return;
        }
        let Some(probe) = app.jobs.probe.result.clone() else {
            widgets::hint(ui, "Checking the Python environment…");
            return;
        };
        let text = |key: &str| probe.get(key).and_then(Value::as_str).unwrap_or("—").to_string();
        let weights_found = probe.get("yolo_exists").and_then(Value::as_bool).unwrap_or(false);
        widgets::kv_table(ui, "environment", [
            ("Python", text("python")),
            ("OpenCV", super::yes_no(probe.get("cv2"))),
            ("Ultralytics", super::yes_no(probe.get("ultralytics"))),
            ("MediaPipe", super::yes_no(probe.get("mediapipe"))),
            ("YOLO weights", if weights_found { "found".to_string() } else { "missing".to_string() }),
        ]);
        if let Some(path) = probe.get("yolo_weights").and_then(Value::as_str) {
            widgets::path_label(ui, std::path::Path::new(path));
        }
        if !weights_found {
            ui.label(RichText::new("Vision cannot detect food without the weights.").size(11.0).color(t.warning));
        }
        ui.horizontal(|ui| {
            if ui.button("Re-check").clicked() {
                app.jobs.probe_models();
                app.log(Level::Info, "sidecar: re-probing models");
            }
        });
    });
}

fn rssi_color(t: &Tokens, rssi: i32) -> egui::Color32 {
    if rssi > -60 {
        t.success
    } else if rssi > -75 {
        t.warning
    } else {
        t.danger
    }
}
