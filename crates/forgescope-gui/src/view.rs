//! Draws the window.

use std::path::Path;
use std::process::Command;

use eframe::egui::{
    Align, Button, CentralPanel, Color32, Context, Label, Layout, Pos2, Rect, RichText, ScrollArea,
    Sense, SidePanel, TextEdit, TextStyle, TextWrapMode, Ui, pos2, vec2,
};
use forgescope_monitor::mebibytes;

use crate::app::{App, Line, MOST_EVENTS, Saving, Session, State, Tab};
use crate::{graph, map, pages, stops, style};

/// What the user wants to do. It is done after drawing.
enum Action {
    Open(String),
    Stop,
    /// Begins or ends a recording.
    Record(bool),
    ShowFolder,
}

pub fn draw(app: &mut App, context: &Context) {
    context.request_repaint_after(app.update());
    let mut action = None;
    SidePanel::left("programs")
        .default_width(230.0)
        .show(context, |ui| programs(app, ui, &mut action));
    CentralPanel::default().show(context, |ui| {
        if app.session.is_some() {
            session(app, ui, &mut action);
        } else {
            ui.heading("What is a program doing?");
            ui.add_space(4.0);
            ui.label("Choose one on the left. ForgeScope shows what it uses, which processes and libraries come and go, and which connections and files it opens.");
            ui.add_space(4.0);
            ui.weak("ForgeScope only looks. It does not change the program.");
        }
    });
    match action {
        Some(Action::Open(name)) => app.open(&name),
        Some(Action::Stop) => {
            if let Some(session) = &mut app.session {
                session.stop();
            }
        }
        Some(Action::Record(record)) => {
            if let Some(session) = &mut app.session {
                session.record(record);
            }
        }
        Some(Action::ShowFolder) => show_folder(&app.folder),
        None => {}
    }
}

/// Opens the folder in the file manager.
fn show_folder(folder: &Path) {
    let program = if cfg!(windows) {
        let windows = std::env::var_os("SystemRoot").unwrap_or_default();
        Path::new(&windows).join("explorer.exe")
    } else {
        "xdg-open".into()
    };
    // The window shows the path as well, if this does not work.
    let _ = Command::new(program).arg(folder).spawn();
}

fn programs(app: &mut App, ui: &mut Ui, action: &mut Option<Action>) {
    ui.add_space(6.0);
    ui.heading("Programs");
    ui.add(
        TextEdit::singleline(&mut app.search)
            .hint_text("Search")
            .desired_width(f32::INFINITY),
    );
    if let Some(problem) = &app.problem {
        ui.colored_label(ui.visuals().error_fg_color, problem);
    }
    let found = app.found();
    if found.is_empty() && app.problem.is_none() {
        ui.weak("No running program has this name.");
    }
    ui.separator();
    let height = ui.spacing().interact_size.y;
    ScrollArea::vertical()
        .auto_shrink(false)
        .show_rows(ui, height, found.len(), |ui, rows| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            for program in &found[rows] {
                let is_current = app
                    .session
                    .as_ref()
                    .is_some_and(|session| session.name.eq_ignore_ascii_case(&program.name));
                let text = match program.processes {
                    1 => program.name.clone(),
                    count => format!("{} ({count})", program.name),
                };
                ui.horizontal(|ui| {
                    let (place, icon) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                    let path = program.path.as_deref();
                    if let Some(texture) = path.and_then(|path| app.icons.get(ui.ctx(), path)) {
                        let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                        ui.painter().image(texture, place, whole, Color32::WHITE);
                    }
                    if ui.selectable_label(is_current, text).clicked() || icon.clicked() {
                        *action = Some(Action::Open(program.name.clone()));
                    }
                });
            }
        });
}

fn session(app: &mut App, ui: &mut Ui, action: &mut Option<Action>) {
    let Some(session) = &app.session else {
        return;
    };
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let path = session.path.as_deref();
        if let Some(texture) = path.and_then(|path| app.icons.get(ui.ctx(), path)) {
            let (place, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            ui.painter().image(texture, place, whole, Color32::WHITE);
        }
        ui.heading(&session.name);
        let time = session.samples.back().map_or(0.0, |(time, _)| *time);
        match &session.state {
            State::Starting => ui.weak("Starting"),
            State::Running => ui.weak(format!("Following for {time:.0} s")),
            State::Stopped => ui.weak(format!("Stopped after {time:.0} s")),
            State::Ended(how) => ui.colored_label(ui.visuals().warn_fg_color, how),
            State::Failed(_) => ui.colored_label(ui.visuals().error_fg_color, "Not possible"),
        };
    });
    if let State::Failed(reason) = &session.state {
        ui.colored_label(ui.visuals().error_fg_color, reason);
    }
    saving(session, ui, action);
    ui.add_space(4.0);
    stops::bar(ui, &mut app.debugger, &app.repaint);
    // The code needs the space more then.
    if app.debugger.session.is_none() && app.debugger.question.is_none() {
        numbers(session, ui);
    }
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.selectable_value(&mut app.tab, Tab::Map, "Map")
            .on_hover_text("What is open right now.");
        ui.selectable_value(&mut app.tab, Tab::Inside, "Inside")
            .on_hover_text("What the program is made of, and what it could do.");
        ui.selectable_value(&mut app.tab, Tab::Events, "Events")
            .on_hover_text("What happened, one after the other.");
        ui.separator();
        // The file says at its beginning what it contains.
        let is_free = !matches!(session.saving, Saving::Soon | Saving::Running(_));
        ui.add_enabled_ui(is_free, |ui| {
            let fixed = "This cannot be changed while recording.";
            ui.checkbox(&mut app.follow.connections, "Connections")
                .on_disabled_hover_text(fixed);
            ui.checkbox(&mut app.follow.files, "Files")
                .on_hover_text("Files that are only open for a moment are mostly missed.")
                .on_disabled_hover_text(fixed);
        });
        if app.tab == Tab::Events {
            ui.add(
                TextEdit::singleline(&mut app.filter)
                    .hint_text("Only with this text, such as .db")
                    .desired_width(f32::INFINITY),
            );
        }
    });
    match app.tab {
        Tab::Map => {}
        Tab::Events => return events(session, &app.filter, ui),
        Tab::Inside => {
            // The program itself is the most interesting one.
            if let (None, Some(program)) = (&app.inside.file, app.inside.files.first().cloned()) {
                app.inside.open(&program.path);
            }
            return pages::draw(ui, &mut app.inside, &mut app.debugger, &session.name);
        }
    }
    let sample = session.samples.back();
    let is_over = matches!(session.state, State::Ended(_));
    let middle = map::Middle {
        name: &session.name,
        processes: sample.map_or(0, |(_, s)| if is_over { 0 } else { s.processes }),
        icon: session
            .path
            .as_deref()
            .and_then(|path| app.icons.get(ui.ctx(), path)),
    };
    let now = sample.map_or(0.0, |(time, _)| *time);
    let details = app
        .selected
        .and_then(|kind| Some((kind, session.groups.get(kind)?)));
    let share = if details.is_some() { 0.6 } else { 1.0 };
    let height = ui.available_height() * share;
    map::draw(ui, &middle, &session.groups, now, &mut app.selected, height);
    if let Some((kind, group)) = details {
        map::details(ui, kind, group, session.plural, &mut app.selected);
    }
}

/// The buttons, and what became of the last recording.
fn saving(session: &Session, ui: &mut Ui, action: &mut Option<Action>) {
    ui.horizontal(|ui| {
        if session.is_active() {
            if ui.button("Stop").clicked() {
                *action = Some(Action::Stop);
            }
        } else if ui.button("Follow again").clicked() {
            *action = Some(Action::Open(session.name.clone()));
        }
        if matches!(session.saving, Saving::Running(_)) && session.is_active() {
            if ui.button("Stop recording").clicked() {
                *action = Some(Action::Record(false));
            }
        } else {
            let is_possible = session.state == State::Running && session.saving != Saving::Soon;
            let button = ui.add_enabled(is_possible, Button::new("Record"));
            let button = button.on_hover_text("Saves everything from now on in a new file.");
            if button.clicked() {
                *action = Some(Action::Record(true));
            }
        }
        match &session.saving {
            Saving::No | Saving::Soon => {}
            Saving::Running(path) => {
                ui.colored_label(ui.visuals().error_fg_color, "Recording");
                file("to", path, ui);
            }
            Saving::Done(path) => {
                if ui.button("Open folder").clicked() {
                    *action = Some(Action::ShowFolder);
                }
                file("Saved as", path, ui);
            }
            Saving::Failed(reason) => {
                let color = ui.visuals().error_fg_color;
                ui.colored_label(color, format!("Not saved: {reason}"));
            }
        }
    });
}

/// Only the name, as the end of a long path would not be visible.
fn file(before: &str, path: &Path, ui: &mut Ui) {
    let name = path.file_name().unwrap_or_default().display();
    ui.add(Label::new(format!("{before} {name}")).truncate())
        .on_hover_text(path.display().to_string());
}

/// The CPU and RAM over time, and how much there is of the rest.
fn numbers(session: &Session, ui: &mut Ui) {
    let samples = session.samples.iter();
    let cpu: Vec<(f64, f64)> = samples
        .clone()
        .filter_map(|(time, sample)| Some((*time, sample.cpu_percent?)))
        .collect();
    let ram: Vec<(f64, f64)> = samples
        .filter_map(|(time, sample)| Some((*time, sample.ram? as f64 / f64::from(1 << 20))))
        .collect();
    let top = |points: &[(f64, f64)]| {
        let most = points.iter().map(|(_, value)| *value).fold(0.0, f64::max);
        graph::round_up(most)
    };
    let sample = session.samples.back().map(|(_, sample)| sample);
    let percent = sample.and_then(|sample| sample.cpu_percent);
    let percent = percent.map_or("-".into(), |cpu| format!("{cpu:.1}%"));
    let used = mebibytes(sample.and_then(|sample| sample.ram));
    let count = |number: Option<u32>| number.map_or("-".into(), |number| number.to_string());
    let counts = [
        ("Processes", count(sample.map(|s| s.processes as u32))),
        ("Threads", count(sample.map(|s| s.threads))),
        ("Handles", count(sample.map(|s| s.handles))),
    ];
    ui.columns(3, |columns| {
        let label = |value: f64| format!("{value:.1}%");
        let limit = top(&cpu).min(100.0);
        graph::draw(&mut columns[0], "CPU", &percent, &cpu, limit, label);
        let label = |value: f64| format!("{value:.0} MiB");
        graph::draw(&mut columns[1], "RAM", &used, &ram, top(&ram), label);
        let ui = &mut columns[2];
        style::card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(graph::HEIGHT - 22.0);
            for (name, value) in counts {
                ui.horizontal(|ui| {
                    ui.weak(name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(value).size(15.0).strong());
                    });
                });
            }
        });
    });
}
fn events(session: &Session, filter: &str, ui: &mut Ui) {
    let filter = filter.trim().to_lowercase();
    // The newest is on top.
    let shown: Vec<&Line> = session
        .events
        .iter()
        .rev()
        .filter(|line| line.text.to_lowercase().contains(&filter))
        .collect();
    if session.events.is_empty() {
        ui.weak("Nothing so far. What was already open or loaded at the start is not listed.");
    } else if shown.is_empty() {
        ui.weak("Nothing with this text.");
    } else if session.events.len() == MOST_EVENTS {
        ui.weak(format!("Only the last {MOST_EVENTS} are kept."));
    }
    let height = ui.text_style_height(&TextStyle::Monospace);
    ScrollArea::vertical()
        .id_salt("events")
        .auto_shrink(false)
        .show_rows(ui, height, shown.len(), |ui, rows| {
            for line in &shown[rows] {
                let text = format!("{:>7.0} s  {}", line.time, line.text);
                // The whole text appears under the mouse.
                ui.add(Label::new(RichText::new(text).monospace()).truncate());
            }
        });
}
