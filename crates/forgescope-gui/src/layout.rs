//! Finds a place for boxes that are connected by arrows, from top to bottom.
//!
//! Each box is in a row below all that lead to it. Arrows that skip a row get a
//! place of their own in it, so they do not run through other boxes. Those that
//! lead back go up at the side.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

/// Between two boxes in the same row.
const GAP: f32 = 28.0;
/// Between two rows, where the arrows are.
const ROW_GAP: f32 = 62.0;
/// How much space an arrow needs in a row.
const ARROW: f32 = 14.0;
/// More rounds hardly improve anything.
const ROUNDS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arrow {
    pub from: usize,
    pub to: usize,
    /// Whether it leads back.
    pub is_loop: bool,
}

#[derive(Debug)]
pub struct Layout {
    /// In the order of the boxes.
    pub places: Vec<Rect>,
    /// The points that each arrow goes through. Between an odd and an even one,
    /// it passes a row and is straight.
    pub routes: Vec<Vec<Pos2>>,
    pub area: Rect,
}

/// A box, or an arrow that passes a row.
struct Part {
    row: usize,
    size: Vec2,
    above: Vec<usize>,
    below: Vec<usize>,
    /// The box in the same row that a loop belongs to.
    beside: Option<usize>,
    x: f32,
}

/// `sizes` are those of the boxes, and `arrows` connect their indexes. Without
/// the ones that lead back, no arrow may be a part of a circle. The boxes in
/// `late` come below all others, and only lead back to these.
pub fn arrange(sizes: &[Vec2], arrows: &[Arrow], late: &[usize]) -> Layout {
    if sizes.is_empty() {
        return Layout {
            places: Vec::new(),
            routes: Vec::new(),
            area: Rect::ZERO,
        };
    }
    let mut rows = rows(sizes.len(), arrows);
    let early = (0..sizes.len()).filter(|index| !late.contains(index));
    let below = early.map(|index| rows[index] + 1).max().unwrap_or(0);
    for index in late {
        rows[*index] += below;
    }
    let mut parts: Vec<Part> = sizes.iter().zip(&rows).map(|(s, r)| part(*r, *s)).collect();
    let mut ways = Vec::new();
    for arrow in arrows {
        let (from, to) = (rows[arrow.from], rows[arrow.to]);
        // A loop also passes the rows of both of its boxes.
        let passed: Vec<usize> = if arrow.is_loop {
            (to.min(from)..=from.max(to)).collect()
        } else {
            (from + 1..to).collect()
        };
        let first = parts.len();
        parts.extend(passed.iter().map(|row| part(*row, vec2(ARROW, 0.0))));
        let way: Vec<usize> = (first..parts.len()).collect();
        let mut chain = way.clone();
        if arrow.is_loop {
            parts[first].beside = Some(arrow.to);
            let last = parts.len() - 1;
            parts[last].beside.get_or_insert(arrow.from);
        } else {
            chain.insert(0, arrow.from);
            chain.push(arrow.to);
        }
        for pair in chain.windows(2) {
            parts[pair[0]].below.push(pair[1]);
            parts[pair[1]].above.push(pair[0]);
        }
        ways.push(way);
    }

    let count = parts.iter().map(|part| part.row + 1).max().unwrap_or(0);
    let mut order: Vec<Vec<usize>> = vec![Vec::new(); count];
    for (index, part) in parts.iter().enumerate() {
        order[part.row].push(index);
    }
    sort_rows(&mut parts, &mut order);
    set_x(&mut parts, &order);

    let mut tops = Vec::new();
    let mut heights = Vec::new();
    let mut y = 0.0;
    for row in &order {
        let height = row.iter().map(|i| parts[*i].size.y).fold(0.0, f32::max);
        tops.push(y);
        heights.push(height);
        y += height + ROW_GAP;
    }
    let places: Vec<Rect> = (parts[..sizes.len()].iter())
        .map(|part| {
            let corner = pos2(part.x - part.size.x / 2.0, tops[part.row]);
            Rect::from_min_size(corner, part.size)
        })
        .collect();
    let routes = routes(&parts, &places, arrows, &ways, &tops, &heights);
    let points = routes.iter().flatten().copied();
    let area = points.fold(places[0], |mut area, point| {
        area.extend_with(point);
        area
    });
    let area = places.iter().fold(area, |area, place| area.union(*place));
    Layout {
        places,
        routes,
        area,
    }
}

fn part(row: usize, size: Vec2) -> Part {
    Part {
        row,
        size,
        above: Vec::new(),
        below: Vec::new(),
        beside: None,
        x: 0.0,
    }
}

/// The row of each box: one more than the lowest box that leads to it.
fn rows(count: usize, arrows: &[Arrow]) -> Vec<usize> {
    let mut missing = vec![0; count];
    let mut next = vec![Vec::new(); count];
    for arrow in arrows.iter().filter(|arrow| !arrow.is_loop) {
        missing[arrow.to] += 1;
        next[arrow.from].push(arrow.to);
    }
    let mut rows = vec![0; count];
    let mut ready: Vec<usize> = (0..count).filter(|index| missing[*index] == 0).collect();
    while let Some(index) = ready.pop() {
        for to in &next[index] {
            rows[*to] = rows[*to].max(rows[index] + 1);
            missing[*to] -= 1;
            if missing[*to] == 0 {
                ready.push(*to);
            }
        }
    }
    rows
}

fn average(values: impl Iterator<Item = f32>) -> Option<f32> {
    let (sum, count) = values.fold((0.0, 0), |(sum, count), value| (sum + value, count + 1));
    (count > 0).then(|| sum / count as f32)
}

/// Puts what is connected next to each other, so that few arrows cross. Until
/// this is done, `x` is the place in the row.
fn sort_rows(parts: &mut [Part], order: &mut [Vec<usize>]) {
    let number = |parts: &mut [Part], row: &[usize]| {
        for (place, index) in row.iter().enumerate() {
            parts[*index].x = place as f32;
        }
    };
    for row in order.iter() {
        number(parts, row);
    }
    for round in 0..ROUNDS {
        let is_down = round % 2 == 0;
        for turn in 0..order.len() {
            let row = if is_down {
                turn
            } else {
                order.len() - 1 - turn
            };
            let wish = |index: &usize| {
                let part = &parts[*index];
                let others = if is_down { &part.above } else { &part.below };
                let beside = part.beside.map(|other| parts[other].x + 0.5);
                average(others.iter().map(|other| parts[*other].x))
                    .or(beside)
                    .unwrap_or(part.x)
            };
            let mut wishes: Vec<(f32, usize)> = order[row]
                .iter()
                .map(|index| (wish(index), *index))
                .collect();
            wishes.sort_by(|a, b| a.0.total_cmp(&b.0));
            order[row] = wishes.into_iter().map(|(_, index)| index).collect();
            number(parts, &order[row]);
        }
    }
}

/// Moves everything close to the middle of what it is connected with.
fn set_x(parts: &mut [Part], order: &[Vec<usize>]) {
    let place = |parts: &mut [Part], row: &[usize], wishes: &[f32]| {
        let mut end = f32::NEG_INFINITY;
        let mut moved = 0.0;
        for (index, wish) in row.iter().zip(wishes) {
            let half = parts[*index].size.x / 2.0;
            let x = wish.max(end + half);
            parts[*index].x = x;
            end = x + half + GAP;
            moved += x - wish;
        }
        // They were only pushed to the right so far.
        let back = moved / row.len().max(1) as f32;
        for index in row {
            parts[*index].x -= back;
        }
    };
    for row in order {
        place(parts, row, &vec![0.0; row.len()]);
    }
    for round in 0..ROUNDS {
        let is_down = round % 2 == 0;
        for turn in 0..order.len() {
            let row = if is_down {
                turn
            } else {
                order.len() - 1 - turn
            };
            let wish = |index: &usize| {
                let part = &parts[*index];
                let others = part.above.iter().chain(&part.below);
                average(others.map(|other| parts[*other].x)).unwrap_or(part.x)
            };
            let wishes: Vec<f32> = order[row].iter().map(wish).collect();
            place(parts, &order[row], &wishes);
        }
    }
}

fn routes(
    parts: &[Part],
    places: &[Rect],
    arrows: &[Arrow],
    ways: &[Vec<usize>],
    tops: &[f32],
    heights: &[f32],
) -> Vec<Vec<Pos2>> {
    // Where an arrow goes first and comes from last, to sort them at a box.
    let ends: Vec<(f32, f32)> = (arrows.iter().zip(ways))
        .map(|(arrow, way)| {
            let x = |index: Option<&usize>, other: usize| parts[*index.unwrap_or(&other)].x;
            if arrow.is_loop {
                (x(way.last(), arrow.to), x(way.first(), arrow.from))
            } else {
                (x(way.first(), arrow.to), x(way.last(), arrow.from))
            }
        })
        .collect();
    // Spreads the arrows of a box along its edge.
    let port = |box_index: usize, arrow: usize, is_out: bool| {
        let end = |index: usize| if is_out { ends[index].0 } else { ends[index].1 };
        let is_here = |other: &Arrow| if is_out { other.from } else { other.to } == box_index;
        let same = arrows
            .iter()
            .enumerate()
            .filter(|(_, other)| is_here(other));
        let (mut before, mut count) = (0, 0);
        for (index, _) in same {
            count += 1;
            before += usize::from((end(index), index) < (end(arrow), arrow));
        }
        let place = places[box_index];
        place.left() + place.width() * (before as f32 + 1.0) / (count as f32 + 1.0)
    };
    let lines = arrows.iter().zip(ways).enumerate();
    lines
        .map(|(index, (arrow, way))| {
            let (from, to) = (places[arrow.from], places[arrow.to]);
            let mut route = vec![pos2(port(arrow.from, index, true), from.bottom())];
            let pass = |part: &usize| {
                let Part { row, x, .. } = parts[*part];
                [pos2(x, tops[row]), pos2(x, tops[row] + heights[row])]
            };
            if arrow.is_loop {
                let up = way.iter().rev().flat_map(|part| {
                    let [top, bottom] = pass(part);
                    [bottom, top]
                });
                route.extend(up);
            } else {
                route.extend(way.iter().flat_map(pass));
            }
            route.push(pos2(port(arrow.to, index, false), to.top()));
            route
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(count: usize, arrows: &[(usize, usize, bool)]) -> Layout {
        let arrows: Vec<Arrow> = arrows
            .iter()
            .map(|&(from, to, is_loop)| Arrow { from, to, is_loop })
            .collect();
        let layout = arrange(&vec![vec2(200.0, 80.0); count], &arrows, &[]);
        assert_eq!(layout.routes.len(), arrows.len());
        for (index, place) in layout.places.iter().enumerate() {
            assert!(layout.area.expand(0.1).contains_rect(*place));
            for other in &layout.places[index + 1..] {
                assert!(!place.intersects(*other), "{place:?} {other:?}");
            }
            // No arrow passes through a box.
            for point in layout.routes.iter().flatten() {
                assert!(!place.shrink(1.0).contains(*point), "{place:?} {point:?}");
            }
        }
        layout
    }

    #[test]
    fn a_decision_is_below_and_side_by_side() {
        let places = layout(
            4,
            &[(0, 1, false), (0, 2, false), (1, 3, false), (2, 3, false)],
        )
        .places;
        assert_eq!(places[1].top(), places[2].top());
        assert!(places[0].bottom() < places[1].top() && places[1].bottom() < places[3].top());
        // The first and last one are in the middle of both.
        let middle = (places[1].center().x + places[2].center().x) / 2.0;
        assert!((places[0].center().x - middle).abs() < 1.0, "{places:?}");
        assert!((places[3].center().x - middle).abs() < 1.0, "{places:?}");
    }

    #[test]
    fn long_arrows_go_around_boxes() {
        let found = layout(3, &[(0, 1, false), (1, 2, false), (0, 2, false)]);
        assert_eq!(found.routes[0].len(), 2);
        assert_eq!(found.routes[2].len(), 4);
        // They leave the box at different places.
        assert_ne!(found.routes[0][0], found.routes[2][0]);
    }

    #[test]
    fn loops_go_up_at_the_side() {
        let found = layout(
            3,
            &[(0, 1, false), (1, 2, false), (2, 1, true), (1, 1, true)],
        );
        let up = &found.routes[2];
        assert_eq!(up[0].y, found.places[2].bottom());
        assert_eq!(up[up.len() - 1].y, found.places[1].top());
        assert!(up[1].y > up[up.len() - 2].y);
        assert_eq!(found.routes[3].len(), 4);
    }

    #[test]
    fn some_boxes_come_below_all_others() {
        let back = Arrow {
            from: 1,
            to: 0,
            is_loop: true,
        };
        let down = Arrow {
            from: 0,
            to: 2,
            is_loop: false,
        };
        let places = arrange(&[vec2(200.0, 80.0); 3], &[back, down], &[1]).places;
        assert!(places[2].bottom() < places[1].top());
    }

    #[test]
    fn large_functions_are_arranged_quickly() {
        assert!(arrange(&[], &[], &[]).places.is_empty());
        // Each box leads to the next one, to one far below, and some back.
        let mut arrows = Vec::new();
        for index in 0..299 {
            arrows.push((index, index + 1, false));
            arrows.push((index, (index + 40).min(299), false));
            if index % 10 == 9 {
                arrows.push((index, index - 5, true));
            }
        }
        let started = std::time::Instant::now();
        layout(300, &arrows);
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }
}
