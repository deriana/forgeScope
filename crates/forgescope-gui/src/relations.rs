//! Draws a function in the middle, who uses it on the left, and what it uses on
//! the right. Every box leads further.

use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, ScrollArea, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};
use forgescope_monitor::clean;

use crate::inside::All;
use crate::inside::{Code, LinkKind, Uses, Wanted};
use crate::map::{self, GAP, NODE_HEIGHT, Node, TITLE_HEIGHT};
use crate::pages::Action;
use crate::style;

/// With more boxes on a side, the map gets hard to read.
const MOST_CALLERS: usize = 12;
const MOST_LINKS: usize = 40;

const MIDDLE_HEIGHT: f32 = 78.0;
const GRAY: Color32 = Color32::from_gray(120);

/// A box, and what a click on it does.
struct Entry {
    symbol: &'static str,
    color: Color32,
    title: String,
    detail: String,
    /// The user came from there.
    is_wanted: bool,
    action: Option<Action>,
}

pub fn title(code: &Code) -> String {
    match (&code.name, code.is_function) {
        (Some(name), _) => name.clone(),
        (None, true) => format!("Function +0x{:x}", code.start),
        (None, false) => format!("Code at +0x{:x}", code.start),
    }
}

/// Tells in one sentence what the map shows.
pub fn summary(code: &Code, callers: Option<&Uses>) -> String {
    let count = |number: usize, one: &str, many: &str| match number {
        1 => format!("1 {one}"),
        number => format!("{number} {many}"),
    };
    let users = match callers {
        None => "Searching who uses it.".into(),
        Some(uses) if uses.lines.is_empty() => "Nothing visible uses it.".into(),
        Some(uses) => format!("Used in {}.", count(uses.lines.len(), "place", "places")),
    };
    let of = |kind| code.links.iter().filter(|link| link.kind == kind).count();
    let parts = [
        (of(LinkKind::Function), "function", "functions"),
        (
            of(LinkKind::Import),
            "function of another file",
            "functions of other files",
        ),
        (of(LinkKind::Text), "text", "texts"),
    ];
    let parts = parts.iter().filter(|(number, _, _)| *number > 0);
    let parts: Vec<String> = parts
        .map(|(number, one, many)| count(*number, one, many))
        .collect();
    match parts.as_slice() {
        [] => format!("{users} It uses nothing else."),
        [one] => format!("{users} It uses {one}."),
        [first @ .., last] => format!("{users} It uses {} and {last}.", first.join(", ")),
    }
}

/// Each function that uses it once, and the data that contains its address.
fn callers(uses: &Uses, notes: Option<&All>) -> Vec<Entry> {
    // The start of a function, its name, the first position and the count.
    let mut found: Vec<(Option<u64>, String, u64, usize)> = Vec::new();
    for line in &uses.lines {
        let same = |known: &&mut (Option<u64>, String, u64, usize)| {
            line.start.is_some() && known.0 == line.start
        };
        if let Some(known) = found.iter_mut().find(same) {
            known.3 += 1;
            continue;
        }
        let own = line.start.and_then(|start| notes?.get(&start));
        let own = own.filter(|note| !note.name.is_empty());
        let name = match (own, line.start) {
            (Some(note), _) => clean(&note.name),
            (None, Some(_)) => line.place.replacen("function at ", "Function ", 1),
            (None, None) => format!("Table in {}", line.place),
        };
        found.push((line.start, name, line.rva, 1));
    }
    let more = found.len().saturating_sub(MOST_CALLERS);
    let entries = found.into_iter().take(MOST_CALLERS);
    let entries = entries.map(|(start, title, rva, count)| Entry {
        symbol: if start.is_some() { "f" } else { "#" },
        color: if start.is_some() { style::BLUE } else { GRAY },
        detail: match (start, count) {
            (None, _) => "contains its address".into(),
            (_, 1) => "uses it once".into(),
            (_, count) => format!("uses it {count} times"),
        },
        is_wanted: false,
        action: Some(match start {
            Some(_) => Action::Show(rva),
            None => Action::Find(format!("the data at +0x{rva:x}"), Wanted::Place(rva)),
        }),
        title,
    });
    let mut entries: Vec<Entry> = entries.collect();
    if more > 0 || !uses.is_complete {
        entries.push(Entry {
            symbol: "…",
            color: GRAY,
            title: "More places".into(),
            detail: "show all as a list".into(),
            is_wanted: false,
            action: Some(Action::ListCallers),
        });
    }
    entries
}

fn links(code: &Code) -> Vec<Entry> {
    // The one that the user looks for is always there.
    let mut shown: Vec<_> = code.links.iter().collect();
    if let Some(at) = shown.iter().position(|link| link.is_wanted)
        && at >= MOST_LINKS
    {
        let wanted = shown.remove(at);
        shown.insert(0, wanted);
    }
    let more = shown.len().saturating_sub(MOST_LINKS);
    let entries = shown.into_iter().take(MOST_LINKS).map(|link| {
        let times = match link.count {
            1 => String::new(),
            count => format!(", {count} times"),
        };
        let place = Wanted::Place(link.rva);
        let (symbol, color, title, detail, action) = match link.kind {
            LinkKind::Function => (
                "f",
                style::BLUE,
                link.title.clone(),
                format!("function{times}"),
                Action::Show(link.rva),
            ),
            LinkKind::Import => (
                "W",
                style::GREEN,
                link.title.clone(),
                format!("from {}{times}", link.library),
                Action::Find(format!("{} in {}", link.title, link.library), place),
            ),
            LinkKind::Text => (
                "T",
                style::ORANGE,
                format!("\"{}\"", link.title),
                format!("text{times}"),
                Action::Find(format!("\"{}\"", link.title), place),
            ),
        };
        Entry {
            symbol,
            color,
            title,
            detail,
            is_wanted: link.is_wanted,
            action: Some(action),
        }
    });
    let mut entries: Vec<Entry> = entries.collect();
    if more > 0 {
        entries.push(Entry {
            symbol: "…",
            color: GRAY,
            title: format!("{more} more"),
            detail: "show the machine code".into(),
            is_wanted: false,
            action: Some(Action::ShowRaw),
        });
    }
    entries
}

pub fn draw(
    ui: &mut Ui,
    code: &Code,
    users: Option<&Uses>,
    notes: Option<&All>,
    is_beginning: bool,
    action: &mut Option<Action>,
) {
    let height = ui.available_height();
    let left_hint = match users {
        None => "Searching",
        Some(_) if is_beginning => "Windows starts the file here.",
        Some(_) => "Nothing visible. It can be called through a position that is calculated.",
    };
    let sides = [
        (
            "Used by",
            users.map_or(Vec::new(), |uses| callers(uses, notes)),
            left_hint,
        ),
        ("Uses", links(code), "Nothing outside of itself."),
    ];
    ScrollArea::vertical()
        .id_salt(("relations", code.start))
        .auto_shrink(false)
        .show(ui, |ui| {
            let most = sides.iter().map(|(_, entries, _)| entries.len()).max();
            let needed = TITLE_HEIGHT + most.unwrap_or(0) as f32 * (NODE_HEIGHT + GAP);
            let size = vec2(ui.available_width(), needed.max(height - 4.0));
            let (area, _) = ui.allocate_exact_size(size, Sense::hover());

            let middle_width = (area.width() * 0.26).clamp(90.0, 190.0);
            // It stays visible while a long side is scrolled.
            let visible = ui.clip_rect().intersect(area).center().y;
            let half = MIDDLE_HEIGHT / 2.0;
            let lowest = (area.bottom() - half).max(area.top() + half);
            let y = visible.clamp(area.top() + half, lowest);
            let center = pos2(area.center().x, y);
            let middle = Rect::from_center_size(center, vec2(middle_width, MIDDLE_HEIGHT));
            let width = ((area.width() - middle_width) / 2.0 * 0.78).min(260.0);

            for (index, (name, entries, hint)) in sides.into_iter().enumerate() {
                let is_left = index == 0;
                let left = if is_left {
                    area.left()
                } else {
                    area.right() - width
                };
                let weak = ui.visuals().weak_text_color();
                let font = FontId::proportional(13.0);
                let corner = pos2(left, area.top());
                ui.painter()
                    .text(corner, Align2::LEFT_TOP, name, font.clone(), weak);
                if entries.is_empty() {
                    let hint = ui.painter().layout(hint.into(), font, weak, width);
                    let place = pos2(left, y - hint.size().y / 2.0);
                    ui.painter().galley(place, hint, weak);
                    continue;
                }
                let rows = entries.len() as f32 * (NODE_HEIGHT + GAP) - GAP;
                let mut top = top_of(rows, y, area, ui.clip_rect().height());
                for (row, entry) in entries.into_iter().enumerate() {
                    let place = Rect::from_min_size(pos2(left, top), vec2(width, NODE_HEIGHT));
                    top += NODE_HEIGHT + GAP;
                    let (from, to) = if is_left {
                        (middle.left_center(), place.right_center())
                    } else {
                        (middle.right_center(), place.left_center())
                    };
                    let (line, strength) = if entry.is_wanted {
                        (3.0, 1.0)
                    } else {
                        (1.5_f32, 0.5_f32)
                    };
                    let color = entry.color.gamma_multiply(strength);
                    map::connect(ui.painter(), from, to, Stroke::new(line, color));
                    let node = Node {
                        symbol: entry.symbol,
                        color: entry.color,
                        title: &entry.title,
                        detail: &entry.detail,
                        is_strong: true,
                        is_selected: entry.is_wanted,
                    };
                    let id = ui.id().with((code.start, index, row));
                    if map::node(ui, place, id, &node)
                        .on_hover_text(&entry.title)
                        .clicked()
                    {
                        *action = entry.action;
                    }
                }
            }
            center_box(ui, middle, code, action);
        });
}

/// Where a side begins. It stays next to the function in the middle if it fits
/// on the screen, and else can be scrolled from its beginning.
fn top_of(rows: f32, middle: f32, area: Rect, visible: f32) -> f32 {
    let first = area.top() + TITLE_HEIGHT;
    if rows + TITLE_HEIGHT > visible {
        return first;
    }
    let last = (area.bottom() - rows).max(first);
    (middle - rows / 2.0).clamp(first, last)
}

fn center_box(ui: &Ui, place: Rect, code: &Code, action: &mut Option<Action>) {
    let title = title(code);
    let response = ui.interact(place, ui.id().with("middle"), Sense::click());
    let response = response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(&title);
    if response.clicked() {
        *action = Some(Action::ShowFlow);
    }
    let visuals = ui.visuals();
    let painter = ui.painter();
    let corners = CornerRadius::same(8);
    painter.rect_filled(place, corners, visuals.extreme_bg_color);
    let stroke = Stroke::new(1.5_f32, visuals.hyperlink_color);
    painter.rect_stroke(place, corners, stroke, StrokeKind::Inside);
    let (strong, weak) = (visuals.strong_text_color(), visuals.weak_text_color());
    let size = format!("{} instructions", code.lines.len());
    for (text, size, color, y) in [
        (title.as_str(), 14.0, strong, 13.0),
        (&size, 12.0, weak, 34.0),
        ("Show its steps", 12.0, visuals.hyperlink_color, 52.0),
    ] {
        let text = map::fit(painter, text, size, color, place.width() - 16.0);
        let x = place.center().x - text.size().x / 2.0;
        painter.galley(pos2(x, place.top() + y), text, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inside::Note;
    use forgescope_binary::UseKind;
    use forgescope_inside::{Link, UseLine};

    fn link(kind: LinkKind, rva: u64) -> Link {
        Link {
            kind,
            rva,
            title: format!("link {rva}"),
            library: String::new(),
            count: 1,
            is_wanted: rva == 99,
        }
    }

    fn code(links: Vec<Link>) -> Code {
        Code {
            rva: 0x1000,
            start: 0x1000,
            name: None,
            original: None,
            note: Note::default(),
            is_function: true,
            lines: Vec::new(),
            blocks: Vec::new(),
            links,
        }
    }

    fn uses(starts: &[Option<u64>]) -> Uses {
        let lines = starts.iter().enumerate().map(|(index, start)| UseLine {
            rva: 0x2000 + index as u64,
            kind: UseKind::Calls,
            start: *start,
            place: "place".into(),
            text: String::new(),
        });
        Uses {
            title: String::new(),
            lines: lines.collect(),
            is_complete: true,
        }
    }

    #[test]
    fn one_sentence_tells_what_there_is() {
        let code = code(vec![
            link(LinkKind::Function, 1),
            link(LinkKind::Import, 2),
            link(LinkKind::Import, 3),
            link(LinkKind::Text, 4),
        ]);
        assert_eq!(
            summary(&code, Some(&uses(&[Some(1)]))),
            "Used in 1 place. It uses 1 function, 2 functions of other files and 1 text."
        );
        let empty = super::tests::code(Vec::new());
        assert_eq!(
            summary(&empty, None),
            "Searching who uses it. It uses nothing else."
        );
    }

    #[test]
    fn a_short_side_stays_visible_next_to_a_long_one() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(500.0, 2000.0));
        assert_eq!(top_of(40.0, 200.0, area, 400.0), 180.0);
        // Scrolled further down.
        assert_eq!(top_of(40.0, 1000.0, area, 400.0), 980.0);
        assert_eq!(top_of(40.0, 1990.0, area, 400.0), 1960.0);
        // Its beginning and end must both be reachable.
        assert_eq!(top_of(900.0, 1000.0, area, 400.0), TITLE_HEIGHT);
    }

    #[test]
    fn callers_are_shown_once() {
        let found = callers(&uses(&[Some(1), Some(2), Some(1), None, None]), None);
        let details: Vec<&str> = found.iter().map(|entry| entry.detail.as_str()).collect();
        let table = "contains its address";
        assert_eq!(details, ["uses it 2 times", "uses it once", table, table]);
        let many: Vec<_> = (0..50).map(Some).collect();
        let found = callers(&uses(&many), None);
        assert_eq!(found.len(), MOST_CALLERS + 1);
        assert_eq!(found.last().unwrap().title, "More places");
    }

    #[test]
    fn what_the_user_looks_for_is_never_hidden() {
        let many = (0..100).map(|rva| link(LinkKind::Text, rva)).collect();
        let found = links(&code(many));
        assert_eq!(found.len(), MOST_LINKS + 1);
        assert!(found[0].is_wanted);
        assert_eq!(found.last().unwrap().title, "60 more");
    }
}
