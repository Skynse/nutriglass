//! The views of one session. Everything drawn here comes from the files the pipeline saved
//! (`results.rs`); each stage can be re-run with its parameters from a compact bar at the top.

use crate::app::{NutriGlassApp, ReviewView};
use crate::jobs::{Analysis, RunState};
use crate::ui::theme::{self, Tokens};
use crate::widgets::{self, Band, Markers, Series};
use egui::RichText;
use egui_phosphor::regular as icons;
use serde_json::Value;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    if app.review.results.is_none() {
        app.reload_results();
    }
    match app.review.view {
        ReviewView::Overview => overview(app, ui, &t),
        ReviewView::Signal => signal(app, ui, &t),
        ReviewView::Vision => vision(app, ui, &t),
        ReviewView::Fusion => fusion(app, ui, &t),
        ReviewView::Behavior => behavior(app, ui, &t),
    }
}

// --- overview ---------------------------------------------------------------------------------

fn overview(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let Some(session) = app.selected.clone() else {
        return;
    };
    let m = &session.manifest;

    widgets::section(ui, "Results", |ui| {
        let metrics = app.review.results.as_ref().and_then(|r| r.metrics.clone());
        match metrics {
            Some(metrics) => result_figures(ui, &metrics),
            None => widgets::hint(ui, "Not analyzed yet. Press Analyze to run the pipeline on this session."),
        }
    });

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::section(ui, "Participant & notes", |ui| {
            let width = ui.available_width() - 90.0;
            let mut changed = false;
            widgets::form(ui, "review-notes", |ui| {
                widgets::form_label(ui, "Participant");
                changed |= ui.add(egui::TextEdit::singleline(&mut app.review.participant).desired_width(width)).changed();
                ui.end_row();
                widgets::form_label(ui, "Condition");
                changed |= ui.add(egui::TextEdit::singleline(&mut app.review.condition).desired_width(width)).changed();
                ui.end_row();
                widgets::form_label(ui, "Notes");
                changed |= ui
                    .add(egui::TextEdit::multiline(&mut app.review.notes).desired_rows(4).desired_width(width))
                    .changed();
                ui.end_row();
            });
            app.review.dirty |= changed;
            if app.review.dirty {
                ui.horizontal(|ui| {
                    ui.add_space(90.0);
                    if ui.add(egui::Button::new("Save").fill(t.accent_soft)).clicked() {
                        app.save_session_notes();
                    }
                    if ui.button("Revert").clicked() {
                        if let Some(selected) = &app.selected {
                            app.review.participant = selected.manifest.participant.clone();
                            app.review.condition = selected.manifest.condition.clone();
                            app.review.notes = selected.manifest.notes.clone();
                        }
                        app.review.dirty = false;
                    }
                    ui.label(RichText::new("unsaved").size(10.5).color(t.warning));
                });
            }
        });
        widgets::section(ui, "Recording", |ui| {
            widgets::kv_table(ui, "review-recording", [
                ("Started", widgets::fmt_started(&m.started_at)),
                ("Duration", widgets::fmt_duration(m.duration_s)),
                ("Jaw samples", format!("{} at {:.0} Hz", m.samples, m.sensor_rate_hz)),
                ("Camera frames", format!("{} at {:.1} fps", m.frames, m.camera_fps)),
                ("Device", format!("{} · fw {}", super::or_dash(&m.device_ip), super::or_dash(&m.firmware))),
                ("Source", m.source.clone()),
            ]);
            ui.add_space(4.0);
            widgets::path_label(ui, &session.path);
            if !crate::app::session_has_sensor_data(&session) {
                widgets::warning_text(ui, "sensor.csv is empty: the jaw-signal stages have nothing to analyze.");
            }
        });
        let ui = &mut cols[1];
        widgets::section(ui, "First frame", |ui| {
            let Some(preview) = app.sessions.preview.clone() else {
                widgets::hint(ui, "No camera frames were recorded.");
                return;
            };
            match app.images.texture(ui.ctx(), &preview) {
                Some(texture) => {
                    let width = ui.available_width();
                    widgets::fitted_image(ui, &texture, egui::vec2(width, 240.0));
                }
                None => widgets::warning_text(ui, app.images.error(&preview).unwrap_or("Cannot decode the frame.").to_string()),
            }
        });
        let ui = &mut cols[1];
        widgets::section(ui, "Markers", |ui| {
            let Some(results) = &app.review.results else {
                return;
            };
            if results.markers.is_empty() {
                widgets::hint(ui, "No markers were placed during this recording.");
                return;
            }
            egui::Grid::new("review-markers").num_columns(2).spacing([16.0, 3.0]).show(ui, |ui| {
                for marker in &results.markers {
                    ui.label(
                        RichText::new(widgets::fmt_seconds(results.marker_x(marker)))
                            .monospace()
                            .size(11.5)
                            .color(t.text_dim),
                    );
                    ui.label(&marker.label);
                    ui.end_row();
                }
            });
        });
    });
}

/// The headline numbers from `metrics.json`, two rows of four.
fn result_figures(ui: &mut egui::Ui, metrics: &Value) {
    let num = |key: &str| metrics.get(key).and_then(Value::as_f64);
    let dur = |key: &str| num(key).map_or("—".to_string(), widgets::fmt_seconds);
    let pct = |v: Option<f64>| v.map_or("—".to_string(), |v| format!("{:.0} %", v * 100.0));
    let plain = |v: Option<f64>, unit: &str| v.map_or("—".to_string(), |v| format!("{}{unit}", widgets::fmt_number(v)));
    let consumed = metrics.get("plate").and_then(|p| p.get("consumed_fraction")).and_then(Value::as_f64);
    widgets::readout_row(ui, &[
        (match metrics.get("duration_source").and_then(Value::as_str) {
            Some("confirmed_bite_span") => "Confirmed bite span",
            Some("chewing_bout_span") => "Chewing bout span",
            _ => "Meal duration",
        }, dur("meal_duration_s"), None),
        ("Meal start", dur("meal_start_s"), None),
        ("Meal end", dur("meal_end_s"), None),
        ("Plate consumed", pct(consumed), None),
    ]);
    ui.add_space(10.0);
    widgets::readout_row(ui, &[
        ("Chews", plain(num("chews_total"), ""), None),
        ("Chew rate", plain(num("chew_rate_cpm"), " /min"), None),
        ("Time chewing", pct(num("chewing_fraction")), None),
        ("Bites (confirmed)", plain(num("bites_fused"), ""), None),
    ]);
}

// --- stage views ------------------------------------------------------------------------------

/// The parameter bar of a stage: the caller's controls, then Re-run / Cancel and the job state.
fn stage_bar(
    ui: &mut egui::Ui,
    t: &Tokens,
    job: &Analysis,
    session_id: &str,
    ready: bool,
    controls: impl FnOnce(&mut egui::Ui),
) -> StageAction {
    let mut action = StageAction::None;
    egui::Frame::new()
        .fill(t.chrome)
        .stroke(egui::Stroke::new(1.0, t.separator))
        .corner_radius(t.radius)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Parameters").size(10.5).color(t.text_faint));
                ui.add_space(6.0);
                controls(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if job.running() {
                        if ui.button("Cancel").clicked() {
                            action = StageAction::Cancel;
                        }
                        ui.add(
                            egui::ProgressBar::new((job.progress / 100.0).clamp(0.0, 1.0))
                                .desired_width(160.0)
                                .text(RichText::new(format!("{:.0}s", job.elapsed_s())).size(10.5)),
                        );
                    } else {
                        if ui
                            .add_enabled(ready, egui::Button::new((theme::icon(icons::ARROW_CLOCKWISE).size(12.0), "Re-run stage")))
                            .on_disabled_hover_text("The analysis backend is busy or unavailable")
                            .clicked()
                        {
                            action = StageAction::Run;
                        }
                        match job.state {
                            RunState::Error => {
                                let error = job.error.clone().unwrap_or_default();
                                ui.label(RichText::new("failed").size(11.0).color(t.danger)).on_hover_text(error);
                            }
                            RunState::Ok if job.session_id.as_deref() == Some(session_id) => {
                                ui.label(
                                    RichText::new(format!("updated in {:.1}s", job.elapsed_s())).size(11.0).color(t.text_faint),
                                );
                            }
                            _ => {}
                        }
                    }
                });
            });
        });
    ui.add_space(14.0);
    action
}

enum StageAction {
    None,
    Run,
    Cancel,
}

fn ready(app: &NutriGlassApp) -> bool {
    app.jobs.sidecar.is_some() && !app.jobs.any_running()
}

fn session_id(app: &NutriGlassApp) -> String {
    app.selected.as_ref().map(|s| s.manifest.id.clone()).unwrap_or_default()
}

fn signal(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let id = session_id(app);
    let ok = ready(app);
    let action = stage_bar(ui, t, &app.jobs.signal, &id, ok, |ui| {
        ui.label("Peak prominence");
        ui.add(egui::DragValue::new(&mut app.signal_params.prominence).speed(0.1).range(0.0..=50.0).max_decimals(2).suffix(" mV"))
            .on_hover_text("Raise to ignore small jaw movements; lower for soft foods.");
    });
    match action {
        StageAction::Run => app.run_signal(),
        StageAction::Cancel => app.jobs.cancel("signal"),
        StageAction::None => {}
    }
    let Some(results) = &app.review.results else {
        return;
    };
    let Some(trace) = &results.signal else {
        widgets::hint(ui, "No saved jaw-signal analysis. Press Analyze, or Re-run stage.");
        return;
    };
    widgets::section(ui, "Jaw envelope with detected chewing", |ui| {
        let series = [
            Series::line("envelope", t.plot_accent, trace.points(&trace.envelope)),
            Series::line("threshold", t.warning, trace.points(&trace.threshold)),
            Series::line("noise floor", t.plot_muted, trace.points(&trace.noise)),
        ];
        let bands: Vec<Band> =
            trace.runs.iter().map(|(start, end)| Band { start: *start, end: *end, color: t.accent_soft }).collect();
        widgets::plot(ui, "review-signal", 300.0, &series, &[], &bands, &results.rules(t));
        plot_caption(ui, t, "Shaded: chewing runs. Dashed: your markers (amber) and the detected meal start/end (grey).");
    });
    widgets::section(ui, "Band-passed signal", |ui| {
        let series = [Series::line("filtered", t.plot_secondary, trace.points(&trace.filtered))];
        widgets::plot(ui, "review-filtered", 160.0, &series, &[], &[], &[]);
    });
    if let Some(summary) = &results.signal_summary {
        widgets::section(ui, "Summary", |ui| summary_table(ui, "signal", summary));
    }
}

fn vision(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let id = session_id(app);
    let ok = ready(app);
    let action = stage_bar(ui, t, &app.jobs.vision, &id, ok, |ui| {
        ui.label("Every");
        ui.add(egui::DragValue::new(&mut app.vision_params.stride).range(1..=120).suffix(" frames"));
        ui.label("max");
        ui.add(egui::DragValue::new(&mut app.vision_params.max_frames).range(1..=5000));
        ui.label("confidence");
        ui.add(egui::DragValue::new(&mut app.vision_params.conf).speed(0.01).range(0.05..=0.95).max_decimals(2));
        ui.checkbox(&mut app.vision_params.annotate, "annotated frames");
    });
    match action {
        StageAction::Run => app.run_vision(),
        StageAction::Cancel => app.jobs.cancel("vision"),
        StageAction::None => {}
    }
    model_line(app, ui, t);
    let Some(results) = &app.review.results else {
        return;
    };
    let Some(summary) = &results.vision_summary else {
        widgets::hint(ui, "No saved vision analysis. Press Analyze, or Re-run stage.");
        return;
    };
    if summary.get("cancelled").and_then(Value::as_bool) == Some(true) {
        widgets::warning_text(ui, "The saved vision run was cancelled before it finished; its numbers are partial.");
        ui.add_space(8.0);
    }
    widgets::section(ui, "Summary", |ui| summary_table(ui, "vision", summary));
    let annotated = results.annotated.clone();
    widgets::section(ui, &format!("Annotated frames · {}", annotated.len()), |ui| {
        if annotated.is_empty() {
            widgets::hint(ui, "None saved. Enable “annotated frames” and re-run the stage.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            for path in annotated.iter().take(60) {
                if let Some(texture) = app.images.texture(ui.ctx(), path) {
                    let size = texture.size_vec2();
                    let shown = size * (120.0 / size.y.max(1.0));
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
                    ui.add(egui::Image::new(&texture).fit_to_exact_size(shown).corner_radius(t.radius_sm))
                        .on_hover_text(name);
                }
            }
        });
        if annotated.len() > 60 {
            widgets::hint(ui, format!("Showing 60 of {}. All are in pipeline/annotated/.", annotated.len()));
        }
    });
}

/// One line on whether the vision models are importable, from the sidecar's probe.
fn model_line(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let Some(probe) = app.jobs.probe.result.clone() else {
        return;
    };
    let flag = |key: &str| probe.get(key).and_then(Value::as_bool).unwrap_or(false);
    let missing: Vec<&str> = [("ultralytics", "YOLO"), ("mediapipe", "MediaPipe"), ("yolo_exists", "YOLO weights")]
        .iter()
        .filter(|(key, _)| !flag(key))
        .map(|(_, label)| *label)
        .collect();
    if !missing.is_empty() {
        widgets::warning_text(
            ui,
            format!("Missing: {}. Vision results will be incomplete. Details on the Device page.", missing.join(", ")),
        );
        ui.add_space(8.0);
    }
    let _ = t;
}

fn fusion(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let id = session_id(app);
    let ok = ready(app);
    let action = stage_bar(ui, t, &app.jobs.fusion, &id, ok, |ui| {
        ui.label("Window");
        ui.add(egui::DragValue::new(&mut app.fusion_params.window_s).speed(0.1).range(0.1..=10.0).max_decimals(2).suffix(" s"))
            .on_hover_text("Jaw activity is examined this long before and after each camera bite.");
        ui.label("accept at");
        ui.add(egui::DragValue::new(&mut app.fusion_params.accept).speed(0.01).range(0.0..=1.0).max_decimals(2))
            .on_hover_text("A bite is confirmed when chewing in the window reaches this fraction.");
    });
    match action {
        StageAction::Run => app.run_fusion(),
        StageAction::Cancel => app.jobs.cancel("fusion"),
        StageAction::None => {}
    }
    let Some(results) = &app.review.results else {
        return;
    };
    let Some(summary) = &results.fusion_summary else {
        widgets::hint(ui, "No saved fusion analysis. It needs the signal and vision stages first.");
        return;
    };
    widgets::section(ui, "Camera bites against jaw activity", |ui| {
        let Some(trace) = &results.signal else {
            widgets::hint(ui, "No jaw signal saved to plot against.");
            return;
        };
        let top = trace.max_envelope() * 1.08;
        let at = |confirmed: Option<bool>| -> Vec<[f64; 2]> {
            results.fusion.iter().filter(|b| confirmed.is_none_or(|c| b.confirmed == c)).map(|b| [b.t, top]).collect()
        };
        let series = [Series::line("envelope", t.plot_accent, trace.points(&trace.envelope))];
        let markers = [
            Markers::dots("camera bite (unconfirmed)", t.bite, at(Some(false)), 3.5),
            Markers::dots("confirmed bite", t.success, at(Some(true)), 4.5),
        ];
        let bands: Vec<Band> =
            trace.runs.iter().map(|(start, end)| Band { start: *start, end: *end, color: t.accent_soft }).collect();
        widgets::plot(ui, "review-fusion", 280.0, &series, &markers, &bands, &results.rules(t));
        if results.fusion.is_empty() {
            plot_caption(ui, t, "The camera found no bite candidates in this session.");
        } else {
            plot_caption(ui, t, "Bites are drawn above the envelope; green ones were confirmed by chewing.");
        }
    });
    widgets::section(ui, "Summary", |ui| summary_table(ui, "fusion", summary));
}

fn behavior(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let id = session_id(app);
    let ok = ready(app);
    let action = stage_bar(ui, t, &app.jobs.behavior, &id, ok, |ui| {
        ui.label(RichText::new("none").color(t.text_faint));
    });
    match action {
        StageAction::Run => app.run_behavior(),
        StageAction::Cancel => app.jobs.cancel("behavior"),
        StageAction::None => {}
    }
    let Some(results) = &app.review.results else {
        return;
    };
    let Some(metrics) = results.metrics.clone() else {
        widgets::hint(ui, "No saved behavior metrics. Press Analyze.");
        return;
    };
    let plots = results.plots.clone();
    widgets::section(ui, "Metrics", |ui| summary_table(ui, "behavior", &metrics));
    if plots.is_empty() {
        return;
    }
    widgets::section(ui, "Plots", |ui| {
        for pair in plots.chunks(2) {
            ui.columns(2, |cols| {
                for (col, (label, path)) in cols.iter_mut().zip(pair) {
                    col.label(RichText::new(*label).size(11.0).color(t.text_dim));
                    match app.images.texture(col.ctx(), path) {
                        Some(texture) => {
                            let width = col.available_width();
                            widgets::fitted_image(col, &texture, egui::vec2(width, 400.0));
                        }
                        None => widgets::warning_text(col, app.images.error(path).unwrap_or("Cannot decode the plot.").to_string()),
                    }
                }
            });
            ui.add_space(10.0);
        }
    });
}

// --- tables -----------------------------------------------------------------------------------

fn plot_caption(ui: &mut egui::Ui, t: &Tokens, text: &str) {
    ui.label(RichText::new(text).size(10.5).color(t.text_faint));
}

/// A summary JSON as a two-column key/value table. File paths and bookkeeping keys are left out;
/// nested objects are flattened one level (`plate · start fill`).
fn summary_table(ui: &mut egui::Ui, id: &str, value: &Value) {
    let rows = summary_rows(value);
    if rows.is_empty() {
        widgets::hint(ui, "Nothing to show.");
        return;
    }
    let half = rows.len().div_ceil(2);
    ui.columns(2, |cols| {
        widgets::kv_table(&mut cols[0], &format!("{id}-a"), rows[..half].iter().cloned());
        widgets::kv_table(&mut cols[1], &format!("{id}-b"), rows[half..].iter().cloned());
    });
}

fn summary_rows(value: &Value) -> Vec<(String, String)> {
    let Some(map) = value.as_object() else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for (key, value) in map {
        if skip_key(key) {
            continue;
        }
        match value {
            Value::Object(inner) => {
                for (sub, v) in inner {
                    if !skip_key(sub) && !v.is_object() && !v.is_array() {
                        rows.push((format!("{} · {}", pretty(key), pretty(sub).to_lowercase()), cell(sub, v)));
                    }
                }
            }
            Value::Array(items) if items.iter().all(Value::is_number) && !items.is_empty() => {
                rows.push((pretty(key), widgets::json_value_string(value)));
            }
            Value::Array(_) => {}
            other => rows.push((pretty(key), cell(key, other))),
        }
    }
    rows
}

fn skip_key(key: &str) -> bool {
    matches!(key, "session" | "path" | "plots" | "notes") || key.ends_with("_csv") || key.ends_with("_json")
}

/// Formats a value using its key's unit suffix.
fn cell(key: &str, value: &Value) -> String {
    match value.as_f64() {
        Some(v) if key.ends_with("_s") => format!("{} s", widgets::fmt_number(v)),
        Some(v) if key.ends_with("_cpm") => format!("{} /min", widgets::fmt_number(v)),
        Some(v) if key.ends_with("_hz") => format!("{} Hz", widgets::fmt_number(v)),
        Some(v) if key.ends_with("fraction") => format!("{:.1} %", v * 100.0),
        _ => match value {
            Value::Bool(true) => "yes".to_string(),
            Value::Bool(false) => "no".to_string(),
            other => widgets::json_value_string(other),
        },
    }
}

fn pretty(key: &str) -> String {
    let trimmed = key.trim_end_matches("_s").trim_end_matches("_cpm").trim_end_matches("_hz");
    let spaced = trimmed.replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => spaced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summary_rows_drop_paths_and_flatten_objects() {
        let rows = summary_rows(&json!({
            "session": "x",
            "duration_s": 12.5,
            "signal_csv": "/tmp/a.csv",
            "chewing_fraction": 0.5,
            "plate": {"start_fill": 1.0},
            "annotated": ["/a.jpg"],
        }));
        assert_eq!(rows, vec![
            ("Duration".to_string(), "12.50 s".to_string()),
            ("Chewing fraction".to_string(), "50.0 %".to_string()),
            ("Plate · start fill".to_string(), "1".to_string()),
        ]);
    }
}
