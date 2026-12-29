//! Pictures of the native stream widgets, composed on the CPU into straight-alpha BGRA.

use crate::{
    avatar::Motion,
    text::{self, Bitmap},
};
use live_scene::{AlertLook, TextStyle};
use live_twitch::{Alert, AlertKind};

/// Time the red wipe takes to uncover an alert, and to take it away.
const ENTER: f32 = 0.5;
const LEAVE: f32 = 0.45;
/// Sideways lean of the wipes and the shine.
const SLANT: f32 = 0.6;
/// Width of the red edge of a wipe, in pixels.
const BAND: f32 = 90.0;
pub const RED: [u8; 3] = [42, 19, 224];
pub const DARK: [u8; 3] = [36, 31, 30];

/// A picture file fitted inside a transparent `width` x `height` box, centered.
pub fn fitted(path: &str, width: u32, height: u32) -> Result<Bitmap, String> {
    let picture = image::open(path).map_err(|e| e.to_string())?.resize(width, height, image::imageops::FilterType::Triangle).into_rgba8();
    let mut out = vec![0u8; width as usize * height as usize * 4];
    let (left, top) = (width.saturating_sub(picture.width()) / 2, height.saturating_sub(picture.height()) / 2);
    for (x, y, p) in picture.enumerate_pixels() {
        if left + x < width && top + y < height {
            let i = (((top + y) * width + left + x) * 4) as usize;
            out[i..i + 4].copy_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
    }
    Ok((width, height, out))
}

/// Draw `top` over `base` with its corner at (`x`, `y`), `strength` from 0 to 1.
pub fn over(base: &mut Bitmap, top: &Bitmap, x: i32, y: i32, strength: f32) {
    let strength = (strength.clamp(0.0, 1.0) * 255.0) as u32;
    for row in 0..top.1 as i32 {
        for column in 0..top.0 as i32 {
            let (bx, by) = (x + column, y + row);
            if bx < 0 || by < 0 || bx >= base.0 as i32 || by >= base.1 as i32 {
                continue;
            }
            let t = ((row * top.0 as i32 + column) * 4) as usize;
            let b = ((by * base.0 as i32 + bx) * 4) as usize;
            let ink = top.2[t + 3] as u32 * strength / 255;
            let under = base.2[b + 3] as u32 * (255 - ink) / 255;
            let alpha = ink + under;
            if alpha == 0 {
                continue;
            }
            for c in 0..3 {
                base.2[b + c] = ((top.2[t + c] as u32 * ink + base.2[b + c] as u32 * under) / alpha) as u8;
            }
            base.2[b + 3] = alpha as u8;
        }
    }
}

/// The alert pictures of one source, already at its size.
#[derive(Default)]
pub struct Cards {
    follow: Option<Bitmap>,
    subscribe: Option<Bitmap>,
    bits: Option<Bitmap>,
    raid: Option<Bitmap>,
}

impl Cards {
    pub fn load(look: &AlertLook, width: u32, height: u32) -> Result<Self, String> {
        let card = |path: &str, what: &str| (!path.is_empty()).then(|| fitted(path, inner(width), inner(height)).map_err(|e| format!("{what} picture: {e}"))).transpose();
        Ok(Self { follow: card(&look.follow, "follow")?, subscribe: card(&look.subscribe, "subscription")?, bits: card(&look.bits, "bits")?, raid: card(&look.raid, "raid")? })
    }

    fn of(&self, kind: &AlertKind) -> Option<&Bitmap> {
        match kind {
            // The test alert is there to place and check the design.
            AlertKind::Follow | AlertKind::TikTokFollow | AlertKind::TikTokShare | AlertKind::Test => self.follow.as_ref(),
            AlertKind::Subscribe | AlertKind::Resubscribe { .. } | AlertKind::GiftSubs { .. } => self.subscribe.as_ref(),
            AlertKind::Cheer { .. } | AlertKind::TikTokGift { .. } => self.bits.as_ref(),
            AlertKind::Raid { .. } => self.raid.as_ref(),
        }
    }
}

/// What is written on a card, which already says what happened.
fn card_line(alert: &Alert) -> String {
    let user = &alert.user;
    match alert.kind {
        AlertKind::Resubscribe { months } => format!("{user} \u{00b7} {months} meses"),
        AlertKind::GiftSubs { count } => format!("{user} \u{00b7} {count} de regalo"),
        AlertKind::Cheer { bits } => format!("{user} \u{00b7} {bits}"),
        AlertKind::Raid { viewers } => format!("{user} \u{00b7} {viewers}"),
        AlertKind::Follow | AlertKind::Subscribe | AlertKind::TikTokFollow | AlertKind::TikTokShare | AlertKind::TikTokGift { .. } | AlertKind::Test => user.clone(),
    }
}

/// One alert ready to be animated inside a box of `width` x `height`.
pub struct Shot {
    card: Bitmap,
    /// The name, and where it rests on the card.
    name: Option<(Bitmap, i32, i32)>,
    width: u32,
    height: u32,
}

/// The card takes four fifths of the box; the rest is room for the sparkles.
fn inner(side: u32) -> u32 {
    side * 4 / 5
}

pub fn alert(alert: &Alert, cards: &Cards, look: &AlertLook, style: &TextStyle, width: u32, height: u32) -> Result<Shot, String> {
    let (cw, ch) = (inner(width), inner(height));
    let Some(card) = cards.of(&alert.kind) else {
        // Without a picture the text goes on a dark plate, so it is always light.
        let card = text::rasterize_alert(&alert.text(), &TextStyle { color: [255, 255, 255], ..style.clone() }, cw, ch)?;
        return Ok(Shot { card, name: None, width, height });
    };
    let style = TextStyle { size: inner(style.size), ..style.clone() };
    let x = (cw * look.name_x as u32 / 100) as i32;
    // Names are written by strangers: one line, cut to the card.
    let mut name: String = card_line(alert).chars().filter(|c| !c.is_control()).take(80).collect();
    let mut line = text::rasterize(&name, &style)?;
    while line.0 as i32 > cw as i32 * 3 / 4 - x && name.chars().count() > 2 {
        name = name.chars().take(name.chars().count() * 3 / 4).collect();
        line = text::rasterize(&format!("{name}\u{2026}"), &style)?;
    }
    let y = (ch * look.name_y as u32 / 100) as i32 - line.1 as i32 / 2;
    Ok(Shot { card: card.clone(), name: Some((line, x, y)), width, height })
}

/// 0 to 1, fast at first.
pub fn ease_out(p: f32) -> f32 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powi(3)
}

/// 0 to 1, going a little past before settling.
pub fn ease_back(p: f32) -> f32 {
    let q = p.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.70158 * q * q * q + 1.70158 * q * q
}

/// How far the leaving wipe has got, 0 to 1.
fn leaving(age: f32, total: f32) -> f32 {
    ((age - (total - LEAVE)) / LEAVE).clamp(0.0, 1.0).powi(2)
}

/// The card drops in and grows, wobbles as it lands, then floats.
pub fn motion(age: f32, total: f32) -> Motion {
    let p = (age / 0.55).clamp(0.0, 1.0);
    let scale = 0.55 + 0.45 * ease_back(p);
    let landing = ((age - 0.4) / 0.6).clamp(0.0, 1.0);
    let wobble = 0.07 * (landing * 18.0).sin() * (1.0 - landing);
    let float = if age > 1.0 { 0.018 * ((age - 1.0) * 2.6).sin() } else { 0.0 };
    Motion { dx: 0.05 * leaving(age, total), dy: float - 0.35 * (1.0 - p).powi(3), sx: scale * (1.0 + wobble), sy: scale * (1.0 - wobble) }
}

/// A number from 0 to 1 that is always the same for the same sparkle.
fn chance(sparkle: u32, what: u32) -> f32 {
    let mixed = (sparkle * 31 + what).wrapping_mul(2_654_435_761);
    (mixed >> 16) as f32 / 65535.0
}

/// A four-pointed star of radius `r` centered at (`cx`, `cy`).
pub fn star(out: &mut Bitmap, cx: f32, cy: f32, r: f32, color: [u8; 3], strength: f32) {
    if r < 1.0 {
        return;
    }
    let side = (r * 2.0).ceil() as u32 + 2;
    let mut shape: Bitmap = (side, side, vec![0u8; (side * side * 4) as usize]);
    let middle = side as f32 / 2.0;
    for (i, p) in shape.2.chunks_exact_mut(4).enumerate() {
        let dx = ((i as u32 % side) as f32 + 0.5 - middle).abs() / r;
        let dy = ((i as u32 / side) as f32 + 0.5 - middle).abs() / r;
        let inside = ((1.0 - dx.sqrt() - dy.sqrt()) * r * 0.5 + 0.5).clamp(0.0, 1.0);
        p.copy_from_slice(&[color[0], color[1], color[2], (inside * 255.0) as u8]);
    }
    over(out, &shape, (cx - middle) as i32, (cy - middle) as i32, strength);
}

/// The picture of an alert `age` seconds into the `total` it is shown.
pub fn frame(shot: &Shot, age: f32, total: f32) -> Vec<u8> {
    let (w, h) = (shot.width, shot.height);
    let mut out: Bitmap = (w, h, vec![0u8; w as usize * h as usize * 4]);
    let (cw, ch) = (shot.card.0 as f32, shot.card.1 as f32);
    let (left, top) = ((w as i32 - shot.card.0 as i32) / 2, (h as i32 - shot.card.1 as i32) / 2);
    over(&mut out, &shot.card, left, top, 1.0);
    if let Some((name, x, y)) = &shot.name {
        let p = ((age - 0.35) / 0.5).clamp(0.0, 1.0);
        let shift = ((ease_back(p) - 1.0) * 70.0) as i32;
        over(&mut out, name, left + x + shift, top + y, p * 2.0);
    }

    // The wipes and the shine move along slanted lines.
    let span = w as f32 + h as f32 * SLANT;
    let uncovered = ease_out(age / ENTER) * (span + BAND);
    let removed = leaving(age, total) * (span + BAND);
    let shines = [1.2, total - 1.7].map(|start| (age - start) / 0.7).into_iter().find(|u| (0.0..1.0).contains(u));
    let shine = shines.map(|u| u * (span + 120.0) - 60.0);
    for (y, row) in out.2.chunks_exact_mut(w as usize * 4).enumerate() {
        let lean = (h as f32 - y as f32) * SLANT;
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            if p[3] == 0 {
                continue;
            }
            let d = x as f32 + lean;
            if d > uncovered || d < removed - BAND {
                p[3] = 0;
            } else if d > uncovered - BAND || d < removed {
                p[..3].copy_from_slice(&RED);
            } else if let Some(center) = shine {
                let k = (1.0 - (d - center).abs() / 60.0).max(0.0) * 0.75;
                for c in &mut p[..3] {
                    *c += ((255 - *c) as f32 * k) as u8;
                }
            }
        }
    }

    // A burst of sparkles from around the card as it lands.
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    for i in 0..26u32 {
        let u = (age - 0.3 - 0.3 * chance(i, 1)) / (0.8 + 0.8 * chance(i, 2));
        if !(0.0..1.0).contains(&u) {
            continue;
        }
        let angle = (i as f32 + chance(i, 3)) / 26.0 * std::f32::consts::TAU;
        let (sin, cos) = angle.sin_cos();
        let far = ease_out(u) * (50.0 + 70.0 * chance(i, 4));
        let color = [RED, DARK, RED, [255, 255, 255]][i as usize % 4];
        let r = (10.0 + 16.0 * chance(i, 5)) * (1.0 - u * u);
        star(&mut out, cx + cos * (cw * 0.42 + far), cy + sin * (ch * 0.3 + far * 0.4), r, color, 1.0 - u * u);
    }
    // And a few that keep twinkling at its corners.
    if age > ENTER && age < total - LEAVE {
        for (i, (fx, fy)) in [(0.05, 0.2), (0.93, 0.1), (0.97, 0.8), (0.1, 0.9), (0.62, 0.08)].into_iter().enumerate() {
            let pulse = (age * 3.2 + i as f32 * 1.9).sin().max(0.0);
            star(&mut out, w as f32 * fx, h as f32 * fy, 20.0 * pulse, if i % 2 == 0 { RED } else { DARK }, pulse);
        }
    }
    out.2
}

/// A dark pill with a red dot, the number and "VIEWERS". A dash while no platform reports a number.
pub fn viewers(count: Option<u32>, style: &TextStyle, width: u32, height: u32) -> Result<Bitmap, String> {
    let (w, h) = (width as f32, height as f32);
    let radius = h / 5.0;
    let mut out: Bitmap = (width, height, vec![0u8; width as usize * height as usize * 4]);
    for y in 0..height {
        for x in 0..width {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distance outside the rounded corners, and from the dot, for smooth edges.
            let corner = ((px - px.clamp(radius, w - radius)).powi(2) + (py - py.clamp(radius, h - radius)).powi(2)).sqrt();
            let dot = ((px - h * 0.45).powi(2) + (py - h * 0.5).powi(2)).sqrt();
            let plate = (radius - corner + 0.5).clamp(0.0, 1.0);
            let red = (h * 0.13 - dot + 0.5).clamp(0.0, 1.0);
            let i = ((y * width + x) * 4) as usize;
            for (c, (dark, bright)) in [(36.0, 77.0), (31.0, 72.0), (30.0, 229.0)].into_iter().enumerate() {
                out.2[i + c] = (dark + (bright - dark) * red) as u8;
            }
            out.2[i + 3] = (plate * 255.0) as u8;
        }
    }
    // Line spacing is dropped so both lines can be large.
    let number = inked(text::rasterize(&count.map_or_else(|| "\u{2013}".to_string(), |n| n.to_string()), style)?);
    let label = inked(text::rasterize("VIEWERS", &TextStyle { size: style.size * 3 / 5, ..style.clone() })?);
    let left = (h * 0.85) as i32;
    let gap = height as i32 / 10;
    // A dash is only a few rows tall: give it the room of a digit so nothing jumps.
    let line = (style.size as i32 * 2 / 5).max(number.1 as i32);
    let top = (height as i32 - line - gap - label.1 as i32) / 2;
    over(&mut out, &number, left, top + (line - number.1 as i32) / 2, 1.0);
    over(&mut out, &label, left, top + line + gap, 1.0);
    Ok(out)
}

/// `picture` without the empty rows above and below what is drawn.
fn inked(picture: Bitmap) -> Bitmap {
    let (width, _, pixels) = picture;
    let row = width as usize * 4;
    let drawn = |line: &[u8]| line.chunks_exact(4).any(|p| p[3] > 32);
    let first = pixels.chunks_exact(row).position(drawn).unwrap_or(0);
    let end = pixels.chunks_exact(row).rposition(drawn).map_or(first, |last| last + 1);
    (width, (end - first) as u32, pixels[first * row..end * row].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_covers_and_clear_leaves() {
        let mut base: Bitmap = (2, 1, vec![10, 10, 10, 255, 10, 10, 10, 255]);
        over(&mut base, &(2, 1, vec![200, 100, 50, 255, 200, 100, 50, 0]), 0, 0, 1.0);
        assert_eq!(base.2, [200, 100, 50, 255, 10, 10, 10, 255]);
    }

    #[test]
    fn an_alert_is_wiped_in_and_out() {
        let shot = Shot { card: (40, 40, vec![255; 6400]), name: None, width: 50, height: 50 };
        // The middle pixel of the box.
        let alpha = |age: f32| frame(&shot, age, 6.0)[(25 * 50 + 25) * 4 + 3];
        assert_eq!(alpha(0.0), 0);
        assert_eq!(alpha(3.0), 255);
        assert_eq!(alpha(6.0), 0);
    }
}
