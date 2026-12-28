//! Draws a value over time.

use eframe::egui::{Align2, FontId, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};

use crate::app::SPAN;

/// The shortest time that a graph shows, in seconds.
const SHORTEST: f64 = 60.0;

/// The smallest of 1, 2, 5, 10, 20 and so on that is not below `value`.
pub fn round_up(value: f64) -> f64 {
    let mut step = 1.0;
    // Nothing that is measured comes near this limit.
    while step < 1e15 {
        for factor in [1.0, 2.0, 5.0] {
            if value <= step * factor {
                return step * factor;
            }
        }
        step *= 10.0;
    }
    step
}

/// `points` are times in seconds and values, oldest first. `top` is the value
/// at the upper edge, and `label` describes a value.
pub fn draw(ui: &mut Ui, points: &[(f64, f64)], top: f64, label: impl Fn(f64) -> String) {
    let size = vec2(ui.available_width(), 84.0);
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let area = response.rect;
    let visuals = ui.visuals();
    painter.rect_filled(area, 3.0, visuals.extreme_bg_color);

    let time_of = |point: Option<&(f64, f64)>| point.map_or(0.0, |(time, _)| *time);
    let newest = time_of(points.last());
    // It shows more with time, until it begins to move.
    let span = (newest - time_of(points.first())).clamp(SHORTEST, SPAN);
    let place = |(time, value): (f64, f64)| -> Pos2 {
        let x = 1.0 - (newest - time) / span;
        let y = 1.0 - (value / top).clamp(0.0, 1.0);
        let inner = Rect::from_min_max(area.min + vec2(0.0, 2.0), area.max - vec2(0.0, 2.0));
        inner.min + inner.size() * vec2(x as f32, y as f32)
    };
    let color = visuals.hyperlink_color;
    let line: Vec<Pos2> = points.iter().copied().map(place).collect();
    let clipped = painter.with_clip_rect(area);
    clipped.add(Shape::line(line, Stroke::new(1.5_f32, color)));
    let font = FontId::proportional(11.0);
    let weak = visuals.weak_text_color();
    let corner = area.left_top() + vec2(5.0, 3.0);
    painter.text(corner, Align2::LEFT_TOP, label(top), font.clone(), weak);
    let corner = area.left_bottom() + vec2(5.0, -3.0);
    let ago = format!("{span:.0} s ago");
    painter.text(corner, Align2::LEFT_BOTTOM, ago, font, weak);

    // Shows the value under the mouse.
    let Some(mouse) = response.hover_pos() else {
        return;
    };
    let distance = |point: &(f64, f64)| (place(*point).x - mouse.x).abs();
    let nearest = points
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)));
    let Some(&(time, value)) = nearest else {
        return;
    };
    let at = place((time, value));
    let stroke = Stroke::new(1.0_f32, weak);
    painter.line_segment([pos2(at.x, area.top()), pos2(at.x, area.bottom())], stroke);
    painter.circle_filled(at, 3.0, color);
    response.on_hover_text(format!("{} at {time:.0} s", label(value)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_have_round_numbers() {
        assert_eq!(round_up(0.0), 1.0);
        assert_eq!(round_up(1.0), 1.0);
        assert_eq!(round_up(1.1), 2.0);
        assert_eq!(round_up(37.0), 50.0);
        assert_eq!(round_up(2700.0), 5000.0);
        assert!(round_up(f64::NAN).is_finite());
    }
}
