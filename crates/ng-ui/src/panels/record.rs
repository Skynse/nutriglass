//! Record: everything needed during an experiment on one screen, without scrolling. The left column
//! is the protocol (device link, session metadata, the record button, markers); the right side is
//! the live evidence (camera, jaw signal, readouts).

use crate::app::{NutriGlassApp, Page};
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui::RichText;
use egui_phosphor::regular as icons;
use ng_core::SensorSample;

/// One-click markers for the events every meal protocol records.
const QUICK_MARKERS: [&str; 3] = ["meal start", "meal end", "interruption"];

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::left("record-controls")
        .exact_size(320.0)
        .resizable(false)
        .frame(super::side_frame(&t))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                device_section(app, ui, &t);
                session_section(app, ui, &t);
                record_section(app, ui, &t);
                markers_section(app, ui, &t);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(t.viewport).inner_margin(egui::Margin::symmetric(20, 16)))
        .show(ui, |ui| live_view(app, ui, &t));
}

fn device_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    widgets::section(ui, "Device", |ui| {
        let locked = app.device.recording.is_some();
        let connected = app.device.live.is_some();
        ui.horizontal(|ui| {
            let width = ui.available_width() - 96.0;
            ui.add_enabled(
                !locked && !connected,
                egui::TextEdit::singleline(&mut app.device.host).hint_text("device IP, e.g. 192.168.1.26").desired_width(width),
            );
            if connected {
                if ui
                    .add_enabled(!locked && !app.device.stopping, egui::Button::new("Stop live").min_size(egui::vec2(88.0, 0.0)))
                    .clicked()
                {
                    app.disconnect_device();
                }
            } else if ui
                .add_enabled(
                    !app.device.stopping && !app.device.host.trim().is_empty(),
                    egui::Button::new("Go live").min_size(egui::vec2(88.0, 0.0)),
                )
                .clicked()
            {
                app.connect_device();
            }
        });
        let (color, text) = if let Some(error) = &app.device.last_error {
            (t.warning, error.clone())
        } else if connected {
            match (&app.device.last_status, app.device.recording.is_some()) {
                (Some(status), true) => (t.text_dim, format!("Recording · fw {} · {} dBm", status.fw, status.rssi)),
                (Some(status), false) => (
                    t.accent_text,
                    format!("Live preview, not saving · fw {} · {} dBm", status.fw, status.rssi),
                ),
                (None, _) => (t.text_dim, "Connecting…".to_string()),
            }
        } else if app.device.stopping {
            (t.text_dim, "Disconnecting…".to_string())
        } else {
            (t.text_faint, "Go live to preview the camera and jaw signal before recording.".to_string())
        };
        ui.add(egui::Label::new(RichText::new(text).size(11.0).color(color)).wrap());
        let board = app.connectivity.ports.iter().find(|port| port.espressif).map(|port| port.name.clone());
        if !connected && !locked {
            match board {
                Some(name) => {
                    if ui
                        .add_enabled(!app.connectivity.busy, egui::Link::new(RichText::new("Find its address over USB").size(11.0)))
                        .on_hover_text(format!("Ask the ESP32 on {name} for its WiFi address, then go live"))
                        .clicked()
                    {
                        app.connectivity.selected = Some(name);
                        app.send_serial(crate::jobs::SerialAction::WifiStatus, "asking for the WiFi address");
                    }
                }
                None => {
                    ui.label(RichText::new("No ESP32 on USB.").size(11.0).color(t.text_faint));
                }
            }
            if let Some((false, note)) = &app.connectivity.note {
                ui.add(egui::Label::new(RichText::new(note).size(11.0).color(t.danger)).wrap());
            }
        }
    });
}

fn session_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    widgets::section(ui, "Session", |ui| {
        let editable = app.device.recording.is_none();
        let width = ui.available_width() - 90.0;
        ui.add_enabled_ui(editable, |ui| {
            widgets::form(ui, "record-session", |ui| {
                widgets::form_label(ui, "Participant");
                ui.add(egui::TextEdit::singleline(&mut app.form.participant).hint_text("e.g. P07").desired_width(width));
                ui.end_row();
                widgets::form_label(ui, "Condition");
                ui.add(egui::TextEdit::singleline(&mut app.form.condition).hint_text("e.g. baseline").desired_width(width));
                ui.end_row();
                widgets::form_label(ui, "Notes");
                ui.add(egui::TextEdit::multiline(&mut app.form.notes).desired_rows(3).desired_width(width));
                ui.end_row();
            });
        });
        if !editable {
            ui.label(RichText::new("Locked while recording; edit later on the Sessions page.").size(10.5).color(t.text_faint));
        }
    });
}

fn record_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    if let Some(recording) = app.device.recording.clone() {
        let elapsed = recording.started.elapsed().as_secs_f32();
        ui.horizontal(|ui| {
            let pulse = (ui.input(|i| i.time) * 2.0).sin() * 0.5 + 0.5;
            widgets::dot(ui, t.danger.gamma_multiply(0.55 + 0.45 * pulse as f32));
            ui.label(RichText::new("RECORDING").font(theme::semibold(11.0)).color(t.danger));
        });
        ui.label(RichText::new(widgets::fmt_clock(elapsed)).font(egui::FontId::monospace(30.0)).color(t.text));
        ui.label(RichText::new(&recording.id).monospace().size(11.0).color(t.text_faint));
        ui.add_space(8.0);
        let stopping = app.device.stopping;
        let label = if stopping { "Saving…" } else { "Stop recording" };
        let content = (
            theme::icon(icons::STOP).size(14.0).color(t.text),
            RichText::new(label).font(theme::semibold(13.0)).color(if stopping { t.text_dim } else { t.text }),
        );
        if widgets::wide_button(ui, !stopping, content, t.pressed).clicked() {
            app.stop_recording();
        }
        ui.add_space(14.0);
        return;
    }

    let can_record = !app.device.host.trim().is_empty() && !app.device.stopping;
    let ink = if can_record { egui::Color32::WHITE } else { t.text_faint };
    let content = (
        theme::icon(icons::RECORD).size(14.0).color(ink),
        RichText::new("Start recording").font(theme::semibold(13.0)).color(ink),
    );
    if widgets::wide_button(ui, can_record, content, t.danger.gamma_multiply(0.85)).clicked() {
        app.start_recording();
    }
    if app.form.participant.trim().is_empty() && can_record {
        ui.label(RichText::new("No participant entered.").size(10.5).color(t.warning));
    }
    if let Some(finished) = app.device.finished.clone() {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            widgets::dot(ui, t.success);
            ui.label(
                RichText::new(format!("Saved {} · {}", finished.id, widgets::fmt_duration(finished.duration_s)))
                    .size(11.0)
                    .color(t.text_dim),
            );
        });
        if ui.link("Review this session").clicked() {
            let entry = app.sessions.entries.iter().find(|entry| entry.session.manifest.id == finished.id).cloned();
            if let Some(entry) = entry {
                app.select_session(entry);
            }
            app.page = Page::Sessions;
        }
    }
    ui.add_space(14.0);
}

fn markers_section(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let recording = app.device.recording.is_some();
    if !recording && app.device.markers.is_empty() {
        return;
    }
    widgets::section(ui, "Markers", |ui| {
        ui.add_enabled_ui(recording, |ui| {
            ui.horizontal_wrapped(|ui| {
                for label in QUICK_MARKERS {
                    if ui.button(label).clicked() {
                        app.add_marker(label);
                    }
                }
            });
            ui.horizontal(|ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut app.form.marker_label)
                        .hint_text("custom marker")
                        .desired_width(ui.available_width() - 54.0),
                );
                let submit = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Add").clicked() || submit) && !app.form.marker_label.trim().is_empty() {
                    let label = std::mem::take(&mut app.form.marker_label);
                    app.add_marker(&label);
                }
            });
        });
        if app.device.markers.is_empty() {
            ui.label(RichText::new("No markers yet.").size(11.0).color(t.text_faint));
        } else {
            egui::Grid::new("record-markers").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
                for marker in app.device.markers.iter().rev() {
                    ui.label(RichText::new(widgets::fmt_clock(marker.t_s)).monospace().size(11.5).color(t.text_dim));
                    ui.label(RichText::new(&marker.label).color(t.text));
                    ui.end_row();
                }
            });
        }
    });
}

fn live_view(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let connected = app.device.live.is_some();
    let status = app.device.last_status.clone();
    let chewing = status.as_ref().map(|s| s.chewing);
    widgets::readout_row(ui, &[
        ("Camera", if connected { format!("{:.1} fps", app.device.fps) } else { "—".into() }, None),
        ("Frame", app.device.latest_frame.as_ref().map_or("—".into(), |(seq, _)| seq.to_string()), None),
        (
            "Jaw",
            match chewing {
                Some(true) => "chewing".into(),
                Some(false) => "idle".into(),
                None => "—".into(),
            },
            chewing.and_then(|c| c.then_some(t.accent)),
        ),
        ("Chews since boot", status.as_ref().map_or("—".into(), |s| s.chews.to_string()), None),
        ("Chew rate", status.as_ref().map_or("—".into(), |s| format!("{:.0} /min", s.rate_cpm)), None),
        ("Signal", status.as_ref().map_or("—".into(), |s| format!("{} dBm", s.rssi)), None),
    ]);
    ui.add_space(12.0);

    // The camera takes whatever height the signal plot leaves.
    let plot_height = 150.0;
    let camera_height = (ui.available_height() - plot_height - 52.0).max(160.0);
    let camera_size = egui::vec2(ui.available_width(), camera_height);
    let frame = app.device.latest_frame.as_ref().map(|(seq, jpeg)| (*seq, jpeg.as_slice()));
    let texture = frame.and_then(|(seq, jpeg)| app.images.live(ui.ctx(), seq, jpeg));
    let (rect, _) = ui.allocate_exact_size(camera_size, egui::Sense::hover());
    ui.painter().rect_filled(rect, t.radius_sm, t.field);
    match texture {
        Some(texture) => {
            let size = texture.size_vec2();
            let scale = (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
            let shown = egui::Rect::from_center_size(rect.center(), size * scale);
            egui::Image::new(&texture).corner_radius(t.radius_sm).paint_at(ui, shown);
        }
        None => {
            let message = if let Some(error) = app.images.live_error() {
                format!("Frame decode failed: {error}")
            } else if connected {
                "Waiting for the first frame…".to_string()
            } else {
                "Camera offline — press Go live".to_string()
            };
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                message,
                egui::FontId::proportional(13.0),
                t.text_faint,
            );
        }
    }

    ui.add_space(12.0);
    widgets::section_header(ui, "Jaw signal · last 60 s");
    let samples = &app.device.samples;
    if samples.is_empty() {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), plot_height), egui::Sense::hover());
        ui.painter().rect_stroke(rect, t.radius_sm, egui::Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "No sensor data", egui::FontId::proportional(12.0), t.text_faint);
        return;
    }
    let newest = samples.last().map_or(0.0, |sample| sample.device_ms as f64);
    let rel = |sample: &SensorSample| (sample.device_ms as f64 - newest) / 1000.0;
    let envelope: Vec<[f64; 2]> = samples.iter().map(|s| [rel(s), f64::from(s.envelope)]).collect();
    let threshold: Vec<[f64; 2]> = samples.iter().map(|s| [rel(s), f64::from(s.threshold)]).collect();
    let bands = chewing_bands(samples, newest);
    egui_plot::Plot::new("record-signal")
        .height(plot_height)
        .show_background(false)
        .grid_color(t.text_faint.gamma_multiply(0.45))
        .grid_spacing(egui::Rangef::new(36.0, 240.0))
        .y_axis_min_width(36.0)
        .include_x(-60.0)
        .include_x(0.0)
        .include_y(0.0)
        .x_axis_label("seconds before now")
        .legend(egui_plot::Legend::default().position(egui_plot::Corner::LeftTop).background_alpha(0.85))
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .show(ui, |plot| {
            for (start, end) in &bands {
                plot.span(egui_plot::Span::new("", *start..=*end).fill(t.accent_soft));
            }
            plot.line(egui_plot::Line::new("envelope", envelope).color(t.plot_accent).width(1.4));
            plot.line(egui_plot::Line::new("threshold", threshold).color(t.warning).width(1.2));
        });
}

/// Contiguous runs where the device reported chewing, in seconds relative to the newest sample.
fn chewing_bands(samples: &[SensorSample], newest: f64) -> Vec<(f64, f64)> {
    let mut bands = Vec::new();
    let mut start: Option<f64> = None;
    let mut last = 0.0;
    for sample in samples {
        let x = (sample.device_ms as f64 - newest) / 1000.0;
        match (sample.chewing, start) {
            (true, None) => start = Some(x),
            (false, Some(s)) => {
                bands.push((s, x));
                start = None;
            }
            _ => {}
        }
        last = x;
    }
    if let Some(s) = start {
        bands.push((s, last));
    }
    bands
}
