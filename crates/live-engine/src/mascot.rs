//! The little character beside the on-screen chat: cuts its sprite sheets into frames and decides
//! which one to show. It reacts to each new message and, after a silence, loops its idle sheet.

use crate::text::Bitmap;
use image::{RgbaImage, imageops};
use std::time::{Duration, Instant};

/// How long the gesture for a message is held, and the hop it starts with.
const GESTURE: f32 = 1.8;
const HOP: f32 = 0.35;
/// A newer message changes the gesture only once the current one has been seen.
const GESTURE_MIN: f32 = 0.8;
const IDLE_FPS: f32 = 4.0;
/// Only a message this recent is reacted to, not what was already there when the source started.
const FRESH: Duration = Duration::from_secs(3);
/// Fainter pixels do not join shapes together.
const SOLID: u8 = 32;
/// Shapes smaller than this are specks left by the background removal.
const SPECK: usize = 24;

/// The frames of one sheet, all of one size and aligned on the base of the character.
pub struct Sheet {
    /// BGRA pictures.
    pub frames: Vec<Bitmap>,
    /// Where the middle of the base is in each picture.
    pub anchor: (u32, u32),
}

struct Shape {
    pixels: Vec<u32>,
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

/// Pixels joined to each other, diagonals included.
fn shapes(picture: &RgbaImage) -> Vec<Shape> {
    let (w, h) = picture.dimensions();
    let solid = |i: u32| picture.as_raw()[i as usize * 4 + 3] > SOLID;
    let mut seen = vec![false; (w * h) as usize];
    let mut found = Vec::new();
    for start in 0..w * h {
        if seen[start as usize] || !solid(start) {
            continue;
        }
        seen[start as usize] = true;
        let mut shape = Shape { pixels: Vec::new(), left: w, top: h, right: 0, bottom: 0 };
        let mut pending = vec![start];
        while let Some(i) = pending.pop() {
            let (x, y) = (i % w, i / w);
            shape.pixels.push(i);
            (shape.left, shape.right) = (shape.left.min(x), shape.right.max(x + 1));
            (shape.top, shape.bottom) = (shape.top.min(y), shape.bottom.max(y + 1));
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    let n = ny * w + nx;
                    if !seen[n as usize] && solid(n) {
                        seen[n as usize] = true;
                        pending.push(n);
                    }
                }
            }
        }
        if shape.pixels.len() >= SPECK {
            found.push(shape);
        }
    }
    found
}

/// How far apart the rectangles around two shapes are.
fn gap(a: &Shape, b: &Shape) -> f32 {
    let x = a.left.saturating_sub(b.right).max(b.left.saturating_sub(a.right));
    let y = a.top.saturating_sub(b.bottom).max(b.top.saturating_sub(a.bottom));
    (x as f32).hypot(y as f32)
}

/// Cut a sheet with a transparent background into its frames, in reading order, scaled so that the
/// character is `body` pixels wide. Frames are found by their content rather than by a grid, so a
/// mark or a "zzz" that strays past its cell stays with its own character.
pub fn slice(picture: &RgbaImage, body: u32) -> Result<Sheet, String> {
    let found = shapes(picture);
    let largest = found.iter().map(|s| s.pixels.len()).max().ok_or("the sprite sheet is empty")?;
    // The characters are the big shapes; the small ones are what floats around them.
    let (mut bodies, extras): (Vec<Shape>, Vec<Shape>) = found.into_iter().partition(|s| s.pixels.len() * 5 >= largest * 2);
    // Reading order: rows first, then left to right.
    bodies.sort_by_key(|s| s.top + s.bottom);
    let mut rows: Vec<Vec<Shape>> = Vec::new();
    for shape in bodies {
        match rows.last_mut() {
            Some(row) if (shape.top + shape.bottom) / 2 < row[0].bottom => row.push(shape),
            _ => rows.push(vec![shape]),
        }
    }
    let mut groups: Vec<Vec<Shape>> = Vec::new();
    for mut row in rows {
        row.sort_by_key(|s| s.left);
        groups.extend(row.into_iter().map(|s| vec![s]));
    }
    for extra in extras {
        let nearest = groups.iter_mut().min_by(|a, b| gap(&a[0], &extra).total_cmp(&gap(&b[0], &extra)));
        if let Some(group) = nearest {
            group.push(extra);
        }
    }

    let w = picture.width();
    // The base of a character: its lowest rows, where the hands rest. It barely moves between
    // frames, while the head, the antenna and the marks do.
    let anchors: Vec<(u32, u32)> = groups
        .iter()
        .map(|group| {
            let main = &group[0];
            let band = main.bottom.saturating_sub(((main.bottom - main.top) / 8).max(1));
            let base = main.pixels.iter().filter(|i| *i / w >= band).map(|i| i % w);
            let (left, right) = base.fold((w, 0), |(l, r), x| (l.min(x), r.max(x + 1)));
            ((left + right) / 2, main.bottom)
        })
        .collect();
    // Room around the anchor that fits every frame.
    let (mut left, mut right, mut up, mut down) = (1u32, 1u32, 1u32, 0u32);
    for (group, &(ax, ay)) in groups.iter().zip(&anchors) {
        for s in group {
            left = left.max(ax.saturating_sub(s.left) + 1);
            right = right.max(s.right.saturating_sub(ax) + 1);
            up = up.max(ay.saturating_sub(s.top) + 1);
            down = down.max(s.bottom.saturating_sub(ay) + 1);
        }
    }
    let mut widths: Vec<u32> = groups.iter().map(|g| g[0].right - g[0].left).collect();
    widths.sort_unstable();
    let scale = body as f32 / widths[widths.len() / 2] as f32;
    let scaled = |v: u32| ((v as f32 * scale).round() as u32).max(1);
    let (cw, ch) = (left + right, up + down);

    let frames = groups
        .iter()
        .zip(&anchors)
        .map(|(group, &(ax, ay))| {
            let mut frame = RgbaImage::new(cw, ch);
            let mut put = |x: u32, y: u32| {
                let (fx, fy) = (x as i64 - ax as i64 + left as i64, y as i64 - ay as i64 + up as i64);
                if fx >= 0 && fy >= 0 && (fx as u32) < cw && (fy as u32) < ch {
                    frame.put_pixel(fx as u32, fy as u32, *picture.get_pixel(x, y));
                }
            };
            for &i in group.iter().flat_map(|s| &s.pixels) {
                let (x, y) = (i % w, i / w);
                put(x, y);
                // The soft edge around the shape.
                for ny in y.saturating_sub(1)..(y + 2).min(picture.height()) {
                    for nx in x.saturating_sub(1)..(x + 2).min(w) {
                        if picture.get_pixel(nx, ny)[3] <= SOLID {
                            put(nx, ny);
                        }
                    }
                }
            }
            let mut small = imageops::resize(&frame, scaled(cw), scaled(ch), imageops::FilterType::Triangle);
            let size = small.dimensions();
            small.pixels_mut().for_each(|p| p.0.swap(0, 2));
            (size.0, size.1, small.into_raw())
        })
        .collect();
    Ok(Sheet { frames, anchor: (scaled(left), scaled(up)) })
}

pub fn load(path: &str, body: u32) -> Result<Sheet, String> {
    let picture = image::open(path).map_err(|e| format!("cannot read the sprite sheet: {e}"))?.into_rgba8();
    slice(&picture, body)
}

/// What the character is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pose {
    /// Waiting: the first frame of the reaction sheet.
    Rest,
    /// The gesture for a message: `turn` counts them, `lift` is the hop, 0 to 100.
    React { turn: usize, lift: u8 },
    Idle(usize),
}

pub struct Mood {
    idle_after: Duration,
    started: Instant,
    /// The newest message already taken into account.
    seen: u64,
    heard: Option<Instant>,
    reacting: Option<Instant>,
    /// Gestures made so far.
    turns: usize,
}

impl Mood {
    pub fn new(now: Instant, idle_after: u32) -> Self {
        Self { idle_after: Duration::from_secs(idle_after as u64), started: now, seen: 0, heard: None, reacting: None, turns: 0 }
    }

    /// Advance to `now`. `newest` is the id and arrival time of the latest message on screen;
    /// `idle` is the number of frames of the idle sheet.
    pub fn step(&mut self, now: Instant, newest: Option<(u64, Instant)>, idle: usize) -> Pose {
        if let Some((id, at)) = newest.filter(|(id, _)| *id > self.seen) {
            self.seen = id;
            self.heard = Some(self.heard.map_or(at, |h| h.max(at)));
            let held = self.reacting.map(|since| now.saturating_duration_since(since).as_secs_f32());
            if held.is_none_or(|held| held >= GESTURE_MIN) && now.saturating_duration_since(at) < FRESH {
                self.reacting = Some(now);
                self.turns += 1;
            }
        }
        if let Some(since) = self.reacting {
            let held = now.saturating_duration_since(since).as_secs_f32();
            if held < GESTURE {
                let lift = if held < HOP { ((held / HOP * std::f32::consts::PI).sin() * 100.0) as u8 } else { 0 };
                return Pose::React { turn: self.turns - 1, lift };
            }
            self.reacting = None;
        }
        let silence = now.saturating_duration_since(self.heard.unwrap_or(self.started));
        match silence.checked_sub(self.idle_after) {
            Some(over) if idle > 0 => Pose::Idle((over.as_secs_f32() * IDLE_FPS) as usize % idle),
            _ => Pose::Rest,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, seconds: f32) -> Instant {
        start + Duration::from_secs_f32(seconds)
    }

    fn react(turn: usize) -> Pose {
        Pose::React { turn, lift: 0 }
    }

    #[test]
    fn each_message_gets_the_next_gesture_then_rests_and_idles() {
        let start = Instant::now();
        let mut mood = Mood::new(start, 60);
        assert_eq!(mood.step(start, None, 16), Pose::Rest);
        let first = Some((1, at(start, 10.0)));
        assert_eq!(mood.step(at(start, 10.0), first, 16), react(0));
        // It hops as the gesture starts.
        assert!(matches!(mood.step(at(start, 10.175), first, 16), Pose::React { turn: 0, lift: 99..=100 }));
        assert_eq!(mood.step(at(start, 11.0), first, 16), react(0));
        assert_eq!(mood.step(at(start, 12.0), first, 16), Pose::Rest);
        // 60 s after the message, not after the start.
        assert_eq!(mood.step(at(start, 69.0), first, 16), Pose::Rest);
        assert_eq!(mood.step(at(start, 70.0), first, 16), Pose::Idle(0));
        assert_eq!(mood.step(at(start, 71.0), first, 16), Pose::Idle(4));
        // It goes round.
        assert_eq!(mood.step(at(start, 74.0), first, 16), Pose::Idle(0));
        assert_eq!(mood.step(at(start, 80.0), Some((2, at(start, 80.0))), 16), react(1));
        assert_eq!(mood.step(at(start, 90.0), Some((2, at(start, 80.0))), 16), Pose::Rest);
    }

    #[test]
    fn idles_when_nothing_was_ever_said() {
        let start = Instant::now();
        let mut mood = Mood::new(start, 30);
        assert_eq!(mood.step(at(start, 29.0), None, 16), Pose::Rest);
        assert_eq!(mood.step(at(start, 30.0), None, 16), Pose::Idle(0));
        // Without an idle sheet it keeps resting.
        assert_eq!(mood.step(at(start, 40.0), None, 0), Pose::Rest);
    }

    #[test]
    fn a_burst_of_messages_does_not_flicker() {
        let start = Instant::now();
        let mut mood = Mood::new(start, 60);
        mood.step(start, Some((1, start)), 16);
        assert_eq!(mood.step(at(start, 0.5), Some((2, at(start, 0.5))), 16), react(0));
        assert_eq!(mood.step(at(start, 1.0), Some((3, at(start, 1.0))), 16), react(1));
    }

    #[test]
    fn old_messages_and_deleted_ones_do_not_make_it_react() {
        let start = at(Instant::now(), 100.0);
        let mut mood = Mood::new(start, 60);
        // Already there when the source started.
        assert_eq!(mood.step(start, Some((5, start - Duration::from_secs(20))), 16), Pose::Rest);
        // The newest one was deleted, so an older one is the newest again.
        assert_eq!(mood.step(at(start, 1.0), Some((4, start - Duration::from_secs(90))), 16), Pose::Rest);
    }

    fn block(picture: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32) {
        for py in y..y + h {
            for px in x..x + w {
                picture.put_pixel(px, py, image::Rgba([200, 10, 10, 255]));
            }
        }
    }

    #[test]
    fn cuts_frames_in_reading_order_and_keeps_marks_with_their_character() {
        let mut picture = RgbaImage::new(200, 200);
        // Two rows of two; the second of the first row sits a little higher and has a mark that
        // strays past the middle of the sheet.
        block(&mut picture, 10, 20, 40, 40);
        block(&mut picture, 120, 15, 40, 45);
        block(&mut picture, 92, 30, 8, 8);
        block(&mut picture, 10, 120, 40, 40);
        block(&mut picture, 120, 120, 40, 40);
        let sheet = slice(&picture, 40).unwrap();
        assert_eq!(sheet.frames.len(), 4);
        let ink = |f: &Bitmap| f.2.chunks(4).filter(|p| p[3] == 255).count();
        assert_eq!(ink(&sheet.frames[0]), 1600);
        assert_eq!(ink(&sheet.frames[1]), 1800 + 64);
        // All the same size, with the base in the same place.
        let (w, h) = (sheet.frames[0].0, sheet.frames[0].1);
        assert!(sheet.frames.iter().all(|f| (f.0, f.1) == (w, h)));
        for f in &sheet.frames {
            let alpha = |x: u32, y: u32| f.2[((y * w + x) * 4 + 3) as usize];
            assert_eq!(alpha(sheet.anchor.0, sheet.anchor.1 - 1), 255);
            assert!(sheet.anchor.1 == h || alpha(sheet.anchor.0, sheet.anchor.1) == 0);
        }
    }

    #[test]
    fn an_empty_sheet_is_refused() {
        assert!(slice(&RgbaImage::new(10, 10), 40).is_err());
    }
}
