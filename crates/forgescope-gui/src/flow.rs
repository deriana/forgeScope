//! Draws the steps of a function from top to bottom: what happens first, where it
//! decides, and what repeats.

use std::sync::Arc;

use eframe::egui::epaint::CubicBezierShape;
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Painter, Pos2, Rect, Scene, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use forgescope_binary::{Block, Exit, Way};
use forgescope_inside::steps::{self, DeedKind};

use crate::inside::Code;
use crate::layout::{Arrow, Layout, arrange};
use crate::pages::Action;
use crate::style;

/// Larger functions would only be a tangle of lines.
const MOST_STEPS: usize = 300;

const WIDTH: f32 = 270.0;
const HEAD: f32 = 26.0;
const LINE: f32 = 17.0;
const MARGIN: f32 = 10.0;

/// How many lines a box has, in short and with all instructions.
const MOST_LINES: usize = 5;
const MOST_INSTRUCTIONS: usize = 16;

const GRAY: Color32 = Color32::from_gray(130);

/// What is kept from one frame to the next.
#[derive(Default)]
pub struct Drawing {
    /// Whether the boxes show their instructions.
    pub is_detailed: bool,
    /// `None` until it is needed, as for a new function.
    ready: Option<Ready>,
}

struct Ready {
    steps: Vec<Step>,
    /// The kind of each arrow, and whether it repeats something.
    ways: Vec<(Way, bool)>,
    arrows: Vec<Arrow>,
    layout: Layout,
    /// How many steps are not shown.
    hidden: usize,
    /// The visible part. Everything if it has no size.
    view: Rect,
}

/// A box.
struct Step {
    rva: u64,
    title: String,
    lines: Vec<Line>,
    /// What it decides, or how the function ends here.
    end: Option<(String, Color32)>,
    /// Where the code goes on, if that is another function of the file.
    leaves_to: Option<u64>,
    /// The user came from here.
    is_wanted: bool,
    /// Nothing visible leads here.
    is_separate: bool,
}

struct Line {
    text: String,
    color: Option<Color32>,
    is_code: bool,
    /// The function that a click leads to.
    target: Option<u64>,
}

impl Drawing {
    /// Has to be called if the shown function changes.
    pub fn forget(&mut self) {
        self.ready = None;
    }
}

fn way_color(way: Way, is_loop: bool) -> Color32 {
    match way {
        _ if is_loop => style::ORANGE,
        Way::Yes => style::GREEN,
        Way::No => style::RED,
        Way::Always => GRAY,
        Way::Case => style::BLUE,
    }
}

/// Tells in one sentence what the drawing shows.
pub fn summary(code: &Code) -> String {
    let count = |number: usize, one: &str| match number {
        1 => format!("1 {one}"),
        number => format!("{number} {one}s"),
    };
    let edges = code.blocks.iter().flat_map(|block| &block.next);
    let loops = edges.filter(|edge| edge.is_loop).count();
    let decides = |block: &&Block| block.condition.is_some() || block.next.len() > 1;
    let decisions = code.blocks.iter().filter(decides).count();
    let mut text = format!(
        "{}, {}, {}.",
        count(code.blocks.len(), "step"),
        count(decisions, "decision"),
        count(loops, "loop")
    );
    let separate = code.blocks.iter().filter(|block| !block.is_reached).count();
    if separate > 0 {
        text += &format!(
            " Nothing visible leads to {separate} of them, such as those that handle errors."
        );
    }
    text
}

/// The steps that are near the beginning, sorted by their position.
fn choose(blocks: &[Block], most: usize) -> Vec<usize> {
    let mut chosen = Vec::new();
    let mut is_known = vec![false; blocks.len()];
    for root in 0..blocks.len() {
        if std::mem::replace(&mut is_known[root], true) {
            continue;
        }
        let mut next = chosen.len();
        chosen.push(root);
        while let Some(&index) = chosen.get(next) {
            for edge in &blocks[index].next {
                if !std::mem::replace(&mut is_known[edge.to], true) {
                    chosen.push(edge.to);
                }
            }
            next += 1;
        }
    }
    chosen.truncate(most);
    chosen.sort_unstable();
    chosen
}

/// What a step does, without the instructions that only calculate.
fn short_lines(code: &Code, block: &Block) -> Vec<Line> {
    let lines = steps::deeds(code, block).into_iter().map(|deed| Line {
        text: deed.text,
        color: Some(match deed.kind {
            DeedKind::Text => style::ORANGE,
            DeedKind::Own => style::BLUE,
            DeedKind::Named => style::GREEN,
            DeedKind::Calculated => GRAY,
        }),
        is_code: false,
        target: deed.target,
    });
    lines.collect()
}
fn all_lines(code: &Code, block: &Block) -> Vec<Line> {
    let lines = steps::lines(code, block).iter().map(|line| {
        let is_call = line.text.starts_with("call");
        let note = line.note.as_ref();
        Line {
            text: match note {
                Some(note) => format!("{}  {note}", line.text),
                None => line.text.clone(),
            },
            color: note.map(|_| style::GREEN),
            is_code: true,
            target: line.target.filter(|_| is_call),
        }
    });
    lines.collect()
}

fn step(code: &Code, block: &Block, is_detailed: bool) -> Step {
    let lines = steps::lines(code, block);
    let rva = lines.first().map_or(code.start, |line| line.rva);
    let plain = |text: String| Line {
        text,
        color: None,
        is_code: false,
        target: None,
    };
    let (mut shown, most) = if is_detailed {
        (all_lines(code, block), MOST_INSTRUCTIONS)
    } else {
        (short_lines(code, block), MOST_LINES)
    };
    if shown.len() > most {
        let more = shown.len() - (most - 1);
        shown.truncate(most - 1);
        shown.push(plain(format!("{more} more")));
    }
    if shown.is_empty() {
        shown.push(plain("only calculates".into()));
    }
    let exit = steps::ending(code, block).map(|text| {
        let color = match block.exit {
            Some(Exit::Stops) => style::RED,
            Some(Exit::Leaves(_)) => style::BLUE,
            _ => GRAY,
        };
        (text, color)
    });
    let end = match (&block.condition, exit) {
        // It leaves the function if the condition is true.
        (Some(condition), Some((exit, _))) if matches!(block.exit, Some(Exit::Leaves(_))) => {
            Some((format!("if {condition}: {exit}"), GRAY))
        }
        (Some(condition), _) => Some((format!("if {condition} ?"), style::BLUE)),
        (None, None) if block.next.len() > 1 => {
            Some((format!("chooses one of {}", block.next.len()), style::BLUE))
        }
        (None, exit) => exit,
    };
    let range = rva..lines.last().map_or(rva, |line| line.rva + 1);
    Step {
        rva,
        title: format!("+0x{rva:x}"),
        lines: shown,
        end,
        leaves_to: lines
            .last()
            .and_then(|line| line.target)
            .filter(|target| block.exit == Some(Exit::Leaves(*target))),
        is_wanted: code.rva != code.start && range.contains(&code.rva),
        is_separate: !block.is_reached,
    }
}

fn height(step: &Step) -> f32 {
    let end = if step.end.is_some() { LINE + 6.0 } else { 0.0 };
    HEAD + step.lines.len() as f32 * LINE + end + 6.0
}

fn prepare(code: &Code, is_detailed: bool, size: Vec2) -> Ready {
    let chosen = choose(&code.blocks, MOST_STEPS);
    let steps: Vec<Step> = chosen
        .iter()
        .map(|index| step(code, &code.blocks[*index], is_detailed))
        .collect();
    let (mut arrows, mut ways) = (Vec::new(), Vec::new());
    for (from, index) in chosen.iter().enumerate() {
        for edge in &code.blocks[*index].next {
            if let Ok(to) = chosen.binary_search(&edge.to) {
                // The steps of the usual way are always above the others.
                let is_back = steps[from].is_separate && !steps[to].is_separate;
                arrows.push(Arrow {
                    from,
                    to,
                    is_loop: edge.is_loop || is_back,
                });
                ways.push((edge.way, edge.is_loop));
            }
        }
    }
    let sizes: Vec<Vec2> = steps.iter().map(|step| vec2(WIDTH, height(step))).collect();
    let late = (0..steps.len()).filter(|index| steps[*index].is_separate);
    let layout = arrange(&sizes, &arrows, &late.collect::<Vec<_>>());
    let mut ready = Ready {
        hidden: code.blocks.len() - steps.len(),
        steps,
        ways,
        arrows,
        layout,
        view: Rect::ZERO,
    };
    // At the position that the user looks for, or at the beginning.
    let wanted = ready.steps.iter().position(|step| step.is_wanted);
    ready.look_at(wanted.unwrap_or(0), size);
    ready
}

impl Ready {
    /// Shows a box at the top, with the ones that it leads to. The text stays
    /// large enough to read.
    fn look_at(&mut self, step: usize, size: Vec2) {
        const SMALLEST: f32 = 0.7;
        let Some(place) = self.layout.places.get(step) else {
            return;
        };
        let next = self.arrows.iter().filter(|arrow| arrow.from == step);
        let next = next.map(|arrow| self.layout.places[arrow.to]);
        let all = next.fold(*place, Rect::union);
        let zoom = (size.x / (all.width() + 40.0)).clamp(SMALLEST, 1.0);
        let size = size / zoom;
        let corner = pos2(all.center().x - size.x / 2.0, place.top() - 24.0);
        // The box itself matters most if there is not enough space.
        let left = corner.x.clamp(
            (place.right() + 20.0 - size.x).min(place.left() - 20.0),
            place.left() - 20.0,
        );
        self.view = Rect::from_min_size(pos2(left, corner.y), size);
    }
}

pub fn draw(ui: &mut Ui, code: &Code, drawing: &mut Drawing, action: &mut Option<Action>) {
    let mut wants_top = false;
    let mut wants_whole = false;
    ui.horizontal_wrapped(|ui| {
        let top = ui.button("Top").on_hover_text("Go back to the first step.");
        wants_top = top.clicked();
        let whole = ui.button("Whole");
        let whole = whole.on_hover_text("Make everything small enough to be visible.");
        wants_whole = whole.clicked();
        let details = ui.checkbox(&mut drawing.is_detailed, "Instructions");
        if details.changed() {
            drawing.ready = None;
        }
        for (name, color) in [
            ("yes", style::GREEN),
            ("no", style::RED),
            ("repeats", style::ORANGE),
        ] {
            let (line, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
            let stroke = Stroke::new(2.0_f32, color);
            ui.painter().hline(line.x_range(), line.center().y, stroke);
            ui.colored_label(color, name);
        }
        ui.weak("Drag to move, Ctrl + wheel to zoom.")
            .on_hover_text("Click on a step for its machine code, and on a call to follow it.");
    });
    let size = ui.available_size();
    let is_detailed = drawing.is_detailed;
    let ready = drawing
        .ready
        .get_or_insert_with(|| prepare(code, is_detailed, size));
    if wants_top {
        ready.look_at(0, size);
    }
    if wants_whole {
        ready.view = Rect::ZERO;
    }
    if ready.hidden > 0 {
        ui.colored_label(
            style::ORANGE,
            format!(
                "This function is large. {} more steps are only in the machine code.",
                ready.hidden
            ),
        );
    }
    let mut view = ready.view;
    Scene::new()
        .zoom_range(0.05..=1.0)
        .show(ui, &mut view, |ui| {
            // The drawing is larger than what is visible, and has to stay clickable.
            ui.allocate_rect(ready.layout.area.expand(60.0), Sense::hover());
            let visible = ui.clip_rect().expand(40.0);
            for (index, route) in ready.layout.routes.iter().enumerate() {
                if Rect::from_points(route).expand(40.0).intersects(visible) {
                    let is_up = ready.arrows[index].is_loop;
                    let (way, repeats) = ready.ways[index];
                    let color = way_color(way, repeats);
                    arrow(ui.painter(), route, color, way, is_up);
                }
            }
            for (step, place) in ready.steps.iter().zip(&ready.layout.places) {
                if place.intersects(visible) {
                    step_box(ui, step, *place, action);
                }
            }
        });
    ready.view = view;
}

/// A bent line that begins and ends vertically.
fn arrow(painter: &Painter, route: &[Pos2], color: Color32, way: Way, is_loop: bool) {
    let stroke = Stroke::new(if is_loop { 2.0_f32 } else { 1.6 }, color);
    let last = route.len().saturating_sub(2);
    for (index, pair) in route.windows(2).enumerate() {
        let (from, to) = (pair[0], pair[1]);
        if index % 2 == 1 {
            painter.line_segment([from, to], stroke);
            continue;
        }
        // Loops turn around at both ends.
        let bend = if to.y > from.y {
            ((to.y - from.y) / 2.0).max(18.0)
        } else {
            26.0
        };
        let is_up = is_loop && index != 0 && index != last;
        let bend = vec2(0.0, if is_up { -bend } else { bend });
        // The first one arrives at the bottom of its row, and goes up there.
        let start = if is_loop && index == last && index != 0 {
            -bend
        } else {
            bend
        };
        let end = if is_loop && index == 0 { -bend } else { bend };
        painter.add(CubicBezierShape::from_points_stroke(
            [from, from + start, to - end, to],
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
    }
    if let Some(tip) = route.last() {
        let points = [vec2(0.0, 0.0), vec2(-4.5, -8.0), vec2(4.5, -8.0)];
        let points = points.map(|offset| *tip + offset).to_vec();
        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
    }
    let name = match way {
        Way::Yes => "yes",
        Way::No => "no",
        Way::Always | Way::Case => return,
    };
    if let [start, next, ..] = route {
        // On the side that the arrow turns away from.
        let (side, align) = if next.x > start.x {
            (-5.0, Align2::RIGHT_TOP)
        } else {
            (5.0, Align2::LEFT_TOP)
        };
        let font = FontId::proportional(11.0);
        painter.text(*start + vec2(side, 3.0), align, name, font, color);
    }
}

fn step_box(ui: &Ui, step: &Step, place: Rect, action: &mut Option<Action>) {
    let id = ui.id().with(step.rva);
    let whole = ui
        .interact(place, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if whole.clicked() {
        *action = Some(Action::ShowRawAt(step.rva));
    }
    let visuals = ui.visuals();
    let painter = ui.painter();
    let corners = CornerRadius::same(6);
    painter.rect_filled(place, corners, visuals.panel_fill);
    painter.rect_filled(place, corners, visuals.faint_bg_color);
    let stroke = if step.is_wanted || whole.hovered() {
        Stroke::new(1.5_f32, visuals.hyperlink_color)
    } else {
        visuals.widgets.noninteractive.bg_stroke
    };
    painter.rect_stroke(place, corners, stroke, StrokeKind::Inside);

    let width = place.width() - 2.0 * MARGIN;
    let weak = visuals.weak_text_color();
    let corner = place.min + vec2(MARGIN, 6.0);
    let mono = FontId::monospace(11.5);
    painter.text(corner, Align2::LEFT_TOP, &step.title, mono.clone(), weak);
    if step.is_separate {
        let corner = place.right_top() + vec2(-MARGIN, 6.0);
        let font = FontId::proportional(11.0);
        let text = "nothing visible leads here";
        painter.text(corner, Align2::RIGHT_TOP, text, font, weak);
    }
    let mut y = place.top() + HEAD;
    for (index, line) in step.lines.iter().enumerate() {
        let row = Rect::from_min_size(pos2(place.left() + MARGIN, y), vec2(width, LINE));
        y += LINE;
        let font = if line.is_code {
            mono.clone()
        } else {
            FontId::proportional(12.5)
        };
        let color = line.color.unwrap_or(if line.is_code {
            visuals.text_color()
        } else {
            weak
        });
        let text = fit(painter, &line.text, font, color, width);
        let is_cut = text.elided;
        painter.galley(row.min, text, color);
        if line.target.is_none() && !is_cut {
            continue;
        }
        let response = ui.interact(row, id.with(index), Sense::click());
        let response = response.on_hover_text(&line.text);
        match line.target {
            Some(target) => {
                if response.hovered() {
                    let stroke = Stroke::new(1.0_f32, color);
                    painter.hline(row.x_range(), row.bottom() - 1.0, stroke);
                }
                let response = response.on_hover_cursor(CursorIcon::PointingHand);
                if response.clicked() {
                    *action = Some(Action::Show(target));
                }
            }
            None if response.clicked() => *action = Some(Action::ShowRawAt(step.rva)),
            None => {}
        }
    }
    if let Some((text, color)) = &step.end {
        y += 3.0;
        painter.hline(
            place.x_range().shrink(1.0),
            y,
            visuals.widgets.noninteractive.bg_stroke,
        );
        let galley = fit(painter, text, FontId::proportional(12.5), *color, width);
        let row = Rect::from_min_size(pos2(place.left() + MARGIN, y + 3.0), vec2(width, LINE));
        painter.galley(row.min, galley, *color);
        if let Some(target) = step.leaves_to {
            let response = ui
                .interact(row, id.with("end"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(text);
            if response.hovered() {
                let stroke = Stroke::new(1.0_f32, *color);
                painter.hline(row.x_range(), row.bottom() - 1.0, stroke);
            }
            if response.clicked() {
                *action = Some(Action::Show(target));
            }
        }
    }
}

fn fit(painter: &Painter, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    painter.layout_job(job)
}

#[cfg(test)]
mod tests {
    use super::*;
    use forgescope_binary::Edge;

    fn block(next: &[usize]) -> Block {
        let edge = |to: &usize| Edge {
            to: *to,
            way: Way::Always,
            is_loop: false,
        };
        Block {
            code: 0..0,
            condition: None,
            next: next.iter().map(edge).collect(),
            exit: None,
            is_reached: true,
        }
    }

    #[test]
    fn the_steps_near_the_beginning_are_kept() {
        // The first one leads to the last one.
        let blocks = [block(&[3]), block(&[2]), block(&[]), block(&[1])];
        assert_eq!(choose(&blocks, 2), [0, 3]);
        assert_eq!(choose(&blocks, 10), [0, 1, 2, 3]);
        assert!(choose(&[], 10).is_empty());
    }
}
