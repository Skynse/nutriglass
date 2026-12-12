//! Small shared widgets: section headings, key/value tables, signal plots, status dots and the
//! formatting helpers that keep panel code short.

use crate::ui::theme::{self, Tokens};
use egui::{Color32, FontId, RichText, Stroke, Ui};
use egui_plot::{Legend, Line, MarkerShape, Plot, Points, Span, VLine};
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

/// A vertical annotation line (operator markers, meal start/end).
pub struct Rule {
    pub x: f64,
    pub label: String,
    pub color: Color32,
}

/// Draws lines, optional point markers, shaded x-bands and vertical rules. Series are downsampled to
/// <= 4000 points. Drag to pan, scroll with ctrl to zoom, double-click to reset.
pub fn plot(
    ui: &mut Ui,
    id: &str,
    height: f32,
    series: &[Series],
    markers: &[Markers],
    bands: &[Band],
    rules: &[Rule],
) {
    let t = Tokens::get(ui.ctx());
    let plot = Plot::new(id.to_string())
        .height(height)
        .show_background(false)
        .show_grid(true)
        .grid_color(t.text_faint.gamma_multiply(0.45))
        .grid_spacing(egui::Rangef::new(36.0, 240.0))
        .y_axis_min_width(36.0)
        .legend(Legend::default().position(egui_plot::Corner::RightTop).background_alpha(0.85))
        .x_axis_label("time (s)")
        .allow_scroll(false);
    plot.show(ui, |plot_ui| {
        for rule in rules {
            plot_ui.vline(
                VLine::new(rule.label.clone(), rule.x)
                    .color(rule.color)
                    .width(1.2)
                    .style(egui_plot::LineStyle::dashed_loose()),
            );
        }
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

// --- layout primitives ------------------------------------------------------------------------

/// A page tab in the top bar: plain text, with an accent underline when selected.
pub fn page_tab(ui: &mut Ui, selected: bool, label: &str, bar_bottom: f32) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let text = if selected {
        RichText::new(label).font(theme::semibold(13.0)).color(t.text)
    } else {
        RichText::new(label).size(13.0).color(t.text_dim)
    };
    let response = ui.add(egui::Button::new(text).frame(false).min_size(egui::vec2(0.0, 26.0)));
    if selected {
        let x = response.rect.x_range().shrink(4.0);
        ui.painter().hline(x, bar_bottom - 1.0, Stroke::new(2.0, t.accent));
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A captioned block inside a panel: caption, content, then a gap before the next block.
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    section_header(ui, title);
    ui.add_space(2.0);
    let inner = add(ui);
    ui.add_space(14.0);
    inner
}

/// A two-column form: dim labels on the left, controls on the right.
pub fn form<R>(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Grid::new(format!("form-{id}"))
        .num_columns(2)
        .spacing([12.0, 7.0])
        .min_col_width(78.0)
        .show(ui, add)
        .inner
}

/// A dim form label.
pub fn form_label(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.label(RichText::new(text).color(t.text_dim));
}

/// A small caption above a monospace value, for live readouts and result figures.
pub fn readout(ui: &mut Ui, label: &str, value: &str, color: Option<Color32>) {
    let t = Tokens::get(ui.ctx());
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(RichText::new(label).size(10.5).color(t.text_faint));
        ui.label(RichText::new(value).font(FontId::monospace(15.0)).color(color.unwrap_or(t.text)));
    });
}

/// A row of readouts laid out in equal columns.
pub fn readout_row(ui: &mut Ui, items: &[(&str, String, Option<Color32>)]) {
    if items.is_empty() {
        return;
    }
    ui.columns(items.len(), |cols| {
        for (col, (label, value, color)) in cols.iter_mut().zip(items) {
            readout(col, label, value, *color);
        }
    });
}

/// A full-width button for the one primary action of a panel.
pub fn wide_button<'a>(
    ui: &mut Ui,
    enabled: bool,
    content: impl egui::IntoAtoms<'a>,
    fill: Color32,
) -> egui::Response {
    let width = ui.available_width();
    ui.add_enabled(enabled, egui::Button::new(content).fill(fill).min_size(egui::vec2(width, 34.0)))
}

/// Seconds with one decimal, as minutes once past a minute: `42.5 s`, `8 min 18.2 s`.
pub fn fmt_seconds(seconds: f64) -> String {
    if !seconds.is_finite() {
        return "—".to_string();
    }
    if seconds.abs() < 60.0 {
        format!("{seconds:.1} s")
    } else {
        let minutes = (seconds / 60.0).floor();
        format!("{minutes:.0} min {:.1} s", seconds - minutes * 60.0)
    }
}

/// A thin horizontal rule in the separator colour.
pub fn rule(ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, t.separator));
}

/// An image scaled to fit `max` while keeping its aspect ratio, centred horizontally.
pub fn fitted_image(ui: &mut Ui, texture: &egui::TextureHandle, max: egui::Vec2) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let size = texture.size_vec2();
    let scale = (max.x / size.x.max(1.0)).min(max.y / size.y.max(1.0));
    let shown = size * scale;
    ui.vertical_centered(|ui| {
        ui.add(egui::Image::new(texture).fit_to_exact_size(shown).corner_radius(t.radius_sm))
    })
    .inner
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

/// Formats seconds as a `HH:MM:SS` clock (recording timers).
pub fn fmt_clock(seconds: f32) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", total / 3600, (total % 3600) / 60, total % 60)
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
