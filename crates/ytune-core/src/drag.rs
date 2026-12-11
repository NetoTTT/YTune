//! Drag-to-reorder math for list views: where a dragged row would land. Pure, so every front end
//! (and the tests) share the same rules.
//!
//! A list is `n` rows of equal pitch (row height + spacing) starting `pad` below its top. While a
//! row is dragged the pointer picks a *gap*: 0 is above the first row, `n` below the last one.
//! Dropping row `from` into gap `g` moves it to index `g - 1` when the gap is below it (the row
//! leaves its own slot first) and to `g` otherwise; the two gaps around the row itself are a no-op.

/// The gap (0..=n) nearest to the pointer. `view_y` is the pointer's y in the visible viewport,
/// `scroll` how far the content is scrolled (>= 0: content pixels above the viewport top).
pub fn drop_gap(view_y: f32, scroll: f32, pad: f32, pitch: f32, n: usize) -> usize {
    if n == 0 || !(pitch > 0.0) || !view_y.is_finite() || !scroll.is_finite() {
        return 0;
    }
    let g = ((view_y + scroll - pad) / pitch).round();
    if g <= 0.0 {
        0
    } else {
        (g as usize).min(n)
    }
}

/// The index row `from` moves to when dropped into `gap`, `None` when that changes nothing.
pub fn move_target(from: usize, gap: usize, n: usize) -> Option<usize> {
    if from >= n {
        return None;
    }
    let gap = gap.min(n);
    let to = if gap > from { gap - 1 } else { gap };
    (to != from).then_some(to)
}

/// Auto-scroll step for this frame while dragging: negative near the top edge, positive near the
/// bottom one, faster the closer the pointer gets (or the further past the edge it is), 0 in the
/// middle. `zone` is the edge band height, `max_step` the step at (or beyond) the edge.
pub fn edge_scroll(view_y: f32, view_h: f32, zone: f32, max_step: f32) -> f32 {
    if !(zone > 0.0) || !(view_h > 0.0) || !view_y.is_finite() {
        return 0.0;
    }
    let zone = zone.min(view_h / 2.0);
    if view_y < zone {
        -max_step * ((zone - view_y) / zone).min(1.0)
    } else if view_y > view_h - zone {
        max_step * ((view_y - (view_h - zone)) / zone).min(1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // rows of 60 px + 2 px spacing under a 6 px padding (the desktop "A seguir" list)
    const PAD: f32 = 6.0;
    const PITCH: f32 = 62.0;

    #[test]
    fn gap_follows_the_pointer() {
        assert_eq!(drop_gap(0.0, 0.0, PAD, PITCH, 5), 0);
        assert_eq!(drop_gap(PAD + 20.0, 0.0, PAD, PITCH, 5), 0); // upper half of row 0
        assert_eq!(drop_gap(PAD + 40.0, 0.0, PAD, PITCH, 5), 1); // lower half of row 0
        assert_eq!(drop_gap(PAD + 2.0 * PITCH + 5.0, 0.0, PAD, PITCH, 5), 2);
        assert_eq!(drop_gap(-50.0, 0.0, PAD, PITCH, 5), 0);
        assert_eq!(drop_gap(10_000.0, 0.0, PAD, PITCH, 5), 5);
        assert_eq!(drop_gap(30.0, 0.0, PAD, PITCH, 0), 0);
        assert_eq!(drop_gap(f32::NAN, 0.0, PAD, PITCH, 3), 0);
    }

    #[test]
    fn gap_counts_the_scroll_offset() {
        // scrolled 10 rows down: the viewport top shows row 10
        let s = 10.0 * PITCH;
        assert_eq!(drop_gap(PAD + 5.0, s, PAD, PITCH, 40), 10);
        assert_eq!(drop_gap(PAD + 40.0, s, PAD, PITCH, 40), 11);
        assert_eq!(drop_gap(PAD + 40.0, s, PAD, PITCH, 8), 8);
    }

    #[test]
    fn dropping_in_place_is_a_no_op() {
        assert_eq!(move_target(2, 2, 5), None); // gap right above itself
        assert_eq!(move_target(2, 3, 5), None); // gap right below itself
        assert_eq!(move_target(0, 0, 1), None);
        assert_eq!(move_target(5, 0, 5), None); // out of range
    }

    #[test]
    fn moving_down_skips_its_own_slot() {
        assert_eq!(move_target(0, 2, 5), Some(1));
        assert_eq!(move_target(0, 5, 5), Some(4)); // to the end
        assert_eq!(move_target(1, 9, 5), Some(4)); // gap clamped
        assert_eq!(move_target(3, 0, 5), Some(0));
        assert_eq!(move_target(4, 2, 5), Some(2));
    }

    #[test]
    fn edge_scroll_speeds_up_near_the_edges() {
        assert_eq!(edge_scroll(200.0, 400.0, 40.0, 12.0), 0.0);
        assert_eq!(edge_scroll(0.0, 400.0, 40.0, 12.0), -12.0);
        assert_eq!(edge_scroll(20.0, 400.0, 40.0, 12.0), -6.0);
        assert_eq!(edge_scroll(-30.0, 400.0, 40.0, 12.0), -12.0);
        assert_eq!(edge_scroll(380.0, 400.0, 40.0, 12.0), 6.0);
        assert_eq!(edge_scroll(500.0, 400.0, 40.0, 12.0), 12.0);
        assert_eq!(edge_scroll(10.0, 0.0, 40.0, 12.0), 0.0);
    }
}
