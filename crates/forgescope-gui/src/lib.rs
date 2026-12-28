//! A window that follows what a program is doing.
//!
//! `app` holds what is known and talks to the thread that follows the program.
//! `groups` sorts what is open for the map, and `inside` reads the files of the
//! program. `view` draws everything, with the help of `graph`, `map`, `pages` and `relations`,
//! and passes on what the user does.

mod app;
mod graph;
mod groups;
mod icon;
mod inside;
mod map;
mod notes;
mod pages;
mod recording;
mod relations;
mod style;
#[cfg(all(test, windows))]
mod tests;
mod view;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{Context, ViewportBuilder};

/// The time between two samples.
const INTERVAL: Duration = Duration::from_secs(1);

struct Window(app::App);

impl eframe::App for Window {
    fn update(&mut self, context: &Context, _: &mut eframe::Frame) {
        view::draw(&mut self.0, context);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.0.close();
    }
}

/// Where recordings are saved.
fn folder() -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let documents = home.join("Documents");
    let place = if documents.is_dir() { documents } else { home };
    place.join("ForgeScope")
}

/// Shows the window until the user closes it. `program` is followed from the
/// beginning.
pub fn run(program: Option<String>) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1120.0, 760.0])
            .with_min_inner_size([640.0, 440.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ForgeScope",
        options,
        Box::new(|creation| {
            style::apply(&creation.egui_ctx);
            let context = creation.egui_ctx.clone();
            let repaint = Arc::new(move || context.request_repaint());
            let mut app = app::App::new(repaint, INTERVAL, folder());
            if let Some(program) = program {
                app.open(&program);
            }
            Ok(Box::new(Window(app)))
        }),
    )
}
