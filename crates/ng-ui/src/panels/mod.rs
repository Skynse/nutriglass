//! The four pages. `mod.rs` routes between them and holds the few helpers they share.

pub mod console;
pub mod record;
pub mod review;
pub mod sessions;
pub mod setup;

use crate::app::{NutriGlassApp, Page};
use crate::jobs::Level;
use crate::ui::theme::Tokens;
use egui::RichText;

/// Draws the active page into the central area.
pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    match app.page {
        Page::Record => record::show(app, ui),
        Page::Sessions => sessions::show(app, ui),
        Page::Device => setup::show(app, ui),
        Page::Log => padded(ui, |ui| console::show(app, ui)),
    }
}

/// A page body with the shared inset.
pub fn padded<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new().inner_margin(egui::Margin::symmetric(20, 16)).show(ui, add).inner
}

/// The frame of a side panel: the chrome surface with a hairline on its inner edge.
pub fn side_frame(t: &Tokens) -> egui::Frame {
    egui::Frame::new()
        .fill(t.chrome)
        .inner_margin(egui::Margin::symmetric(16, 14))
        .stroke(egui::Stroke::new(1.0, t.separator))
}

/// A centred message for empty states.
pub fn empty_state(ui: &mut egui::Ui, title: &str, detail: &str) {
    let t = Tokens::get(ui.ctx());
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 30.0).max(0.0));
            ui.label(RichText::new(title).font(crate::ui::theme::semibold(14.0)).color(t.text_dim));
            ui.add_space(4.0);
            ui.label(RichText::new(detail).color(t.text_faint));
        });
    });
}

/// The error + retry line shown when the Python sidecar is not running. Returns whether it is.
pub fn sidecar_gate(app: &mut NutriGlassApp, ui: &mut egui::Ui) -> bool {
    if app.jobs.sidecar.is_some() {
        return true;
    }
    let t = Tokens::get(ui.ctx());
    let message = app.jobs.sidecar_message();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("Analysis backend unavailable: {message}")).color(t.danger));
        if ui.button("Retry").clicked() {
            app.jobs.retry_sidecar();
            app.log(Level::Info, "sidecar: retry requested");
        }
    });
    false
}

/// `yes`/`no` for a JSON boolean, with `—` for missing values.
pub fn yes_no(value: Option<&serde_json::Value>) -> String {
    match value.and_then(serde_json::Value::as_bool) {
        Some(true) => "yes".to_string(),
        Some(false) => "no".to_string(),
        None => "—".to_string(),
    }
}

/// Empty strings become an em dash in key/value tables.
pub fn or_dash(value: &str) -> String {
    if value.is_empty() { "—".to_string() } else { value.to_string() }
}
