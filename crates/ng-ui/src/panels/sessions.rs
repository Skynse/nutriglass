//! Sessions: scan `sessions/` on a worker thread, list manifests newest first and show the selected
//! session's manifest plus its first recorded frame.

use crate::app::{NutriGlassApp, SessionEntry, sessions_dir};
use crate::ui::theme::Tokens;
use crate::widgets;
use egui::RichText;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    super::card(ui, |ui| {
        super::heading(ui, "Sessions on disk");
        ui.horizontal(|ui| {
            if ui
                .button((crate::ui::theme::icon(egui_phosphor::regular::ARROW_CLOCKWISE).size(13.0), "Refresh"))
                .clicked()
            {
                app.refresh_sessions();
            }
            if app.sessions.loading {
                ui.spinner();
                ui.label(RichText::new("scanning…").size(10.5).color(t.text_faint));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("{} session(s)", app.sessions.entries.len()))
                        .size(10.5)
                        .color(t.text_faint),
                );
            });
        });
        widgets::path_label(ui, &sessions_dir());
        if let Some(error) = app.sessions.error.clone() {
            widgets::error_text(ui, error);
        }
    });

    if app.sessions.entries.is_empty() {
        if !app.sessions.loading {
            widgets::hint(ui, "No sessions found. Record one from the Device tab.");
        }
        return;
    }

    let selected_id = app.selected.as_ref().map(|session| session.manifest.id.clone());
    let mut clicked: Option<SessionEntry> = None;
    super::card(ui, |ui| {
        super::heading(ui, "Recorded sessions");
        egui::Grid::new("sessions-table").num_columns(6).striped(true).spacing([18.0, 4.0]).show(ui, |ui| {
            for header in ["Session", "Started", "Source", "Samples", "Frames", "Duration"] {
                ui.label(RichText::new(header).size(10.5).color(t.text_faint));
            }
            ui.end_row();
            for entry in &app.sessions.entries {
                let manifest = &entry.session.manifest;
                let is_selected = selected_id.as_deref() == Some(manifest.id.as_str());
                if ui.selectable_label(is_selected, &manifest.id).clicked() {
                    clicked = Some(entry.clone());
                }
                ui.label(RichText::new(widgets::fmt_started(&manifest.started_at)).size(11.0).color(t.text_dim));
                ui.label(RichText::new(&manifest.source).size(11.0).color(t.text_dim));
                ui.label(RichText::new(manifest.samples.to_string()).size(11.0).color(t.text_dim));
                ui.label(RichText::new(manifest.frames.to_string()).size(11.0).color(t.text_dim));
                ui.label(RichText::new(widgets::fmt_duration(manifest.duration_s)).size(11.0).color(t.text_dim));
                ui.end_row();
            }
        });
        widgets::hint(ui, "Newest first. Select a row to drive the Signals, Vision, Fusion, Behavior and Pipeline tabs.");
    });
    if let Some(entry) = clicked {
        app.select_session(entry);
    }

    let Some(selected) = app.selected.clone() else {
        return;
    };
    super::card(ui, |ui| {
        super::heading(ui, "Session detail");
        let manifest = &selected.manifest;
        widgets::kv_table(ui, "session-manifest", [
            ("Session", manifest.id.clone()),
            ("Started", widgets::fmt_started(&manifest.started_at)),
            (
                "Finished",
                manifest.finished_at.as_deref().map(widgets::fmt_started).unwrap_or_else(|| "—".to_string()),
            ),
            ("Source", manifest.source.clone()),
            ("Device IP", super::or_dash(&manifest.device_ip)),
            ("Firmware", super::or_dash(&manifest.firmware)),
            ("Sensor rate", format!("{:.1} Hz", manifest.sensor_rate_hz)),
            ("Camera FPS", format!("{:.1}", manifest.camera_fps)),
            ("Samples", manifest.samples.to_string()),
            ("Frames", manifest.frames.to_string()),
            ("Duration", widgets::fmt_duration(manifest.duration_s)),
            ("Schema", manifest.schema.to_string()),
        ]);
        widgets::path_label(ui, &selected.path);
        ui.add_space(4.0);
        if let Some(preview) = app.sessions.preview.clone() {
            if let Some(texture) = app.images.texture(ui.ctx(), &preview) {
                let width = ui.available_width().clamp(160.0, 520.0);
                let size = texture.size_vec2();
                let height = width * size.y / size.x.max(1.0);
                ui.add(
                    egui::Image::new(&texture)
                        .fit_to_exact_size(egui::vec2(width, height))
                        .corner_radius(t.radius),
                );
                widgets::path_label(ui, &preview);
            } else {
                let error = app.images.error(&preview).map(str::to_string);
                widgets::warning_text(
                    ui,
                    error.unwrap_or_else(|| "The first frame could not be decoded.".to_string()),
                );
            }
        } else {
            widgets::hint(ui, "This session has no recorded frames.");
        }
        if !crate::app::session_has_sensor_data(&selected) {
            widgets::warning_text(ui, "sensor.csv is missing or empty; signal analysis will not have data.");
        }
    });
}
