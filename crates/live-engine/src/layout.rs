//! Pure placement math: crop, scale and nested scenes. All rectangles are in canvas pixels.

use live_renderer::{Rect, Round, fit_rect};
use live_scene::Transform;

/// Where a source lands and which part of its texture is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub rect: Rect,
    /// u0, v0, width, height in 0..1.
    pub uv: [f32; 4],
    pub opacity: f32,
    /// Degrees clockwise around `origin`, a point of `rect` given as fractions of its size.
    pub rotation: f32,
    pub origin: [f32; 2],
    /// Rounded corners: the item's own, and those of a nested scene that holds it.
    pub round: [Round; 2],
}

/// Place a source of `native` pixels according to its item transform. `None` if cropped away.
pub fn place(native: (u32, u32), canvas: (u32, u32), t: &Transform) -> Option<Placed> {
    let (w, h) = (native.0.max(1) as f32, native.1.max(1) as f32);
    let c = t.crop;
    let (cw, ch) = (w - (c.left + c.right) as f32, h - (c.top + c.bottom) as f32);
    if cw <= 0.0 || ch <= 0.0 {
        return None;
    }
    let uv = [c.left as f32 / w, c.top as f32 / h, cw / w, ch / h];
    let rect = match t.size {
        Some((sw, sh)) => Rect { x: t.x, y: t.y, w: sw, h: sh },
        None if t.native_scale => Rect { x: t.x, y: t.y, w: cw * t.scale_x, h: ch * t.scale_y },
        None => {
            // Solid colors (a 1x1 texture) fill the canvas.
            let (fw, fh) = if native == (1, 1) { canvas } else { (cw as u32, ch as u32) };
            let f = fit_rect(fw, fh, canvas.0, canvas.1);
            Rect { x: f.x + t.x, y: f.y + t.y, w: f.w * t.scale_x, h: f.h * t.scale_y }
        }
    };
    // From source pixels to canvas pixels. A solid color has no pixels of its own to count.
    let k = if native == (1, 1) { 1.0 } else { (rect.w / cw).abs().min((rect.h / ch).abs()) };
    let own = Round { radius: c.radius as f32 * k, ..Round::default() };
    Some(Placed { rect, uv, opacity: t.opacity, rotation: t.rotation, origin: [t.origin.0, t.origin.1], round: [own, Round::default()] })
}

/// Map an item of a nested scene (placed on that scene's canvas) through the placement of the
/// nested scene itself (`outer`, computed with `place(canvas, canvas, ..)`), clipping to its crop.
pub fn nest(inner: Placed, outer: Placed, canvas: (u32, u32)) -> Option<Placed> {
    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
    let (rx, ry, rw, rh) = (outer.uv[0] * cw, outer.uv[1] * ch, outer.uv[2] * cw, outer.uv[3] * ch);
    let i = inner.rect;
    let (x0, y0) = (i.x.max(rx), i.y.max(ry));
    let (x1, y1) = ((i.x + i.w).min(rx + rw), (i.y + i.h).min(ry + rh));
    if x1 <= x0 || y1 <= y0 || i.w <= 0.0 || i.h <= 0.0 {
        return None;
    }
    let uv = [
        inner.uv[0] + (x0 - i.x) / i.w * inner.uv[2],
        inner.uv[1] + (y0 - i.y) / i.h * inner.uv[3],
        (x1 - x0) / i.w * inner.uv[2],
        (y1 - y0) / i.h * inner.uv[3],
    ];
    let (sx, sy) = (outer.rect.w / rw, outer.rect.h / rh);
    let rect = Rect { x: outer.rect.x + (x0 - rx) * sx, y: outer.rect.y + (y0 - ry) * sy, w: (x1 - x0) * sx, h: (y1 - y0) * sy };
    // Rounded boxes are kept as fractions of the drawn rectangle, so they follow it around; after
    // the clipping they have to be told again where they are.
    let (nw, nh) = (x1 - x0, y1 - y0);
    let mut round = inner.round.map(|r| {
        let [fx, fy, fw, fh] = r.frame;
        Round { frame: [(i.x + fx * i.w - x0) / nw, (i.y + fy * i.h - y0) / nh, fw * i.w / nw, fh * i.h / nh], radius: r.radius * sx.abs().min(sy.abs()) }
    });
    if outer.round[0].radius > 0.0 {
        let slot = if round[0].radius > 0.0 { 1 } else { 0 };
        round[slot] = Round { frame: [(rx - x0) / nw, (ry - y0) / nh, rw / nw, rh / nh], radius: outer.round[0].radius };
    }
    let mut placed = Placed { rect, uv, opacity: inner.opacity * outer.opacity, rotation: inner.rotation, origin: inner.origin, round };
    if outer.rotation != 0.0 {
        // The inner item goes around with the nested scene: its pivot moves and it turns as much.
        let at = |p: &Placed| (p.rect.x + p.origin[0] * p.rect.w, p.rect.y + p.origin[1] * p.rect.h);
        let ((px, py), (ox, oy)) = (at(&placed), at(&outer));
        let (sin, cos) = outer.rotation.to_radians().sin_cos();
        let (dx, dy) = (px - ox, py - oy);
        placed.rect.x += ox + dx * cos - dy * sin - px;
        placed.rect.y += oy + dx * sin + dy * cos - py;
        placed.rotation += outer.rotation;
    }
    Some(placed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use live_scene::Crop;

    const C: (u32, u32) = (1920, 1080);

    #[test]
    fn native_scale_with_crop_matches_obs() {
        let t = Transform { x: 100.0, y: 50.0, scale_x: 0.5, scale_y: 0.5, native_scale: true, crop: Crop { left: 200, top: 0, right: 200, bottom: 80, radius: 0 }, ..Default::default() };
        let p = place((1400, 880), C, &t).unwrap();
        assert_eq!(p.rect, Rect { x: 100.0, y: 50.0, w: 500.0, h: 400.0 });
        assert!((p.uv[0] - 200.0 / 1400.0).abs() < 1e-6 && (p.uv[2] - 1000.0 / 1400.0).abs() < 1e-6);
    }

    #[test]
    fn a_turned_nested_scene_takes_its_items_around() {
        let inner = place((10, 10), C, &Transform { x: 100.0, native_scale: true, ..Default::default() }).unwrap();
        let outer = place(C, C, &Transform { rotation: 90.0, native_scale: true, ..Default::default() }).unwrap();
        let p = nest(inner, outer, C).unwrap();
        assert!(p.rect.x.abs() < 0.01 && (p.rect.y - 100.0).abs() < 0.01 && p.rotation == 90.0);
    }

    #[test]
    fn rounded_corners_scale_with_the_item_and_survive_nesting() {
        let crop = Crop { radius: 40, ..Default::default() };
        let inner = place((1920, 1080), C, &Transform { native_scale: true, scale_x: 0.5, scale_y: 0.5, crop, ..Default::default() }).unwrap();
        assert_eq!(inner.round[0].radius, 20.0);
        // The nested scene shows only its right half, at half size, with corners of its own.
        let crop = Crop { left: 960, radius: 30, ..Default::default() };
        let outer = place(C, C, &Transform { native_scale: true, scale_x: 0.5, scale_y: 0.5, crop, ..Default::default() }).unwrap();
        let p = nest(place((1920, 1080), C, &Transform { crop: Crop { radius: 40, ..Default::default() }, ..Default::default() }).unwrap(), outer, C).unwrap();
        assert_eq!((p.round[0].radius, p.round[0].frame), (20.0, [-1.0, 0.0, 2.0, 1.0]));
        assert_eq!((p.round[1].radius, p.round[1].frame), (15.0, [0.0, 0.0, 1.0, 1.0]));
    }

    #[test]
    fn nested_scene_scales_and_clips() {
        // Inner item covers the whole inner canvas; the nested scene is cropped to its right half
        // and drawn at quarter size.
        let inner = place((1920, 1080), C, &Transform::default()).unwrap();
        let outer = place(C, C, &Transform { x: 10.0, y: 20.0, scale_x: 0.5, scale_y: 0.5, native_scale: true, crop: Crop { left: 960, top: 0, right: 0, bottom: 0, radius: 0 }, ..Default::default() }).unwrap();
        let p = nest(inner, outer, C).unwrap();
        assert_eq!(p.rect, Rect { x: 10.0, y: 20.0, w: 480.0, h: 540.0 });
        assert_eq!(p.uv, [0.5, 0.0, 0.5, 1.0]);
        let off = place((10, 10), C, &Transform { native_scale: true, ..Default::default() }).unwrap();
        assert!(nest(off, outer, C).is_none());
    }
}
