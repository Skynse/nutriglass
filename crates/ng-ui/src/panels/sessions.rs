//! Sessions: the recorded sessions on the left; the selected session on the right with one Analyze
//! action and its views (overview, jaw signal, vision, fusion, behavior).

use crate::app::{NutriGlassApp, ReviewView, SessionEntry, sessions_dir};
use crate::ui::theme::{self, Tokens};
use crate::widgets;
use egui::RichText;
use egui_phosphor::regular as icons;

pub fn show(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::left("session-list")
        .resizable(true)
        .default_size(300.0)
        .size_range(240.0..=460.0)
        .frame(super::side_frame(&t).inner_margin(egui::Margin::symmetric(10, 14)))
        .show(ui, |ui| session_list(app, ui, &t));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(t.viewport).inner_margin(egui::Margin { left: 22, right: 22, top: 14, bottom: 0 }))
        .show(ui, |ui| {
            if app.selected.is_none() {
                super::empty_state(ui, "No session selected", "Pick a session on the left, or record one on the Record page.");
                return;
            }
            header(app, ui, &t);
            ui.add_space(6.0);
            view_tabs(app, ui);
            widgets::rule(ui);
            egui::ScrollArea::vertical()
                .id_salt(("review", app.review.view as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(14.0);
                    super::review::show(app, ui);
                    ui.add_space(20.0);
                });
        });
}

fn session_list(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        widgets::section_header(ui, &format!("Sessions · {}", app.sessions.entries.len()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if app.sessions.loading {
                ui.spinner();
            } else if ui
                .add(egui::Button::new(theme::icon(icons::ARROW_CLOCKWISE).size(13.0).color(t.text_dim)).frame(false))
                .on_hover_text(format!("Rescan {}", sessions_dir().display()))
                .clicked()
            {
                app.refresh_sessions();
            }
        });
    });
    ui.add_space(4.0);
    ui.add(
        egui::TextEdit::singleline(&mut app.review.filter)
            .hint_text("Filter by id, participant, condition")
            .desired_width(f32::INFINITY),
    );
    ui.add_space(6.0);
    if let Some(error) = app.sessions.error.clone() {
        widgets::error_text(ui, error);
    }
    if app.sessions.entries.is_empty() && !app.sessions.loading {
        widgets::hint(ui, "No sessions recorded yet.");
        return;
    }

    let filter = app.review.filter.trim().to_lowercase();
    let selected_id = app.selected.as_ref().map(|session| session.manifest.id.clone());
    let mut clicked: Option<SessionEntry> = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for entry in &app.sessions.entries {
            let m = &entry.session.manifest;
            if !filter.is_empty()
                && ![&m.id, &m.participant, &m.condition].iter().any(|field| field.to_lowercase().contains(&filter))
            {
                continue;
            }
            let selected = selected_id.as_deref() == Some(m.id.as_str());
            if session_row(ui, t, entry, selected).clicked() {
                clicked = Some(entry.clone());
            }
        }
    });
    if let Some(entry) = clicked {
        app.select_session(entry);
    }
}

/// A two-line list row: id and analysis state, then participant · condition · duration.
fn session_row(ui: &mut egui::Ui, t: &Tokens, entry: &SessionEntry, selected: bool) -> egui::Response {
    let m = &entry.session.manifest;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 46.0), egui::Sense::click());
    let fill = if selected {
        t.accent_soft
    } else if response.hovered() {
        t.hover
    } else {
        egui::Color32::TRANSPARENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, t.radius_sm, fill);
    let left = rect.left() + 10.0;
    painter.text(
        egui::pos2(left, rect.top() + 14.0),
        egui::Align2::LEFT_CENTER,
        &m.id,
        egui::FontId::monospace(12.0),
        if selected { t.text } else { t.text_dim },
    );
    let started = widgets::fmt_started(&m.started_at);
    let who = [m.participant.as_str(), m.condition.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ");
    let second = if who.is_empty() {
        format!("{} · {}", started.get(5..16).unwrap_or(&started), widgets::fmt_duration(m.duration_s))
    } else {
        format!("{who} · {}", widgets::fmt_duration(m.duration_s))
    };
    painter.text(
        egui::pos2(left, rect.top() + 32.0),
        egui::Align2::LEFT_CENTER,
        second,
        egui::FontId::proportional(11.0),
        t.text_faint,
    );
    let (badge, color) = if m.source == "device" && m.finished_at.is_none() {
        ("incomplete", t.danger)
    } else if entry.analyzed {
        ("analyzed", t.accent_text)
    } else {
        ("raw", t.text_faint)
    };
    painter.text(
        egui::pos2(rect.right() - 10.0, rect.top() + 14.0),
        egui::Align2::RIGHT_CENTER,
        badge,
        egui::FontId::proportional(10.5),
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn header(app: &mut NutriGlassApp, ui: &mut egui::Ui, t: &Tokens) {
    let Some(session) = app.selected.clone() else {
        return;
    };
    let m = &session.manifest;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(RichText::new(&m.id).font(egui::FontId::monospace(16.0)).color(t.text));
            let mut line = vec![widgets::fmt_started(&m.started_at), widgets::fmt_duration(m.duration_s)];
            if !m.participant.is_empty() {
                line.push(format!("participant {}", m.participant));
            }
            if !m.condition.is_empty() {
                line.push(m.condition.clone());
            }
            ui.label(RichText::new(line.join("  ·  ")).size(11.5).color(t.text_dim));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let (running, progress, message, error, failed) = {
                let job = &app.jobs.pipeline;
                (job.running(), job.progress, job.message.clone(), job.error.clone(), job.session_id.is_none())
            };
            if running {
                if ui.button("Cancel").clicked() {
                    app.jobs.cancel("pipeline");
                }
                ui.add(
                    egui::ProgressBar::new((progress / 100.0).clamp(0.0, 1.0))
                        .desired_width(220.0)
                        .text(RichText::new(if message.is_empty() { "starting…".to_string() } else { message }).size(10.5)),
                );
            } else {
                let analyzed = app.review.results.as_ref().is_some_and(|r| r.analyzed());
                let label = if analyzed { "Re-analyze" } else { "Analyze" };
                let ready = app.jobs.sidecar.is_some() && !app.jobs.any_running()
                    && (m.source != "device" || m.finished_at.is_some());
                let button = egui::Button::new((
                    theme::icon(icons::PLAY).size(13.0).color(t.text),
                    RichText::new(label).font(theme::semibold(12.5)).color(t.text),
                ))
                .fill(if analyzed { t.field } else { t.accent_soft })
                .min_size(egui::vec2(120.0, 30.0));
                if ui
                    .add_enabled(ready, button)
                    .on_hover_text("Run signal → vision → fusion → behavior and save the outputs in this session's pipeline/ folder")
                    .on_disabled_hover_text("The analysis backend is busy or unavailable")
                    .clicked()
                {
                    app.run_pipeline();
                }
                if let Some(error) = error
                    && failed
                {
                    ui.label(RichText::new("last run failed — see Log").size(11.0).color(t.danger)).on_hover_text(error);
                }
            }
        });
    });
}

fn view_tabs(app: &mut NutriGlassApp, ui: &mut egui::Ui) {
    let bottom = ui.cursor().top() + 32.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        for view in ReviewView::ALL {
            if widgets::page_tab(ui, app.review.view == view, view.label(), bottom).clicked() {
                app.review.view = view;
            }
        }
    });
    ui.add_space(2.0);
}
