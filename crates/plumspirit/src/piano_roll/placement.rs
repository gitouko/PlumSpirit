//! Shared drag displacement and magnetic adjacency for notes and clips.

use egui::{Align2, FontId, Painter, Pos2, Rect, Stroke};
use plumspirit_engine::view::TimeAxis;

use crate::ui::theme::Palette;

const MAGNET_POINTS: f64 = 6.0;
pub const CANDIDATE_BUDGET: usize = 4096;

/// Keep the large timeline origin in integer space. Round only the viewport
/// offset so the same pointer location always produces the same displacement.
pub fn pointer_tick(time: &TimeAxis, x: f32, left: f32) -> i128 {
    let relative = ((f64::from(x) - f64::from(left)) / time.pixels_per_tick).round() as i128;
    i128::from(time.origin_tick).saturating_add(relative)
}

pub fn grid_delta(raw: i128, snap: Option<u64>, bounds: (i128, i128)) -> i128 {
    let raw = raw.clamp(-i128::from(u64::MAX), i128::from(u64::MAX));
    let stepped = snap.filter(|&unit| unit > 1).map_or(raw, |unit| {
        let step = i128::from(unit);
        raw.signum() * ((raw.abs() + step / 2) / step) * step
    });
    stepped.clamp(bounds.0, bounds.1)
}

pub fn move_tick(tick: u64, delta: i128) -> u64 {
    (i128::from(tick) + delta).clamp(0, i128::from(u64::MAX)) as u64
}

pub struct Magnet {
    raw: i128,
    bounds: (i128, i128),
    radius: f64,
    best: Option<(i128, u64, i128)>,
}

impl Magnet {
    pub fn new(raw: i128, bounds: (i128, i128), time: &TimeAxis) -> Self {
        Self { raw: raw.clamp(bounds.0, bounds.1), bounds, radius: MAGNET_POINTS / time.pixels_per_tick, best: None }
    }

    pub fn window(&self, edge: u64) -> (u64, u64) {
        let at = move_tick(edge, self.raw);
        let radius = self.radius.ceil() as u64;
        (at.saturating_sub(radius), at.saturating_add(radius))
    }

    /// Offer the stationary end for a moving start, or vice versa.
    pub fn consider(&mut self, moving: u64, fixed: u64) {
        let delta = i128::from(fixed) - i128::from(moving);
        let distance = (delta - self.raw).abs();
        let candidate = (distance, fixed, delta);
        if delta >= self.bounds.0
            && delta <= self.bounds.1
            && distance as f64 <= self.radius
            && self.best.is_none_or(|best| candidate < best)
        {
            self.best = Some(candidate);
        }
    }

    pub fn finish(self) -> Option<(i128, u64)> {
        self.best.map(|(_, fixed, delta)| (delta, fixed))
    }
}

pub fn guide(painter: &Painter, area: Rect, time: &TimeAxis, tick: u64, edge: bool, palette: &Palette) {
    let x = area.left() + time.tick_to_x(tick) as f32;
    if !area.x_range().contains(x) {
        return;
    }
    let color = if edge { palette.accent } else { palette.text_weak };
    let painter = painter.with_clip_rect(area);
    painter.vline(x, area.y_range(), Stroke::new(1.0, color.gamma_multiply(0.75)));
    let label = if edge { "Edge · zero gap" } else { "Grid step" };
    painter.text(
        Pos2::new((x + 4.0).min(area.right() - 80.0), area.top() + 4.0),
        Align2::LEFT_TOP,
        label,
        FontId::proportional(11.0),
        color,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_steps_keep_the_original_offset_and_clamp_both_ends() {
        assert_eq!(grid_delta(78, Some(77), (-960, 1_000)), 77);
        assert_eq!(grid_delta(-40, Some(77), (-960, 1_000)), -77);
        assert_eq!(grid_delta(38, Some(77), (-960, 1_000)), 0);
        assert_eq!(grid_delta(-3, None, (-2, 100)), -2);
        assert_eq!(grid_delta(83, Some(77), (-2, 60)), 60);
        let origin = u64::MAX - 10_000;
        let time = TimeAxis::new(origin, 1.0);
        assert_eq!(pointer_tick(&time, 13.0, 5.0), i128::from(origin) + 8);
    }

    #[test]
    fn off_grid_edges_take_priority_at_exact_ticks_in_both_directions() {
        let time = TimeAxis::new(0, 1.0);
        let mut right = Magnet::new(108, (-1_200, 1_000), &time);
        right.consider(1_200, 1_310);
        assert_eq!(right.finish(), Some((110, 1_310)));
        let mut left = Magnet::new(-87, (-1_200, 1_000), &time);
        left.consider(1_400, 1_310);
        assert_eq!(left.finish(), Some((-90, 1_310)));
        let mut away = Magnet::new(101, (-1_200, 1_000), &time);
        away.consider(1_200, 1_310);
        assert_eq!(away.finish(), None);
    }
}
