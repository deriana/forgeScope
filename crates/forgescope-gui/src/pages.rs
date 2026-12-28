//! Draws what is inside of the files of a program.

use eframe::egui::{
    Align2, Button, CentralPanel, CollapsingHeader, Color32, CornerRadius, FontId, Frame, Key,
    Label, Rect, RichText, ScrollArea, Sense, SidePanel, TextEdit, TextStyle, TextWrapMode,
    TopBottomPanel, Ui, pos2, vec2,
};
use forgescope_binary::{Ability, Section, Symbol, UseKind};
use forgescope_inside::imports_of;
use forgescope_monitor::clean;

use crate::debugger::Debugger;
use crate::inside::All;
use crate::inside::{
    Code, Contents, Edit, FoundTexts, Inside, Origin, Page, ProgramFile, Uses, View, Wanted, name,
};
use crate::{flow, relations, stops, style};

/// What the user wants to do. It is done after drawing.
pub enum Action {
    Show(u64),
    ShowRaw,
    ShowFlow,
    /// The machine code at a position.
    ShowRawAt(u64),
    ListCallers,
    /// Stops the program at a position, or not any more.
    ToggleStop(u64),
    Open(Page),
    OpenProgram,
    Typed,
    Back,
    Find(String, Wanted),
    StartEdit,
    SaveEdit,
    CancelEdit,
}

/// `program` is the name of what is followed.
pub fn draw(ui: &mut Ui, inside: &mut Inside, debugger: &mut Debugger, program: &str) {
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
        .show_inside(ui, |ui| file(ui, inside, debugger, program));
}

fn files(ui: &mut Ui, inside: &mut Inside) {
    ui.add(
        TextEdit::singleline(&mut inside.file_filter)
            .hint_text("Find a file")
            .desired_width(f32::INFINITY),
    );
    let filter = inside.file_filter.trim().to_lowercase();
    let fits = |file: &&ProgramFile| name(&file.path).to_lowercase().contains(&filter);
    let found: Vec<ProgramFile> = inside.files.iter().filter(fits).cloned().collect();
    ScrollArea::vertical()
        .id_salt("files")
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            for files in found.chunk_by(|a, b| a.origin == b.origin) {
                let (title, explanation) = match files[0].origin {
                    Origin::Program => ("The program", "What was started."),
                    Origin::Own => ("Its own files", "They are in the folder of the program."),
                    Origin::Other => (
                        "From other programs",
                        "Such as overlays and drivers, which put themselves into the program.",
                    ),
                    Origin::Windows => (
                        "From Windows",
                        "They are the same for every program, so they tell little about this one.",
                    ),
                };
                ui.add_space(4.0);
                let text = format!("{title} ({})", files.len());
                if files[0].origin == Origin::Windows {
                    // A search looks everywhere.
                    let is_open = inside.shows_windows || !filter.is_empty();
                    let text = format!("{} {text}", if is_open { "⏷" } else { "⏵" });
                    let button = ui.selectable_label(false, RichText::new(text).weak());
                    if button.on_hover_text(explanation).clicked() {
                        inside.shows_windows = !inside.shows_windows;
                    }
                    if !is_open {
                        continue;
                    }
                } else {
                    let text = if files[0].origin == Origin::Program {
                        title.to_owned()
                    } else {
                        text
                    };
                    ui.weak(text).on_hover_text(explanation);
                }
                for file in files {
                    let is_current = inside.file.as_ref() == Some(&file.path);
                    let row = ui.selectable_label(is_current, name(&file.path));
                    let row = row.on_hover_text(clean(&file.path.to_string_lossy()));
                    if row.clicked() {
                        inside.open(&file.path);
                    }
                }
            }
        });
}
fn file(ui: &mut Ui, inside: &mut Inside, debugger: &mut Debugger, program: &str) {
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
    ui.horizontal_wrapped(|ui| {
        let page = &mut inside.page;
        ui.strong(name(&path));
        ui.separator();
        ui.selectable_value(page, Page::Start, "Start");
        ui.selectable_value(page, Page::Texts, "Texts")
            .on_hover_text("Messages and names in the file. Click on one to find its code.");
        ui.selectable_value(page, Page::Functions, "Functions")
            .on_hover_text("What it asks other files for, and what it offers to them.");
        ui.selectable_value(page, Page::Code, "Explore")
            .on_hover_text("One function, who uses it, and what it uses.");
        if inside.uses.is_some() || inside.wanted.is_some() {
            ui.selectable_value(page, Page::Uses, "Results")
                .on_hover_text("The places that the last search has found.");
        }
    });
    ui.add_space(4.0);
    let mut action = None;
    match inside.page {
        Page::Start => {
            let origin = inside.files.iter().find(|file| file.path == path);
            let is_from_windows = origin.is_some_and(|file| file.origin == Origin::Windows);
            if is_from_windows {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        style::ORANGE,
                        "This file belongs to Windows and is the same for every program.",
                    );
                    if ui.button("Open the program").clicked() {
                        action = Some(Action::OpenProgram);
                    }
                });
                ui.add_space(4.0);
            }
            start(ui, contents, &mut inside.ability, &mut action);
        }
        Page::Functions => {
            ui.horizontal_wrapped(|ui| {
                let exports = &mut inside.shows_exports;
                let text = format!("Asks for ({})", binary.imports.len());
                ui.selectable_value(exports, false, text)
                    .on_hover_text("Functions of other files. Click on one to see who uses it.");
                let text = format!("Offers ({})", binary.exports.len());
                ui.selectable_value(exports, true, text)
                    .on_hover_text("Its own functions, which other files can use.");
            });
            let list = if inside.shows_exports {
                &binary.exports
            } else {
                &binary.imports
            };
            symbols(ui, &mut inside.filter, list, &mut action);
        }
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
                ui.weak("Click on a text or a function to find the code that uses it.");
            }
        }
        Page::Code => {
            if inside.code.is_none() && inside.problem.is_none() && binary.entry == 0 {
                ui.weak("This file does not begin to run by itself. Choose something in Texts or Functions.");
            }
            let position = &mut inside.position;
            ui.horizontal_wrapped(|ui| {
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
                ui.separator();
                let view = &mut inside.view;
                ui.selectable_value(view, View::Map, "Map")
                    .on_hover_text("Who uses this function, and what it uses.");
                ui.selectable_value(view, View::Flow, "Flow")
                    .on_hover_text("What it does first, where it decides, and what repeats.");
                let raw = ui.selectable_value(view, View::MachineCode, "Machine code");
                if raw.clicked() {
                    inside.is_new = true;
                }
                // It is always there, so that nothing moves under the mouse
                // when the code appears.
                let shown = inside.code.as_ref().map(|code| code.rva);
                let is_stop = shown.is_some_and(|rva| debugger.is_stop(&path, rva));
                let text = if is_stop { "Remove stop" } else { "Stop here" };
                let button = ui
                    .add_enabled(shown.is_some(), Button::new(text).min_size(vec2(100.0, 0.0)))
                    .on_hover_text(format!(
                        "Let the program stand still when it gets to +0x{:x}, to see its registers and stack.",
                        shown.unwrap_or_default()
                    ));
                if button.clicked() {
                    action = shown.map(Action::ToggleStop);
                }
                if inside.view == View::MachineCode {
                    let field = TextEdit::singleline(position)
                        .hint_text("Go to 0x18a4")
                        .desired_width(110.0);
                    let field = ui.add(field).on_hover_text(
                        "The distance from the start of the file in memory, as `watch` shows it.",
                    );
                    let is_done = field.lost_focus();
                    if is_done && ui.input(|input| input.key_pressed(Key::Enter)) {
                        action = Some(Action::Typed);
                    }
                }
            });
            if let Some(problem) = &inside.problem {
                ui.colored_label(ui.visuals().warn_fg_color, problem);
            }
            let is_new = inside.view == View::MachineCode && std::mem::take(&mut inside.is_new);
            if let Some(shown) = &inside.code {
                let callers = inside.callers.as_ref();
                heading(
                    ui,
                    shown,
                    inside.view,
                    callers,
                    &mut inside.edit,
                    &mut action,
                );
                if let Some(session) = &debugger.session
                    && let Some(halt) = &session.halt
                {
                    TopBottomPanel::bottom("values")
                        .exact_height(stops::HEIGHT)
                        .frame(Frame::NONE.inner_margin(vec2(0.0, 6.0)))
                        .show_inside(ui, |ui| {
                            let before = session.before.as_deref();
                            stops::values(ui, halt, before, session.is_stopped());
                        });
                }
                match inside.view {
                    View::Map => {
                        let notes = contents.notes.as_ref().ok();
                        let is_beginning = shown.start == binary.entry;
                        relations::draw(ui, shown, callers, notes, is_beginning, &mut action);
                    }
                    View::Flow => flow::draw(ui, shown, &mut inside.drawing, &mut action),
                    View::MachineCode => {
                        let halt = debugger.session.as_ref().and_then(|s| s.halt.as_ref());
                        let current = halt.and_then(|halt| {
                            let module = halt.module().filter(|module| module.path == path)?;
                            Some(halt.hit.rip - module.base)
                        });
                        let is_stop = |rva| debugger.is_stop(&path, rva);
                        code(ui, shown, is_new, current, &is_stop, &mut action);
                    }
                }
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
        Some(Action::ShowRaw) => {
            inside.view = View::MachineCode;
            inside.is_new = true;
        }
        Some(Action::ShowRawAt(rva)) => {
            inside.view = View::MachineCode;
            inside.go_to(rva);
        }
        Some(Action::ShowFlow) => inside.view = View::Flow,
        Some(Action::ToggleStop(rva)) => debugger.toggle(program, &path, rva),
        Some(Action::ListCallers) => {
            if let Some(code) = &inside.code {
                let wanted = Wanted::Place(code.start);
                inside.find_uses(relations::title(code), wanted);
            }
        }
        Some(Action::Open(page)) => inside.page = page,
        Some(Action::OpenProgram) => {
            if let Some(program) = inside.files.first().cloned() {
                inside.open(&program.path);
            }
        }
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

/// What to know first about a file, and where to go from there.
fn start(
    ui: &mut Ui,
    contents: &Contents,
    ability: &mut Option<usize>,
    action: &mut Option<Action>,
) {
    ScrollArea::vertical()
        .id_salt("start")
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
                ui.weak(
                    "Click on one to see why. Most of this is normal, and it may never happen.",
                );
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    for (index, shown) in contents.abilities.iter().enumerate() {
                        let is_open = *ability == Some(index);
                        let button = Button::new(shown.title).corner_radius(11);
                        if ui.add(button.selected(is_open)).clicked() {
                            *ability = (!is_open).then_some(index);
                        }
                    }
                });
                if let Some(ability) = ability.and_then(|index| contents.abilities.get(index)) {
                    ui.add_space(4.0);
                    reasons(ui, ability, &contents.binary.imports, action);
                }
            }
            ui.add_space(12.0);
            ui.strong("How to go on");
            ui.add_space(2.0);
            let has_entry = contents.binary.entry != 0;
            let ways = [
                (
                    "Search a text",
                    "Remember a message from the screen? It leads to the code that shows it.",
                    Action::Open(Page::Texts),
                ),
                (
                    "Follow it from the beginning",
                    "See the first function that runs, and go from one to the next.",
                    Action::Show(contents.binary.entry),
                ),
                (
                    "See what it asks for",
                    "All functions of Windows and other files, and who uses them.",
                    Action::Open(Page::Functions),
                ),
            ];
            for (title, meaning, way) in ways {
                if matches!(way, Action::Show(_)) && !has_entry {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button(title).clicked() {
                        *action = Some(way);
                    }
                    ui.weak(meaning);
                });
            }
            ui.add_space(12.0);
            CollapsingHeader::new("Technical details").show(ui, |ui| {
                let binary = &contents.binary;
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
                ui.weak(about);
                sections(ui, &binary.sections);
            });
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

/// The functions that are the reason for an ability. Each leads to its users.
fn reasons(ui: &mut Ui, ability: &Ability, imports: &[Symbol], action: &mut Option<Action>) {
    style::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(ability.meaning);
        ui.weak("It asks for these functions. Click on one to see where:");
        ui.horizontal_wrapped(|ui| {
            for function in &ability.functions {
                let text = RichText::new(clean(function)).monospace().size(12.0);
                let import = imports_of(imports, function).next();
                let place = import.and_then(|import| Some((import, import.rva?)));
                match place {
                    Some((import, rva)) => {
                        if ui.link(text).clicked() {
                            let title = format!("{} in {}", import.name, import.library);
                            *action = Some(Action::Find(clean(&title), Wanted::Place(rva)));
                        }
                    }
                    None => {
                        ui.label(text);
                    }
                }
            }
        });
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
            .hint_text("Find a function, such as File")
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
        _ if found.part.is_empty() => format!(
            "Some of {} texts that look like sentences. Type something to search all.",
            found.total
        ),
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
fn heading(
    ui: &mut Ui,
    code: &Code,
    view: View,
    callers: Option<&Uses>,
    edit: &mut Option<Edit>,
    action: &mut Option<Action>,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(relations::title(code)).strong().size(16.0));
        ui.weak(format!("RVA +0x{:x}", code.start)).on_hover_text(
            "It counts from the start of the file in memory, as all positions here.",
        );
        if let Some(original) = &code.original {
            ui.weak(original);
        }
        let button = ui.button("Name it");
        if button
            .on_hover_text("Give it an own name and a note. The file stays as it is.")
            .clicked()
        {
            *action = Some(Action::StartEdit);
        }
    });
    ui.weak(match view {
        View::Flow => flow::summary(code),
        View::Map | View::MachineCode => relations::summary(code, callers),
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

/// `current` is where the program stands still.
fn code(
    ui: &mut Ui,
    code: &Code,
    is_new: bool,
    current: Option<u64>,
    is_stop: &dyn Fn(u64) -> bool,
    action: &mut Option<Action>,
) {
    ui.weak("All positions are RVAs.")
        .on_hover_text("They count from the start of the file in memory.");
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
                let (mark, response) = ui.allocate_exact_size(vec2(14.0, height), Sense::click());
                let response = response.on_hover_text("Stop the program here, or not any more.");
                if response.clicked() {
                    *action = Some(Action::ToggleStop(line.rva));
                }
                if current == Some(line.rva) {
                    let row = Rect::everything_right_of(mark.left())
                        .intersect(Rect::everything_below(mark.top()))
                        .intersect(Rect::everything_above(mark.bottom()));
                    let color = style::ORANGE.gamma_multiply(0.25);
                    ui.painter().rect_filled(row, 2.0, color);
                }
                if is_stop(line.rva) {
                    ui.painter().circle_filled(mark.center(), 5.0, style::RED);
                } else if response.hovered() {
                    let color = style::RED.gamma_multiply(0.4);
                    ui.painter().circle_filled(mark.center(), 5.0, color);
                } else if line.rva == code.rva {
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
