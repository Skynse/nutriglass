//! Pipeline: pick steps, run `pipeline.run` and show per-step state plus the final metrics.

use crate::app::NutriGlassApp;
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui::RichText;
use egui_phosphor::regular as icons;
use serde_json::Value;

const STEPS: [(&str, &str); 4] = [
    ("signal", "Signal"),
    ("vision", "Vision"),
    ("fusion", "Fusion"),
    ("behavior", "Behavior"),
];

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(session) = super::require_session(app, ui) else {
        return;
    };
    let session_id = session.manifest.id.clone();

    super::card(ui, |ui| {
        super::heading(ui, "Analysis pipeline");
        widgets::hint(
            ui,
            "Runs the selected steps in order. Each step writes into sessions/<id>/pipeline/ and feeds the next one.",
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut app.pipeline_steps.signal, "Signal");
            ui.checkbox(&mut app.pipeline_steps.vision, "Vision");
            ui.checkbox(&mut app.pipeline_steps.fusion, "Fusion");
            ui.checkbox(&mut app.pipeline_steps.behavior, "Behavior");
        });
        ui.horizontal(|ui| {
            let running = app.jobs.pipeline.running();
            let ready = app.jobs.sidecar.is_some() && !running && !app.pipeline_steps.names().is_empty();
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new((theme::icon(icons::PLAY_CIRCLE).size(13.0), "Run pipeline"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.run_pipeline();
            }
            if running && ui.button((theme::icon(icons::X).size(12.0), "Cancel")).clicked() {
                app.jobs.cancel("pipeline");
            }
        });
        widgets::job_progress(ui, &app.jobs.pipeline);
    });

    if app.jobs.sidecar.is_none() {
        super::card(ui, |ui| {
            super::sidecar_gate(app, ui);
        });
    }

    if app.jobs.pipeline.result.is_some() && app.jobs.pipeline.session_id.as_deref() != Some(session_id.as_str()) {
        super::card(ui, |ui| {
            widgets::hint(ui, "A result from a different session is loaded; run again for this one.");
        });
    }

    let job = &app.jobs.pipeline;
    let result_steps = job.result.as_ref().and_then(|result| result.get("steps")).and_then(Value::as_array);
    let current = job.message.to_lowercase();
    let current_index = STEPS.iter().position(|(name, _)| current.contains(name));
    super::card(ui, |ui| {
        super::heading(ui, "Steps");
        for (index, (name, label)) in STEPS.iter().enumerate() {
            let summary = result_steps.and_then(|steps| {
                steps
                    .iter()
                    .find(|step| step.get("name").and_then(Value::as_str) == Some(*name))
                    .map(|step| {
                        let ok = step.get("ok").and_then(Value::as_bool).unwrap_or(false);
                        let text = step
                            .get("summary")
                            .map_or_else(|| if ok { "ok".to_string() } else { "failed".to_string() }, widgets::one_liner);
                        (ok, text)
                    })
            });
            let enabled = app.pipeline_steps.get(name);
            let (state, color, detail) = if !enabled {
                ("skipped".to_string(), t.text_faint, None)
            } else if let Some((ok, text)) = summary {
                (
                    if ok { "ok".to_string() } else { "error".to_string() },
                    if ok { t.success } else { t.danger },
                    Some(text),
                )
            } else if job.running() {
                match current_index {
                    Some(current) if index < current => ("done".to_string(), t.text_dim, None),
                    Some(current) if index == current => {
                        ("running".to_string(), t.accent, Some(job.message.clone()))
                    }
                    _ => ("pending".to_string(), t.text_faint, None),
                }
            } else {
                ("pending".to_string(), t.text_faint, None)
            };
            ui.horizontal(|ui| {
                widgets::dot(ui, color);
                ui.add_sized(
                    [90.0, 20.0],
                    egui::Label::new(RichText::new(*label).font(theme::semibold(12.0)).color(t.text)),
                );
                ui.add_sized([64.0, 20.0], egui::Label::new(RichText::new(state).size(11.0).color(color)));
                if let Some(detail) = detail {
                    ui.add(
                        egui::Label::new(RichText::new(detail).size(10.5).color(t.text_dim)).truncate(),
                    );
                }
            });
        }
    });

    let Some(result) = job.result_for(&session_id) else {
        return;
    };
    let metrics = result.get("metrics").cloned().unwrap_or(Value::Null);
    super::card(ui, |ui| {
        super::heading(ui, "Final metrics");
        if metrics.is_null() {
            widgets::hint(ui, "The pipeline did not return final metrics.");
        } else {
            widgets::kv_object(ui, "pipeline-metrics", &metrics);
        }
    });
}
