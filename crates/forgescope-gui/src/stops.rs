//! Draws the buttons for a stopped program, and its registers and stack.

use eframe::egui::{
    Button, ComboBox, Key, Label, Modifiers, RichText, ScrollArea, TextStyle, TextWrapMode, Ui,
};
use forgescope_locate::Halt;

use crate::app::Repaint;
use crate::debugger::{Debugger, Go, Session};
use crate::style;

/// The height of the registers and the stack.
pub const HEIGHT: f32 = 230.0;

/// What the program does at the moment, and how to go on. It is visible in all
/// tabs, because a program that stands still looks as if it had crashed.
pub fn bar(ui: &mut Ui, debugger: &mut Debugger, repaint: &Repaint) {
    question(ui, debugger, repaint);
    if let Some(news) = debugger.news.clone() {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(style::ORANGE, news);
            if ui.small_button("OK").clicked() {
                debugger.news = None;
            }
        });
    }
    let Some(session) = &debugger.session else {
        return;
    };
    let is_stopped = session.is_stopped();
    let mut go = None;
    let mut detach = false;
    style::card(ui).inner_margin(6).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            if is_stopped {
                ui.colored_label(style::ORANGE, RichText::new("Stopped").strong());
            } else if session.is_attached {
                ui.colored_label(style::GREEN, "Running");
            } else {
                ui.weak("Attaching");
            }
            for (title, key, shift, wanted, explanation) in [
                ("Continue", Key::F5, false, Go::On, "Run to the next stop."),
                (
                    "Step into",
                    Key::F11,
                    false,
                    Go::Into,
                    "Run one instruction. A call leads into the other function.",
                ),
                (
                    "Step over",
                    Key::F10,
                    false,
                    Go::Over,
                    "Run one instruction. A call runs as a whole.",
                ),
                (
                    "Step out",
                    Key::F11,
                    true,
                    Go::Out,
                    "Run until this function is done.",
                ),
            ] {
                let modifiers = if shift {
                    Modifiers::SHIFT
                } else {
                    Modifiers::NONE
                };
                let shift = if shift { "Shift+" } else { "" };
                let button = ui
                    .add_enabled(is_stopped, Button::new(title))
                    .on_hover_text(format!("{explanation} ({shift}{})", key.name()));
                let is_pressed = is_stopped
                    && ui.input_mut(|input| {
                        input.modifiers.shift == modifiers.shift && input.key_pressed(key)
                    });
                if button.clicked() || is_pressed {
                    go = Some(wanted);
                }
            }
            let button = ui.button("Detach");
            detach = button
                .on_hover_text("Remove all stops, and let the program run on by itself.")
                .clicked();
            ui.weak(describe(session));
        });
    });
    if let Some(go) = go {
        debugger.go(go);
    } else if detach {
        debugger.detach();
    }
}

fn describe(session: &Session) -> String {
    match &session.halt {
        Some(halt) if session.is_stopped() => {
            let place = halt.place.as_ref();
            let place = place.map_or_else(|| "generated code".into(), ToString::to_string);
            format!("at {place}, thread {}", halt.hit.thread_id)
        }
        _ => {
            let count = session.spots.len();
            let places = if count == 1 { "place" } else { "places" };
            format!("process {}, stops at {count} {places}", session.pid)
        }
    }
}

/// Tells what attaching means before it happens.
fn question(ui: &mut Ui, debugger: &mut Debugger, repaint: &Repaint) {
    let Some(question) = &mut debugger.question else {
        return;
    };
    let mut answer = None;
    style::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.strong(format!(
            "Stop the program whenever it gets to +0x{:x}?",
            question.spot.rva
        ));
        ui.label("It then stands still, and does not react, until you let it go on. ForgeScope attaches as a debugger for that. It does not change the memory of the program.");
        ui.colored_label(
            style::ORANGE,
            "Do not use this on games with anti-cheat, which can block your account. Do not end ForgeScope by force meanwhile, as the program would crash at the next stop.",
        );
        ui.horizontal(|ui| {
            match (&question.pids[..], &mut question.pid) {
                ([_, _, ..], Some(pid)) => {
                    ComboBox::from_label("Which of its processes")
                        .selected_text(pid.to_string())
                        .show_ui(ui, |ui| {
                            for known in &question.pids {
                                ui.selectable_value(pid, *known, known.to_string());
                            }
                        });
                }
                (_, None) => {
                    ui.weak("No process that can be examined has loaded this file.");
                }
                _ => {}
            }
            if question.pid.is_some() && ui.button("Attach").clicked() {
                answer = Some(true);
            }
            if ui.button("Cancel").clicked() {
                answer = Some(false);
            }
        });
    });
    match answer {
        Some(true) => debugger.attach(repaint.clone()),
        Some(false) => debugger.question = None,
        None => {}
    }
}

/// The registers on the left, and the stack on the right.
pub fn values(ui: &mut Ui, halt: &Halt, before: Option<&[u64]>, is_stopped: bool) {
    if !is_stopped {
        ui.disable();
    }
    let height = ui.text_style_height(&TextStyle::Monospace);
    // More of them fit without the space for buttons.
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.columns(2, |columns| {
        let ui = &mut columns[0];
        ui.horizontal(|ui| {
            ui.strong("Registers")
                .on_hover_text("Orange ones have changed since the last stop.");
            if let Some(jumps) = halt.will_jump() {
                let text = if jumps { "will jump" } else { "will not jump" };
                ui.colored_label(style::BLUE, text)
                    .on_hover_text("What the next instruction does with the current values.");
            }
        });
        let count = halt.registers.len();
        ScrollArea::vertical()
            .id_salt("registers")
            .auto_shrink(false)
            .show_rows(ui, height, count, |ui, rows| {
                for index in rows {
                    let known = &halt.registers[index];
                    let old = before.and_then(|values| values.get(index));
                    let has_changed = old.is_some_and(|old| *old != known.value);
                    let color = has_changed.then_some(style::ORANGE);
                    let name = format!("{:<3}", known.name);
                    let meaning = known.meaning.as_deref().map(|text| (text, style::GREEN));
                    line(ui, &name, known.value, color, meaning);
                }
            });

        let ui = &mut columns[1];
        ui.horizontal(|ui| {
            ui.strong("Stack").on_hover_text(
                "The newest value is on top. Blue ones tell where functions return to.",
            );
        });
        ScrollArea::vertical()
            .id_salt("stack")
            .auto_shrink(false)
            .show_rows(ui, height, halt.stack.len(), |ui, rows| {
                for slot in &halt.stack[rows] {
                    let name = format!("+{:<3x}", slot.address - halt.hit.rsp);
                    let color = if slot.is_return {
                        style::BLUE
                    } else {
                        style::GREEN
                    };
                    let meaning = slot.meaning.as_deref().map(|text| (text, color));
                    line(ui, &name, slot.value, None, meaning);
                }
            });
    });
}

fn line(
    ui: &mut Ui,
    name: &str,
    value: u64,
    color: Option<eframe::egui::Color32>,
    meaning: Option<(&str, eframe::egui::Color32)>,
) {
    ui.horizontal(|ui| {
        ui.set_height(ui.text_style_height(&TextStyle::Monospace));
        ui.spacing_mut().interact_size.y = 0.0;
        ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
        ui.label(RichText::new(name).monospace().weak());
        let text = RichText::new(format!("{value:016x}")).monospace();
        let text = match color {
            Some(color) => text.color(color),
            None => text,
        };
        // Numbers are easier to read in the usual way.
        let signed = value.cast_signed();
        ui.label(text).on_hover_text(format!("{signed}"));
        if let Some((meaning, color)) = meaning {
            let text = RichText::new(meaning).color(color);
            ui.add(Label::new(text).truncate());
        } else if signed.unsigned_abs() < 1_000_000 {
            ui.weak(signed.to_string());
        }
    });
}
