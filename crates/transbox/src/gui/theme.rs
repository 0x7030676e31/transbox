//! One palette and spacing scale for every screen.
use eframe::egui::{self, Color32, CornerRadius, FontId, Stroke, TextStyle};

/// Fits a 1080p screen at 150% scaling, title bar included.
pub const WINDOW: [f32; 2] = [440.0, 600.0];
/// Space between the window edge and content: sides, then top and bottom.
pub const MARGIN: (i8, i8) = (32, 24);
/// Within a group, between groups, and between sections.
pub const TIGHT: f32 = 6.0;
pub const GAP: f32 = 16.0;
pub const SECTION: f32 = 24.0;
/// Height shared by inputs, selectors and buttons.
pub const CONTROL: f32 = 40.0;
pub const RADIUS: u8 = 8;

pub const BACKGROUND: Color32 = Color32::from_rgb(19, 24, 32);
pub const SURFACE: Color32 = Color32::from_rgb(28, 35, 46);
pub const INPUT: Color32 = Color32::from_rgb(12, 17, 24);
pub const BORDER: Color32 = Color32::from_rgb(48, 58, 73);
pub const TEXT: Color32 = Color32::from_rgb(226, 231, 239);
pub const MUTED: Color32 = Color32::from_rgb(155, 165, 181);
pub const ACCENT: Color32 = Color32::from_rgb(104, 218, 191);
pub const ON_ACCENT: Color32 = Color32::from_rgb(12, 28, 26);
pub const WARNING: Color32 = Color32::from_rgb(240, 190, 100);
pub const DANGER: Color32 = Color32::from_rgb(255, 128, 128);
pub const DANGER_FILL: Color32 = Color32::from_rgb(140, 42, 52);

pub fn apply(ctx: &egui::Context) {
    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = INPUT;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.3);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    let radius = CornerRadius::same(RADIUS);
    for (widget, fill, border) in [
        (&mut visuals.widgets.noninteractive, BACKGROUND, BORDER),
        (&mut visuals.widgets.inactive, SURFACE, BORDER),
        (&mut visuals.widgets.hovered, BORDER, MUTED),
        (&mut visuals.widgets.active, BORDER, ACCENT),
        (&mut visuals.widgets.open, SURFACE, ACCENT),
    ] {
        widget.corner_radius = radius;
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, border);
        widget.fg_stroke.color = TEXT;
        widget.expansion = 0.0;
    }
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(10.0, TIGHT);
    style.spacing.button_padding = egui::vec2(14.0, 8.0);
    style.spacing.interact_size.y = CONTROL;
    style.spacing.icon_width = 18.0;
    style.spacing.combo_height = 220.0;
    for (name, size) in [
        (TextStyle::Heading, 26.0),
        (TextStyle::Body, 14.0),
        (TextStyle::Button, 14.0),
        (TextStyle::Small, 12.0),
    ] {
        style.text_styles.insert(name, FontId::proportional(size));
    }
    ctx.set_style_of(egui::Theme::Dark, style);
    ctx.set_theme(egui::Theme::Dark);
}
