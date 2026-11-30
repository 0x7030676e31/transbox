use super::theme::*;
use eframe::egui::{self, Align, Align2, Button, Color32, Margin, Response, RichText, Stroke, Ui};

pub fn title(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).heading().strong().color(TEXT));
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(MUTED));
    }
    ui.add_space(GAP);
}

pub fn label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED));
}

pub fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).small().color(color));
}

fn full_width(ui: &mut Ui, enabled: bool, button: Button) -> bool {
    let size = [ui.available_width(), CONTROL];
    ui.add_enabled_ui(enabled, |ui| ui.add_sized(size, button))
        .inner
        .clicked()
}

pub fn primary(ui: &mut Ui, text: &str) -> bool {
    full_width(
        ui,
        true,
        Button::new(RichText::new(text).strong().color(ON_ACCENT))
            .fill(ACCENT)
            .stroke(Stroke::NONE),
    )
}

pub fn secondary(ui: &mut Ui, text: &str) -> bool {
    full_width(ui, true, Button::new(text))
}

pub fn danger(ui: &mut Ui, enabled: bool, text: &str) -> bool {
    full_width(
        ui,
        enabled,
        Button::new(RichText::new(text).strong().color(Color32::WHITE))
            .fill(DANGER_FILL)
            .stroke(Stroke::NONE),
    )
}

/// A quiet text action for secondary choices.
pub fn link(ui: &mut Ui, text: &str) -> bool {
    ui.vertical_centered(|ui| {
        ui.add(
            Button::new(RichText::new(text).small().color(MUTED))
                .frame(false)
                .min_size(egui::vec2(0.0, 28.0)),
        )
    })
    .inner
    .clicked()
}

pub fn input(ui: &mut Ui, value: &mut String, id: &str, hint: &str, secret: bool) -> Response {
    ui.add_sized(
        [ui.available_width(), CONTROL],
        egui::TextEdit::singleline(value)
            .id_salt(id)
            .password(secret)
            .char_limit(256)
            .margin(Margin::symmetric(12, 0))
            .align(Align2::LEFT_CENTER)
            .hint_text(hint),
    )
}

pub fn password(ui: &mut Ui, value: &mut String, id: &str, hint: &str) -> Response {
    let response = input(ui, value, id, hint, true);
    // Password values must not be recoverable through a later Ctrl+Z in
    // an apparently empty field after an unlock attempt or reset.
    if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), response.id) {
        state.clear_undoer();
        state.store(ui.ctx(), response.id);
    }
    response
}

pub fn card(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(SURFACE)
        .corner_radius(RADIUS)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Rows of text are not controls and need no control height.
            ui.spacing_mut().interact_size.y = 20.0;
            contents(ui);
        });
}

/// A name on the left and its value on the right.
pub fn row(ui: &mut Ui, name: &str, value: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(value).color(color)).truncate());
        });
    });
}
