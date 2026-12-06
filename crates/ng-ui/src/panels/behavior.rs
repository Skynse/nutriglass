//! Behavior: run `behavior.analyze`, show KPI cards built from the returned metrics and display the
//! four Matplotlib PNGs scaled to the panel width.

use crate::app::NutriGlassApp;
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui_phosphor::regular as icons;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The metrics we know how to name and order; anything else numeric follows.
const METRIC_ORDER: [(&str, &str, &str); 8] = [
    ("bites", "Bites", ""),
    ("chews", "Chews", ""),
    ("duration_s", "Duration", "seconds"),
    ("chew_rate_cpm", "Chew rate", "cpm"),
    ("mean_bite_interval_s", "Bite interval", "seconds"),
    ("chewing_fraction", "Chewing", "fraction of time"),
    ("rate_cpm", "Chew rate", "cpm"),
    ("bites_per_min", "Bites / min", ""),
];

const PLOTS: [(&str, &str); 4] = [
    ("timeline", "Timeline"),
    ("bite_intervals", "Bite intervals"),
    ("chew_rate", "Chew rate"),
    ("cumulative", "Cumulative chews"),
];

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(session) = super::require_session(app, ui) else {
        return;
    };
    let session_id = session.manifest.id.clone();

    super::card(ui, |ui| {
        super::heading(ui, "Behavior analysis");
        widgets::hint(
            ui,
            "Computes the meal KPIs and writes four Matplotlib plots into the session's pipeline/ directory.",
        );
        ui.horizontal(|ui| {
            let running = app.jobs.behavior.running();
            let ready = app.jobs.sidecar.is_some() && !running;
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new((theme::icon(icons::PLAY_CIRCLE).size(13.0), "Run behavior analysis"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.run_behavior();
            }
            if running && ui.button((theme::icon(icons::X).size(12.0), "Cancel")).clicked() {
                app.jobs.cancel("behavior");
            }
        });
        widgets::job_progress(ui, &app.jobs.behavior);
    });

    if app.jobs.sidecar.is_none() {
        super::card(ui, |ui| {
            super::sidecar_gate(app, ui);
        });
    }

    if app.jobs.behavior.result.is_some() && app.jobs.behavior.session_id.as_deref() != Some(session_id.as_str()) {
        super::card(ui, |ui| {
            widgets::hint(ui, "A result from a different session is loaded; run again for this one.");
        });
    }

    let Some(result) = app.jobs.behavior.result_for(&session_id) else {
        return;
    };
    let metrics = result.get("metrics").cloned().unwrap_or(Value::Null);
    let plots: Vec<(String, PathBuf)> = PLOTS
        .iter()
        .filter_map(|(key, label)| {
            let path = result.get("plots")?.get(*key)?.as_str()?;
            Some(((*label).to_string(), PathBuf::from(path)))
        })
        .collect();

    let entries = metric_entries(&metrics);
    if entries.is_empty() {
        widgets::hint(ui, "No numeric metrics were returned.");
    } else {
        super::card(ui, |ui| {
            super::heading(ui, "Key metrics");
            let cards = entries.iter().take(4).collect::<Vec<_>>();
            let columns = cards.len().max(1);
            ui.columns(columns, |cols| {
                for (index, (label, value, unit)) in cards.iter().enumerate() {
                    widgets::kpi_card(&mut cols[index], label, value, unit);
                }
            });
            if entries.len() > 4 {
                ui.add_space(4.0);
                widgets::kv_table(
                    ui,
                    "behavior-extra",
                    entries.iter().skip(4).map(|(label, value, unit)| {
                        (label.clone(), if unit.is_empty() { value.clone() } else { format!("{value} {unit}") })
                    }),
                );
            }
        });
    }

    if plots.is_empty() {
        super::card(ui, |ui| {
            widgets::hint(ui, "No plots were returned for this session.");
        });
    }
    for (label, path) in &plots {
        plot_card(app, ui, &t, label, path);
    }
}

fn plot_card(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens, label: &str, path: &Path) {
    super::card(ui, |ui| {
        super::heading(ui, label);
        if let Some(texture) = app.images.texture(ui.ctx(), path) {
            let width = ui.available_width().max(160.0);
            let size = texture.size_vec2();
            let height = width * size.y / size.x.max(1.0);
            ui.add(
                egui::Image::new(&texture)
                    .fit_to_exact_size(egui::vec2(width, height))
                    .corner_radius(t.radius),
            );
        } else {
            let error = app.images.error(path).map(str::to_string);
            widgets::warning_text(
                ui,
                error.unwrap_or_else(|| "The plot could not be decoded.".to_string()),
            );
        }
        widgets::path_label(ui, path);
    });
}

fn metric_entries(metrics: &Value) -> Vec<(String, String, String)> {
    let Some(map) = metrics.as_object() else {
        return Vec::new();
    };
    let mut used = BTreeSet::new();
    let mut entries = Vec::new();
    for (key, label, unit) in METRIC_ORDER {
        if let Some(value) = map.get(key)
            && value.is_number()
        {
            entries.push((label.to_string(), widgets::json_value_string(value), unit.to_string()));
            used.insert(key);
        }
    }
    for (key, value) in map {
        if used.contains(key.as_str()) || !value.is_number() {
            continue;
        }
        entries.push((pretty_metric(key), widgets::json_value_string(value), guessed_unit(key).to_string()));
    }
    entries
}

fn pretty_metric(key: &str) -> String {
    let spaced = key.trim_end_matches("_s").replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => spaced,
    }
}

fn guessed_unit(key: &str) -> &'static str {
    if key.ends_with("_s") {
        "seconds"
    } else if key.ends_with("_cpm") {
        "cpm"
    } else if key.ends_with("_pct") {
        "%"
    } else {
        ""
    }
}
