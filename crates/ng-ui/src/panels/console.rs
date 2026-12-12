//! Console: every sidecar log/progress/error line and every app error, with timestamps, severity
//! colours, selectable text, optional follow-scroll and copy/clear actions.

use crate::app::NutriGlassApp;
use crate::jobs::Level;
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui::RichText;
use egui_phosphor::regular as icons;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    let total = app.jobs.console.len();
    ui.horizontal(|ui| {
        widgets::section_header(ui, "Log");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(egui::Button::new(RichText::new("Clear").color(t.text_dim)).frame(false)).clicked() {
                app.jobs.console.clear();
            }
            if ui.button((theme::icon(icons::COPY).size(12.0), "Copy all")).clicked() {
                let mut text = String::new();
                for line in app.jobs.console.iter() {
                    text.push_str(&line.at);
                    text.push(' ');
                    text.push_str(line.level.label());
                    text.push(' ');
                    text.push_str(&line.message);
                    text.push('\n');
                }
                ui.ctx().copy_text(text);
            }
            ui.checkbox(&mut app.console_auto_scroll, "Follow");
            ui.label(RichText::new(format!("{total} lines")).size(10.5).color(t.text_faint));
        });
    });
    ui.add_space(6.0);

    egui::ScrollArea::vertical()
        .id_salt("console-log")
        .auto_shrink([false, false])
        .stick_to_bottom(app.console_auto_scroll)
        .show(ui, |ui| {
            if app.jobs.console.is_empty() {
                widgets::hint(ui, "Nothing yet — sidecar logs, progress and app errors appear here.");
                return;
            }
            for line in app.jobs.console.iter() {
                let color = match line.level {
                    Level::Debug => t.text_faint,
                    Level::Info => t.text_dim,
                    Level::Warn => t.warning,
                    Level::Error => t.danger,
                };
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    &format!("{}  ", line.at),
                    0.0,
                    egui::TextFormat {
                        font_id: widgets::mono(11.0),
                        color: t.text_faint,
                        ..Default::default()
                    },
                );
                if line.level != Level::Info {
                    job.append(
                        &format!("{:<5} ", line.level.label()),
                        0.0,
                        egui::TextFormat {
                            font_id: widgets::mono(11.0),
                            color,
                            ..Default::default()
                        },
                    );
                }
                job.append(
                    &line.message,
                    0.0,
                    egui::TextFormat {
                        font_id: widgets::mono(12.0),
                        color,
                        ..Default::default()
                    },
                );
                ui.add(egui::Label::new(job).selectable(true).wrap());
            }
        });
}
