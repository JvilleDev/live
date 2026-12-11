//! Pure placement math: crop, scale and nested scenes. All rectangles are in canvas pixels.

use live_renderer::{Rect, fit_rect};
use live_scene::Transform;

/// Where a source lands and which part of its texture is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub rect: Rect,
    /// u0, v0, width, height in 0..1.
    pub uv: [f32; 4],
    pub opacity: f32,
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
    Some(Placed { rect, uv, opacity: t.opacity })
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
    Some(Placed { rect, uv, opacity: inner.opacity * outer.opacity })
}

#[cfg(test)]
mod tests {
    use super::*;
    use live_scene::Crop;

    const C: (u32, u32) = (1920, 1080);

    #[test]
    fn native_scale_with_crop_matches_obs() {
        let t = Transform { x: 100.0, y: 50.0, scale_x: 0.5, scale_y: 0.5, native_scale: true, crop: Crop { left: 200, top: 0, right: 200, bottom: 80 }, ..Default::default() };
        let p = place((1400, 880), C, &t).unwrap();
        assert_eq!(p.rect, Rect { x: 100.0, y: 50.0, w: 500.0, h: 400.0 });
        assert!((p.uv[0] - 200.0 / 1400.0).abs() < 1e-6 && (p.uv[2] - 1000.0 / 1400.0).abs() < 1e-6);
    }

    #[test]
    fn nested_scene_scales_and_clips() {
        // Inner item covers the whole inner canvas; the nested scene is cropped to its right half
        // and drawn at quarter size.
        let inner = place((1920, 1080), C, &Transform::default()).unwrap();
        let outer = place(C, C, &Transform { x: 10.0, y: 20.0, scale_x: 0.5, scale_y: 0.5, native_scale: true, crop: Crop { left: 960, top: 0, right: 0, bottom: 0 }, ..Default::default() }).unwrap();
        let p = nest(inner, outer, C).unwrap();
        assert_eq!(p.rect, Rect { x: 10.0, y: 20.0, w: 480.0, h: 540.0 });
        assert_eq!(p.uv, [0.5, 0.0, 0.5, 1.0]);
        let off = place((10, 10), C, &Transform { native_scale: true, ..Default::default() }).unwrap();
        assert!(nest(off, outer, C).is_none());
    }
}
