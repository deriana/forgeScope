//! Draws what is inside of the files of a program.

use eframe::egui::{
    Align2, Button, CentralPanel, Color32, CornerRadius, FontId, Frame, Label, Rect, RichText,
    ScrollArea, Sense, SidePanel, TextEdit, TextStyle, TextWrapMode, Ui, pos2, vec2,
};
use forgescope_binary::{Ability, Section, Symbol};
use forgescope_monitor::clean;

use crate::inside::{Code, Contents, Inside, Page, name};
use crate::style;

/// What the user wants to do. It is done after drawing.
enum Action {
    Show(u64),
    Typed,
    Back,
}

pub fn draw(ui: &mut Ui, inside: &mut Inside) {
    if inside.files.is_empty() {
        ui.weak("Windows does not tell which files this program consists of.");
        return;
    }
    let width = (ui.available_width() * 0.28).clamp(120.0, 250.0);
    SidePanel::left("files")
        .exact_width(width)
        .resizable(false)
        .frame(Frame::NONE.inner_margin(vec2(0.0, 4.0)))
        .show_inside(ui, |ui| files(ui, inside));
    CentralPanel::default()
        .frame(Frame::NONE.inner_margin(vec2(10.0, 4.0)))
        .show_inside(ui, |ui| file(ui, inside));
}

fn files(ui: &mut Ui, inside: &mut Inside) {
    ui.add(
        TextEdit::singleline(&mut inside.file_filter)
            .hint_text("Find a file")
            .desired_width(f32::INFINITY),
    );
    let filter = inside.file_filter.trim().to_lowercase();
    let files = inside.files.iter();
    let found: Vec<_> = files
        .filter(|path| name(path).to_lowercase().contains(&filter))
        .cloned()
        .collect();
    let height = ui.spacing().interact_size.y;
    ScrollArea::vertical()
        .id_salt("files")
        .auto_shrink(false)
        .show_rows(ui, height, found.len(), |ui, rows| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            for path in &found[rows] {
                let is_current = inside.file.as_ref() == Some(path);
                let row = ui.selectable_label(is_current, name(path));
                if row.on_hover_text(clean(&path.to_string_lossy())).clicked() {
                    inside.open(path);
                }
            }
        });
}

fn file(ui: &mut Ui, inside: &mut Inside) {
    let Some(path) = inside.file.clone() else {
        return;
    };
    let can_go_back = inside.can_go_back();
    let contents = match &inside.contents {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(format!("Reading {}", name(&path)));
            });
            return;
        }
        Some(Err(problem)) => {
            ui.colored_label(ui.visuals().error_fg_color, clean(problem));
            return;
        }
        Some(Ok(contents)) => contents,
    };
    let binary = &contents.binary;
    ui.horizontal(|ui| {
        ui.strong(name(&path));
        let mut about = format!(
            "{} for {}, {}",
            binary.format,
            binary.architecture,
            size(contents.size)
        );
        if binary.function_count() > 0 {
            about += &format!(", {} functions", binary.function_count());
        }
        if contents.has_symbols {
            about += ", with their names";
        }
        ui.add(Label::new(RichText::new(about).weak()).truncate());
    });
    ui.horizontal(|ui| {
        let page = &mut inside.page;
        ui.selectable_value(page, Page::Overview, "Overview");
        ui.selectable_value(page, Page::Imports, "Imports")
            .on_hover_text("The functions of other files that it asks for.");
        ui.selectable_value(page, Page::Exports, "Exports")
            .on_hover_text("The functions that it offers to other files.");
        ui.selectable_value(page, Page::Code, "Code")
            .on_hover_text("The machine code. Click on a call to follow it.");
    });
    ui.add_space(4.0);
    let mut action = None;
    match inside.page {
        Page::Overview => overview(ui, contents),
        Page::Imports => {
            symbols(ui, &mut inside.filter, &binary.imports, &mut None);
        }
        Page::Exports => symbols(ui, &mut inside.filter, &binary.exports, &mut action),
        Page::Code => {
            if inside.code.is_none() && inside.problem.is_none() && binary.entry == 0 {
                ui.weak("This file does not begin to run by itself. Choose an exported function.");
            }
            let position = &mut inside.position;
            ui.horizontal(|ui| {
                let back = ui.add_enabled(can_go_back, Button::new("Back"));
                if back.clicked() {
                    action = Some(Action::Back);
                }
                let start = ui.add_enabled(binary.entry != 0, Button::new("Beginning"));
                if start
                    .on_hover_text("The first code of this file that runs.")
                    .clicked()
                {
                    action = Some(Action::Show(binary.entry));
                }
                let field = TextEdit::singleline(position)
                    .hint_text("Go to 0x18a4")
                    .desired_width(130.0);
                let field = ui.add(field).on_hover_text(
                    "The distance from the start of the file in memory, as `watch` shows it.",
                );
                let is_done = field.lost_focus();
                if is_done && ui.input(|input| input.key_pressed(eframe::egui::Key::Enter)) {
                    action = Some(Action::Typed);
                }
            });
            if let Some(problem) = &inside.problem {
                ui.colored_label(ui.visuals().warn_fg_color, problem);
            }
            let is_new = std::mem::take(&mut inside.is_new);
            if let Some(shown) = &inside.code {
                code(ui, shown, is_new, &mut action);
            } else if binary.entry != 0
                && inside.problem.is_none()
                && !inside.is_waiting
                && action.is_none()
            {
                action = Some(Action::Show(binary.entry));
            }
        }
    }
    match action {
        Some(Action::Show(rva)) => inside.go_to(rva),
        Some(Action::Typed) => inside.go_to_typed(),
        Some(Action::Back) => inside.go_back(),
        None => {}
    }
}

fn overview(ui: &mut Ui, contents: &Contents) {
    ScrollArea::vertical()
        .id_salt("overview")
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.strong("What it could do");
            if contents.abilities.is_empty() {
                ui.weak("Nothing that ForgeScope knows. It asks for no function that stands out.");
            } else {
                ui.weak("Judging by the functions of Windows that it asks for. It may never use them, and most of this is normal.");
                ui.add_space(4.0);
                let columns = if ui.available_width() > 460.0 { 2 } else { 1 };
                for row in contents.abilities.chunks(columns) {
                    ui.columns(columns, |columns| {
                        for (ui, ability) in columns.iter_mut().zip(row) {
                            card(ui, ability);
                        }
                    });
                }
            }
            ui.add_space(10.0);
            ui.strong("What the file consists of");
            ui.add_space(2.0);
            sections(ui, &contents.binary.sections);
        });
}

fn card(ui: &mut Ui, ability: &Ability) {
    style::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(ability.title).strong().size(14.5));
        ui.weak(ability.meaning);
        let functions = clean(&ability.functions.join(", "));
        let color = ui.visuals().hyperlink_color;
        let text = RichText::new(&functions)
            .monospace()
            .size(11.0)
            .color(color);
        // All of them appear under the mouse.
        ui.add(Label::new(text).truncate());
    });
}

/// What a section is for, going by what may be done with it.
fn purpose(section: &Section) -> (&'static str, Color32) {
    match (section.execute, section.write) {
        (true, false) => ("Code", style::BLUE),
        (true, true) => ("Code that can change itself", style::RED),
        (false, true) => ("Data that can change", style::ORANGE),
        (false, false) => ("Fixed data", style::GREEN),
    }
}

/// A bar that shows how large the parts are, and a list of them.
fn sections(ui: &mut Ui, sections: &[Section]) {
    let total: u64 = sections.iter().map(|section| section.file_size).sum();
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(bar);
    let mut left = bar.left();
    for section in sections {
        let share = section.file_size as f64 / total.max(1) as f64;
        let right = left + bar.width() * share as f32;
        let part = Rect::from_min_max(pos2(left, bar.top()), pos2(right, bar.bottom()));
        // The gap keeps neighbours of the same color apart.
        let part = part.with_max_x((right - 2.0).max(left));
        painter.rect_filled(part, CornerRadius::same(2), purpose(section).1);
        left = right;
    }
    for section in sections {
        let (purpose, color) = purpose(section);
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(dot, 2.0, color);
            ui.add_sized(
                [90.0, 16.0],
                Label::new(RichText::new(clean(&section.name)).monospace()).truncate(),
            );
            let text = format!("{purpose}, {}", size(section.file_size));
            ui.add(Label::new(RichText::new(text).weak()).truncate());
        });
    }
}

/// Exported functions can be clicked to see their code.
fn symbols(ui: &mut Ui, filter: &mut String, symbols: &[Symbol], action: &mut Option<Action>) {
    ui.add(
        TextEdit::singleline(filter)
            .hint_text("Only with this text, such as File")
            .desired_width(f32::INFINITY),
    );
    let text = filter.trim().to_lowercase();
    let contains = |name: &str| name.to_lowercase().contains(&text);
    let found: Vec<&Symbol> = symbols
        .iter()
        .filter(|symbol| contains(&symbol.name) || contains(&symbol.library))
        .collect();
    ui.weak(format!("{} of {}", found.len(), symbols.len()));
    let height = ui.text_style_height(&TextStyle::Monospace);
    ScrollArea::vertical()
        .id_salt("symbols")
        .auto_shrink(false)
        .show_rows(ui, height, found.len(), |ui, rows| {
            for symbol in &found[rows] {
                let name = clean(&symbol.name);
                // Only exports have no library.
                if !symbol.library.is_empty() {
                    let text = format!("{:<28} {name}", clean(&symbol.library));
                    ui.add(Label::new(RichText::new(text).monospace()).truncate());
                    continue;
                }
                match symbol.rva {
                    Some(rva) => {
                        if ui.link(RichText::new(name).monospace()).clicked() {
                            *action = Some(Action::Show(rva));
                        }
                    }
                    None => {
                        ui.weak(RichText::new(format!("{name} (in another file)")).monospace());
                    }
                }
            }
        });
}

fn code(ui: &mut Ui, code: &Code, is_new: bool, action: &mut Option<Action>) {
    let kind = match (&code.name, code.is_function) {
        (Some(name), _) => name.clone(),
        (None, true) => "Function without a known name".into(),
        (None, false) => "Code that the file does not describe".into(),
    };
    ui.horizontal(|ui| {
        ui.strong(kind);
        let positions = RichText::new("All positions are RVAs.").weak();
        ui.add(Label::new(positions).truncate())
            .on_hover_text("They count from the start of the file in memory.");
    });
    let height = ui.text_style_height(&TextStyle::Monospace);
    let mut area = ScrollArea::both().id_salt("code").auto_shrink(false);
    if is_new {
        let lines = code.lines.iter();
        let before = lines.filter(|line| line.rva < code.rva).count();
        // Some lines before it stay visible.
        let above = before.saturating_sub(3) as f32;
        area = area.scroll_offset(vec2(0.0, above * (height + ui.spacing().item_spacing.y)));
    }
    area.show_rows(ui, height, code.lines.len(), |ui, rows| {
        for line in &code.lines[rows] {
            ui.horizontal(|ui| {
                ui.set_height(height);
                ui.spacing_mut().interact_size.y = height;
                let (mark, _) = ui.allocate_exact_size(vec2(8.0, height), Sense::hover());
                if line.rva == code.rva {
                    let color = ui.visuals().hyperlink_color;
                    let font = FontId::monospace(height * 0.8);
                    ui.painter()
                        .text(mark.center(), Align2::CENTER_CENTER, ">", font, color);
                }
                let mono = |text: String| RichText::new(text).monospace();
                // Long instructions are rare, and their first bytes tell enough.
                let bytes: String = line.bytes.chars().take(23).collect();
                let position = mono(format!("+0x{:<8x} {bytes:<23}", line.rva));
                ui.add(Label::new(position.weak()).extend());
                let text = mono(line.text.clone());
                match line.target {
                    Some(target) => {
                        if ui.link(text).on_hover_text("Go there").clicked() {
                            *action = Some(Action::Show(target));
                        }
                    }
                    None => {
                        ui.add(Label::new(text).extend());
                    }
                }
                if let Some(note) = &line.note {
                    let note = mono(note.clone()).color(style::GREEN);
                    ui.add(Label::new(note).extend());
                }
            });
        }
    });
}

fn size(bytes: u64) -> String {
    let kibibytes = bytes as f64 / 1024.0;
    if kibibytes < 1024.0 {
        format!("{kibibytes:.0} KiB")
    } else {
        format!("{:.1} MiB", kibibytes / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_have_a_fitting_unit() {
        assert_eq!(size(166_400), "162 KiB");
        assert_eq!(size(5_328_384), "5.1 MiB");
    }
}
