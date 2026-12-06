//! The design system: colour tokens, radii and type. Panels read [`Tokens::get`] and never spell a hex
//! value, so the dark and light themes apply everywhere.
//!
//! The look follows the NutriGlass sibling studio UI: layered near-black surfaces, soft rounded cards,
//! Inter for text, one mint accent, and the same red/green/blue trio for signal series.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Visuals};
use std::sync::Arc;

/// The available themes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ThemeKind {
    #[default]
    Dark,
    Light,
}

impl ThemeKind {
    /// The other theme.
    pub fn toggled(self) -> Self {
        match self {
            ThemeKind::Dark => ThemeKind::Light,
            ThemeKind::Light => ThemeKind::Dark,
        }
    }
}

/// Colour and shape tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub kind: ThemeKind,
    // Surfaces, darkest to lightest in the dark theme.
    /// Behind the workspace content.
    pub viewport: Color32,
    /// Title bar, navigation rail and status bar.
    pub chrome: Color32,
    /// Panels inside the workspace.
    pub panel: Color32,
    /// Cards, popups and windows.
    pub card: Color32,
    pub card_border: Color32,
    /// Text fields and other inset controls.
    pub field: Color32,
    pub field_border: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub separator: Color32,
    // Text.
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    // Accent.
    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_text: Color32,
    // Meaning.
    pub success: Color32,
    pub warning: Color32,
    pub danger: Color32,
    pub shadow: Color32,
    // Signal/plot series. The axis colours are inherited from the 3D sibling and doubled as semantic
    // aliases so panels never hard-code a series colour:
    //   axis_x (red)    = danger / bite markers
    //   axis_y (green)  = jaw activity
    //   axis_z (blue)   = filtered envelope
    //   plot_accent     = envelope
    //   plot_secondary  = filtered
    //   plot_muted      = noise / faint reference
    //   bite            = camera bite markers
    //   jaw             = jaw activity line
    pub axis_x: Color32,
    pub axis_y: Color32,
    pub axis_z: Color32,
    pub plot_accent: Color32,
    pub plot_secondary: Color32,
    pub plot_muted: Color32,
    pub bite: Color32,
    pub jaw: Color32,
    // Shape.
    pub radius_sm: f32,
    pub radius: f32,
    pub radius_lg: f32,
}

/// Parses `#rrggbb` or `#rrggbbaa`. Tokens are compile-time data, so a bad literal is a bug and panics.
const fn hex(s: &str) -> Color32 {
    const fn nib(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            b'A'..=b'F' => c - b'A' + 10,
            _ => panic!("bad hex digit in colour token"),
        }
    }
    const fn byte(b: &[u8], i: usize) -> u8 {
        nib(b[i]) * 16 + nib(b[i + 1])
    }
    let b = s.as_bytes();
    assert!(b[0] == b'#' && (b.len() == 7 || b.len() == 9), "colour tokens are #rrggbb or #rrggbbaa");
    let a = if b.len() == 9 { byte(b, 7) } else { 255 };
    Color32::from_rgba_unmultiplied_const(byte(b, 1), byte(b, 3), byte(b, 5), a)
}

const DARK: Tokens = Tokens {
    kind: ThemeKind::Dark,
    viewport: hex("#0c0d10"),
    chrome: hex("#131418"),
    panel: hex("#17191d"),
    card: hex("#1f2227"),
    card_border: hex("#2a2e35"),
    field: hex("#0f1013"),
    field_border: hex("#2a2d33"),
    hover: hex("#262a30"),
    pressed: hex("#2d323a"),
    separator: hex("#23262c"),
    text: hex("#e4e7ec"),
    text_dim: hex("#9aa1ad"),
    text_faint: hex("#626976"),
    accent: hex("#4fdcab"),
    accent_soft: hex("#4fdcab2e"),
    accent_text: hex("#7ff0c6"),
    success: hex("#4fdcab"),
    warning: hex("#e9b44c"),
    danger: hex("#f0656f"),
    shadow: hex("#00000080"),
    axis_x: hex("#f0656f"),
    axis_y: hex("#86d98a"),
    axis_z: hex("#6ea6ff"),
    plot_accent: hex("#4fdcab"),
    plot_secondary: hex("#6ea6ff"),
    plot_muted: hex("#626976"),
    bite: hex("#f0656f"),
    jaw: hex("#86d98a"),
    radius_sm: 5.0,
    radius: 7.0,
    radius_lg: 10.0,
};

const LIGHT: Tokens = Tokens {
    kind: ThemeKind::Light,
    viewport: hex("#e9ebef"),
    chrome: hex("#f6f7f9"),
    panel: hex("#fbfbfc"),
    card: hex("#ffffff"),
    card_border: hex("#dde0e6"),
    field: hex("#f1f2f5"),
    field_border: hex("#d5d9e0"),
    hover: hex("#eceef2"),
    pressed: hex("#e1e4ea"),
    separator: hex("#e4e6eb"),
    text: hex("#1b1e24"),
    text_dim: hex("#5d6573"),
    text_faint: hex("#9aa1ad"),
    accent: hex("#14a77a"),
    accent_soft: hex("#14a77a26"),
    accent_text: hex("#0d7a59"),
    success: hex("#14a77a"),
    warning: hex("#c98a12"),
    danger: hex("#d63c49"),
    shadow: hex("#1b1e2426"),
    axis_x: hex("#d63c49"),
    axis_y: hex("#3e9f45"),
    axis_z: hex("#2f6fdc"),
    plot_accent: hex("#14a77a"),
    plot_secondary: hex("#2f6fdc"),
    plot_muted: hex("#9aa1ad"),
    bite: hex("#d63c49"),
    jaw: hex("#3e9f45"),
    radius_sm: 5.0,
    radius: 7.0,
    radius_lg: 10.0,
};

impl Tokens {
    /// The tokens for a theme.
    pub fn for_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::Dark => DARK,
            ThemeKind::Light => LIGHT,
        }
    }

    /// The tokens of the theme currently applied to `ctx`.
    pub fn get(ctx: &egui::Context) -> Self {
        ctx.data(|d| d.get_temp(egui::Id::new(TOKENS_ID))).unwrap_or(DARK)
    }

    /// Whether this is a dark theme.
    pub fn dark(&self) -> bool {
        self.kind == ThemeKind::Dark
    }
}

const TOKENS_ID: &str = "ng-theme-tokens";

/// The font family for headings and emphasised labels.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// The font family of the Phosphor icons.
const ICONS: &str = "phosphor";

/// An icon glyph (from `egui_phosphor::regular`) as text in the icon font.
pub fn icon(glyph: &str) -> egui::RichText {
    egui::RichText::new(glyph).family(FontFamily::Name(ICONS.into()))
}

/// An icon followed by a label, for places that take a single piece of text (nav captions).
pub fn icon_label(glyph: &str, label: &str, size: f32, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let format = |family: FontFamily| egui::TextFormat {
        font_id: FontId::new(size, family),
        color,
        valign: egui::Align::Center,
        ..Default::default()
    };
    job.append(glyph, 0.0, format(FontFamily::Name(ICONS.into())));
    job.append(label, 7.0, format(FontFamily::Proportional));
    job
}

/// Installs Inter (regular and semibold) and the Phosphor icon font.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "inter".into(),
        Arc::new(FontData::from_static(include_bytes!("../../../../assets/fonts/Inter-Regular.ttf"))),
    );
    fonts.font_data.insert(
        "inter-semibold".into(),
        Arc::new(FontData::from_static(include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf"))),
    );
    fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "inter".into());
    // Icons get a family of their own rather than joining the text fonts: Inter has glyphs of its own in
    // the Private Use Area where Phosphor's icons live, and Phosphor has blank Latin glyphs, so whichever
    // came first in one list would break the other. Use [`icon`] and [`icon_label`] to mix the two.
    fonts.font_data.insert(
        ICONS.into(),
        Arc::new(FontData::from_static(egui_phosphor::Variant::Regular.font_bytes())),
    );
    fonts.families.insert(FontFamily::Name(ICONS.into()), vec![ICONS.into()]);
    let mut semi = vec!["inter-semibold".to_string()];
    semi.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name("semibold".into()), semi);
    ctx.set_fonts(fonts);
}

/// Applies a theme's visuals and spacing to the whole app.
pub fn apply(ctx: &egui::Context, kind: ThemeKind) {
    let t = Tokens::for_kind(kind);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(TOKENS_ID), t));
    let mut v = if t.dark() { Visuals::dark() } else { Visuals::light() };
    v.panel_fill = t.panel;
    v.window_fill = t.card;
    v.window_stroke = Stroke::new(1.0, t.card_border);
    v.extreme_bg_color = t.field;
    v.faint_bg_color = t.card;
    v.code_bg_color = t.field;
    v.override_text_color = Some(t.text);
    v.hyperlink_color = t.accent;
    v.warn_fg_color = t.warning;
    v.error_fg_color = t.danger;
    v.window_corner_radius = CornerRadius::same(t.radius_lg as u8);
    v.menu_corner_radius = CornerRadius::same(t.radius as u8);
    v.window_shadow = egui::Shadow { offset: [0, 10], blur: 32, spread: 0, color: t.shadow };
    v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 20, spread: 0, color: t.shadow };
    v.selection.bg_fill = t.accent_soft;
    v.selection.stroke = Stroke::new(1.0, t.accent_text);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.striped = false;
    let r = CornerRadius::same(t.radius_sm as u8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = t.card;
    w.noninteractive.weak_bg_fill = t.card;
    w.noninteractive.bg_stroke = Stroke::new(1.0, t.separator);
    w.noninteractive.fg_stroke = Stroke::new(1.0, t.text_dim);
    w.noninteractive.corner_radius = r;
    for (wv, bg, stroke) in [
        (&mut w.inactive, t.field, t.field_border),
        (&mut w.hovered, t.hover, t.field_border),
        (&mut w.active, t.pressed, t.accent),
        (&mut w.open, t.hover, t.field_border),
    ] {
        wv.bg_fill = bg;
        wv.weak_bg_fill = bg;
        wv.bg_stroke = Stroke::new(1.0, stroke);
        wv.fg_stroke = Stroke::new(1.0, t.text);
        wv.corner_radius = r;
        wv.expansion = 0.0;
    }
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(10.5)),
            (TextStyle::Body, FontId::proportional(12.5)),
            (TextStyle::Button, FontId::proportional(12.5)),
            (TextStyle::Heading, semibold(15.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 4.0);
        s.spacing.interact_size = egui::vec2(24.0, 24.0);
        s.spacing.slider_width = 140.0;
        s.spacing.combo_width = 120.0;
        s.spacing.menu_margin = egui::Margin::same(6);
        s.spacing.window_margin = egui::Margin::same(14);
        s.spacing.icon_width = 14.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        s.visuals.indent_has_left_vline = false;
        s.interaction.tooltip_delay = 0.35;
    });
    // egui picks a style by OS appearance; both branches get the chosen palette.
    let style = ctx.global_style();
    ctx.set_style_of(egui::Theme::Light, Arc::clone(&style));
    ctx.set_style_of(egui::Theme::Dark, style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parses_rgb_and_rgba() {
        assert_eq!(hex("#ff8000"), Color32::from_rgb(255, 128, 0));
        assert_eq!(hex("#00000080"), Color32::from_rgba_unmultiplied(0, 0, 0, 128));
    }

    #[test]
    fn applying_a_theme_publishes_its_tokens() {
        let ctx = egui::Context::default();
        apply(&ctx, ThemeKind::Light);
        assert_eq!(Tokens::get(&ctx).kind, ThemeKind::Light);
    }
}
