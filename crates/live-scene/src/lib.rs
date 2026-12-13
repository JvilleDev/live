//! Scene graph and source model (pure data; no GPU or OS dependencies).
//!
//! Sources (shared resources) are separated from scene items (placements of a source in a
//! scene), so one capture or image can appear in many scenes without duplicate pipelines.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

pub type SourceId = Uuid;
pub type SceneId = Uuid;
pub type ItemId = Uuid;

impl SourceKind {
    /// An avatar with just the two required pictures.
    pub fn avatar(idle: String, talking: String, threshold_db: f32) -> Self {
        Self::Avatar { idle, talking, threshold_db, blink: String::new(), mouths: Vec::new(), talking_blinks: Vec::new(), happy: String::new(), motion: default_motion(), microphone: None }
    }

    /// A phone camera with a new, unguessable link.
    pub fn external_cam() -> Self {
        // Short enough to type on a phone, with 60 random bits.
        let mut token = Uuid::new_v4().simple().to_string();
        token.truncate(16);
        Self::ExternalCam { token, tune: CameraTune::default() }
    }

    /// A chat box with the default size and style.
    /// Follows, subscriptions, raids and cheers, shown one at a time.
    pub fn alerts() -> Self {
        Self::Alerts { width: 920, height: 300, style: TextStyle { size: 56, weight: 800, ..Default::default() }, look: AlertLook::default() }
    }

    pub fn discord_voice() -> Self {
        Self::DiscordVoice { width: default_voice_width(), height: default_voice_height(), style: default_voice_style() }
    }

    /// The number of people watching.
    pub fn viewers() -> Self {
        Self::TwitchViewers { width: default_viewers_width(), height: default_viewers_height(), style: default_viewers_style(), hide_empty: false }
    }

    pub fn chat() -> Self {
        Self::TwitchChat { width: default_chat_width(), height: default_chat_height(), style: default_chat_style(), empty_image: String::new(), hide_after: 0 }
    }

    /// The text style of the kinds that draw text.
    pub fn text_style(&self) -> Option<&TextStyle> {
        match self {
            Self::Text { style, .. } | Self::TwitchChat { style, .. } | Self::Alerts { style, .. } | Self::TwitchViewers { style, .. } | Self::DiscordVoice { style, .. } => Some(style),
            Self::Countdown(c) => Some(&c.style),
            _ => None,
        }
    }
}

/// How text is drawn. `font` is an installed family name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    pub font: String,
    /// Line height in canvas pixels.
    pub size: u32,
    /// 100 (thin) to 900 (black); 400 is regular, 700 bold.
    pub weight: u16,
    pub italic: bool,
    pub color: [u8; 3],
}

impl Default for TextStyle {
    fn default() -> Self {
        // Bundled with the app (`live_engine::fonts::TEXT`).
        Self { font: "Geologica Roman".into(), size: 96, weight: 600, italic: false, color: [255, 255, 255] }
    }
}

/// How a phone camera is set from this computer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CameraTune {
    /// The selfie camera instead of the back one.
    pub front: bool,
    /// Camera controls set by hand (zoom, exposure…); the others stay automatic.
    pub settings: BTreeMap<String, f64>,
    /// Picture adjustments made on this computer, each -100..=100.
    pub brightness: i16,
    pub contrast: i16,
    pub saturation: i16,
}

/// A countdown for `seconds`, or until `until` (hour, minute) when set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Countdown {
    pub seconds: u32,
    pub until: Option<(u8, u8)>,
    /// `%mm:%ss` style; empty chooses automatically.
    pub format: String,
    /// Shown at zero; empty shows the zero time.
    pub end_text: String,
    /// Scene to switch to at zero.
    pub next_scene: Option<SceneId>,
    pub style: TextStyle,
}

impl Default for Countdown {
    fn default() -> Self {
        Self { seconds: 600, until: None, format: String::new(), end_text: String::new(), next_scene: None, style: TextStyle::default() }
    }
}

/// The pictures and sound of the alerts. All optional: an alert without a picture is plain text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertLook {
    pub follow: String,
    pub subscribe: String,
    pub bits: String,
    pub raid: String,
    pub sound: String,
    /// How long each alert stays.
    pub seconds: u32,
    /// Where the name starts on a picture, and where its middle is, in percent.
    pub name_x: u8,
    pub name_y: u8,
}

impl Default for AlertLook {
    fn default() -> Self {
        Self { follow: String::new(), subscribe: String::new(), bits: String::new(), raid: String::new(), sound: String::new(), seconds: 6, name_x: 9, name_y: 48 }
    }
}

fn default_voice_width() -> u32 {
    920
}
fn default_voice_height() -> u32 {
    140
}
fn default_voice_style() -> TextStyle {
    TextStyle { size: 28, weight: 800, italic: true, ..Default::default() }
}
fn default_viewers_width() -> u32 {
    240
}
fn default_viewers_height() -> u32 {
    80
}
fn default_viewers_style() -> TextStyle {
    TextStyle { size: 64, weight: 800, ..Default::default() }
}

fn default_motion() -> u16 {
    100
}

fn default_chat_width() -> u32 {
    800
}
fn default_chat_height() -> u32 {
    1080
}
fn default_chat_style() -> TextStyle {
    TextStyle { size: 36, ..Default::default() }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceKind {
    WindowCapture { title: String, class: String, exe: String },
    MonitorCapture { index: u32 },
    Image { path: String },
    /// Solid color, `[r, g, b, a]`.
    Color { rgba: Vec<u8> },
    Video { path: String, looping: bool },
    /// A webcam or capture card, by DirectShow name.
    Camera { device: String },
    /// A phone's camera, received over the local network. `token` is the secret part of the link
    /// the phone opens.
    ExternalCam {
        token: String,
        #[serde(default)]
        tune: CameraTune,
    },
    /// Pictures shown one after another.
    Slideshow { files: Vec<String>, seconds: u32 },
    Text {
        text: String,
        #[serde(default)]
        style: TextStyle,
    },
    Countdown(Countdown),
    /// A web page drawn as a picture (widgets, overlays). The address may carry a secret token.
    Browser {
        url: String,
        width: u32,
        height: u32,
        #[serde(default)]
        css: String,
    },
    MusicPlaylist { files: Vec<String> },
    /// A microphone or other recording device; an empty id follows the Windows default.
    AudioInput {
        #[serde(default)]
        device: String,
    },
    /// Everything the computer plays, except programs that have an `AppAudio` source.
    AudioOutput {
        #[serde(default)]
        device: String,
    },
    /// The sound of one program, by file name (`web` stands for the web widgets).
    AppAudio { exe: String },
    /// A scene embedded as a source. Cycles are rejected by `SceneCollection::add_nested_scene`.
    NestedScene { scene: SceneId },
    /// PNG-Tuber: one image while silent, another while the microphone is above the threshold.
    /// Only `idle` and `talking` are required; each extra picture adds an animation.
    Avatar {
        idle: String,
        talking: String,
        threshold_db: f32,
        /// WASAPI endpoint ID. Old scenes without a choice use their existing mixer input.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        microphone: Option<String>,
        /// Eyes closed, mouth closed.
        #[serde(default)]
        blink: String,
        /// More mouth shapes besides `talking`.
        #[serde(default)]
        mouths: Vec<String>,
        /// Eyes closed with each mouth, in the order `talking`, then `mouths`.
        #[serde(default)]
        talking_blinks: Vec<String>,
        /// A smile shown now and then.
        #[serde(default)]
        happy: String,
        /// Percent of the normal movement; 0 keeps the picture still.
        #[serde(default = "default_motion")]
        motion: u16,
    },
    /// Local captions from a specific microphone, optionally placed above an avatar.
    LiveCaptions {
        microphone: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar: Option<SourceId>,
    },
    /// Who is in the user's Discord voice channel, side by side.
    DiscordVoice {
        #[serde(default = "default_voice_width")]
        width: u32,
        #[serde(default = "default_voice_height")]
        height: u32,
        #[serde(default = "default_voice_style")]
        style: TextStyle,
    },
    Alerts {
        width: u32,
        height: u32,
        #[serde(default)]
        style: TextStyle,
        #[serde(default)]
        look: AlertLook,
    },
    /// The chat of the configured channel in a box of `width` x `height`.
    TwitchChat {
        #[serde(default = "default_chat_width")]
        width: u32,
        #[serde(default = "default_chat_height")]
        height: u32,
        #[serde(default = "default_chat_style")]
        style: TextStyle,
        /// Shown while there are no messages.
        #[serde(default)]
        empty_image: String,
        /// Seconds a message stays on screen; 0 keeps it.
        #[serde(default)]
        hide_after: u32,
    },
    TwitchViewers {
        #[serde(default = "default_viewers_width")]
        width: u32,
        #[serde(default = "default_viewers_height")]
        height: u32,
        #[serde(default = "default_viewers_style")]
        style: TextStyle,
        /// Fade out while nobody is watching.
        #[serde(default)]
        hide_empty: bool,
    },
    TwitchAlerts,
}

impl SourceKind {
    /// Whether the source is only heard, never drawn.
    pub fn is_audio(&self) -> bool {
        matches!(self, Self::AudioInput { .. } | Self::AudioOutput { .. } | Self::AppAudio { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub id: SourceId,
    pub name: String,
    pub kind: SourceKind,
    /// Color of its row in the list of sources (RGB), to tell it apart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<[u8; 3]>,
    /// Applied in order, the first one first. They belong to the source, so every scene that shows
    /// it sees and hears the same.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<Filter>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub id: Uuid,
    pub enabled: bool,
    pub kind: FilterKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FilterKind {
    Gain { db: f32 },
    NoiseGate { threshold_db: f32 },
    Compressor { threshold_db: f32, ratio: f32 },
    Limiter { threshold_db: f32 },
    /// Brightness is added (-1..1); contrast and saturation multiply (0..2); opacity 0..1.
    ColorCorrection { brightness: f32, contrast: f32, saturation: f32, opacity: f32 },
    /// Makes one color transparent. Similarity is how far from it still goes; smoothness softens the edge.
    ChromaKey { color: [u8; 3], similarity: f32, smoothness: f32 },
}

impl FilterKind {
    /// What can be added to a sound, with its starting values.
    pub const AUDIO: [FilterKind; 4] = [
        Self::Gain { db: 0.0 },
        Self::NoiseGate { threshold_db: -45.0 },
        Self::Compressor { threshold_db: -18.0, ratio: 4.0 },
        Self::Limiter { threshold_db: -6.0 },
    ];
    /// What can be added to a picture.
    pub const VIDEO: [FilterKind; 2] = [
        Self::ColorCorrection { brightness: 0.0, contrast: 1.0, saturation: 1.0, opacity: 1.0 },
        Self::ChromaKey { color: [0, 255, 0], similarity: 0.4, smoothness: 0.08 },
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Gain { .. } => "Gain",
            Self::NoiseGate { .. } => "Noise gate",
            Self::Compressor { .. } => "Compressor",
            Self::Limiter { .. } => "Limiter",
            Self::ColorCorrection { .. } => "Color correction",
            Self::ChromaKey { .. } => "Chroma key",
        }
    }

    pub fn is_audio(self) -> bool {
        !matches!(self, Self::ColorCorrection { .. } | Self::ChromaKey { .. })
    }

    /// The same filter with every value inside its range.
    pub fn clamped(self) -> Self {
        let c = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo.max(0.0).min(hi) };
        match self {
            Self::Gain { db } => Self::Gain { db: c(db, -30.0, 30.0) },
            Self::NoiseGate { threshold_db } => Self::NoiseGate { threshold_db: c(threshold_db, -90.0, 0.0) },
            Self::Compressor { threshold_db, ratio } => Self::Compressor { threshold_db: c(threshold_db, -60.0, 0.0), ratio: c(ratio, 1.0, 20.0) },
            Self::Limiter { threshold_db } => Self::Limiter { threshold_db: c(threshold_db, -30.0, 0.0) },
            Self::ColorCorrection { brightness, contrast, saturation, opacity } => {
                Self::ColorCorrection { brightness: c(brightness, -1.0, 1.0), contrast: c(contrast, 0.0, 2.0), saturation: c(saturation, 0.0, 2.0), opacity: c(opacity, 0.0, 1.0) }
            }
            Self::ChromaKey { color, similarity, smoothness } => Self::ChromaKey { color, similarity: c(similarity, 0.01, 1.0), smoothness: c(smoothness, 0.001, 0.5) },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Default for Crop {
    fn default() -> Self {
        Self { left: 0, top: 0, right: 0, bottom: 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub x: f32,
    pub y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    /// Degrees, clockwise.
    pub rotation: f32,
    pub crop: Crop,
    pub opacity: f32,
    /// Explicit size in canvas pixels. `None` fits the source to the canvas (then applies scale).
    #[serde(default)]
    pub size: Option<(f32, f32)>,
    /// With `size == None`: draw at the source's own pixel size times scale (OBS semantics)
    /// instead of fitting it to the canvas.
    #[serde(default)]
    pub native_scale: bool,
    /// Normalised transform origin in [0,1]; (0,0) = top-left.
    pub origin: (f32, f32),
}

impl Default for Transform {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, scale_x: 1.0, scale_y: 1.0, rotation: 0.0, crop: Crop::default(), opacity: 1.0, size: None, native_scale: false, origin: (0.0, 0.0) }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneItem {
    pub id: ItemId,
    pub source: SourceId,
    pub visible: bool,
    pub locked: bool,
    pub transform: Transform,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub id: SceneId,
    pub name: String,
    /// Bottom-to-top draw order.
    pub items: Vec<SceneItem>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SceneError {
    #[error("unknown scene {0}")]
    UnknownScene(SceneId),
    #[error("unknown source {0}")]
    UnknownSource(SourceId),
    #[error("adding this nested scene would create a cycle")]
    Cycle,
}

pub const COLLECTION_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneCollection {
    pub format_version: u32,
    pub name: String,
    pub sources: HashMap<SourceId, Source>,
    pub scenes: Vec<Scene>,
}

impl SceneCollection {
    pub fn new(name: impl Into<String>) -> Self {
        Self { format_version: COLLECTION_FORMAT_VERSION, name: name.into(), sources: HashMap::new(), scenes: vec![] }
    }

    pub fn add_scene(&mut self, name: impl Into<String>) -> SceneId {
        let id = Uuid::new_v4();
        self.scenes.push(Scene { id, name: name.into(), items: vec![] });
        id
    }

    pub fn add_source(&mut self, name: impl Into<String>, kind: SourceKind) -> SourceId {
        let id = Uuid::new_v4();
        self.sources.insert(id, Source { id, name: name.into(), kind, color: None, filters: Vec::new() });
        id
    }

    fn scene(&self, id: SceneId) -> Result<&Scene, SceneError> {
        self.scenes.iter().find(|s| s.id == id).ok_or(SceneError::UnknownScene(id))
    }

    /// Place an existing (possibly shared) source on top of `scene`.
    pub fn add_item(&mut self, scene: SceneId, source: SourceId) -> Result<ItemId, SceneError> {
        if !self.sources.contains_key(&source) {
            return Err(SceneError::UnknownSource(source));
        }
        if let SourceKind::NestedScene { scene: inner } = self.sources[&source].kind {
            if self.reaches(inner, scene)? {
                return Err(SceneError::Cycle);
            }
        }
        let s = self.scenes.iter_mut().find(|s| s.id == scene).ok_or(SceneError::UnknownScene(scene))?;
        let id = Uuid::new_v4();
        let native_scale = matches!(self.sources[&source].kind, SourceKind::LiveCaptions { .. });
        s.items.push(SceneItem { id, source, visible: true, locked: false, transform: Transform { native_scale, ..Transform::default() } });
        Ok(id)
    }

    /// Create a nested-scene source for `inner` and place it in `outer`, rejecting cycles.
    pub fn add_nested_scene(&mut self, outer: SceneId, inner: SceneId) -> Result<ItemId, SceneError> {
        self.scene(inner)?;
        self.scene(outer)?;
        if outer == inner || self.reaches(inner, outer)? {
            return Err(SceneError::Cycle);
        }
        let name = self.scene(inner)?.name.clone();
        let src = self.add_source(name, SourceKind::NestedScene { scene: inner });
        self.add_item(outer, src)
    }

    /// True if `target` is reachable from `from` (inclusive) via nested-scene items.
    fn reaches(&self, from: SceneId, target: SceneId) -> Result<bool, SceneError> {
        let mut seen = HashSet::new();
        let mut stack = vec![from];
        while let Some(cur) = stack.pop() {
            if cur == target {
                return Ok(true);
            }
            if !seen.insert(cur) {
                continue;
            }
            for item in &self.scene(cur)?.items {
                if let Some(Source { kind: SourceKind::NestedScene { scene }, .. }) = self.sources.get(&item.source) {
                    stack.push(*scene);
                }
            }
        }
        Ok(false)
    }

    /// Move an item within its scene's draw order (drag-and-drop reorder).
    pub fn move_item(&mut self, scene: SceneId, from: usize, to: usize) -> Result<(), SceneError> {
        let s = self.scenes.iter_mut().find(|s| s.id == scene).ok_or(SceneError::UnknownScene(scene))?;
        if from < s.items.len() && to < s.items.len() {
            let it = s.items.remove(from);
            s.items.insert(to, it);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_source_in_two_scenes() {
        let mut c = SceneCollection::new("t");
        let a = c.add_scene("A");
        let b = c.add_scene("B");
        let src = c.add_source("mic", SourceKind::AudioInput { device: String::new() });
        c.add_item(a, src).unwrap();
        c.add_item(b, src).unwrap();
        assert_eq!(c.sources.len(), 1);
    }

    #[test]
    fn nested_cycles_rejected() {
        let mut c = SceneCollection::new("t");
        let a = c.add_scene("A");
        let b = c.add_scene("B");
        let d = c.add_scene("C");
        c.add_nested_scene(a, b).unwrap();
        c.add_nested_scene(b, d).unwrap();
        assert_eq!(c.add_nested_scene(d, a), Err(SceneError::Cycle));
        assert_eq!(c.add_nested_scene(a, a), Err(SceneError::Cycle));
    }

    #[test]
    fn reorder_and_roundtrip() {
        let mut c = SceneCollection::new("t");
        let s = c.add_scene("S");
        let x = c.add_source("x", SourceKind::Text { text: "hi".into(), style: TextStyle::default() });
        let y = c.add_source("y", SourceKind::Image { path: "a.png".into() });
        c.add_item(s, x).unwrap();
        c.add_item(s, y).unwrap();
        c.move_item(s, 0, 1).unwrap();
        assert_eq!(c.scenes[0].items[0].source, y);
        let json = serde_json::to_string(&c).unwrap();
        let back: SceneCollection = serde_json::from_str(&json).unwrap();
        assert_eq!(back, c);
    }
}
