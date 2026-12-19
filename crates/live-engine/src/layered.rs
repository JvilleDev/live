//! An avatar made of separate pictures (hair, face, body...) instead of whole-face pictures.
//! The `Animator` in `avatar.rs` still decides the mouth, the blinks and the bounce; this module
//! turns them into a pose where the head tilts and bobs, the bangs and the locks of hair lag
//! behind it on springs, and the body breathes. The result is drawn on the CPU into one picture.
//!
//! The set is recognised by the avatar's "idle" file: pick `base.png` in a folder that also holds
//! the other layers (see `PARTS`).

use crate::avatar::{Face, Motion};
use std::path::{Path, PathBuf};

/// Output pixels per picture pixel. The layers are pixel art, so they are enlarged without blur.
const SCALE: usize = 4;
/// Where the head turns: the base of the neck, in picture pixels.
const PIVOT: (f32, f32) = (120.0, 160.0);

/// The most a lock of hair may trail the head, in picture pixels.
const LAG: f32 = 0.75;

/// File names (without `.png`) of the layers.
const PARTS: [&str; 13] = [
    "base", "body", "hairR", "hairL", "face", "band", "cupL", "cupR", "bangs", "eyes_closed", "mouth_a", "mouth_b", "mouth_c",
];
const BASE: usize = 0;
const BODY: usize = 1;
const HAIR_R: usize = 2;
const HAIR_L: usize = 3;
const FACE: usize = 4;
const BAND: usize = 5;
const CUP_L: usize = 6;
const CUP_R: usize = 7;
const BANGS: usize = 8;
const EYES: usize = 9;
const MOUTH: usize = 10;
/// Mouth pictures available; the animator picks among this many.
pub const MOUTHS: usize = 3;

/// The folder of a layer set if `idle` is its `base.png`.
pub fn set_dir(idle: &str) -> Option<PathBuf> {
    let path = Path::new(idle);
    if !path.file_name()?.to_str()?.eq_ignore_ascii_case("base.png") {
        return None;
    }
    let dir = path.parent()?;
    dir.join("body.png").is_file().then(|| dir.to_path_buf())
}

struct Layer {
    w: usize,
    h: usize,
    /// Straight RGBA.
    rgba: Vec<u8>,
    /// Where the visible pixels are: `x0, y0, x1, y1` (end exclusive).
    bounds: (usize, usize, usize, usize),
}

impl Layer {
    fn new(w: usize, h: usize, rgba: Vec<u8>) -> Self {
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for y in 0..h {
            for x in 0..w {
                if rgba[(y * w + x) * 4 + 3] != 0 {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                }
            }
        }
        let bounds = if x1 > x0 { (x0, y0, x1, y1) } else { (0, 0, 0, 0) };
        Self { w, h, rgba, bounds }
    }
}

/// A damped spring that follows a target.
#[derive(Default, Clone, Copy)]
struct Spring {
    x: f32,
    v: f32,
}

impl Spring {
    /// Integrated in small steps so that it stays stable at low frame rates.
    fn step(&mut self, target: f32, stiffness: f32, damping: f32, dt: f32) -> f32 {
        for _ in 0..4 {
            let h = dt / 4.0;
            self.v += (stiffness * (target - self.x) - damping * self.v) * h;
            self.x += self.v * h;
        }
        self.x
    }
}

pub struct Layered {
    layers: Vec<Layer>,
    /// Size of the picture in layer pixels.
    w: usize,
    h: usize,
    /// The static background, already enlarged, as BGRA.
    background: Vec<u8>,
    out: Vec<u8>,
    time: f32,
    head_x: Spring,
    head_y: Spring,
    head_r: Spring,
    bangs_x: Spring,
    bangs_y: Spring,
    left_x: Spring,
    left_y: Spring,
    right_x: Spring,
    right_y: Spring,
    /// What the last drawn picture looked like, to skip drawing the same one again.
    key: Option<[i32; 20]>,
}

impl Layered {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let mut layers = Vec::with_capacity(PARTS.len());
        for name in PARTS {
            let path = dir.join(format!("{name}.png"));
            let rgba = image::open(&path).map_err(|e| format!("{}: {e}", path.display()))?.into_rgba8();
            let (w, h) = rgba.dimensions();
            layers.push(Layer::new(w as usize, h as usize, rgba.into_raw()));
        }
        Self::from_layers(layers)
    }

    fn from_layers(layers: Vec<Layer>) -> Result<Self, String> {
        let (w, h) = (layers[BASE].w, layers[BASE].h);
        if w == 0 || h == 0 || w * SCALE > 8192 || h * SCALE > 8192 {
            return Err("layer size out of range".into());
        }
        if let Some(i) = layers.iter().position(|l| (l.w, l.h) != (w, h)) {
            return Err(format!("{}.png is not the same size as base.png", PARTS[i]));
        }
        let mut background = vec![0u8; w * SCALE * h * SCALE * 4];
        blit(&mut background, w * SCALE, h * SCALE, &layers[BASE], (0.0, 0.0), 0.0);
        let out = background.clone();
        Ok(Self {
            layers,
            w,
            h,
            background,
            out,
            time: 0.0,
            head_x: Spring::default(),
            head_y: Spring::default(),
            head_r: Spring::default(),
            bangs_x: Spring::default(),
            bangs_y: Spring::default(),
            left_x: Spring::default(),
            left_y: Spring::default(),
            right_x: Spring::default(),
            right_y: Spring::default(),
            key: None,
        })
    }

    /// Size of the drawn picture in pixels.
    pub fn size(&self) -> (u32, u32) {
        ((self.w * SCALE) as u32, (self.h * SCALE) as u32)
    }

    /// Advance by `dt` seconds. `motion` is what the animator wants (lean and bounce), `strength`
    /// scales every movement (0 holds still). Returns the new BGRA picture, or `None` if it looks
    /// the same as the one already returned.
    pub fn render(&mut self, dt: f32, motion: Motion, strength: f32, face: Face) -> Option<&[u8]> {
        let dt = dt.clamp(0.0, 0.1);
        self.time += dt;
        let (t, k) = (self.time, strength);
        let (w, h) = (self.w as f32, self.h as f32);
        let bounce = motion.sy - 1.0;

        // The head follows the lean and the hop, and drifts a little by itself.
        let target_x = motion.dx * w * 0.8 + (t * 0.7).sin() * 0.9 * k;
        let target_y = -bounce * h * 0.35 + (t * 1.15).sin() * 0.55 * k;
        let target_r = (t * 0.55).sin() * 0.012 * k + motion.dx * 2.5;
        let hx = self.head_x.step(target_x, 70.0, 9.0, dt);
        let hy = self.head_y.step(target_y, 90.0, 10.0, dt);
        let hr = self.head_r.step(target_r, 60.0, 8.0, dt);

        // The body rises with the hop and the breath; the head rides on it.
        let body_dy = -bounce * h * 0.12;
        let (head_dx, head_dy) = (hx * 0.55, hy * 0.7 + body_dy * 1.2);

        // The hair follows the head a moment late and sways a little. Each lock is placed where the
        // head is plus a small lag, never more than `LAG` away from it: the hair has no body of its
        // own behind it, so any larger gap would show as a split from the head.
        let near = |own: f32, head: f32| head + (own - head).clamp(-LAG, LAG);
        let bx = near(self.bangs_x.step(head_dx + (t * 1.9).sin() * 0.25 * k, 120.0, 14.0, dt), head_dx);
        let by = near(self.bangs_y.step(head_dy + (t * 2.3 + 1.0).sin() * 0.2 * k, 120.0, 14.0, dt), head_dy);
        let lx = near(self.left_x.step(head_dx + (t * 1.5).sin() * 0.35 * k, 90.0, 12.0, dt), head_dx);
        let ly = near(self.left_y.step(head_dy + (t * 1.9 + 2.0).sin() * 0.3 * k, 90.0, 12.0, dt), head_dy);
        let rx = near(self.right_x.step(head_dx + (t * 1.5 + 2.2).sin() * 0.35 * k, 90.0, 12.0, dt), head_dx);
        let ry = near(self.right_y.step(head_dy + (t * 1.9).sin() * 0.3 * k, 90.0, 12.0, dt), head_dy);

        let eyes_closed = matches!(face, Face::Blink | Face::MouthBlink(_));
        let mouth = match face {
            Face::Mouth(m) | Face::MouthBlink(m) | Face::MouthHalfBlink(m) => Some(m % MOUTHS),
            _ => None,
        };

        // Where each layer goes, in whole output pixels so that identical poses compare equal.
        let q = |v: f32| (v * SCALE as f32).round() as i32;
        let angle = (hr * 400.0).round() as i32;
        let offsets = [
            (q(rx), q(ry)),                             // hair, right
            (q(lx), q(ly)),                             // hair, left
            (q(head_dx), q(head_dy)),                   // face, headband, eyes, mouth
            (q(head_dx), q(head_dy)),                   // headphone, left
            (q(head_dx), q(head_dy)),                   // headphone, right
            (q(bx), q(by)),                             // bangs
        ];
        let mut key = [0i32; 20];
        key[0] = q(body_dy);
        key[1] = angle;
        key[2] = eyes_closed as i32;
        key[3] = mouth.map_or(-1, |m| m as i32);
        for (i, (x, y)) in offsets.iter().enumerate() {
            (key[4 + 2 * i], key[5 + 2 * i]) = (*x, *y);
        }
        if self.key == Some(key) {
            return None;
        }
        self.key = Some(key);

        let s = SCALE as f32;
        let at = |(x, y): (i32, i32)| (x as f32 / s, y as f32 / s);
        let turn = angle as f32 / 400.0;
        let (dw, dh) = (self.w * SCALE, self.h * SCALE);
        self.out.copy_from_slice(&self.background);
        let out: &mut [u8] = &mut self.out;
        let layers = &self.layers;
        blit(out, dw, dh, &layers[BODY], (0.0, q(body_dy) as f32 / s), 0.0);
        blit_turned(out, dw, dh, &layers[HAIR_R], at(offsets[0]), turn);
        blit_turned(out, dw, dh, &layers[HAIR_L], at(offsets[1]), turn);
        blit_turned(out, dw, dh, &layers[FACE], at(offsets[2]), turn);
        blit_turned(out, dw, dh, &layers[BAND], at(offsets[2]), turn);
        blit_turned(out, dw, dh, &layers[CUP_L], at(offsets[3]), turn);
        blit_turned(out, dw, dh, &layers[CUP_R], at(offsets[4]), turn);
        blit_turned(out, dw, dh, &layers[BANGS], at(offsets[5]), turn);
        if eyes_closed {
            blit_turned(out, dw, dh, &layers[EYES], at(offsets[2]), turn);
        }
        if let Some(m) = mouth {
            blit_turned(out, dw, dh, &layers[MOUTH + m], at(offsets[2]), turn);
        }
        Some(&self.out)
    }
}

/// Draw without turning.
fn blit(dst: &mut [u8], dw: usize, dh: usize, layer: &Layer, offset: (f32, f32), angle: f32) {
    draw(dst, dw, dh, layer, offset, angle, (0.0, 0.0));
}

/// Draw turned around the base of the neck.
fn blit_turned(dst: &mut [u8], dw: usize, dh: usize, layer: &Layer, offset: (f32, f32), angle: f32) {
    draw(dst, dw, dh, layer, offset, angle, PIVOT);
}

/// Draw `layer` into `dst` (BGRA, `dw` x `dh`), moved by `offset` picture pixels and turned by
/// `angle` radians around `pivot`. Each output pixel looks up the layer pixel under it, so the
/// pixel art stays sharp and has no holes.
fn draw(dst: &mut [u8], dw: usize, dh: usize, layer: &Layer, offset: (f32, f32), angle: f32, pivot: (f32, f32)) {
    let (x0, y0, x1, y1) = layer.bounds;
    if x1 <= x0 {
        return;
    }
    let s = SCALE as f32;
    let (sin, cos) = angle.sin_cos();
    // The rectangle the layer covers once moved and turned.
    let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for (cx, cy) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let (u, v) = (cx as f32 - pivot.0, cy as f32 - pivot.1);
        let (tx, ty) = (u * cos - v * sin + pivot.0 + offset.0, u * sin + v * cos + pivot.1 + offset.1);
        lo = (lo.0.min(tx), lo.1.min(ty));
        hi = (hi.0.max(tx), hi.1.max(ty));
    }
    let clamp = |v: f32, max: usize| ((v * s).floor() as i64).clamp(0, max as i64) as usize;
    let (bx0, by0) = (clamp(lo.0 - 1.0, dw), clamp(lo.1 - 1.0, dh));
    let (bx1, by1) = (clamp(hi.0 + 1.0, dw), clamp(hi.1 + 1.0, dh));
    for dy in by0..by1 {
        for dx in bx0..bx1 {
            // The middle of this output pixel, taken back to where it was before moving and turning.
            let u = (dx as f32 + 0.5) / s - pivot.0 - offset.0;
            let v = (dy as f32 + 0.5) / s - pivot.1 - offset.1;
            let sx = u * cos + v * sin + pivot.0;
            let sy = -u * sin + v * cos + pivot.1;
            if sx < 0.0 || sy < 0.0 {
                continue;
            }
            let (ix, iy) = (sx as usize, sy as usize);
            if ix >= layer.w || iy >= layer.h {
                continue;
            }
            let from = (iy * layer.w + ix) * 4;
            if layer.rgba[from + 3] == 0 {
                continue;
            }
            let to = (dy * dw + dx) * 4;
            dst[to] = layer.rgba[from + 2];
            dst[to + 1] = layer.rgba[from + 1];
            dst[to + 2] = layer.rgba[from];
            dst[to + 3] = layer.rgba[from + 3];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layer with one opaque pixel of `colour` at (`x`, `y`); the rest is transparent.
    fn dot(w: usize, h: usize, x: usize, y: usize, colour: [u8; 3]) -> Layer {
        let mut rgba = vec![0u8; w * h * 4];
        let i = (y * w + x) * 4;
        rgba[i..i + 4].copy_from_slice(&[colour[0], colour[1], colour[2], 255]);
        Layer::new(w, h, rgba)
    }

    fn set(w: usize, h: usize) -> Layered {
        let mut layers: Vec<Layer> = (0..PARTS.len()).map(|_| Layer::new(w, h, vec![0; w * h * 4])).collect();
        layers[BASE] = dot(w, h, 1, 1, [10, 20, 30]);
        layers[FACE] = dot(w, h, 4, 4, [200, 100, 50]);
        layers[MOUTH] = dot(w, h, 5, 5, [1, 2, 3]);
        Layered::from_layers(layers).unwrap()
    }

    #[test]
    fn draws_layers_enlarged_in_bgra() {
        let mut l = set(8, 8);
        let px = l.render(0.0, Motion::STILL, 0.0, Face::Idle).expect("first picture").to_vec();
        let at = |x: usize, y: usize| &px[(y * 8 * SCALE + x) * 4..][..4];
        assert_eq!(at(SCALE + 1, SCALE + 1), [30, 20, 10, 255], "the background, blue first");
        assert_eq!(at(4 * SCALE, 4 * SCALE), [50, 100, 200, 255], "the face");
        assert_eq!(at(5 * SCALE, 5 * SCALE)[3], 0, "the mouth is hidden while the mouth is closed");
    }

    #[test]
    fn same_pose_is_not_drawn_twice_and_mouth_appears() {
        let mut l = set(8, 8);
        assert!(l.render(0.0, Motion::STILL, 0.0, Face::Idle).is_some());
        assert!(l.render(0.016, Motion::STILL, 0.0, Face::Idle).is_none(), "nothing moves at strength 0");
        let px = l.render(0.016, Motion::STILL, 0.0, Face::Mouth(0)).expect("a new mouth").to_vec();
        assert_eq!(px[(5 * SCALE * 8 * SCALE + 5 * SCALE) * 4 + 3], 255);
    }

    #[test]
    fn hair_never_strays_far_from_the_head() {
        let mut l = set(8, 8);
        let limit = (LAG * SCALE as f32).ceil() as i32 + 1;
        for i in 0..600 {
            // A hard, jerky hop and lean.
            let s = (i as f32 * 0.7).sin();
            let motion = Motion { dx: 0.02 * s, dy: 0.0, sx: 1.0, sy: 1.0 + 0.08 * (i as f32 * 1.3).sin() };
            l.render(0.016, motion, 1.0, Face::Idle);
            let key = l.key.unwrap();
            for hair in [4, 6, 14] {
                assert!((key[hair] - key[8]).abs() <= limit && (key[hair + 1] - key[9]).abs() <= limit, "frame {i}: hair at {:?}, head at {:?}", (key[hair], key[hair + 1]), (key[8], key[9]));
            }
        }
    }

    #[test]
    fn an_empty_layer_draws_nothing() {
        let layer = Layer::new(4, 4, vec![0; 64]);
        let mut dst = vec![0u8; 16 * 16 * 4];
        draw(&mut dst, 16, 16, &layer, (1.0, 1.0), 0.3, PIVOT);
        assert!(dst.iter().all(|b| *b == 0));
    }
}
