//! Draws the window.

use eframe::egui::{
    CentralPanel, Context, Label, RichText, ScrollArea, SidePanel, TextEdit, TextStyle,
    TextWrapMode, Ui,
};
use forgescope_monitor::mebibytes;

use crate::app::{App, Line, MOST_EVENTS, Session, State};
use crate::graph;

/// What the user wants to do. It is done after drawing.
enum Action {
    Open(String),
    Stop,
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
        None => {}
    }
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
                let row = ui.selectable_label(is_current, text);
                if row.clicked() {
                    *action = Some(Action::Open(program.name.clone()));
                }
            }
        });
}

fn session(app: &mut App, ui: &mut Ui, action: &mut Option<Action>) {
    let Some(session) = &app.session else {
        return;
    };
    ui.horizontal(|ui| {
        ui.heading(&session.name);
        if session.is_active() {
            if ui.button("Stop").clicked() {
                *action = Some(Action::Stop);
            }
        } else if ui.button("Follow again").clicked() {
            *action = Some(Action::Open(session.name.clone()));
        }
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
    ui.add_space(4.0);
    numbers(session, ui);
    ui.add_space(6.0);
    graphs(session, ui);
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        ui.strong("What happened");
        ui.checkbox(&mut app.follow.connections, "Connections");
        ui.checkbox(&mut app.follow.files, "Files")
            .on_hover_text("Files that are only open for a moment are mostly missed.");
        ui.add(
            TextEdit::singleline(&mut app.filter)
                .hint_text("Only with this text, such as .db")
                .desired_width(f32::INFINITY),
        );
    });
    events(session, &app.filter, ui);
}

fn numbers(session: &Session, ui: &mut Ui) {
    let sample = session.samples.back().map(|(_, sample)| sample);
    let count = |number: Option<u32>| number.map_or("-".into(), |number| number.to_string());
    let cpu = sample.and_then(|sample| sample.cpu_percent);
    let values = [
        ("CPU", cpu.map_or("-".into(), |cpu| format!("{cpu:.1}%"))),
        ("RAM", mebibytes(sample.and_then(|sample| sample.ram))),
        ("Processes", count(sample.map(|s| s.processes as u32))),
        ("Threads", count(sample.map(|s| s.threads))),
        ("Handles", count(sample.map(|s| s.handles))),
    ];
    ui.columns(values.len(), |columns| {
        for (ui, (name, value)) in columns.iter_mut().zip(values) {
            ui.weak(name);
            ui.label(RichText::new(value).size(19.0).strong());
        }
    });
}

fn graphs(session: &Session, ui: &mut Ui) {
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
    ui.columns(2, |columns| {
        columns[0].weak("CPU, of the whole computer");
        graph::draw(&mut columns[0], &cpu, top(&cpu).min(100.0), |value| {
            format!("{value:.1}%")
        });
        columns[1].weak("RAM");
        graph::draw(&mut columns[1], &ram, top(&ram), |value| {
            format!("{value:.0} MiB")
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
