//! Vision: run `vision.analyze`, report the model probe (so missing ultralytics/mediapipe is
//! obvious), show the summary and browse the returned annotated frames as thumbnails.

use crate::app::NutriGlassApp;
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui::RichText;
use egui_phosphor::regular as icons;
use serde_json::Value;
use std::path::PathBuf;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(session) = super::require_session(app, ui) else {
        return;
    };
    let session_id = session.manifest.id.clone();

    models_card(app, ui, &t);
    if app.jobs.sidecar.is_none() {
        super::card(ui, |ui| {
            super::sidecar_gate(app, ui);
        });
    }

    super::card(ui, |ui| {
        super::heading(ui, "Vision analysis");
        ui.horizontal(|ui| {
            widgets::row(ui, "Stride", |ui| {
                ui.add(egui::DragValue::new(&mut app.vision_params.stride).range(1..=120));
            });
            widgets::row(ui, "Max frames", |ui| {
                ui.add(egui::DragValue::new(&mut app.vision_params.max_frames).range(1..=5000));
            });
        });
        ui.horizontal(|ui| {
            widgets::row(ui, "Confidence", |ui| {
                ui.add(
                    egui::DragValue::new(&mut app.vision_params.conf)
                        .speed(0.01)
                        .range(0.05..=0.95)
                        .max_decimals(2),
                );
            });
            ui.checkbox(&mut app.vision_params.yolo, "YOLO food/plate");
            ui.checkbox(&mut app.vision_params.annotate, "Write annotated frames");
        });
        widgets::hint(
            ui,
            "Stride skips frames; max_frames caps the work per run. Annotated frames land in sessions/<id>/pipeline/.",
        );
        ui.horizontal(|ui| {
            let running = app.jobs.vision.running();
            let ready = app.jobs.sidecar.is_some() && !running;
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new((theme::icon(icons::PLAY_CIRCLE).size(13.0), "Run vision analysis"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.run_vision();
            }
            if running && ui.button((theme::icon(icons::X).size(12.0), "Cancel")).clicked() {
                app.jobs.cancel("vision");
            }
        });
        widgets::job_progress(ui, &app.jobs.vision);
    });

    if app.jobs.vision.result.is_some() && app.jobs.vision.session_id.as_deref() != Some(session_id.as_str()) {
        super::card(ui, |ui| {
            widgets::hint(ui, "A result from a different session is loaded; run again for this one.");
        });
    }

    let result = app.jobs.vision.result_for(&session_id);
    let summary = result.and_then(|result| result.get("summary")).cloned();
    let detection_count = result
        .and_then(|result| result.get("detections"))
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let preview = result
        .and_then(|result| result.get("preview"))
        .and_then(Value::as_str)
        .map(PathBuf::from);
    let Some(summary) = summary else {
        return;
    };

    let annotated: Vec<PathBuf> = summary
        .get("annotated")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).map(PathBuf::from).collect())
        .unwrap_or_default();

    super::card(ui, |ui| {
        super::heading(ui, "Summary");
        widgets::kv_table(ui, "vision-summary", [
            ("Frames processed", summary_field(&summary, "frames_processed")),
            ("Bites", summary_field(&summary, "bites")),
            ("Hands seen", summary_field(&summary, "hands_seen")),
            ("Food frames", summary_field(&summary, "food_frames")),
            ("Annotated frames", annotated.len().to_string()),
            ("Detections", detection_count.to_string()),
        ]);
        if let Some(path) = summary.get("detections_csv").and_then(Value::as_str) {
            ui.add_space(4.0);
            ui.label(RichText::new("Detections CSV").size(10.5).color(t.text_faint));
            widgets::path_label(ui, std::path::Path::new(path));
        }
        if let Some(path) = summary.get("summary_json").and_then(Value::as_str) {
            ui.label(RichText::new("Summary JSON").size(10.5).color(t.text_faint));
            widgets::path_label(ui, std::path::Path::new(path));
        }
    });

    if let Some(preview) = preview {
        super::card(ui, |ui| {
            super::heading(ui, "Preview frame");
            if let Some(texture) = app.images.texture(ui.ctx(), &preview) {
                let width = ui.available_width().clamp(160.0, 700.0);
                let size = texture.size_vec2();
                let height = width * size.y / size.x.max(1.0);
                ui.add(
                    egui::Image::new(&texture)
                        .fit_to_exact_size(egui::vec2(width, height))
                        .corner_radius(t.radius),
                );
            } else {
                let error = app.images.error(&preview).map(str::to_string);
                widgets::warning_text(ui, error.unwrap_or_else(|| "Preview could not be decoded.".into()));
            }
            widgets::path_label(ui, &preview);
        });
    }

    if !annotated.is_empty() {
        super::card(ui, |ui| {
            super::heading(ui, "Annotated frames");
            widgets::hint(ui, format!("{} frame(s), scroll sideways to browse", annotated.len()));
            egui::ScrollArea::horizontal().id_salt("vision-thumbnails").max_height(230.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for path in annotated.iter().take(24) {
                        ui.vertical(|ui| {
                            if let Some(texture) = app.images.texture(ui.ctx(), path) {
                                let size = texture.size_vec2();
                                let scale = 170.0 / size.y.max(1.0);
                                ui.add(egui::Image::new(&texture).fit_to_exact_size(size * scale));
                            } else {
                                let error = app.images.error(path).map(str::to_string);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(error.unwrap_or_else(|| "cannot decode".into()))
                                            .size(10.5)
                                            .color(t.danger),
                                    )
                                    .wrap(),
                                );
                            }
                            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                                ui.add(
                                    egui::Label::new(RichText::new(name).size(9.5).color(t.text_faint))
                                        .truncate(),
                                )
                                .on_hover_text(path.display().to_string());
                            }
                        });
                    }
                });
            });
        });
    }
}

fn models_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    super::card(ui, |ui| {
        super::heading(ui, "Models");
        let probe = app.jobs.probe.result.clone();
        if let Some(probe) = probe {
            widgets::kv_table(ui, "vision-probe", [
                ("Python", probe.get("python").and_then(Value::as_str).unwrap_or("—").to_string()),
                ("numpy", probe.get("numpy").and_then(Value::as_str).unwrap_or("—").to_string()),
                ("OpenCV", super::yes_no(probe.get("cv2"))),
                ("Ultralytics", super::yes_no(probe.get("ultralytics"))),
                ("MediaPipe", super::yes_no(probe.get("mediapipe"))),
                (
                    "YOLO weights",
                    format!(
                        "{} ({})",
                        probe.get("yolo_weights").and_then(Value::as_str).unwrap_or("—"),
                        if probe.get("yolo_exists").and_then(Value::as_bool).unwrap_or(false) {
                            "found"
                        } else {
                            "missing"
                        }
                    ),
                ),
            ]);
            let ultralytics = probe.get("ultralytics").and_then(Value::as_bool).unwrap_or(false);
            let mediapipe = probe.get("mediapipe").and_then(Value::as_bool).unwrap_or(false);
            if !ultralytics || !mediapipe {
                let mut missing = Vec::new();
                if !ultralytics {
                    missing.push("ultralytics");
                }
                if !mediapipe {
                    missing.push("mediapipe");
                }
                widgets::warning_text(
                    ui,
                    format!(
                        "Missing Python packages: {}. Vision needs them; install the backend vision extras (`uv sync --project backend`) and press Retry.",
                        missing.join(", ")
                    ),
                );
            } else {
                widgets::hint(ui, "YOLO and MediaPipe imports succeeded.");
            }
        } else if let Some(error) = app.jobs.sidecar_error.clone() {
            widgets::error_text(ui, format!("Model probe failed: {error}"));
        } else {
            widgets::hint(ui, "Probing the Python environment…");
        }
        ui.horizontal(|ui| {
            if ui.button("Re-probe").clicked() {
                if app.jobs.sidecar.is_some() {
                    app.jobs.probe_models();
                } else {
                    app.jobs.retry_sidecar();
                }
            }
            if app.jobs.sidecar.is_none() {
                ui.label(RichText::new("sidecar not running").size(10.5).color(t.danger));
            }
        });
    });
}

fn summary_field(summary: &Value, key: &str) -> String {
    summary.get(key).map_or_else(|| "—".to_string(), widgets::json_value_string)
}
