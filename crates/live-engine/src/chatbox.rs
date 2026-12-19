//! Picture of the on-screen chat: one card per message, with the author on a slanted tag. New
//! messages slide in and push the older ones up.

use crate::{
    mascot::{self, Mood, Pose, Sheet},
    text::{self, Bitmap},
    voice::{paint, rounded, segment},
    widgets::{DARK, ease_out, over},
};
use live_scene::{ChatMascot, TextStyle};
use live_stream::ChatMessage;
use std::{collections::HashMap, time::Instant};

/// Color of authors who never chose one (RGB).
const AUTHOR: [u8; 3] = [224, 20, 43];
/// Time to slide in and to fade out, and how far to the side a message starts.
const ENTER: f32 = 0.35;
const LEAVE: f32 = 0.8;
const SLIDE: f32 = 40.0;
const MARGIN: f32 = 10.0;
const GAP: f32 = 10.0;

struct Card {
    picture: Bitmap,
    born: Instant,
}

/// The character in the lower right corner, and what is drawn once around it.
struct Bot {
    react: Sheet,
    idle: Option<Sheet>,
    mood: Mood,
    /// Frames of the reaction sheet shown for messages, one after another.
    gestures: Vec<usize>,
    /// How high the hop goes.
    hop: f32,
    pose: Pose,
    /// Where the middle of its base goes.
    at: (i32, i32),
    /// The speech bubble, or nothing: the bottom of every picture.
    backdrop: Bitmap,
    /// Messages stack up from here.
    floor: f32,
    /// Shown while there are no messages.
    empty: Option<Bitmap>,
    quiet: bool,
}

/// The bubble: a dark column closed below by a white line whose tail points at the character.
fn bubble(out: &mut Bitmap, line: f32, body: f32, left: f32, up: f32) {
    let width = out.0 as f32;
    let thick = (width * 0.012).clamp(3.0, 10.0);
    // Where the tail leaves the line, its tip, and where it comes back.
    let (a, tip, b) = ((left - body * 0.55, line), (left + body * 0.12, line + up * 0.34), (left - body * 0.08, line));
    paint(out, [0.0, 0.0, width, line], DARK, 0.55, |_, y| y - line);
    // How far a point is outside the side of the tail from `p` to `q`.
    let side = |x: f32, y: f32, p: (f32, f32), q: (f32, f32)| {
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        ((x - p.0) * dy - (y - p.1) * dx) / dx.hypot(dy)
    };
    let area = [a.0.min(b.0), line, tip.0.max(b.0), tip.1];
    paint(out, area, DARK, 0.55, |x, y| (line - y).max(side(x, y, b, tip)).max(side(x, y, tip, a)));
    let points = [(MARGIN, line), a, tip, b, (width - MARGIN, line)];
    paint(out, [0.0, line - thick, width, tip.1 + thick], [255, 255, 255], 1.0, |x, y| {
        points.windows(2).map(|s| segment(x, y, s[0], s[1])).fold(f32::MAX, f32::min) - thick / 2.0
    });
}

pub struct ChatBox {
    width: u32,
    height: u32,
    style: TextStyle,
    /// Seconds a message stays; 0 keeps it until newer ones push it out.
    hide_after: u32,
    cards: HashMap<u64, Card>,
    /// Ids on the last picture; `None` before the first one.
    shown: Option<Vec<u64>>,
    moving: bool,
    bot: Option<Bot>,
}

fn bgr([r, g, b]: [u8; 3]) -> [u8; 3] {
    [b, g, r]
}

fn light([r, g, b]: [u8; 3]) -> bool {
    r as u32 * 3 + g as u32 * 6 + b as u32 > 1500
}

impl ChatBox {
    pub fn new(width: u32, height: u32, style: TextStyle, hide_after: u32) -> Self {
        Self { width, height, style, hide_after, cards: HashMap::new(), shown: None, moving: false, bot: None }
    }

    /// Put the character in the box. `empty` is the picture for when there are no messages, which
    /// the box then draws itself.
    pub fn with_mascot(mut self, settings: &ChatMascot, empty: Option<Bitmap>) -> Result<Self, String> {
        let (w, h) = (self.width as f32, self.height as f32);
        let body = (w * 0.24).min(h * 0.2).max(32.0).round();
        let react = mascot::load(&settings.reaction, body as u32)?;
        let idle = Some(&settings.idle).filter(|p| !p.is_empty()).map(|p| mascot::load(p, body as u32)).transpose()?;
        let count = react.frames.len();
        let mut gestures: Vec<usize> = settings.gestures.iter().map(|g| *g as usize).filter(|g| *g < count).collect();
        if gestures.is_empty() {
            // Every frame but the resting one.
            gestures = (1.min(count - 1)..count).collect();
        }
        let up = react.anchor.1 as f32;
        let at = (w - body * 0.68, h - 2.0);
        let mut backdrop: Bitmap = (self.width, self.height, vec![0u8; self.width as usize * self.height as usize * 4]);
        let mut floor = at.1 - up;
        if settings.bubble {
            floor -= body * 0.1;
            bubble(&mut backdrop, floor, body, at.0 - body / 2.0, up);
        }
        let at = (at.0 as i32, at.1 as i32);
        self.bot = Some(Bot { react, idle, gestures, hop: body * 0.1, mood: Mood::new(Instant::now(), settings.idle_after), pose: Pose::Rest, at, backdrop, floor, empty, quiet: true });
        Ok(self)
    }

    /// Start over, so the next picture is produced even if the messages did not change.
    pub fn forget(&mut self) {
        (self.shown, self.moving) = (None, false);
    }

    /// The card of one message: the tag on top, overlapping the box with the text.
    fn card(&self, message: &ChatMessage) -> Result<Bitmap, String> {
        let size = self.style.size as f32;
        let wide = (self.width as f32 - MARGIN * 2.0).max(32.0);
        let (pad, bar) = ((size * 0.45).round(), 5.0);
        let color = message.color.unwrap_or(AUTHOR);
        let ink = if light(color) { [30, 31, 36] } else { [255, 255, 255] };
        let tag_style = TextStyle { size: (self.style.size * 3 / 4).max(8), weight: 800, italic: true, color: ink, ..self.style.clone() };
        // Written by strangers: one line, no control characters, cut to fit.
        let mut user: String = message.user.chars().filter(|c| !c.is_control()).take(40).collect();
        let mut name = text::rasterize(&user, &tag_style)?;
        let role = match message.role() {
            Some((label, color)) => {
                let style = TextStyle { size: (self.style.size * 3 / 5).max(8), color: [255, 255, 255], italic: false, ..tag_style.clone() };
                Some((text::rasterize(label, &style)?, color))
            }
            None => None,
        };
        // A label takes some of the room of a long name.
        let room = if role.is_some() { 0.55 } else { 0.75 };
        while name.0 as f32 > wide * room && user.chars().count() > 2 {
            user = user.chars().take(user.chars().count() * 3 / 4).collect();
            name = text::rasterize(&format!("{user}\u{2026}"), &tag_style)?;
        }
        let body = text::rasterize_wrapped(&message.text, &self.style, (wide - bar - pad * 2.0) as u32)?;

        let tag_h = (name.1 as f32).round();
        let tag_w = name.0 as f32 + pad * 1.6;
        // The box starts a little above the bottom of the tag.
        let top = (tag_h * 0.7).round();
        let height = top + body.1 as f32 + pad * 1.4;
        let mut out: Bitmap = (wide as u32, height.ceil() as u32, vec![0u8; wide as usize * height.ceil() as usize * 4]);

        let dark_text = !light(self.style.color);
        let (plate, edge) = if dark_text { ([255, 255, 255], [232, 226, 226]) } else { (DARK, [66, 59, 58]) };
        let (cx, cy, half_w, half_h) = (wide / 2.0, (top + height) / 2.0, wide / 2.0, (height - top) / 2.0);
        // Rounded, with the lower right corner cut off like the voice portraits.
        let shape = |x: f32, y: f32| {
            let corner = ((x - wide) + (y - height) + 18.0) * std::f32::consts::FRAC_1_SQRT_2;
            rounded(x, y, cx, cy, half_w, half_h, 12.0).max(corner)
        };
        let area = [0.0, top, wide, height];
        paint(&mut out, area, edge, 1.0, shape);
        paint(&mut out, area, plate, 1.0, |x, y| shape(x, y) + 2.0);
        paint(&mut out, [0.0, top, bar, height], bgr(color), 1.0, shape);
        over(&mut out, &body, (bar + pad) as i32, (top + pad * 0.8) as i32, 1.0);

        let (tx, ty) = (pad + tag_w / 2.0, tag_h / 2.0);
        paint(&mut out, [0.0, 0.0, pad + tag_w + tag_h, tag_h], bgr(color), 1.0, |x, y| rounded(x - (ty - y) * 0.21, y, tx, ty, tag_w / 2.0, tag_h / 2.0, 3.0));
        over(&mut out, &name, (tx - name.0 as f32 / 2.0).round() as i32, 0, 1.0);
        if let Some((label, color)) = role {
            let (w, h) = (label.0 as f32 + pad, label.1 as f32);
            let left = pad + tag_w + tag_h * 0.25;
            let (cx, cy) = (left + w / 2.0, tag_h / 2.0);
            paint(&mut out, [left, cy - h / 2.0, left + w, cy + h / 2.0], bgr(color), 1.0, |x, y| rounded(x, y, cx, cy, w / 2.0, h / 2.0, 6.0));
            over(&mut out, &label, (cx - label.0 as f32 / 2.0).round() as i32, (cy - h / 2.0).round() as i32, 1.0);
        }
        Ok(out)
    }

    /// How visible a message of this age is, 0 to 1.
    fn strength(&self, age: f32) -> f32 {
        if self.hide_after == 0 { 1.0 } else { (1.0 - (age - self.hide_after as f32) / LEAVE).clamp(0.0, 1.0) }
    }

    /// Whether the box has no message to draw: none, or all of them had their time.
    pub fn nothing_to_show(&self, messages: &[ChatMessage]) -> bool {
        messages.iter().all(|m| self.strength(m.received.map_or(0.0, |at| at.elapsed().as_secs_f32())) <= 0.0)
    }

    /// Whether any message is sliding in or fading out.
    fn animating(&self) -> bool {
        let stays = self.hide_after as f32;
        self.cards.values().any(|c| {
            let age = c.born.elapsed().as_secs_f32();
            age < ENTER || (self.hide_after > 0 && (stays..stays + LEAVE).contains(&age))
        })
    }

    /// The new picture, or `None` while nothing changes.
    pub fn draw(&mut self, messages: &[ChatMessage]) -> Option<Vec<u8>> {
        let ids: Vec<u64> = messages.iter().map(|m| m.id).collect();
        let changed = self.shown.as_ref() != Some(&ids);
        let quiet = self.nothing_to_show(messages);
        let mut stirred = false;
        if let Some(bot) = &mut self.bot {
            let now = Instant::now();
            let newest = messages.last().map(|m| (m.id, m.received.unwrap_or(now)));
            let pose = bot.mood.step(now, newest, bot.idle.as_ref().map_or(0, |s| s.frames.len()));
            stirred = pose != bot.pose || quiet != bot.quiet;
            (bot.pose, bot.quiet) = (pose, quiet);
        }
        let animating = self.animating();
        // One more picture after an animation ends, to leave it at rest.
        if !changed && !animating && !self.moving && !stirred {
            return None;
        }
        if changed {
            self.cards.retain(|id, _| ids.contains(id));
            for m in messages {
                if !self.cards.contains_key(&m.id) {
                    if let Ok(picture) = self.card(m) {
                        // Counted from its arrival, so what was already there does not slide in again.
                        self.cards.insert(m.id, Card { picture, born: m.received.unwrap_or_else(Instant::now) });
                    }
                }
            }
        }
        self.moving = self.animating();
        self.shown = Some(ids);
        Some(self.compose(messages))
    }

    fn compose(&self, messages: &[ChatMessage]) -> Vec<u8> {
        let h = self.height as f32;
        let mut out: Bitmap = match &self.bot {
            Some(bot) => bot.backdrop.clone(),
            None => (self.width, self.height, vec![0u8; self.width as usize * self.height as usize * 4]),
        };
        let floor = self.bot.as_ref().map_or(h, |b| b.floor);
        let mut cursor = floor - MARGIN;
        for m in messages.iter().rev() {
            if cursor <= 0.0 {
                break;
            }
            let Some(card) = self.cards.get(&m.id) else { continue };
            let age = card.born.elapsed().as_secs_f32();
            // How much of its place it has taken: the older ones move up by that much.
            let grown = ease_out(age / ENTER);
            let top = cursor - card.picture.1 as f32 * grown;
            let x = MARGIN + (1.0 - grown) * SLIDE;
            over(&mut out, &card.picture, x.round() as i32, top.round() as i32, grown * self.strength(age));
            cursor -= (card.picture.1 as f32 + GAP) * grown;
        }
        // Messages leaving by the top fade out.
        let fade = (self.height / 10).max(1);
        for y in 0..fade.min(self.height) {
            for x in 0..self.width {
                let i = ((y * self.width + x) * 4 + 3) as usize;
                out.2[i] = (out.2[i] as u32 * y / fade) as u8;
            }
        }
        if let Some(bot) = &self.bot {
            if let Some(empty) = bot.empty.as_ref().filter(|_| bot.quiet) {
                over(&mut out, empty, 0, 0, 1.0);
            }
            let frame = match bot.pose {
                Pose::Rest => Some((&bot.react, 0, 0)),
                Pose::React { turn, lift } => Some((&bot.react, bot.gestures[turn % bot.gestures.len()], lift)),
                Pose::Idle(i) => bot.idle.as_ref().map(|s| (s, i, 0)),
            };
            if let Some((sheet, i, lift)) = frame {
                let raised = (bot.hop * lift as f32 / 100.0).round() as i32;
                over(&mut out, &sheet.frames[i], bot.at.0 - sheet.anchor.0 as i32, bot.at.1 - sheet.anchor.1 as i32 - raised, 1.0);
            }
        }
        out.2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_again_only_when_something_changes() {
        let mut chat = ChatBox::new(300, 200, TextStyle::default(), 0);
        assert!(chat.draw(&[]).expect("the first picture").iter().all(|b| *b == 0));
        assert!(chat.draw(&[]).is_none());
        let message = ChatMessage { id: 1, user: "Ana".into(), text: "hola".into(), ..Default::default() };
        assert!(chat.draw(std::slice::from_ref(&message)).is_some());
        assert!(chat.draw(std::slice::from_ref(&message)).is_some());
    }

    #[test]
    fn draws_the_character_in_the_corner_under_the_messages() {
        let path = std::env::temp_dir().join(format!("live-mascot-{}.png", std::process::id()));
        image::RgbaImage::from_fn(60, 60, |x, y| image::Rgba([0, 0, 200, if (10..50).contains(&x) && (10..50).contains(&y) { 255 } else { 0 }])).save(&path).unwrap();
        let settings = ChatMascot { reaction: path.to_string_lossy().into_owned(), idle: String::new(), idle_after: 60, gestures: Vec::new(), bubble: true };
        let mut chat = ChatBox::new(300, 400, TextStyle::default(), 0).with_mascot(&settings, None).unwrap();
        std::fs::remove_file(&path).unwrap();
        let picture = chat.draw(&[]).expect("the first picture");
        let pixel = |x: usize, y: usize| &picture[(y * 300 + x) * 4..][..4];
        // The character, red in BGRA.
        assert_eq!(pixel(251, 380), [200, 0, 0, 255]);
        // Nothing to the left of it, below the bubble.
        assert_eq!(pixel(20, 380)[3], 0);
        assert!(chat.draw(&[]).is_none());
    }
}
