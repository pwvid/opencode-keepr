//! Monochrome theme: flat fills, square corners, no shadows, no animations,
//! and hover visuals identical to the resting state.

use std::sync::Arc;

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow, Stroke,
    Style, TextStyle, Visuals, vec2,
};

pub const BG: Color32 = Color32::from_rgb(0x0b, 0x0b, 0x0b);
pub const PANEL: Color32 = Color32::from_rgb(0x15, 0x15, 0x15);
pub const PANEL_2: Color32 = Color32::from_rgb(0x1b, 0x1b, 0x1b);
pub const BORDER: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2a);
pub const TEXT: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
pub const MUTED: Color32 = Color32::from_rgb(0x8c, 0x8c, 0x8c);
pub const DIM: Color32 = Color32::from_rgb(0x5c, 0x5c, 0x5c);

/// The only colors in the UI that are not gray.
pub const GREEN: Color32 = Color32::from_rgb(0x2e, 0xcc, 0x71);
pub const AMBER: Color32 = Color32::from_rgb(0xf2, 0xb3, 0x18);
pub const RED: Color32 = Color32::from_rgb(0xe7, 0x4c, 0x3c);
pub const GRAY: Color32 = Color32::from_rgb(0x80, 0x80, 0x80);

/// The single brand accent: the `keepr` half of the wordmark, primary buttons,
/// active navigation and switches. Nothing else is allowed a hue.
pub const ACCENT: Color32 = Color32::from_rgb(0xff, 0x7a, 0x45);

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);

    let mut style: Style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.animation_time = 0.0;
    style.visuals = visuals();
    style.text_styles = text_styles();
    style.spacing.item_spacing = vec2(10.0, 8.0);
    style.spacing.button_padding = vec2(14.0, 7.0);
    style.spacing.interact_size = vec2(40.0, 30.0);
    style.spacing.window_margin = Margin::same(0);
    style.spacing.menu_margin = Margin::same(4);
    style.spacing.indent = 16.0;
    style.spacing.scroll.floating = false;
    style.spacing.scroll.bar_width = 6.0;
    style.spacing.scroll.bar_inner_margin = 2.0;
    style.spacing.scroll.bar_outer_margin = 2.0;
    // Draw the scrollbar with the widget fill, not the text color: a white bar
    // is the loudest thing on an otherwise monochrome window.
    style.spacing.scroll.foreground_color = false;
    ctx.set_style_of(egui::Theme::Dark, style);
}

fn visuals() -> Visuals {
    let mut visuals = Visuals::dark();

    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT);
    visuals.window_fill = BG;
    visuals.panel_fill = BG;
    visuals.extreme_bg_color = PANEL;
    visuals.faint_bg_color = PANEL;
    visuals.window_stroke = Stroke::new(1.0, BORDER);
    visuals.window_corner_radius = CornerRadius::ZERO;
    visuals.menu_corner_radius = CornerRadius::ZERO;
    visuals.window_shadow = Shadow::NONE;
    visuals.popup_shadow = Shadow::NONE;
    visuals.hyperlink_color = TEXT;
    visuals.warn_fg_color = MUTED;
    visuals.error_fg_color = MUTED;
    visuals.selection.bg_fill = Color32::from_gray(52);
    visuals.selection.stroke = Stroke::new(1.0, Color32::from_gray(190));
    visuals.text_cursor.stroke = Stroke::new(1.0, TEXT);
    visuals.text_cursor.preview = false;
    visuals.text_cursor.blink = false;

    let resting = egui::style::WidgetVisuals {
        bg_fill: PANEL_2,
        weak_bg_fill: PANEL_2,
        bg_stroke: Stroke::new(1.0, BORDER),
        corner_radius: CornerRadius::ZERO,
        fg_stroke: Stroke::new(1.0, TEXT),
        expansion: 0.0,
    };

    visuals.widgets.noninteractive = egui::style::WidgetVisuals {
        bg_fill: PANEL,
        weak_bg_fill: PANEL,
        bg_stroke: Stroke::new(1.0, BORDER),
        corner_radius: CornerRadius::ZERO,
        fg_stroke: Stroke::new(1.0, TEXT),
        expansion: 0.0,
    };
    visuals.widgets.inactive = resting;
    // No hover information anywhere: the hovered state is the resting state.
    visuals.widgets.hovered = resting;
    visuals.widgets.active = egui::style::WidgetVisuals {
        bg_fill: Color32::from_gray(38),
        weak_bg_fill: Color32::from_gray(38),
        bg_stroke: Stroke::new(1.0, Color32::from_gray(70)),
        corner_radius: CornerRadius::ZERO,
        fg_stroke: Stroke::new(1.0, TEXT),
        expansion: 0.0,
    };
    visuals.widgets.open = resting;

    visuals
}

fn text_styles() -> std::collections::BTreeMap<TextStyle, FontId> {
    let mut styles = std::collections::BTreeMap::new();
    styles.insert(
        TextStyle::Heading,
        FontId::new(24.0, FontFamily::Proportional),
    );
    styles.insert(TextStyle::Body, FontId::new(14.0, FontFamily::Proportional));
    styles.insert(
        TextStyle::Button,
        FontId::new(13.5, FontFamily::Proportional),
    );
    styles.insert(
        TextStyle::Small,
        FontId::new(11.5, FontFamily::Proportional),
    );
    styles.insert(
        TextStyle::Monospace,
        FontId::new(12.5, FontFamily::Monospace),
    );
    styles
}

fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut loaded = false;

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts
            .font_data
            .insert("segoe_ui".into(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "segoe_ui".into());
        loaded = true;
    }

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts
            .font_data
            .insert("consola".into(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(0, "consola".into());
        loaded = true;
    }

    if loaded {
        ctx.set_fonts(fonts);
    }
}
