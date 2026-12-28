//! Colors and distances of the window.

use eframe::egui::{Color32, Context, CornerRadius, Frame, Stroke, Theme, Ui, Visuals, vec2};

pub const BLUE: Color32 = Color32::from_rgb(77, 148, 235);
pub const GREEN: Color32 = Color32::from_rgb(38, 166, 121);
pub const ORANGE: Color32 = Color32::from_rgb(222, 122, 52);
pub const RED: Color32 = Color32::from_rgb(230, 92, 92);

/// The window follows the light or dark theme of the system. The light one stays
/// as egui has it, apart from the distances.
pub fn apply(context: &Context) {
    let mut dark = Visuals::dark();
    dark.panel_fill = Color32::from_rgb(18, 21, 28);
    dark.window_fill = Color32::from_rgb(24, 28, 37);
    dark.extreme_bg_color = Color32::from_rgb(11, 13, 18);
    dark.faint_bg_color = Color32::from_rgb(27, 32, 42);
    dark.hyperlink_color = BLUE;
    dark.selection.bg_fill = Color32::from_rgb(35, 82, 140);
    dark.weak_text_color = Some(Color32::from_rgb(143, 152, 168));
    dark.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(43, 50, 64));
    dark.widgets.noninteractive.fg_stroke.color = Color32::from_rgb(208, 214, 224);
    dark.widgets.inactive.weak_bg_fill = Color32::from_rgb(40, 47, 61);
    dark.widgets.inactive.bg_fill = Color32::from_rgb(48, 56, 72);
    dark.widgets.hovered.weak_bg_fill = Color32::from_rgb(52, 61, 79);
    context.set_visuals_of(Theme::Dark, dark);
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 5.0);
        style.spacing.button_padding = vec2(9.0, 3.0);
        style.spacing.interact_size.y = 22.0;
        let widgets = &mut style.visuals.widgets;
        for widget in [
            &mut widgets.noninteractive,
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            widget.corner_radius = CornerRadius::same(4);
        }
    });
}

/// A box around things that belong together.
pub fn card(ui: &Ui) -> Frame {
    let visuals = ui.visuals();
    Frame::NONE
        .fill(visuals.faint_bg_color)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(8)
        .inner_margin(10)
}
