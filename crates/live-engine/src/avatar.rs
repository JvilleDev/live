//! PNG-Tuber behaviour: which face to show and how the picture moves, from the microphone level.
//! Mouths change by syllable, the eyes blink, and the body breathes, bounces and sways. All motion
//! grows from the bottom edge, so whatever the character leans on never lifts off.

use std::f32::consts::TAU;

/// Which picture to show. Mouth indices follow the order of the mouth images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Idle,
    /// Eyes half closed, on the way into and out of a blink.
    HalfBlink,
    Blink,
    Mouth(usize),
    MouthHalfBlink(usize),
    MouthBlink(usize),
    Happy,
}

/// How the picture is drawn, relative to its own size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// Sideways shift as a fraction of the width.
    pub dx: f32,
    /// Vertical shift as a fraction of the height.
    pub dy: f32,
    /// Stretch around the bottom centre.
    pub sx: f32,
    pub sy: f32,
}

impl Motion {
    pub const STILL: Motion = Motion { dx: 0.0, dy: 0.0, sx: 1.0, sy: 1.0 };

    /// Apply to a rectangle `[x, y, width, height]`.
    pub fn apply(&self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let (nw, nh) = (w * self.sx, h * self.sy);
        [x + (w - nw) / 2.0 + self.dx * w, y + h - nh + self.dy * h, nw, nh]
    }
}

/// How long speech is held after the level drops, so the mouth does not flicker between words.
const HOLD: f32 = 0.2;
const BLINK: f32 = 0.15;
const HALF: f32 = 0.035;
const SMILE: f32 = 0.9;
/// This far above the threshold counts as shouting.
const SHOUT_DB: f32 = 24.0;
/// Bounce spring: stiffness and damping.
const STIFFNESS: f32 = 520.0;
const DAMPING: f32 = 13.0;

pub struct Animator {
    random: u32,
    time: f32,
    /// Seconds of speech so far, and since the voice was last heard.
    speaking: f32,
    quiet: f32,
    mouth: Option<usize>,
    next_mouth: f32,
    blink_in: f32,
    blink_age: Option<f32>,
    smile_left: f32,
    smile_in: f32,
    /// Bounce: displacement and speed.
    stretch: f32,
    speed: f32,
    lean: f32,
    lean_to: f32,
    shake: f32,
    shout_wait: f32,
}

impl Animator {
    pub fn new(seed: u32) -> Self {
        let mut a = Self {
            random: seed | 1,
            time: 0.0,
            speaking: 0.0,
            quiet: HOLD,
            mouth: None,
            next_mouth: 0.0,
            blink_in: 0.0,
            blink_age: None,
            smile_left: 0.0,
            smile_in: 0.0,
            stretch: 0.0,
            speed: 0.0,
            lean: 0.0,
            lean_to: 0.0,
            shake: 0.0,
            shout_wait: 0.0,
        };
        a.blink_in = a.between(2.0, 6.0);
        a.smile_in = a.between(14.0, 28.0);
        a
    }

    /// Uniform in 0..1 (xorshift; only used for variety).
    fn chance(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as f32 / (1u32 << 24) as f32
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.chance()
    }

    /// A different mouth from the current one, if there is more than one.
    fn pick_mouth(&mut self, mouths: usize) -> usize {
        if mouths <= 1 {
            return 0;
        }
        let current = self.mouth.unwrap_or(0);
        (current + 1 + (self.chance() * (mouths - 1) as f32) as usize % (mouths - 1)) % mouths
    }

    /// Advance by `dt` seconds with the microphone at `level` dBFS. `strength` scales the movement
    /// (0 still, 1 normal).
    pub fn step(&mut self, dt: f32, level: Option<f32>, threshold: f32, mouths: usize, strength: f32) -> (Face, Motion) {
        let dt = dt.clamp(0.0, 0.1);
        self.time += dt;
        let level = level.unwrap_or(-96.0);
        let heard = level >= threshold;
        let loud = ((level - threshold) / 20.0).clamp(0.0, 1.0);

        let was_talking = self.quiet < HOLD;
        self.quiet = if heard { 0.0 } else { (self.quiet + dt).min(HOLD) };
        let talking = self.quiet < HOLD;
        if talking {
            if !was_talking {
                // Start of a phrase: a hop, and lean to one side.
                self.speed += 0.55 + 0.45 * loud;
                self.lean_to = self.between(-0.008, 0.008);
                self.next_mouth = 0.0;
                self.smile_left = 0.0;
            }
            self.speaking += dt;
            self.next_mouth -= dt;
            if self.next_mouth <= 0.0 && mouths > 0 {
                // Between syllables the mouth sometimes closes for a moment.
                if self.mouth.is_some() && was_talking && self.chance() < 0.18 {
                    self.mouth = None;
                    self.next_mouth = 0.06;
                } else {
                    self.mouth = Some(self.pick_mouth(mouths));
                    self.next_mouth = self.between(0.08, 0.15);
                    self.speed += 0.12 + 0.28 * loud;
                }
            }
            if level >= threshold + SHOUT_DB && self.shout_wait <= 0.0 {
                self.shake = 1.0;
                self.speed += 0.9;
                self.shout_wait = 3.0;
            }
        } else {
            if was_talking {
                // A long phrase sometimes ends with a smile.
                if self.speaking > 2.5 && self.chance() < 0.45 {
                    self.smile_left = SMILE;
                }
                self.speaking = 0.0;
                self.lean_to = 0.0;
                self.speed -= 0.25;
            }
            self.mouth = None;
            self.smile_in -= dt;
            if self.smile_in <= 0.0 {
                self.smile_left = SMILE;
                self.smile_in = self.between(14.0, 28.0);
                self.speed += 0.35;
            }
        }
        self.shout_wait -= dt;

        match &mut self.blink_age {
            Some(age) => {
                *age += dt;
                if *age >= BLINK + 2.0 * HALF {
                    self.blink_age = None;
                    // Now and then two blinks in a row.
                    self.blink_in = if self.chance() < 0.15 { 0.12 } else { self.between(2.0, 7.0) };
                }
            }
            None => {
                self.blink_in -= dt;
                if self.blink_in <= 0.0 {
                    self.blink_age = Some(0.0);
                }
            }
        }

        // The spring is integrated in small steps so that it stays stable at low frame rates.
        for _ in 0..4 {
            let h = dt / 4.0;
            self.speed += (-STIFFNESS * self.stretch - DAMPING * self.speed) * h;
            self.stretch = (self.stretch + self.speed * h).clamp(-0.08, 0.08);
        }
        self.lean += (self.lean_to - self.lean) * (dt * 5.0).min(1.0);
        self.shake = (self.shake - dt * 2.2).max(0.0);
        let breath = 0.007 * (self.time * TAU / 3.6).sin();
        let sway = 0.003 * (self.time * TAU / 7.3).sin();
        let jitter = 0.012 * self.shake * (self.time * 46.0).sin();
        let motion = Motion {
            dx: (sway + self.lean + jitter) * strength,
            dy: 0.0,
            sx: 1.0 - (self.stretch * 0.6 + breath * 0.4) * strength,
            sy: 1.0 + (self.stretch + breath) * strength,
        };

        let smiling = self.smile_left > 0.0 && !talking;
        self.smile_left = (self.smile_left - dt).max(0.0);
        let half = self.blink_age.is_some_and(|a| !(HALF..BLINK + HALF).contains(&a));
        let face = match (self.mouth, self.blink_age) {
            _ if smiling => Face::Happy,
            (Some(m), Some(_)) if half => Face::MouthHalfBlink(m),
            (Some(m), Some(_)) => Face::MouthBlink(m),
            (Some(m), None) => Face::Mouth(m),
            (None, Some(_)) if half => Face::HalfBlink,
            (None, Some(_)) => Face::Blink,
            (None, None) => Face::Idle,
        };
        (face, motion)
    }
}

/// One eye: its bounding box and the columns its pixels cover on the lid's row.
struct Eye {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    lid: (usize, usize),
}

/// The areas where the open and closed pictures (RGBA, same size) differ by enough to be eyes.
fn eyes(open: &[u8], closed: &[u8], w: usize, h: usize) -> Vec<Eye> {
    let mut found = Vec::new();
    if open.len() != w * h * 4 || closed.len() != open.len() {
        return found;
    }
    let differs: Vec<bool> = (0..w * h).map(|p| (0..4).map(|c| (open[p * 4 + c] as i32 - closed[p * 4 + c] as i32).abs()).sum::<i32>() > 60).collect();
    // Pixels this close belong to the same area.
    let reach = (h / 160).max(1) as isize;
    let lid = (h / 100).max(1);
    let smallest = (h / 24).max(2).pow(2);
    let mut seen = vec![false; w * h];
    for first in 0..w * h {
        if !differs[first] || seen[first] {
            continue;
        }
        seen[first] = true;
        let mut area = vec![first];
        let mut at = 0;
        while at < area.len() {
            let (x, y) = ((area[at] % w) as isize, (area[at] / w) as isize);
            at += 1;
            for ny in (y - reach).max(0)..=(y + reach).min(h as isize - 1) {
                for nx in (x - reach).max(0)..=(x + reach).min(w as isize - 1) {
                    let p = ny as usize * w + nx as usize;
                    if differs[p] && !seen[p] {
                        seen[p] = true;
                        area.push(p);
                    }
                }
            }
        }
        // Small differences are outlines or noise, not an eye.
        if area.len() < smallest {
            continue;
        }
        let rows = || area.iter().map(|p| p / w);
        let (top, bottom) = (rows().min().unwrap_or(0), rows().max().unwrap_or(0));
        let line = lid_row(top, bottom);
        let on_lid = area.iter().filter(|p| (line..line + lid).contains(&(*p / w))).fold((w, 0), |(l, r), p| (l.min(p % w), r.max(p % w)));
        let columns = || area.iter().map(|p| p % w);
        let (left, right) = (columns().min().unwrap_or(0), columns().max().unwrap_or(0));
        found.push(Eye { left, right, top, bottom, lid: on_lid });
    }
    found
}

fn lid_row(top: usize, bottom: usize) -> usize {
    top + (bottom - top) * 11 / 20
}

/// Copy whole rows of a box, so that faint differences leave no specks behind.
fn copy_box(out: &mut [u8], from: &[u8], w: usize, eye: &Eye, rows: std::ops::Range<usize>) {
    for y in rows {
        let row = (y * w + eye.left) * 4..(y * w + eye.right + 1) * 4;
        out[row.clone()].copy_from_slice(&from[row]);
    }
}

/// The in-between of a blink: each eye gets a straight lid partway down, closed above it and still
/// open below.
pub fn half_blink(open: &[u8], closed: &[u8], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = open.to_vec();
    for eye in eyes(open, closed, w, h) {
        let line = lid_row(eye.top, eye.bottom);
        copy_box(&mut out, closed, w, &eye, eye.top..line);
        for y in line..(line + (h / 100).max(1)).min(h) {
            for x in eye.lid.0..=eye.lid.1.min(w - 1) {
                let i = (y * w + x) * 4;
                out[i..i + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }
    out
}

/// `picture` with the closed eyes of the blink, for a mouth that has no closed-eyes picture.
pub fn close_eyes(picture: &[u8], open: &[u8], closed: &[u8], width: u32, height: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut out = picture.to_vec();
    if out.len() == open.len() {
        for eye in eyes(open, closed, w, h) {
            copy_box(&mut out, closed, w, &eye, eye.top..eye.bottom + 1);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 60.0;

    fn run(a: &mut Animator, seconds: f32, level: f32) -> Vec<(Face, Motion)> {
        (0..(seconds / FRAME) as usize).map(|_| a.step(FRAME, Some(level), -38.0, 3, 1.0)).collect()
    }

    #[test]
    fn mouths_vary_while_talking_and_close_after() {
        let mut a = Animator::new(7);
        let talking = run(&mut a, 3.0, -20.0);
        let mouths: std::collections::HashSet<usize> = talking.iter().filter_map(|(f, _)| if let Face::Mouth(m) = f { Some(*m) } else { None }).collect();
        assert_eq!(mouths.len(), 3);
        assert!(talking.iter().any(|(_, m)| m.sy > 1.02), "the voice makes it bounce");
        let after = run(&mut a, 1.5, -90.0);
        assert!(after[30..].iter().all(|(f, _)| !matches!(f, Face::Mouth(_) | Face::MouthBlink(_))));
    }

    #[test]
    fn blinks_pass_through_half_closed_eyes() {
        let mut a = Animator::new(3);
        let faces: Vec<Face> = run(&mut a, 12.0, -90.0).into_iter().map(|(f, _)| f).collect();
        let first = faces.iter().position(|f| *f == Face::HalfBlink).unwrap();
        assert!(faces[first..first + 6].contains(&Face::Blink));
    }

    #[test]
    fn movement_is_small_bounded_and_can_be_off() {
        let mut a = Animator::new(11);
        for (_, m) in run(&mut a, 20.0, -2.0) {
            assert!((0.9..1.1).contains(&m.sy) && (0.9..1.1).contains(&m.sx) && m.dx.abs() < 0.03);
        }
        assert_eq!(a.step(FRAME, Some(-2.0), -38.0, 3, 0.0).1, Motion::STILL);
        // The bottom edge stays where it is.
        let r = Motion { dx: 0.0, dy: 0.0, sx: 0.9, sy: 1.1 }.apply([100.0, 100.0, 200.0, 100.0]);
        assert_eq!((r[1] + r[3], r[0] + r[2] / 2.0), (200.0, 200.0));
    }

}
