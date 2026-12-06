//! Fusion: run `fusion.analyze`, compare camera-only and jaw-confirmed bites, plot the jaw activity
//! timeline with bite markers and show the first result rows.

use crate::app::NutriGlassApp;
use crate::ui::theme::{self, Tokens};
use crate::widgets::{self, Markers, Series};
use egui::RichText;
use egui_phosphor::regular as icons;
use serde_json::Value;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(session) = super::require_session(app, ui) else {
        return;
    };
    let session_id = session.manifest.id.clone();

    super::card(ui, |ui| {
        super::heading(ui, "Fusion analysis");
        ui.horizontal(|ui| {
            widgets::row(ui, "Window", |ui| {
                ui.add(
                    egui::DragValue::new(&mut app.fusion_params.window_s)
                        .speed(0.1)
                        .range(0.1..=10.0)
                        .max_decimals(2)
                        .suffix(" s"),
                );
            });
            widgets::row(ui, "Accept", |ui| {
                ui.add(
                    egui::DragValue::new(&mut app.fusion_params.accept)
                        .speed(0.01)
                        .range(0.0..=1.0)
                        .max_decimals(2),
                );
            });
        });
        widgets::hint(
            ui,
            "A camera bite is confirmed when jaw activity inside the window crosses the accept threshold.",
        );
        ui.horizontal(|ui| {
            let running = app.jobs.fusion.running();
            let ready = app.jobs.sidecar.is_some() && !running;
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new((theme::icon(icons::PLAY_CIRCLE).size(13.0), "Run fusion analysis"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.run_fusion();
            }
            if running && ui.button((theme::icon(icons::X).size(12.0), "Cancel")).clicked() {
                app.jobs.cancel("fusion");
            }
        });
        widgets::job_progress(ui, &app.jobs.fusion);
    });

    if app.jobs.sidecar.is_none() {
        super::card(ui, |ui| {
            super::sidecar_gate(app, ui);
        });
    }

    if app.jobs.fusion.result.is_some() && app.jobs.fusion.session_id.as_deref() != Some(session_id.as_str()) {
        super::card(ui, |ui| {
            widgets::hint(ui, "A result from a different session is loaded; run again for this one.");
        });
    }

    let Some(result) = app.jobs.fusion.result_for(&session_id) else {
        return;
    };

    if let Some(summary) = result.get("summary") {
        super::card(ui, |ui| {
            super::heading(ui, "Summary");
            widgets::kv_object(ui, "fusion-summary", summary);
        });
    }

    if let Some(series) = result.get("series") {
        super::card(ui, |ui| {
            super::heading(ui, "Bite and jaw timeline");
            let jaw = widgets::series_points(series, "t", "jaw");
            let bites = markers_above(series, "bite", 0.5, 1.0);
            let confirmed = markers_above(series, "confirmed", 0.5, 1.0);
            if jaw.is_empty() && bites.is_empty() && confirmed.is_empty() {
                widgets::error_text(ui, "The result carries no timeline series.");
                return;
            }
            let lines = [Series::line("jaw activity", t.jaw, jaw)];
            let markers = [
                Markers::dots("camera bite", t.bite, bites, 3.0),
                Markers::rings("confirmed", t.success, confirmed, 5.5),
            ];
            widgets::plot(ui, "fusion-timeline", 260.0, &lines, &markers, &[]);
            widgets::hint(
                ui,
                "Bite markers sit at y=1; confirmed bites are mint rings drawn over them. The jaw line is normalised 0..1.",
            );
        });
    }

    if let Some(rows) = result.get("rows").and_then(Value::as_array) {
        super::card(ui, |ui| {
            super::heading(ui, "Rows");
            if rows.is_empty() {
                widgets::hint(ui, "The sidecar returned no rows.");
                return;
            }
            let Some(first) = rows.first().and_then(Value::as_object) else {
                widgets::hint(ui, "The first row is not an object.");
                return;
            };
            let columns: Vec<&str> = first.keys().take(8).map(String::as_str).collect();
            widgets::hint(ui, format!("{} row(s); first {} shown", rows.len(), rows.len().min(40)));
            egui::ScrollArea::both().id_salt("fusion-rows").max_height(260.0).show(ui, |ui| {
                egui::Grid::new("fusion-table").num_columns(columns.len().max(1)).striped(true).spacing([16.0, 4.0]).show(
                    ui,
                    |ui| {
                        for column in &columns {
                            ui.label(RichText::new(*column).size(10.5).color(t.text_faint));
                        }
                        ui.end_row();
                        for row in rows.iter().take(40) {
                            for column in &columns {
                                let value = row
                                    .get(*column)
                                    .map_or_else(|| "—".to_string(), widgets::json_value_string);
                                ui.label(RichText::new(value).size(10.5).color(t.text_dim));
                            }
                            ui.end_row();
                        }
                    },
                );
            });
        });
    }
}

/// Points where `key` is above `threshold`, collapsed to a fixed y (marker lane).
fn markers_above(series: &Value, key: &str, threshold: f64, y: f64) -> Vec<[f64; 2]> {
    widgets::series_points(series, "t", key)
        .into_iter()
        .filter(|point| point[1] > threshold)
        .map(|point| [point[0], y])
        .collect()
}
