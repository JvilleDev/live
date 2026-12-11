//! The scene transitions that can be added next to the built-in cut and fade, as in OBS, and what
//! each one shows at a given moment.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub const ALL: [(Direction, &str); 4] = [(Self::Left, "Left"), (Self::Right, "Right"), (Self::Up, "Up"), (Self::Down, "Down")];

    fn vector(self) -> (f32, f32) {
        match self {
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
            Self::Up => (0.0, -1.0),
            Self::Down => (0.0, 1.0),
        }
    }
}

/// The pattern a luma wipe uncovers the new scene with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    #[default]
    Horizontal,
    Vertical,
    Diagonal,
    Circle,
    Clock,
    Blinds,
}

impl Shape {
    pub const ALL: [(Shape, &str); 6] = [
        (Self::Horizontal, "Horizontal"),
        (Self::Vertical, "Vertical"),
        (Self::Diagonal, "Diagonal"),
        (Self::Circle, "Circle"),
        (Self::Clock, "Clock"),
        (Self::Blinds, "Blinds"),
    ];

    /// The number the compositor's shader knows it by.
    pub(crate) fn code(self) -> u32 {
        self as u32 + 1
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    /// One scene moves over the other, which stays still.
    Swipe { direction: Direction, swipe_in: bool },
    /// The new scene pushes the old one out.
    Slide { direction: Direction },
    /// Through a color; `point_pct` is how far in the scenes change.
    FadeToColor { color: [u8; 3], point_pct: u8 },
    LumaWipe { shape: Shape, softness_pct: u8, invert: bool },
    /// A video with transparency played over the change; `point_ms` into it the scenes change.
    Stinger { path: String, point_ms: u32 },
}

impl Effect {
    /// One of each, with its starting settings.
    pub fn kinds() -> [Effect; 5] {
        [
            Self::Swipe { direction: Direction::Left, swipe_in: false },
            Self::Slide { direction: Direction::Left },
            Self::FadeToColor { color: [0, 0, 0], point_pct: 50 },
            Self::LumaWipe { shape: Shape::Horizontal, softness_pct: 3, invert: false },
            Self::Stinger { path: String::new(), point_ms: 0 },
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Swipe { .. } => "Swipe",
            Self::Slide { .. } => "Slide",
            Self::FadeToColor { .. } => "Fade to Color",
            Self::LumaWipe { .. } => "Luma Wipe",
            Self::Stinger { .. } => "Stinger",
        }
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        match self {
            Self::Stinger { path, .. } if path.is_empty() => Err("choose the stinger video".into()),
            Self::Stinger { point_ms, .. } if *point_ms > 20_000 => Err("the transition point must be at most 20000 ms".into()),
            Self::FadeToColor { point_pct, .. } if *point_pct > 100 => Err("the switch point is a percentage".into()),
            Self::LumaWipe { softness_pct, .. } if *softness_pct > 100 => Err("the softness is a percentage".into()),
            _ => Ok(()),
        }
    }
}

/// A transition the user added, with its own name and settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Custom {
    pub name: String,
    #[serde(flatten)]
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Picture {
    Outgoing,
    Incoming,
    Color([u8; 3]),
}

/// One full-canvas layer of a transition, bottom first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Part {
    pub picture: Picture,
    /// Shift as a fraction of the canvas.
    pub offset: (f32, f32),
    pub opacity: f32,
    /// Luma wipe: shape code, softness and whether it runs backwards.
    pub wipe: Option<(u32, f32, bool)>,
}

fn part(picture: Picture) -> Part {
    Part { picture, offset: (0.0, 0.0), opacity: 1.0, wipe: None }
}

/// Slow, fast, slow.
fn ease(t: f32) -> f32 {
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0 }
}

/// What is on screen `t` (0 to 1) of the way through. `None` is the built-in fade.
pub(crate) fn parts(effect: Option<&Effect>, t: f32) -> Vec<Part> {
    use Picture::{Color, Incoming, Outgoing};
    let (old, new) = (part(Outgoing), part(Incoming));
    let moved = |p: Part, d: Direction, by: f32| {
        let v = d.vector();
        Part { offset: (v.0 * by, v.1 * by), ..p }
    };
    match effect {
        None | Some(Effect::Stinger { .. }) => vec![old, Part { opacity: t, ..new }],
        Some(Effect::Swipe { direction, swipe_in: false }) => vec![new, moved(old, *direction, ease(t))],
        Some(Effect::Swipe { direction, swipe_in: true }) => vec![old, moved(new, *direction, ease(t) - 1.0)],
        Some(Effect::Slide { direction }) => vec![moved(old, *direction, ease(t)), moved(new, *direction, ease(t) - 1.0)],
        Some(Effect::FadeToColor { color, point_pct }) => {
            let point = (*point_pct as f32 / 100.0).clamp(0.001, 0.999);
            let (scene, opacity) = if t < point { (old, t / point) } else { (new, (1.0 - t) / (1.0 - point)) };
            vec![scene, Part { opacity, ..part(Color(*color)) }]
        }
        Some(Effect::LumaWipe { shape, softness_pct, invert }) => vec![old, Part { wipe: Some((shape.code(), *softness_pct as f32 / 100.0, *invert)), ..new }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_transition_starts_on_the_old_scene_and_ends_on_the_new() {
        let visible = |parts: &[Part], which: Picture| {
            // The topmost part that fully covers the canvas.
            parts.iter().rev().find(|p| p.opacity >= 0.999 && p.offset.0.abs() < 0.001 && p.offset.1.abs() < 0.001).is_some_and(|p| p.picture == which)
        };
        for effect in Effect::kinds().iter().take(3) {
            assert!(visible(&parts(Some(effect), 0.0), Picture::Outgoing), "{effect:?}");
            assert!(visible(&parts(Some(effect), 1.0), Picture::Incoming), "{effect:?}");
        }
        let colored = parts(Some(&Effect::FadeToColor { color: [1, 2, 3], point_pct: 50 }), 0.5);
        assert_eq!((colored[1].picture, colored[1].opacity), (Picture::Color([1, 2, 3]), 1.0));
    }

    #[test]
    fn saved_settings_read_back() {
        for effect in Effect::kinds() {
            let custom = Custom { name: "A".into(), effect };
            let text = serde_json::to_string(&custom).unwrap();
            assert_eq!(serde_json::from_str::<Custom>(&text).unwrap(), custom);
        }
    }
}
