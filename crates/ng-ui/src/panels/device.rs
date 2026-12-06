//! Device: the HTTP link, the `/status` readout, the live JPEG preview, the last 60 s of jaw signal
//! and the session recorder.

use crate::app::NutriGlassApp;
use crate::ui::theme::{self, Tokens};
use crate::widgets::{self, Series};
use egui::RichText;
use egui_phosphor::regular as icons;
use ng_core::SensorSample;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    link_card(app, ui, &t);
    status_card(app, ui);
    preview_card(app, ui, &t);
    signal_card(app, ui, &t);
    recording_card(app, ui, &t);
}

fn link_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "Device link");
        ui.horizontal(|ui| {
            ui.label(RichText::new("Host / IP").color(t.text_dim));
            let editable = app.device.recording.is_none();
            ui.add_enabled(
                editable,
                egui::TextEdit::singleline(&mut app.device.host)
                    .hint_text("192.168.1.50")
                    .desired_width(180.0),
            );
            if app.device.live.is_some() {
                if ui.button("Disconnect").clicked() {
                    app.disconnect_device();
                }
                widgets::status_dot(ui, t.success, "streaming", "The frame, sensor and status pollers are running");
            } else if ui
                .add_enabled(
                    !app.device.stopping,
                    egui::Button::new((theme::icon(icons::PLUGS_CONNECTED), "Connect"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.connect_device();
            }
            if app.device.stopping {
                ui.spinner();
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Capture FPS").color(t.text_dim));
            let fps = ui.add(
                egui::DragValue::new(&mut app.cfg.camera_fps).speed(0.1).range(0.5..=30.0).max_decimals(1),
            );
            ui.label(RichText::new("Sensor poll Hz").color(t.text_dim));
            let hz = ui.add(
                egui::DragValue::new(&mut app.cfg.sensor_poll_hz).speed(0.2).range(1.0..=50.0).max_decimals(1),
            );
            if fps.changed() || hz.changed() {
                app.save_config();
            }
        });
        if app.device.recording.is_some() {
            widgets::hint(ui, "The host is locked while a session is recording; rate changes apply to the next run.");
        }
        if let Some(error) = app.device.last_error.clone() {
            widgets::warning_text(ui, format!("device: {error}"));
        }
        if app.device.live.is_none() && app.device.last_error.is_none() {
            widgets::hint(
                ui,
                "Connect to start the pollers; Record writes sensor.csv, events.csv and frames/ to a session.",
            );
        }
    });
}

fn status_card(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    super::card(ui, |ui| {
        super::heading(ui, "Device status");
        let Some(status) = app.device.last_status.clone() else {
            if app.device.live.is_some() {
                widgets::hint(ui, "Connected; waiting for the first /status payload…");
            } else {
                widgets::hint(ui, "No /status payload yet — connect to the device.");
            }
            return;
        };
        widgets::kv_table(ui, "device-status", [
            ("Firmware", status.fw.clone()),
            ("Protocol", status.proto.to_string()),
            ("IP", or_dash(&status.ip)),
            ("RSSI", format!("{} dBm", status.rssi)),
            ("Uptime", widgets::fmt_uptime(status.uptime_ms)),
            ("Sensor rate", format!("{:.1} Hz", status.sensor_hz)),
            ("Camera", or_dash(&status.camera)),
            ("Chewing", (if status.chewing { "yes" } else { "no" }).to_string()),
            ("Chews", status.chews.to_string()),
            ("Chew rate", format!("{:.1} cpm", status.rate_cpm)),
            ("Frames", status.frames.to_string()),
            ("Free heap", widgets::fmt_bytes(u64::from(status.heap))),
            ("PSRAM free", widgets::fmt_bytes(u64::from(status.psram_free))),
        ]);
        if app.device.live.is_none() {
            widgets::hint(ui, "Last known values — the status poller is not running.");
        }
    });
}

fn preview_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "Camera preview");
        let frame = app.device.latest_frame.as_ref().map(|(seq, jpeg)| (*seq, jpeg.as_slice()));
        let texture = frame.and_then(|(seq, jpeg)| app.images.live(ui.ctx(), seq, jpeg));
        match texture {
            Some(texture) => {
                let width = ui.available_width().clamp(180.0, 700.0);
                let size = texture.size_vec2();
                let height = width * size.y / size.x.max(1.0);
                ui.add(
                    egui::Image::new(&texture)
                        .fit_to_exact_size(egui::vec2(width, height))
                        .corner_radius(t.radius),
                );
            }
            None => {
                if let Some(error) = app.images.live_error().map(str::to_string) {
                    widgets::error_text(ui, format!("frame decode: {error}"));
                } else {
                    placeholder(ui, t, "Waiting for the first /capture frame…");
                }
            }
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("FPS {:.1}", app.device.fps)).size(10.5).color(t.text_dim));
            if let Some((seq, jpeg)) = &app.device.latest_frame {
                ui.label(RichText::new(format!("·  frame {seq}  ·  {} KiB", jpeg.len() / 1024)).size(10.5).color(t.text_faint));
            }
        });
    });
}

fn signal_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "Jaw signal");
        let samples = &app.device.samples;
        if samples.is_empty() {
            widgets::hint(ui, "No sensor samples yet — connect and wait for /sensor.");
            return;
        }
        let newest = samples.last().map_or(0.0, |sample| sample.device_ms as f64);
        let window = 60.0;
        let envelope: Vec<[f64; 2]> = samples
            .iter()
            .map(|sample| [(sample.device_ms as f64 - newest) / 1000.0, f64::from(sample.envelope)])
            .collect();
        let threshold: Vec<[f64; 2]> = samples
            .iter()
            .map(|sample| [(sample.device_ms as f64 - newest) / 1000.0, f64::from(sample.threshold)])
            .collect();
        let series = [
            Series::line("envelope", t.plot_accent, envelope),
            Series::line("threshold", t.warning, threshold),
        ];
        widgets::plot_series(ui, "device-signal", 190.0, &series, &[]);
        chewing_strip(ui, samples, t);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{:.0} s window · {} samples · chewing strip", window, samples.len()))
                    .size(10.5)
                    .color(t.text_faint),
            );
        });
    });
}

fn recording_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "Recording");
        let recording = app.device.recording.clone();
        if let Some(recording) = recording {
            ui.horizontal(|ui| {
                widgets::dot(ui, t.danger);
                ui.label(RichText::new("REC").color(t.danger).font(theme::semibold(11.0)));
                ui.label(RichText::new(&recording.id).monospace().color(t.text));
                ui.label(
                    RichText::new(format!(
                        "·  {}",
                        widgets::fmt_duration(recording.started.elapsed().as_secs_f32())
                    ))
                    .size(11.0)
                    .color(t.text_dim),
                );
            });
            widgets::path_label(ui, &recording.root);
            if app.device.stopping {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new("flushing sensor, events and frames…").size(11.0).color(t.text_dim),
                    );
                });
            } else if ui
                .button((theme::icon(icons::STOP_CIRCLE).size(13.0), "Stop recording"))
                .clicked()
            {
                app.stop_recording();
            }
        } else {
            let can_record = !app.device.host.trim().is_empty();
            if ui
                .add_enabled(
                    can_record,
                    egui::Button::new((theme::icon(icons::RECORD).size(13.0), "Start recording"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.start_recording();
            }
            widgets::hint(
                ui,
                "Creates sessions/<id>/ with sensor.csv, events.csv, frames.csv, frames/ and pipeline/.",
            );
            if let Some(finished) = app.device.finished.clone() {
                ui.separator();
                ui.horizontal(|ui| {
                    widgets::dot(ui, t.success);
                    ui.label(
                        RichText::new(format!("Saved {}", finished.id))
                            .color(t.accent_text)
                            .font(theme::semibold(11.5)),
                    );
                    ui.label(
                        RichText::new(widgets::fmt_duration(finished.duration_s))
                            .size(10.5)
                            .color(t.text_dim),
                    );
                });
                widgets::path_label(ui, &finished.path);
                if ui.button("Refresh sessions").clicked() {
                    app.refresh_sessions();
                }
            }
        }
    });
}

fn chewing_strip(ui: &mut egui::Ui, samples: &[SensorSample], t: &Tokens) {
    let width = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 9.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, egui::CornerRadius::same(3), t.field);
    let Some(newest) = samples.last().map(|sample| sample.device_ms) else {
        return;
    };
    let window_ms = 60_000_u64;
    let start = newest.saturating_sub(window_ms);
    let columns = width.max(1.0) as usize;
    let mut chewing = vec![false; columns];
    for sample in samples {
        if sample.chewing && sample.device_ms >= start {
            let offset = sample.device_ms - start;
            let column = (offset as f64 / window_ms as f64 * columns as f64) as usize;
            if column < columns {
                chewing[column] = true;
            }
        }
    }
    let column_width = width / columns as f32;
    for (column, active) in chewing.iter().enumerate() {
        if *active {
            let x = rect.left() + column as f32 * column_width;
            painter.rect_filled(
                egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(column_width.max(1.0), rect.height())),
                egui::CornerRadius::ZERO,
                t.accent,
            );
        }
    }
}

fn placeholder(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    egui::Frame::new()
        .fill(t.field)
        .stroke(egui::Stroke::new(1.0, t.field_border))
        .corner_radius(t.radius)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            ui.set_min_height(110.0);
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(text).color(t.text_faint));
            });
        });
}

fn or_dash(value: &str) -> String {
    if value.is_empty() { "—".to_string() } else { value.to_string() }
}
