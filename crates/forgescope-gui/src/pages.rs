//! Draws what is inside of the files of a program.

use eframe::egui::{
    Align2, Button, CentralPanel, Color32, CornerRadius, FontId, Frame, Key, Label, Rect, RichText,
    ScrollArea, Sense, SidePanel, TextEdit, TextStyle, TextWrapMode, Ui, pos2, vec2,
};
use forgescope_binary::{Ability, Section, Symbol, UseKind};
use forgescope_monitor::clean;

use crate::inside::{Code, Contents, Edit, FoundTexts, Inside, Page, Uses, Wanted, name};
use crate::notes::All;
use crate::style;

/// What the user wants to do. It is done after drawing.
enum Action {
    Show(u64),
    Typed,
    Back,
    Find(String, Wanted),
    StartEdit,
    SaveEdit,
    CancelEdit,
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
    ui.horizontal_wrapped(|ui| {
        let page = &mut inside.page;
        ui.selectable_value(page, Page::Overview, "Overview");
        ui.selectable_value(page, Page::Imports, "Imports")
            .on_hover_text("The functions of other files that it asks for.");
        ui.selectable_value(page, Page::Exports, "Exports")
            .on_hover_text("The functions that it offers to other files.");
        ui.selectable_value(page, Page::Texts, "Texts")
            .on_hover_text("Messages and names in the file. Click on one to find its code.");
        ui.selectable_value(page, Page::Code, "Code")
            .on_hover_text("The machine code. Click on a call to follow it.");
        ui.selectable_value(page, Page::Uses, "Used by")
            .on_hover_text("The code that uses a text or a function.");
    });
    ui.add_space(4.0);
    let mut action = None;
    match inside.page {
        Page::Overview => overview(ui, contents, &mut action),
        Page::Imports => symbols(ui, &mut inside.filter, &binary.imports, &mut action),
        Page::Exports => symbols(ui, &mut inside.filter, &binary.exports, &mut action),
        Page::Texts => {
            let filter = &mut inside.text_filter;
            texts(ui, filter, inside.texts.as_ref(), &mut action);
        }
        Page::Uses => {
            let notes = contents.notes.as_ref().ok();
            if let Some(title) = &inside.wanted {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(format!("Searching what uses {title}"));
                });
            } else if let Some(found) = &inside.uses {
                uses(ui, found, notes, &mut action);
            } else {
                ui.weak("Click on a text or an import, or on `Who uses it?` above some code.");
            }
        }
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
                if is_done && ui.input(|input| input.key_pressed(Key::Enter)) {
                    action = Some(Action::Typed);
                }
            });
            if let Some(problem) = &inside.problem {
                ui.colored_label(ui.visuals().warn_fg_color, problem);
            }
            let is_new = std::mem::take(&mut inside.is_new);
            if let Some(shown) = &inside.code {
                heading(ui, shown, &mut inside.edit, &mut action);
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
        Some(Action::Find(title, wanted)) => inside.find_uses(title, wanted),
        Some(Action::StartEdit) => inside.start_edit(),
        Some(Action::SaveEdit) => inside.save_edit(),
        Some(Action::CancelEdit) => inside.edit = None,
        None => {}
    }
    if inside.page == Page::Texts {
        inside.find_texts();
    }
}

fn overview(ui: &mut Ui, contents: &Contents, action: &mut Option<Action>) {
    ScrollArea::vertical()
        .id_salt("overview")
        .auto_shrink(false)
        .show(ui, |ui| {
            match &contents.notes {
                Ok(all) if all.is_empty() => {}
                Ok(all) => {
                    notes(ui, all, action);
                    ui.add_space(10.0);
                }
                Err(problem) => {
                    let text = format!("Your notes cannot be read. {problem}");
                    ui.colored_label(ui.visuals().warn_fg_color, clean(&text));
                }
            }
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

/// The functions that the user has named or described.
fn notes(ui: &mut Ui, all: &All, action: &mut Option<Action>) {
    ui.strong("Your notes");
    for (rva, note) in all {
        ui.horizontal(|ui| {
            let title = if note.name.is_empty() {
                format!("+0x{rva:x}")
            } else {
                clean(&note.name)
            };
            if ui.link(RichText::new(title).monospace()).clicked() {
                *action = Some(Action::Show(*rva));
            }
            ui.add(Label::new(RichText::new(clean(&note.text)).weak()).truncate());
        });
    }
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

/// Exported functions lead to their code, and imported ones to their users.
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
                    let library = clean(&symbol.library);
                    let text = RichText::new(format!("{library:<28} {name}")).monospace();
                    match symbol.rva {
                        Some(rva) => {
                            let link = ui.link(text).on_hover_text("Find the code that uses it");
                            if link.clicked() {
                                let title = format!("{name} in {library}");
                                *action = Some(Action::Find(title, Wanted::Place(rva)));
                            }
                        }
                        None => {
                            ui.add(Label::new(text).truncate());
                        }
                    }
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

fn texts(
    ui: &mut Ui,
    filter: &mut String,
    found: Option<&FoundTexts>,
    action: &mut Option<Action>,
) {
    ui.add(
        TextEdit::singleline(filter)
            .hint_text("Find a text, such as error")
            .desired_width(f32::INFINITY),
    );
    let Some(found) = found else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Looking for texts");
        });
        return;
    };
    ui.weak(match found.total - found.lines.len() {
        0 => format!("{} texts. Click on one to find its code.", found.total),
        _ => format!(
            "The first {} of {} texts. Type something to see less.",
            found.lines.len(),
            found.total
        ),
    });
    let height = ui.text_style_height(&TextStyle::Monospace);
    ScrollArea::vertical()
        .id_salt("texts")
        .auto_shrink(false)
        .show_rows(ui, height, found.lines.len(), |ui, rows| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            for (text, shown) in &found.lines[rows] {
                let link = ui.link(RichText::new(shown).monospace());
                let link =
                    link.on_hover_text(format!("RVA +0x{:x}", text.text.rva + u64::from(text.at)));
                if link.clicked() {
                    let title = format!("\"{shown}\"");
                    *action = Some(Action::Find(title, Wanted::Text(*text)));
                }
            }
        });
}

fn uses(ui: &mut Ui, uses: &Uses, notes: Option<&All>, action: &mut Option<Action>) {
    ui.add(Label::new(RichText::new(&uses.title).strong()).truncate());
    if uses.lines.is_empty() {
        ui.weak(
            "Nothing uses it in a way that can be seen. The position can be calculated while the \
             program runs, or this belongs to a resource, which code finds by its number.",
        );
        return;
    }
    ui.weak(match (uses.lines.len(), uses.is_complete) {
        (1, true) => "Used in 1 place.".into(),
        (count, true) => format!("Used in {count} places."),
        (count, false) => format!("The first {count} places that use it."),
    });
    let height = ui.text_style_height(&TextStyle::Monospace);
    ScrollArea::vertical()
        .id_salt("uses")
        .auto_shrink(false)
        .show_rows(ui, height, uses.lines.len(), |ui, rows| {
            for line in &uses.lines[rows] {
                let own = line.start.and_then(|start| notes?.get(&start));
                let own = own.filter(|note| !note.name.is_empty());
                let place = own.map_or(line.place.clone(), |note| clean(&note.name));
                let (verb, explanation) = match line.kind {
                    UseKind::Calls => ("calls", "Show this code"),
                    UseKind::Jumps => ("jumps", "Show this code"),
                    UseKind::Refers => ("uses", "Show this code"),
                    UseKind::Stored => ("stored", "Data with its address. Find what uses that"),
                };
                ui.horizontal(|ui| {
                    ui.set_height(height);
                    ui.spacing_mut().interact_size.y = height;
                    let text = format!("+0x{:<8x} {verb:<6} {place}", line.rva);
                    let link = ui.link(RichText::new(text).monospace());
                    if link.on_hover_text(explanation).clicked() {
                        *action = Some(if line.kind == UseKind::Stored {
                            let title = format!("the data at +0x{:x}", line.rva);
                            Action::Find(title, Wanted::Place(line.rva))
                        } else {
                            Action::Show(line.rva)
                        });
                    }
                    let text = RichText::new(&line.text).monospace().weak();
                    ui.add(Label::new(text).truncate());
                });
            }
        });
}

/// What is known about the shown function, and the fields to change that.
fn heading(ui: &mut Ui, code: &Code, edit: &mut Option<Edit>, action: &mut Option<Action>) {
    let title = match (&code.name, code.is_function) {
        (Some(name), _) => name.clone(),
        (None, true) => "Function without a known name".into(),
        (None, false) => "Code that the file does not describe".into(),
    };
    ui.horizontal_wrapped(|ui| {
        ui.strong(&title);
        if let Some(original) = &code.original {
            ui.weak(original);
        }
        if ui.button("Who uses it?").clicked() {
            let title = match &code.name {
                Some(name) => name.clone(),
                None => format!("the function at +0x{:x}", code.start),
            };
            *action = Some(Action::Find(title, Wanted::Place(code.start)));
        }
        let button = ui.button("Name it");
        if button
            .on_hover_text("Give it an own name and a note. The file stays as it is.")
            .clicked()
        {
            *action = Some(Action::StartEdit);
        }
        let positions = RichText::new("All positions are RVAs.").weak();
        ui.label(positions)
            .on_hover_text("They count from the start of the file in memory.");
    });
    let Some(edit) = edit else {
        if !code.note.text.is_empty() {
            ui.colored_label(style::ORANGE, clean(&code.note.text));
        }
        return;
    };
    style::card(ui).show(ui, |ui| {
        let name = TextEdit::singleline(&mut edit.note.name)
            .hint_text("Own name")
            .char_limit(200)
            .desired_width(f32::INFINITY);
        let name = ui.add(name);
        let note = TextEdit::singleline(&mut edit.note.text)
            .hint_text("What it does")
            .char_limit(2000)
            .desired_width(f32::INFINITY);
        let note = ui.add(note);
        let is_done = name.lost_focus() || note.lost_focus();
        ui.horizontal(|ui| {
            let is_entered = is_done && ui.input(|input| input.key_pressed(Key::Enter));
            if ui.button("Save").clicked() || is_entered {
                *action = Some(Action::SaveEdit);
            }
            if ui.button("Cancel").clicked() {
                *action = Some(Action::CancelEdit);
            }
            ui.weak("Empty fields remove it.");
        });
        if let Some(problem) = &edit.problem {
            ui.colored_label(ui.visuals().error_fg_color, clean(problem));
        }
    });
}

fn code(ui: &mut Ui, code: &Code, is_new: bool, action: &mut Option<Action>) {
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
