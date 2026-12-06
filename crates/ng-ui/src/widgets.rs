//! Small shared widgets: section headings, key/value tables, signal plots, status dots and the
//! formatting helpers that keep panel code short.

use crate::jobs::{Analysis, RunState};
use crate::ui::theme::{self, Tokens};
use egui::{Color32, FontId, RichText, Stroke, Ui};
use egui_plot::{Legend, Line, MarkerShape, Plot, Points, Span};
use serde_json::Value;
use std::path::Path;

/// A downsampled series drawn as a line.
pub struct Series {
    pub name: String,
    pub color: Color32,
    pub points: Vec<[f64; 2]>,
}

impl Series {
    pub fn line(name: impl Into<String>, color: Color32, points: Vec<[f64; 2]>) -> Self {
        Self { name: name.into(), color, points }
    }
}

/// A set of point markers drawn over a plot.
pub struct Markers {
    pub name: String,
    pub color: Color32,
    pub points: Vec<[f64; 2]>,
    pub radius: f32,
    pub filled: bool,
}

impl Markers {
    pub fn dots(name: impl Into<String>, color: Color32, points: Vec<[f64; 2]>, radius: f32) -> Self {
        Self { name: name.into(), color, points, radius, filled: true }
    }

    pub fn rings(name: impl Into<String>, color: Color32, points: Vec<[f64; 2]>, radius: f32) -> Self {
        Self { name: name.into(), color, points, radius, filled: false }
    }
}

/// A shaded vertical band, e.g. a detected chew run.
pub struct Band {
    pub start: f64,
    pub end: f64,
    pub color: Color32,
}

/// An uppercase section caption in the faintest text colour.
pub fn section_header(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(text.to_uppercase()).size(10.5).color(t.text_faint).font(theme::semibold(10.5)));
}

/// Dim helper text.
pub fn hint(ui: &mut Ui, text: impl Into<String>) {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(t.text_faint)).wrap());
}

/// Danger-coloured error text.
pub fn error_text(ui: &mut Ui, text: impl Into<String>) {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).color(t.danger)).wrap());
}

/// Warning-coloured text.
pub fn warning_text(ui: &mut Ui, text: impl Into<String>) {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).color(t.warning)).wrap());
}

/// A two-column key/value table. Keys are dim, values use the body colour.
pub fn kv_table<K, V, I>(ui: &mut Ui, id: &str, rows: I)
where
    K: Into<String>,
    V: Into<String>,
    I: IntoIterator<Item = (K, V)>,
{
    let t = Tokens::get(ui.ctx());
    egui::Grid::new(format!("kv-{id}")).num_columns(2).spacing([18.0, 4.0]).show(ui, |ui| {
        for (key, value) in rows {
            ui.label(RichText::new(key.into()).color(t.text_dim));
            ui.add(egui::Label::new(RichText::new(value.into()).color(t.text)).wrap());
            ui.end_row();
        }
    });
}

/// A key/value table built from a JSON object (analysis summaries).
pub fn kv_object(ui: &mut Ui, id: &str, value: &Value) {
    let Some(map) = value.as_object() else {
        hint(ui, "No summary returned.");
        return;
    };
    if map.is_empty() {
        hint(ui, "No summary returned.");
        return;
    }
    kv_table(ui, id, map.iter().map(|(key, value)| (pretty_key(key), json_value_string(value))));
}

/// A labelled row with a fixed label column, matching the sibling inspector.
pub fn row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.add_sized([110.0, 20.0], egui::Label::new(RichText::new(label).color(t.text_dim)).truncate());
        add(ui)
    })
    .inner
}

/// A small round status light. The tooltip explains the state.
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// A coloured dot with a label and a hover tooltip.
pub fn status_dot(ui: &mut Ui, color: Color32, label: &str, tooltip: &str) {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
    response.on_hover_text(tooltip);
    if !label.is_empty() {
        let t = Tokens::get(ui.ctx());
        ui.label(RichText::new(label).size(11.0).color(t.text_dim)).on_hover_text(tooltip);
    }
}

/// A monospace path with a copy button.
pub fn path_label(ui: &mut Ui, path: &Path) {
    let t = Tokens::get(ui.ctx());
    let text = path.display().to_string();
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(RichText::new(&text).monospace().size(11.0).color(t.text_dim)).truncate())
            .on_hover_text(&text);
        if ui
            .add(egui::Button::new(theme::icon(egui_phosphor::regular::COPY).size(12.0)).frame(false))
            .on_hover_text("Copy path")
            .clicked()
        {
            ui.ctx().copy_text(text);
        }
    });
}

/// A wrapped, selectable monospace line (device replies, status lines).
pub fn selectable_line(ui: &mut Ui, text: impl Into<String>) {
    let t = Tokens::get(ui.ctx());
    ui.add(
        egui::Label::new(RichText::new(text.into()).monospace().size(11.5).color(t.text_dim))
            .selectable(true)
            .wrap(),
    );
}

/// A KPI card: uppercase label, a large semibold value and a dim unit/sub-label.
pub fn kpi_card(ui: &mut Ui, label: &str, value: &str, sub: &str) {
    let t = Tokens::get(ui.ctx());
    let width = ui.available_width();
    egui::Frame::new()
        .fill(t.panel)
        .stroke(Stroke::new(1.0, t.card_border))
        .corner_radius(t.radius)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_min_width(width.max(80.0));
            ui.set_min_height(62.0);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(label.to_uppercase())
                        .size(10.5)
                        .color(t.text_faint)
                        .font(theme::semibold(10.5)),
                );
                ui.label(RichText::new(value).font(theme::semibold(20.0)).color(t.text));
                if !sub.is_empty() {
                    ui.label(RichText::new(sub).size(10.5).color(t.text_dim));
                }
            });
        });
}

/// Progress bar, error or completion line for a sidecar analysis.
pub fn job_progress(ui: &mut Ui, job: &Analysis) {
    let t = Tokens::get(ui.ctx());
    match job.state {
        RunState::Running => {
            let text = if job.message.is_empty() {
                format!("running… {:.0}s", job.elapsed_s())
            } else {
                format!("{} · {:.0}s", job.message, job.elapsed_s())
            };
            ui.add(
                egui::ProgressBar::new((job.progress / 100.0).clamp(0.0, 1.0))
                    .text(text)
                    .desired_width(ui.available_width()),
            );
        }
        RunState::Error => {
            if let Some(error) = &job.error {
                error_text(ui, error.clone());
            }
        }
        RunState::Ok => {
            ui.label(RichText::new(format!("done in {:.1}s", job.elapsed_s())).size(11.0).color(t.text_faint));
        }
        RunState::Idle => {}
    }
}

/// Draws lines, optional point markers and shaded x-bands. Series are downsampled to <= 4000 points.
pub fn plot(
    ui: &mut Ui,
    id: &str,
    height: f32,
    series: &[Series],
    markers: &[Markers],
    bands: &[Band],
) {
    let plot = Plot::new(id.to_string())
        .height(height)
        .show_background(false)
        .show_grid(false)
        .legend(Legend::default().position(egui_plot::Corner::LeftTop))
        .x_axis_label("s")
        .allow_scroll(false);
    plot.show(ui, |plot_ui| {
        for (index, band) in bands.iter().enumerate() {
            if band.end > band.start {
                let name = if index == 0 { "chewing" } else { "" };
                plot_ui.span(Span::new(name, band.start..=band.end).fill(band.color));
            }
        }
        for series in series {
            if series.points.is_empty() {
                continue;
            }
            let points = downsample(&series.points, 4000);
            plot_ui.line(Line::new(series.name.clone(), points).color(series.color).width(1.6));
        }
        for markers in markers {
            if markers.points.is_empty() {
                continue;
            }
            let points = downsample(&markers.points, 4000);
            plot_ui.points(
                Points::new(markers.name.clone(), points)
                    .color(markers.color)
                    .radius(markers.radius)
                    .filled(markers.filled)
                    .shape(MarkerShape::Circle),
            );
        }
    });
}

/// Convenience wrapper for plots without point markers.
pub fn plot_series(ui: &mut Ui, id: &str, height: f32, series: &[Series], bands: &[Band]) {
    plot(ui, id, height, series, &[], bands);
}

/// Downsample by striding, preserving the last sample.
pub fn downsample(points: &[[f64; 2]], max: usize) -> Vec<[f64; 2]> {
    if points.len() <= max || max == 0 {
        return points.to_vec();
    }
    let step = points.len().div_ceil(max);
    let mut out: Vec<[f64; 2]> = points.iter().step_by(step).copied().collect();
    if let Some(last) = points.last() && out.last() != Some(last) {
        out.push(*last);
    }
    out
}

/// Extracts `[x, y]` pairs from a sidecar `series` object with parallel arrays.
pub fn series_points(series: &Value, x_key: &str, y_key: &str) -> Vec<[f64; 2]> {
    let Some(xs) = series.get(x_key).and_then(Value::as_array) else {
        return Vec::new();
    };
    let Some(ys) = series.get(y_key).and_then(Value::as_array) else {
        return Vec::new();
    };
    xs.iter().zip(ys.iter()).filter_map(|(x, y)| Some([x.as_f64()?, y.as_f64()?])).collect()
}

/// Converts `runs: [{start, end}]` into shaded bands.
pub fn bands_from_runs(result: &Value, color: Color32) -> Vec<Band> {
    let Some(runs) = result.get("runs").and_then(Value::as_array) else {
        return Vec::new();
    };
    runs.iter()
        .filter_map(|run| {
            Some(Band { start: run.get("start")?.as_f64()?, end: run.get("end")?.as_f64()?, color })
        })
        .collect()
}

/// A compact one-line rendering of a JSON summary, used for pipeline step captions.
pub fn one_liner(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut parts: Vec<String> = map.iter().take(4).map(|(key, value)| format!("{key}={}", scalar(value))).collect();
            if map.len() > 4 {
                parts.push(format!("+{}", map.len() - 4));
            }
            parts.join("  ")
        }
        other => scalar(other),
    }
}

/// Formats a whole JSON value compactly, truncating very long arrays/objects.
pub fn json_value_string(value: &Value) -> String {
    match value {
        Value::Null => "—".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.as_f64().map_or_else(|| number.to_string(), fmt_number),
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let mut parts: Vec<String> = items.iter().take(4).map(json_value_string).collect();
            if items.len() > 4 {
                parts.push(format!("+{} more", items.len() - 4));
            }
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let mut parts: Vec<String> =
                map.iter().take(3).map(|(key, value)| format!("{key}: {}", json_value_string(value))).collect();
            if map.len() > 3 {
                parts.push(format!("+{} more", map.len() - 3));
            }
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn scalar(value: &Value) -> String {
    match value {
        Value::Number(number) => number.as_f64().map_or_else(|| number.to_string(), fmt_number),
        other => json_value_string(other),
    }
}

fn pretty_key(key: &str) -> String {
    match key {
        "bites_camera" => "Camera bites".to_string(),
        "bites_fused" => "Fused bites".to_string(),
        "confirmed" => "Confirmed".to_string(),
        "rejected" => "Rejected".to_string(),
        "agreement" => "Agreement".to_string(),
        "camera_duration_s" => "Camera duration (s)".to_string(),
        "fused_duration_s" => "Fused duration (s)".to_string(),
        "chewing_around_bite" => "Chewing around bite".to_string(),
        "frames_processed" => "Frames processed".to_string(),
        "hands_seen" => "Hands seen".to_string(),
        "food_frames" => "Food frames".to_string(),
        "bites" => "Bites".to_string(),
        "detections" => "Detections".to_string(),
        _ => {
            let spaced = key.replace('_', " ");
            let mut chars = spaced.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => spaced,
            }
        }
    }
}

/// Formats a number without trailing noise.
pub fn fmt_number(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    if value.fract().abs() < 1e-9 && value.abs() < 1e12 {
        format!("{}", value as i64)
    } else if value.abs() >= 100.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    }
}

/// Formats seconds as `1h 02m 03s` style.
pub fn fmt_duration(seconds: f32) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "—".to_string();
    }
    let total = seconds.round() as u64;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}h {minutes:02}m {secs:02}s")
    } else if minutes > 0 {
        format!("{minutes}m {secs:02}s")
    } else {
        format!("{secs}s")
    }
}

/// Formats a device uptime given in milliseconds.
pub fn fmt_uptime(ms: u64) -> String {
    fmt_duration(ms as f32 / 1000.0)
}

/// Formats a byte count with binary units.
pub fn fmt_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    }
}

/// Shortens an RFC3339 timestamp to `YYYY-MM-DD HH:MM:SS`.
pub fn fmt_started(started_at: &str) -> String {
    let mut text = started_at.chars().take(19).collect::<String>();
    if let Some(space) = text.find('T') {
        text.replace_range(space..=space, " ");
    }
    text
}

/// The font used for console lines.
pub fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}
