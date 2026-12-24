//! Moving, resizing and cropping an item with the pointer. Pure math in canvas pixels.

use crate::layout::place;
use live_scene::Transform;

/// What was grabbed: -1 is the left/top edge, 1 the right/bottom one; (0, 0) moves the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grip {
    pub x: i8,
    pub y: i8,
}

impl Grip {
    pub const MOVE: Grip = Grip { x: 0, y: 0 };
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Modifiers {
    /// Resize without keeping the proportions.
    pub free: bool,
    /// Dragging an edge cuts the picture instead of scaling it.
    pub crop: bool,
}

/// What a press takes hold of and what a click without movement selects, given the items under the
/// pointer (bottom first, with their areas) and the selected one. The top item wins, except that a
/// smaller selected item can still be dragged from under a larger one, which a click then selects.
pub fn pick<T: Copy + PartialEq>(under: &[(T, f32)], selected: Option<T>) -> Option<(T, T)> {
    let &(top, top_area) = under.last()?;
    let held = under.iter().find(|i| Some(i.0) == selected && i.1 < top_area).map_or(top, |i| i.0);
    Some((held, top))
}

/// Where an item is drawn, `[x, y, width, height]`.
pub fn item_rect(canvas: (u32, u32), native: (u32, u32), t: &Transform) -> Option<[f32; 4]> {
    place(native, canvas, t).map(|p| [p.rect.x, p.rect.y, p.rect.w, p.rect.h])
}

/// The offset that puts one of `edges` on a canvas edge or its middle, if one is within `reach`.
fn snap(edges: &[f32], size: f32, reach: f32) -> f32 {
    let guides = [0.0, size / 2.0, size];
    edges
        .iter()
        .flat_map(|e| guides.iter().map(move |g| g - e))
        .filter(|d| d.abs() <= reach)
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .unwrap_or(0.0)
}

/// The transform after dragging `grip` by `delta` from where `start` was. `reach` is the snapping
/// distance (0 turns snapping off).
pub fn drag(canvas: (u32, u32), native: (u32, u32), start: &Transform, grip: Grip, delta: (f32, f32), keys: Modifiers, reach: f32) -> Transform {
    let Some([x, y, w, h]) = item_rect(canvas, native, start) else { return *start };
    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
    let mut t = *start;
    if grip == Grip::MOVE {
        let (mut dx, mut dy) = delta;
        dx += snap(&[x + dx, x + dx + w / 2.0, x + dx + w], cw, reach);
        dy += snap(&[y + dy, y + dy + h / 2.0, y + dy + h], ch, reach);
        // Added to the stored position, which is an offset for items fitted to the canvas.
        t.x = (start.x + dx).round();
        t.y = (start.y + dy).round();
        return t;
    }
    // The grabbed edges, after the pointer movement and snapping.
    let (mut left, mut top, mut right, mut bottom) = (x, y, x + w, y + h);
    let edge = |value: f32, size: f32| value + snap(&[value], size, reach);
    match grip.x {
        -1 => left = edge(left + delta.0, cw).min(right - 8.0),
        1 => right = edge(right + delta.0, cw).max(left + 8.0),
        _ => {}
    }
    match grip.y {
        -1 => top = edge(top + delta.1, ch).min(bottom - 8.0),
        1 => bottom = edge(bottom + delta.1, ch).max(top + 8.0),
        _ => {}
    }
    // Picture pixels per canvas pixel, before the change.
    let c = start.crop;
    let (shown_w, shown_h) = (native.0.saturating_sub(c.left + c.right).max(1) as f32, native.1.saturating_sub(c.top + c.bottom).max(1) as f32);
    let (sx, sy) = (w / shown_w, h / shown_h);
    if keys.crop && native != (1, 1) {
        // Cut (or give back) whole picture pixels on the grabbed edges; the scale stays.
        let cut = |current: u32, moved: f32, scale: f32, room: f32| -> (u32, f32) {
            let by = (moved / scale).round().clamp(-(current as f32), room - 1.0);
            ((current as f32 + by) as u32, by * scale)
        };
        if grip.x == -1 {
            let (v, moved) = cut(c.left, left - x, sx, shown_w);
            (t.crop.left, left) = (v, x + moved);
        } else if grip.x == 1 {
            let (v, moved) = cut(c.right, x + w - right, sx, shown_w);
            (t.crop.right, right) = (v, x + w - moved);
        }
        if grip.y == -1 {
            let (v, moved) = cut(c.top, top - y, sy, shown_h);
            (t.crop.top, top) = (v, y + moved);
        } else if grip.y == 1 {
            let (v, moved) = cut(c.bottom, y + h - bottom, sy, shown_h);
            (t.crop.bottom, bottom) = (v, y + h - moved);
        }
    } else if !keys.free {
        // Keep the proportions.
        let (fx, fy) = ((right - left) / w, (bottom - top) / h);
        if grip.x != 0 && grip.y != 0 {
            // A corner follows whichever side changed more; the other corner stays.
            let f = if (fx - 1.0).abs() > (fy - 1.0).abs() { fx } else { fy };
            if grip.x == -1 { left = right - w * f } else { right = left + w * f }
            if grip.y == -1 { top = bottom - h * f } else { bottom = top + h * f }
        } else if grip.x != 0 {
            // A side grows the other axis equally both ways; the opposite side stays.
            (top, bottom) = (y + h * (1.0 - fx) / 2.0, y + h * (1.0 + fx) / 2.0);
        } else {
            (left, right) = (x + w * (1.0 - fy) / 2.0, x + w * (1.0 + fy) / 2.0);
        }
    }
    let (nw, nh) = (right - left, bottom - top);
    t.x = left.round();
    t.y = top.round();
    if start.size.is_none() && start.native_scale {
        // Items scaled from their own size (as imported from OBS) stay that way.
        let c = t.crop;
        let (shown_w, shown_h) = (native.0.saturating_sub(c.left + c.right).max(1) as f32, native.1.saturating_sub(c.top + c.bottom).max(1) as f32);
        t.scale_x = nw / shown_w;
        t.scale_y = nh / shown_h;
    } else {
        t.size = Some((nw.round(), nh.round()));
        (t.scale_x, t.scale_y, t.native_scale) = (1.0, 1.0, false);
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: (u32, u32) = (1920, 1080);

    fn boxed() -> Transform {
        Transform { x: 100.0, y: 100.0, size: Some((400.0, 200.0)), ..Default::default() }
    }

    fn rect(t: &Transform, native: (u32, u32)) -> [f32; 4] {
        item_rect(C, native, t).unwrap()
    }

    #[test]
    fn moves_and_snaps_to_the_canvas() {
        let t = drag(C, (400, 200), &boxed(), Grip::MOVE, (-95.0, 3.0), Modifiers::default(), 10.0);
        assert_eq!(rect(&t, (400, 200)), [0.0, 103.0, 400.0, 200.0]);
        let free = drag(C, (400, 200), &boxed(), Grip::MOVE, (-95.0, 0.0), Modifiers::default(), 0.0);
        assert_eq!(free.x, 5.0);
    }

    #[test]
    fn a_fitted_item_moves_by_the_pointer_distance() {
        let before = rect(&Transform::default(), (960, 1080));
        let t = drag(C, (960, 1080), &Transform::default(), Grip::MOVE, (50.0, 0.0), Modifiers::default(), 0.0);
        assert_eq!(rect(&t, (960, 1080))[0], before[0] + 50.0);
    }

    #[test]
    fn corners_keep_proportions_unless_free() {
        let grip = Grip { x: 1, y: 1 };
        let t = drag(C, (400, 200), &boxed(), grip, (400.0, 10.0), Modifiers::default(), 0.0);
        assert_eq!(rect(&t, (400, 200)), [100.0, 100.0, 800.0, 400.0]);
        let t = drag(C, (400, 200), &boxed(), grip, (400.0, 10.0), Modifiers { free: true, crop: false }, 0.0);
        assert_eq!(rect(&t, (400, 200)), [100.0, 100.0, 800.0, 210.0]);
        // Grabbing the top-left corner leaves the bottom-right one where it was.
        let t = drag(C, (400, 200), &boxed(), Grip { x: -1, y: -1 }, (200.0, 0.0), Modifiers::default(), 0.0);
        assert_eq!(rect(&t, (400, 200)), [300.0, 200.0, 200.0, 100.0]);
    }

    #[test]
    fn edges_scale_around_the_middle_of_the_other_axis() {
        let free = Modifiers { free: true, crop: false };
        let top = Grip { x: 0, y: -1 };
        let t = drag(C, (400, 200), &boxed(), top, (0.0, -100.0), Modifiers::default(), 0.0);
        assert_eq!(rect(&t, (400, 200)), [0.0, 0.0, 600.0, 300.0]);
        let t = drag(C, (400, 200), &boxed(), top, (0.0, -100.0), free, 0.0);
        assert_eq!(rect(&t, (400, 200)), [100.0, 0.0, 400.0, 300.0]);
        let t = drag(C, (400, 200), &boxed(), Grip { x: 1, y: 0 }, (-200.0, 0.0), Modifiers::default(), 0.0);
        assert_eq!(rect(&t, (400, 200)), [100.0, 150.0, 200.0, 100.0]);
    }

    #[test]
    fn a_press_takes_the_top_item_unless_a_smaller_selected_one_is_under_it() {
        // Big selected background under a small widget: the widget.
        assert_eq!(pick(&[(1, 100.0), (2, 10.0)], Some(1)), Some((2, 2)));
        // Small selected item under a big overlay: dragged as it is, clicked gives the overlay.
        assert_eq!(pick(&[(1, 10.0), (2, 100.0)], Some(1)), Some((1, 2)));
        assert_eq!(pick(&[(1, 10.0), (2, 100.0)], None), Some((2, 2)));
        assert_eq!(pick::<u8>(&[], Some(1)), None);
    }

    #[test]
    fn scaled_items_stay_scaled_and_crop_cuts_pixels() {
        let start = Transform { x: 100.0, y: 100.0, scale_x: 0.5, scale_y: 0.5, native_scale: true, ..Default::default() };
        let t = drag(C, (800, 400), &start, Grip { x: 1, y: 0 }, (200.0, 0.0), Modifiers::default(), 0.0);
        assert_eq!((t.size, t.scale_x, t.scale_y), (None, 0.75, 0.75));
        let keys = Modifiers { free: false, crop: true };
        let t = drag(C, (800, 400), &start, Grip { x: -1, y: 0 }, (50.0, 0.0), keys, 0.0);
        assert_eq!((t.crop.left, t.scale_x), (100, 0.5));
        assert_eq!(rect(&t, (800, 400)), [150.0, 100.0, 350.0, 200.0]);
        // Dragging back gives the picture back, but no more than was there.
        let back = drag(C, (800, 400), &t, Grip { x: -1, y: 0 }, (-500.0, 0.0), keys, 0.0);
        assert_eq!((back.crop.left, back.x), (0, 100.0));
    }
}
