//! Draws the program in the middle, its files on the left and the servers that
//! it talks to on the right.

use std::sync::Arc;

use eframe::egui::epaint::CubicBezierShape;
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Id, Label, Painter, Pos2, Rect,
    Response, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextStyle, TextureId, Ui,
    WidgetInfo, WidgetType, pos2, vec2,
};

use crate::groups::{Group, Groups, Item, Kind, Side};

/// How long a change stands out, in seconds.
const RECENT: f64 = 3.0;

pub const NODE_HEIGHT: f32 = 40.0;
pub const GAP: f32 = 8.0;
pub const TITLE_HEIGHT: f32 = 22.0;
const MIDDLE_HEIGHT: f32 = 104.0;
/// With more, the lines would only get longer.
const MOST_WIDTH: f32 = 1000.0;

/// They only help to tell groups apart. The name is always there as well.
const COLORS: [Color32; 8] = [
    Color32::from_rgb(57, 135, 229),
    Color32::from_rgb(217, 89, 38),
    Color32::from_rgb(25, 158, 112),
    Color32::from_rgb(201, 133, 0),
    Color32::from_rgb(213, 81, 129),
    Color32::from_rgb(0, 131, 0),
    Color32::from_rgb(144, 133, 233),
    Color32::from_rgb(230, 103, 103),
];

/// What is in the middle.
pub struct Middle<'a> {
    pub name: &'a str,
    pub processes: usize,
    pub icon: Option<TextureId>,
}

/// `now` is in seconds since the start. A click on a group changes `selected`.
pub fn draw(
    ui: &mut Ui,
    middle: &Middle,
    groups: &Groups,
    now: f64,
    selected: &mut Option<Kind>,
    height: f32,
) {
    ScrollArea::vertical()
        .id_salt("map")
        .max_height(height)
        .auto_shrink(false)
        .show(ui, |ui| {
            let sides = [Side::Files, Side::Servers].map(|side| (side, groups.of(side)));
            let most = sides.iter().map(|(_, groups)| groups.len()).max();
            let needed = TITLE_HEIGHT + most.unwrap_or(0) as f32 * (NODE_HEIGHT + GAP);
            let size = vec2(ui.available_width(), needed.max(height));
            let (area, _) = ui.allocate_exact_size(size, Sense::hover());
            let spare = (area.width() - MOST_WIDTH).max(0.0);
            let area = area.shrink2(vec2(spare / 2.0, 0.0));

            let middle_width = (area.width() * 0.24).clamp(104.0, 170.0);
            let center = Rect::from_center_size(area.center(), vec2(middle_width, MIDDLE_HEIGHT));
            // A quarter of the space next to it is for the lines.
            let width = ((area.width() - middle_width) / 2.0 * 0.72).min(230.0);
            for (side, groups_of_side) in &sides {
                let left = match side {
                    Side::Files => area.left(),
                    Side::Servers => area.right() - width,
                };
                let column =
                    Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()));
                title(ui, *side, groups, groups_of_side.is_empty(), column);
                let rows = groups_of_side.len() as f32 * (NODE_HEIGHT + GAP) - GAP;
                let space = area.height() - TITLE_HEIGHT;
                let mut top = area.top() + TITLE_HEIGHT + ((space - rows) / 2.0).max(0.0);
                for (kind, group) in groups_of_side {
                    let place = Rect::from_min_size(pos2(left, top), vec2(width, NODE_HEIGHT));
                    line(ui.painter(), *side, center, place, *kind, group, now);
                    group_node(ui, place, *kind, group, selected);
                    top += NODE_HEIGHT + GAP;
                }
            }
            program(ui, center, middle);
        });
}

/// The name of a side, and why it is empty.
fn title(ui: &Ui, side: Side, groups: &Groups, is_empty: bool, column: Rect) {
    let (name, option) = match side {
        Side::Files => ("Files", "Files"),
        Side::Servers => ("Servers", "Connections"),
    };
    let weak = ui.visuals().weak_text_color();
    let painter = ui.painter();
    let font = FontId::proportional(13.0);
    painter.text(column.min, Align2::LEFT_TOP, name, font.clone(), weak);
    let hint = if !groups.is_followed(side) {
        format!("Not followed. Tick {option} above.")
    } else if is_empty {
        "None open.".to_owned()
    } else {
        return;
    };
    let hint = painter.layout(hint, font, weak, column.width());
    let place = column.left_center() - vec2(0.0, hint.size().y / 2.0);
    painter.galley(place, hint, weak);
}

fn program(ui: &Ui, place: Rect, middle: &Middle) {
    let visuals = ui.visuals();
    let painter = ui.painter();
    let corners = CornerRadius::same(8);
    painter.rect_filled(place, corners, visuals.extreme_bg_color);
    let stroke = Stroke::new(1.5_f32, visuals.hyperlink_color);
    painter.rect_stroke(place, corners, stroke, StrokeKind::Inside);

    let icon = Rect::from_center_size(place.center_top() + vec2(0.0, 32.0), vec2(40.0, 40.0));
    match middle.icon {
        Some(texture) => {
            let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            painter.image(texture, icon, whole, Color32::WHITE);
        }
        None => badge(painter, icon, &initial(middle.name), COLORS[0]),
    }
    let count = match middle.processes {
        0 => "not running".to_owned(),
        1 => "1 process".to_owned(),
        count => format!("{count} processes"),
    };
    let width = place.width() - 16.0;
    for (text, size, color, y) in [
        (middle.name, 14.0, visuals.strong_text_color(), 58.0),
        (&count, 12.0, visuals.weak_text_color(), 79.0),
    ] {
        let text = fit(painter, text, size, color, width);
        let x = place.center().x - text.size().x / 2.0;
        painter.galley(pos2(x, place.top() + y), text, color);
    }
}

/// From the program to a group. It is thicker with more members.
fn line(
    painter: &Painter,
    side: Side,
    middle: Rect,
    node: Rect,
    kind: Kind,
    group: &Group,
    now: f64,
) {
    let (from, to) = match side {
        Side::Files => (middle.left_center(), node.right_center()),
        Side::Servers => (middle.right_center(), node.left_center()),
    };
    let is_recent = group.changed.is_some_and(|at| now - at <= RECENT);
    let strength = match (group.open.is_empty(), is_recent) {
        (_, true) => 1.0,
        (false, false) => 0.55,
        (true, false) => 0.18,
    };
    let count = group.open.len() as f32;
    let width = 1.5 + (1.0 + count).ln().min(4.0) + if is_recent { 1.0 } else { 0.0 };
    let color = color(kind).gamma_multiply(strength);
    connect(painter, from, to, Stroke::new(width, color));
}

/// A bent line between two boxes.
pub fn connect(painter: &Painter, from: Pos2, to: Pos2, stroke: Stroke) {
    let bend = vec2((to.x - from.x) / 2.0, 0.0);
    painter.add(CubicBezierShape::from_points_stroke(
        [from, from + bend, to - bend, to],
        false,
        Color32::TRANSPARENT,
        stroke,
    ));
}

/// What a box shows.
pub struct Node<'a> {
    /// A letter or picture in front of the text.
    pub symbol: &'a str,
    pub color: Color32,
    pub title: &'a str,
    pub detail: &'a str,
    /// Whether it is as important as the others.
    pub is_strong: bool,
    pub is_selected: bool,
}

fn group_node(ui: &Ui, place: Rect, kind: Kind, group: &Group, selected: &mut Option<Kind>) {
    let is_selected = *selected == Some(kind);
    let is_open = !group.open.is_empty();
    let detail = match group.open.len() {
        0 => "all closed".to_owned(),
        count => format!("{count} open"),
    };
    let shown = Node {
        symbol: &symbol(kind),
        color: color(kind).gamma_multiply(if is_open { 1.0 } else { 0.4 }),
        title: kind.title(),
        detail: &detail,
        is_strong: is_open,
        is_selected,
    };
    if node(ui, place, ui.id().with(kind.title()), &shown).clicked() {
        *selected = (!is_selected).then_some(kind);
    }
    if kind.side() == Side::Files {
        let center = icon(place).center();
        let part =
            |x, y, width, height| Rect::from_min_size(center + vec2(x, y), vec2(width, height));
        let painter = ui.painter();
        painter.rect_filled(part(-7.0, -5.5, 6.0, 4.0), 1.0, Color32::WHITE);
        painter.rect_filled(part(-7.0, -3.5, 14.0, 9.0), 1.5, Color32::WHITE);
    }
}

/// The place of the symbol in a box.
fn icon(place: Rect) -> Rect {
    Rect::from_center_size(place.left_center() + vec2(21.0, 0.0), vec2(26.0, 26.0))
}

/// A box that can be clicked.
pub fn node(ui: &Ui, place: Rect, id: Id, node: &Node) -> Response {
    let response = ui.interact(place, id, Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(WidgetType::Button, true, node.is_selected, node.title)
    });
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let visuals = ui.visuals();
    let painter = ui.painter();
    let corners = CornerRadius::same(6);
    let fill = if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.faint_bg_color
    };
    painter.rect_filled(place, corners, visuals.panel_fill);
    painter.rect_filled(place, corners, fill);
    let stroke = if node.is_selected || response.has_focus() {
        Stroke::new(1.5_f32, visuals.hyperlink_color)
    } else {
        visuals.widgets.noninteractive.bg_stroke
    };
    painter.rect_stroke(place, corners, stroke, StrokeKind::Inside);
    badge(painter, icon(place), node.symbol, node.color);

    let weak = visuals.weak_text_color();
    let strong = if node.is_strong {
        visuals.strong_text_color()
    } else {
        weak
    };
    let width = place.width() - 48.0;
    let title = fit(painter, node.title, 13.5, strong, width);
    let detail = fit(painter, node.detail, 11.5, weak, width);
    let corner = place.min + vec2(41.0, 0.0);
    painter.galley(corner + vec2(0.0, 4.0), title, strong);
    painter.galley(corner + vec2(0.0, 21.0), detail, weak);
    response
}
fn badge(painter: &Painter, place: Rect, text: &str, color: Color32) {
    painter.circle_filled(place.center(), place.width() / 2.0, color);
    let font = FontId::proportional(place.width() * 0.55);
    painter.text(
        place.center(),
        Align2::CENTER_CENTER,
        text,
        font,
        Color32::WHITE,
    );
}

/// Companies get their first letter, as their logos are not ours to use.
fn symbol(kind: Kind) -> String {
    match kind {
        // It is drawn, as the font has no good one.
        Kind::Folder(_) => String::new(),
        Kind::Owner("this computer") => "💻".into(),
        Kind::Owner("local network") => "🏠".into(),
        Kind::Owner(name) => initial(name),
        Kind::UnknownOwner | Kind::Udp => "?".into(),
        Kind::Listening => "⏳".into(),
    }
}

fn initial(name: &str) -> String {
    name.chars().take(1).flat_map(char::to_uppercase).collect()
}

fn color(kind: Kind) -> Color32 {
    match kind {
        Kind::Folder(_) => Color32::from_rgb(178, 134, 58),
        Kind::Owner("this computer" | "local network") => Color32::from_gray(120),
        // The same company always has the same one.
        Kind::Owner(name) => {
            let sum = name
                .bytes()
                .fold(0, |sum: usize, byte| sum * 7 + byte as usize);
            COLORS[sum % COLORS.len()]
        }
        _ => Color32::from_gray(120),
    }
}

/// One line that ends with `…` if there is not enough space.
pub fn fit(painter: &Painter, text: &str, size: f32, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(size), color);
    job.wrap = TextWrapping::truncate_at_width(width);
    painter.layout_job(job)
}

/// The members of the selected group. The newest of the closed ones is on top.
pub fn details(ui: &mut Ui, kind: Kind, group: &Group, plural: bool, selected: &mut Option<Kind>) {
    ui.separator();
    ui.horizontal(|ui| {
        ui.strong(kind.title());
        if ui.button("Close").clicked() {
            *selected = None;
        }
        ui.add(Label::new(RichText::new(kind.explanation()).weak()).truncate());
    });
    let describe = |item: &Item| {
        if plural {
            format!("{} (process {})", item.text, item.pid)
        } else {
            item.text.clone()
        }
    };
    let height = ui.text_style_height(&TextStyle::Monospace);
    let count = group.open.len() + group.closed.len();
    ScrollArea::vertical()
        .id_salt(("details", kind.title()))
        .auto_shrink(false)
        .show_rows(ui, height, count, |ui, rows| {
            let open = group.open.iter().map(|item| (None, item));
            let closed = group.closed.iter().rev();
            let closed = closed.map(|(time, item)| (Some(*time), item));
            for (closed, item) in open.chain(closed).skip(rows.start).take(rows.len()) {
                let text = match closed {
                    None => RichText::new(format!("open            {}", describe(item))),
                    Some(time) => {
                        let text = format!("closed {time:>6.0} s  {}", describe(item));
                        RichText::new(text).weak()
                    }
                };
                ui.add(Label::new(text.monospace()).truncate());
            }
        });
}
