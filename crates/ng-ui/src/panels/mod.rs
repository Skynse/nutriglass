//! The workspace panels. `mod.rs` holds the shared frame/card helpers so each panel reads as content.

pub mod behavior;
pub mod connectivity;
pub mod console;
pub mod device;
pub mod fusion;
pub mod pipeline;
pub mod sessions;
pub mod signals;
pub mod vision;

use crate::app::{NutriGlassApp, SessionRef, Tab};
use crate::jobs::Level;
use crate::ui::theme::Tokens;
use egui::RichText;

/// Draws the active panel.
pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui, tab: Tab) {
    match tab {
        Tab::Connectivity => connectivity::show(app, ui),
        Tab::Device => device::show(app, ui),
        Tab::Sessions => sessions::show(app, ui),
        Tab::Signals => signals::show(app, ui),
        Tab::Vision => vision::show(app, ui),
        Tab::Fusion => fusion::show(app, ui),
        Tab::Behavior => behavior::show(app, ui),
        Tab::Pipeline => pipeline::show(app, ui),
        Tab::Console => console::show(app, ui),
    }
}

/// A page body with the shared 12 px inset.
pub fn padded(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, add);
}

/// A section caption (uppercase, faint, semibold).
pub fn heading(ui: &mut egui::Ui, text: &str) {
    crate::widgets::section_header(ui, text);
}

/// A rounded card with the design system's surface and border.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let t = Tokens::get(ui.ctx());
    egui::Frame::new()
        .fill(t.card)
        .stroke(egui::Stroke::new(1.0, t.card_border))
        .corner_radius(t.radius_lg)
        .inner_margin(egui::Margin::same(14))
        .show(ui, add)
        .inner
}

/// The error + retry block shown when the Python sidecar is not running.
pub fn sidecar_gate(app: &mut NutriGlassApp, ui: &mut egui::Ui) -> bool {
    if app.jobs.sidecar.is_some() {
        return true;
    }
    let t = Tokens::get(ui.ctx());
    let message = app.jobs.sidecar_message();
    ui.add(
        egui::Label::new(RichText::new(format!("Python sidecar unavailable: {message}")).color(t.danger))
            .wrap(),
    );
    if ui.button("Retry sidecar").clicked() {
        app.jobs.retry_sidecar();
        app.log(Level::Info, "sidecar: retry requested");
    }
    false
}

/// The selected session, or a hint pointing at the Sessions tab.
pub fn require_session(app: &NutriGlassApp, ui: &mut egui::Ui) -> Option<SessionRef> {
    if let Some(session) = &app.selected {
        return Some(session.clone());
    }
    let t = Tokens::get(ui.ctx());
    ui.add(
        egui::Label::new(
            RichText::new("No session selected. Record one from Device, then pick it in Sessions.")
                .color(t.text_faint),
        )
        .wrap(),
    );
    None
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
