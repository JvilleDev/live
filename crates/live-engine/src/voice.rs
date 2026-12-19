//! Picture of the Discord voice channel: a row of compact cards, each a square portrait and a
//! name, lit up red while the person speaks.

use crate::{
    text::{self, Bitmap},
    widgets::{DARK, RED, ease_out, over, star},
};
use live_discord::Member;
use live_scene::TextStyle;
use std::{collections::HashMap, sync::Arc, time::Instant};

const WHITE: [u8; 3] = [255, 255, 255];
const GRAY: [u8; 3] = [150, 144, 142];
/// Frame of a quiet portrait and tag of a muted name (BGR).
const SLATE: [u8; 3] = [66, 59, 58];
const FADED: [u8; 3] = [172, 164, 163];
/// Time the little jump takes when someone starts to speak.
const HOP: f32 = 0.35;
/// Time a person takes to appear.
const ENTER: f32 = 0.4;

#[derive(Clone)]
pub struct Person {
    pub member: Member,
    /// Their picture as downloaded, once it has arrived.
    pub picture: Option<Arc<Vec<u8>>>,
}

pub struct Board {
    width: u32,
    height: u32,
    style: TextStyle,
    faces: HashMap<String, Bitmap>,
    /// Drawn names by text and the room they were cut to.
    names: HashMap<(String, u32), Bitmap>,
    /// When each person showed up.
    since: HashMap<String, Instant>,
    /// When each person speaking started to.
    spoke: HashMap<String, Instant>,
    /// What the last picture showed; `None` before the first one.
    shown: Option<Vec<(Member, bool)>>,
    moving: bool,
    started: Instant,
}

/// Fill the pixels of a box that fall inside a shape given by its signed distance.
pub fn paint(out: &mut Bitmap, area: [f32; 4], color: [u8; 3], strength: f32, distance: impl Fn(f32, f32) -> f32) {
    let [left, top, right, bottom] = area;
    for y in (top.floor().max(0.0) as u32)..(bottom.ceil().max(0.0) as u32).min(out.1) {
        for x in (left.floor().max(0.0) as u32)..(right.ceil().max(0.0) as u32).min(out.0) {
            let cover = (0.5 - distance(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0) * strength;
            let ink = (cover * 255.0) as u32;
            if ink == 0 {
                continue;
            }
            let i = ((y * out.0 + x) * 4) as usize;
            let under = out.2[i + 3] as u32 * (255 - ink) / 255;
            let alpha = ink + under;
            for c in 0..3 {
                out.2[i + c] = ((color[c] as u32 * ink + out.2[i + c] as u32 * under) / alpha) as u8;
            }
            out.2[i + 3] = alpha as u8;
        }
    }
}

/// Distance to a box of half size (`hw`, `hh`) with corners of radius `r`.
pub fn rounded(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let (qx, qy) = ((px - cx).abs() - hw + r, (py - cy).abs() - hh + r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Distance to a line from `a` to `b`.
pub fn segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((px - a.0) * dx + (py - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (px - a.0 - dx * t).hypot(py - a.1 - dy * t)
}

/// Distance to a portrait: a rounded square with its lower right corner cut off.
pub fn portrait(px: f32, py: f32, cx: f32, cy: f32, half: f32, radius: f32, cut: f32) -> f32 {
    let corner = ((px - cx - half) + (py - cy - half) + cut) * std::f32::consts::FRAC_1_SQRT_2;
    rounded(px, py, cx, cy, half, half, radius).max(corner)
}

/// The crossed-out microphone or headphones on a small square. Inverted when the server did it.
fn badge(out: &mut Bitmap, cx: f32, cy: f32, side: f32, deafened: bool, forced: bool, strength: f32) {
    let half = side / 2.0;
    let area = [cx - half - 1.0, cy - half - 1.0, cx + half + 1.0, cy + half + 1.0];
    let (plate, glyph) = if forced { (WHITE, RED) } else { (RED, WHITE) };
    paint(out, area, plate, strength, |x, y| rounded(x, y, cx, cy, half, half, side * 0.25));
    let r = side * 0.55;
    paint(out, area, glyph, strength, |x, y| {
        let (u, v) = ((x - cx) / r, (y - cy) / r);
        let d = if deafened {
            let band = if v < 0.05 { (u.hypot(v - 0.05) - 0.43).abs() - 0.07 } else { 9.0 };
            let cup = |at: f32| rounded(u, v, at, 0.2, 0.12, 0.22, 0.08);
            band.min(cup(-0.38)).min(cup(0.38))
        } else {
            let capsule = (segment(u, v, (0.0, -0.36), (0.0, -0.06)) - 0.19).abs() - 0.06;
            let cradle = if v > -0.06 { (u.hypot(v + 0.06) - 0.38).abs() - 0.065 } else { 9.0 };
            let stem = segment(u, v, (0.0, 0.34), (0.0, 0.52)) - 0.065;
            capsule.min(cradle).min(stem)
        };
        d * r
    });
    paint(out, area, glyph, strength, |x, y| segment(x, y, (cx - r * 0.55, cy - r * 0.55), (cx + r * 0.55, cy + r * 0.55)) - r * 0.07);
}

/// Put a square picture on `out`, shaped by `distance`; quiet people are darker and paler.
fn blit(out: &mut Bitmap, face: &Bitmap, x: i32, y: i32, quiet: bool, strength: f32, distance: impl Fn(f32, f32) -> f32) {
    let mut shaped = face.clone();
    for (i, p) in shaped.2.chunks_exact_mut(4).enumerate() {
        let (column, row) = ((i as u32 % face.0) as i32, (i as u32 / face.0) as i32);
        let cover = (0.5 - distance((x + column) as f32 + 0.5, (y + row) as f32 + 0.5)).clamp(0.0, 1.0);
        p[3] = (p[3] as f32 * cover) as u8;
        if quiet {
            let light = (p[0] as f32 * 0.07 + p[1] as f32 * 0.72 + p[2] as f32 * 0.21) * 0.2;
            for c in &mut p[..3] {
                *c = ((*c as f32 * 0.8 + light) * 0.55) as u8;
            }
        }
    }
    over(out, &shaped, x, y, strength);
}

/// A downloaded picture scaled to `side` pixels.
fn face(bytes: &[u8], side: u32) -> Option<Bitmap> {
    let picture = image::load_from_memory(bytes).ok()?.resize_exact(side, side, image::imageops::FilterType::Triangle).into_rgba8();
    let pixels = picture.pixels().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    Some((side, side, pixels))
}

impl Board {
    pub fn new(width: u32, height: u32, style: TextStyle) -> Self {
        Self { width, height, style, faces: HashMap::new(), names: HashMap::new(), since: HashMap::new(), spoke: HashMap::new(), shown: None, moving: false, started: Instant::now() }
    }

    /// A name no wider than `room`, drawn once.
    fn name(&mut self, name: &str, room: u32) -> Bitmap {
        let key = (name.to_string(), room);
        if let Some(done) = self.names.get(&key) {
            return done.clone();
        }
        // Names are written by strangers: one line, cut to fit.
        let mut cut: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
        let mut line = text::rasterize(&cut, &self.style).unwrap_or((0, 0, Vec::new()));
        while line.0 > room && cut.chars().count() > 2 {
            cut = cut.chars().take(cut.chars().count() * 3 / 4).collect();
            line = text::rasterize(&format!("{cut}\u{2026}"), &self.style).unwrap_or((0, 0, Vec::new()));
        }
        self.names.insert(key, line.clone());
        line
    }

    /// The new picture, or `None` while nothing changes.
    pub fn draw(&mut self, people: &[Person]) -> Option<Vec<u8>> {
        self.since.retain(|id, _| people.iter().any(|p| p.member.id == *id));
        self.spoke.retain(|id, _| people.iter().any(|p| p.member.speaking && p.member.id == *id));
        for p in people {
            self.since.entry(p.member.id.clone()).or_insert_with(Instant::now);
            if p.member.speaking {
                self.spoke.entry(p.member.id.clone()).or_insert_with(Instant::now);
            }
        }
        let now: Vec<(Member, bool)> = people.iter().map(|p| (p.member.clone(), p.picture.is_some())).collect();
        let animating = people.iter().any(|p| p.member.speaking) || self.since.values().any(|t| t.elapsed().as_secs_f32() < ENTER);
        // One more picture after an animation ends, to leave it at rest.
        if !animating && !self.moving && self.shown.as_ref() == Some(&now) {
            return None;
        }
        self.moving = animating;
        self.shown = Some(now);
        Some(self.compose(people))
    }

    fn compose(&mut self, people: &[Person]) -> Vec<u8> {
        let w = self.width as f32;
        let mut out: Bitmap = (self.width, self.height, vec![0u8; self.width as usize * self.height as usize * 4]);
        // Everything is laid out on a 140 high board and scaled to the real one.
        let u = self.height as f32 / 140.0;
        let (gap, pad, tall, rim) = (8.0 * u, 16.0 * u, 82.0 * u, 4.0 * u);
        let side = tall - rim * 2.0;
        // Everything in a card but the name.
        let fixed = side + rim + 24.0 * u;
        // The fuller the channel, the shorter the names.
        let share = (w - pad * 2.0) / people.len().max(1) as f32 - fixed - gap;
        let room = share.clamp(64.0 * u, 190.0 * u) as u32;
        let time = self.started.elapsed().as_secs_f32();
        let mut x = pad;
        for (i, person) in people.iter().enumerate() {
            let m = &person.member;
            let off = m.muted || m.deafened;
            let mut name = self.name(&m.name, room);
            let wide = fixed + name.0 as f32;
            // Leave a square to say how many did not fit.
            let limit = if i + 1 < people.len() { w - tall - gap } else { w };
            if x + wide > limit {
                let more = text::rasterize(&format!("+{}", people.len() - i), &self.style).unwrap_or((0, 0, Vec::new()));
                let (cx, cy) = (x + tall / 2.0, pad + tall / 2.0);
                paint(&mut out, [x, pad, x + tall, pad + tall], DARK, 0.95, |px, py| portrait(px, py, cx, cy, tall / 2.0, 14.0 * u, 18.0 * u));
                over(&mut out, &more, (cx - more.0 as f32 / 2.0) as i32, (cy - more.1 as f32 / 2.0) as i32, 1.0);
                break;
            }
            let shown = ease_out(self.since.get(&m.id).map_or(ENTER, |t| t.elapsed().as_secs_f32()) / ENTER);
            let jumped = self.spoke.get(&m.id).map_or(1.0, |t| t.elapsed().as_secs_f32() / HOP).min(1.0);
            let hop = 8.0 * u * (jumped * std::f32::consts::PI).sin();
            let top = pad + (1.0 - shown) * 20.0 * u - hop;
            let (cx, cy) = (x + wide / 2.0, top + tall / 2.0);
            // One card, with its lower right corner cut off.
            let card = |px: f32, py: f32| {
                let corner = ((px - x - wide) + (py - top - tall) + 18.0 * u) * std::f32::consts::FRAC_1_SQRT_2;
                rounded(px, py, cx, cy, wide / 2.0, tall / 2.0, 14.0 * u).max(corner)
            };
            let plate = if m.speaking { RED } else if off { SLATE } else { DARK };
            paint(&mut out, [x, top, x + wide, top + tall], plate, shown, card);

            let (fx, fy, inner) = (x + rim + side / 2.0, cy, side / 2.0);
            let pixels = side.round().max(8.0) as u32;
            let key = format!("{}/{}", m.id, m.avatar);
            if !self.faces.contains_key(&key) {
                if let Some(picture) = person.picture.as_ref().and_then(|bytes| face(bytes, pixels)) {
                    self.faces.insert(key.clone(), picture);
                }
            }
            let inside = |px: f32, py: f32| rounded(px, py, fx, fy, inner, inner, 11.0 * u);
            match self.faces.get(&key) {
                Some(picture) => blit(&mut out, picture, (fx - inner).round() as i32, (fy - inner).round() as i32, !m.speaking, shown, inside),
                None => paint(&mut out, [fx - inner, fy - inner, fx + inner, fy + inner], GRAY, shown * if m.speaking { 1.0 } else { 0.55 }, inside),
            }

            if off {
                name.2.chunks_exact_mut(4).for_each(|p| p[..3].copy_from_slice(&FADED));
            }
            over(&mut out, &name, (x + rim + side + 11.0 * u).round() as i32, (cy - name.1 as f32 / 2.0).round() as i32, shown);

            if off {
                let forced = if m.deafened { m.server_deafened } else { m.server_muted };
                badge(&mut out, x + rim + side - 11.0 * u, top + tall - rim - 11.0 * u, 28.0 * u, m.deafened, forced, shown);
            } else if m.speaking {
                let pulse = 0.8 + 0.2 * (time * std::f32::consts::TAU / 1.2).cos();
                star(&mut out, x + wide - 2.0 * u, top + 2.0 * u, 11.0 * u * pulse, WHITE, shown);
            }
            x += wide + gap;
        }
        out.2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_again_only_when_something_changes() {
        let mut board = Board::new(400, 100, TextStyle::default());
        let empty = board.draw(&[]).expect("the first picture");
        assert!(empty.iter().all(|b| *b == 0));
        assert!(board.draw(&[]).is_none());
        let speaking = Person { member: Member { id: "1".into(), name: "Ana".into(), speaking: true, ..Default::default() }, picture: None };
        assert!(board.draw(std::slice::from_ref(&speaking)).is_some());
        assert!(board.draw(std::slice::from_ref(&speaking)).is_some());
    }
}
