//! Connectivity: list serial ports, talk to the ESP32 provisioning console and join WiFi. The
//! password is only ever put on the serial wire; it is never logged or written to the config.

use crate::app::NutriGlassApp;
use crate::jobs::SerialAction;
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui::RichText;
use egui_phosphor::regular as icons;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    ports_card(app, ui, &t);
    provisioning_card(app, ui, &t);
    if !app.connectivity.scan.is_empty() {
        networks_card(app, ui, &t);
    }
    if !app.connectivity.progress.is_empty() {
        super::card(ui, |ui| {
            super::heading(ui, "NG WIFI PROGRESS");
            for line in &app.connectivity.progress {
                widgets::selectable_line(ui, line.clone());
            }
        });
    }
    if let Some(line) = app.connectivity.status_line.clone() {
        super::card(ui, |ui| {
            super::heading(ui, "Device reply");
            widgets::selectable_line(ui, line);
        });
    }
}

fn ports_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "Serial ports");
        ui.horizontal(|ui| {
            if ui.button((theme::icon(icons::ARROW_CLOCKWISE).size(13.0), "Refresh")).clicked() {
                app.connectivity.busy = true;
                app.jobs.serial.refresh_ports();
            }
            if app.connectivity.busy {
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} found", app.connectivity.ports.len()))
                        .size(10.5)
                        .color(t.text_faint),
                );
            });
        });
        if app.connectivity.ports.is_empty() {
            widgets::hint(
                ui,
                "No serial ports found. Connect the ESP32-S3 over USB-C; Espressif devices are listed first.",
            );
            return;
        }
        let mut selected = app.connectivity.selected.clone();
        egui::ScrollArea::vertical().id_salt("serial-ports").max_height(150.0).auto_shrink([false, true]).show(
            ui,
            |ui| {
                for port in &app.connectivity.ports {
                    ui.horizontal(|ui| {
                        widgets::dot(ui, if port.espressif { t.accent } else { t.text_faint });
                        let label = format!("{}  {}", port.name, port.label);
                        let is_selected = selected.as_deref() == Some(port.name.as_str());
                        if ui
                            .selectable_label(is_selected, label)
                            .on_hover_text(if port.espressif {
                                "Espressif USB device — this is the ESP32-S3"
                            } else {
                                "Not an Espressif device"
                            })
                            .clicked()
                        {
                            selected = Some(port.name.clone());
                        }
                        if port.espressif {
                            ui.label(RichText::new("ESP32").size(9.0).color(t.accent_text));
                        }
                    });
                }
            },
        );
        app.connectivity.selected = selected;
        widgets::hint(ui, "USB Serial/JTAG carries the NG provisioning protocol; pick the ESP32 row.");
    });
}

fn provisioning_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "WiFi provisioning");
        egui::Grid::new("wifi-credentials").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(RichText::new("SSID").color(t.text_dim));
            ui.add(
                egui::TextEdit::singleline(&mut app.connectivity.ssid)
                    .hint_text("home wifi")
                    .desired_width(260.0),
            );
            ui.end_row();
            ui.label(RichText::new("Password").color(t.text_dim));
            ui.add(
                egui::TextEdit::singleline(&mut app.connectivity.password)
                    .password(true)
                    .hint_text("device-only; never saved")
                    .desired_width(260.0),
            );
            ui.end_row();
        });
        widgets::hint(
            ui,
            "The password is sent over USB and stored in the device's NVS; it is never written to config or the console.",
        );
        let ready = app.connectivity.selected.is_some() && !app.connectivity.busy;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(ready, egui::Button::new((theme::icon(icons::PLUGS), "Hello")))
                .clicked()
            {
                app.send_serial(SerialAction::Hello, "sending NG HELLO");
            }
            if ui
                .add_enabled(ready, egui::Button::new((theme::icon(icons::WIFI_HIGH), "Scan")))
                .clicked()
            {
                app.send_serial(SerialAction::Scan, "scanning WiFi");
            }
            if ui.add_enabled(ready, egui::Button::new("WiFi status")).clicked() {
                app.send_serial(SerialAction::WifiStatus, "reading WiFi status");
            }
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(ready, egui::Button::new("Clear credentials")).clicked() {
                app.send_serial(SerialAction::Clear, "clearing credentials");
            }
            let can_join = ready && !app.connectivity.ssid.trim().is_empty();
            if ui
                .add_enabled(
                    can_join,
                    egui::Button::new((theme::icon(icons::PLUGS_CONNECTED), "Set WiFi"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.set_wifi();
            }
            if app.connectivity.busy {
                ui.spinner();
            }
        });
        if let Some((ok, note)) = app.connectivity.note.clone() {
            let color = if ok { t.accent_text } else { t.danger };
            ui.add(egui::Label::new(RichText::new(note).color(color)).wrap());
        }
    });
}

fn networks_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "Networks");
        let networks = app.connectivity.scan.clone();
        egui::Grid::new("wifi-networks").num_columns(3).striped(true).spacing([18.0, 4.0]).show(ui, |ui| {
            for header in ["SSID", "RSSI", "Security"] {
                ui.label(RichText::new(header).size(10.5).color(t.text_faint));
            }
            ui.end_row();
            for network in &networks {
                if ui.selectable_label(false, &network.ssid).clicked() {
                    app.connectivity.ssid = network.ssid.clone();
                    app.cfg.last_ssid = network.ssid.clone();
                    app.save_config();
                }
                ui.label(RichText::new(format!("{} dBm", network.rssi)).color(rssi_color(t, network.rssi)));
                ui.label(RichText::new(if network.secure { "WPA" } else { "open" }).color(t.text_dim));
                ui.end_row();
            }
        });
        widgets::hint(ui, "Click a network name to put it in the SSID field.");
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
