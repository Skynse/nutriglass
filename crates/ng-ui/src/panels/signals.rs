//! Signals: run `signal.analyze` for the selected session, show its summary and plot the envelope,
//! filtered signal, threshold and noise with detected chew runs shaded behind them.

use crate::app::NutriGlassApp;
use crate::ui::theme::{self, Tokens};
use crate::widgets::{self, Series};
use egui::RichText;
use egui_phosphor::regular as icons;
use serde_json::Value;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(session) = super::require_session(app, ui) else {
        return;
    };
    let session_id = session.manifest.id.clone();
    let has_sensor = crate::app::session_has_sensor_data(&session);

    super::card(ui, |ui| {
        super::heading(ui, "Jaw signal analysis");
        widgets::row(ui, "Prominence", |ui| {
            ui.add(
                egui::DragValue::new(&mut app.signal_params.prominence)
                    .speed(0.1)
                    .range(0.0..=50.0)
                    .max_decimals(2)
                    .suffix(" mV"),
            );
        });
        widgets::hint(
            ui,
            "Peak prominence for the chewing detector. Raise it to ignore small jaw movements; lower it for soft foods.",
        );
        if !has_sensor {
            widgets::error_text(
                ui,
                format!("Session {session_id} has no sensor data (sensor.csv is missing or empty)."),
            );
        }
        ui.horizontal(|ui| {
            let running = app.jobs.signal.running();
            let ready = has_sensor && app.jobs.sidecar.is_some() && !running;
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new((theme::icon(icons::PLAY_CIRCLE).size(13.0), "Run signal analysis"))
                        .fill(t.accent_soft),
                )
                .clicked()
            {
                app.run_signal();
            }
            if running && ui.button((theme::icon(icons::X).size(12.0), "Cancel")).clicked() {
                app.jobs.cancel("signal");
            }
        });
        widgets::job_progress(ui, &app.jobs.signal);
    });

    if app.jobs.sidecar.is_none() {
        super::card(ui, |ui| {
            super::sidecar_gate(app, ui);
        });
    }

    if app.jobs.signal.result.is_some() && app.jobs.signal.session_id.as_deref() != Some(session_id.as_str()) {
        super::card(ui, |ui| {
            widgets::hint(ui, "A result from a different session is loaded; run again for this one.");
        });
    }

    let Some(result) = app.jobs.signal.result_for(&session_id) else {
        return;
    };
    if let Some(summary) = result.get("summary") {
        super::card(ui, |ui| {
            super::heading(ui, "Summary");
            widgets::kv_object(ui, "signal-summary", summary);
            let runs = result.get("runs").and_then(Value::as_array).map_or(0, Vec::len);
            let peaks = result.get("peaks").and_then(Value::as_array).map_or(0, Vec::len);
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("{peaks} peak(s) · {runs} chewing run(s)"))
                    .size(10.5)
                    .color(t.text_faint),
            );
        });
    }

    super::card(ui, |ui| {
        super::heading(ui, "Envelope, filtered, threshold and noise");
        let Some(series) = result.get("series") else {
            widgets::error_text(ui, "The sidecar returned no series for this session.");
            return;
        };
        let data = [
            Series::line("envelope", t.plot_accent, widgets::series_points(series, "t", "envelope")),
            Series::line("filtered", t.plot_secondary, widgets::series_points(series, "t", "filtered")),
            Series::line("threshold", t.warning, widgets::series_points(series, "t", "threshold")),
            Series::line("noise", t.plot_muted, widgets::series_points(series, "t", "noise")),
        ];
        if data.iter().all(|line| line.points.is_empty()) {
            widgets::error_text(
                ui,
                "The result has no envelope samples — this session has no usable sensor data.",
            );
            return;
        }
        let bands = widgets::bands_from_runs(result, t.accent_soft);
        widgets::plot_series(ui, "signal-series", 300.0, &data, &bands);
        ui.label(
            RichText::new(format!("{} chew run(s) shaded in mint", bands.len()))
                .size(10.5)
                .color(t.text_faint),
        );
    });
}
