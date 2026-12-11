//! OBS-style "Add source" dialog: the source types on the left, the chosen type's settings on the
//! right. The same dialog is the "Properties" of an existing source.

use crate::modal::{self, Frame, Modal, Motion};
use crate::components::{self, LINE, chip, icon, list_row, primary_button};
use crate::panels::source_icon;
use gpui_kit::component::input::{Editor, EditorState, Input, InputState};
use gpui_kit::{AnyElement, App, Context,Div, Entity, Global, IntoElement, PathPromptOptions, Render, SharedString, Subscription, Window, div, prelude::*, px, rgb};
use live_engine::{
    Command, CountdownAction, Engine, WEB_AUDIO, channel_name,
    scene::{AlertLook, Countdown, SceneId, SourceId, SourceKind, TextStyle},
};
use std::sync::Arc;

/// Bumped by whoever wants the dialog open; `edit` names the source to change.
#[derive(Default)]
pub struct AddSourceRequest {
    serial: u64,
    edit: Option<SourceId>,
}
impl Global for AddSourceRequest {}

fn open_dialog(edit: Option<SourceId>, cx: &mut App) {
    let serial = cx.try_global::<AddSourceRequest>().map_or(0, |r| r.serial) + 1;
    cx.set_global(AddSourceRequest { serial, edit });
}

pub fn request(cx: &mut App) {
    open_dialog(None, cx);
}

/// Change the settings of an existing source (OBS's "Properties").
pub fn edit(source: SourceId, cx: &mut App) {
    open_dialog(Some(source), cx);
}

#[derive(Clone, Copy, PartialEq)]
enum Type {
    Window,
    Display,
    Image,
    Video,
    Camera,
    Slideshow,
    Music,
    Mic,
    Desktop,
    App,
    Text,
    Countdown,
    Avatar,
    Chat,
    Alerts,
    Viewers,
    Voice,
    Browser,
    Color,
    Scene,
}

impl Type {
    const ALL: [Type; 20] = [Self::Mic, Self::Desktop, Self::App, Self::Browser, Self::Window, Self::Display, Self::Camera, Self::Image, Self::Slideshow, Self::Video, Self::Music, Self::Text, Self::Countdown, Self::Avatar, Self::Chat, Self::Alerts, Self::Viewers, Self::Voice, Self::Color, Self::Scene];

    fn title(self) -> &'static str {
        match self {
            Self::Window => "Window / Game Capture",
            Self::Camera => "Camera",
            Self::Slideshow => "Image Slideshow",
            Self::Music => "Music Playlist",
            Self::Mic => "Microphone",
            Self::Desktop => "Desktop Audio",
            Self::App => "Application Audio",
            Self::Display => "Display Capture",
            Self::Image => "Image",
            Self::Video => "Video",
            Self::Text => "Text",
            Self::Countdown => "Countdown",
            Self::Avatar => "Avatar",
            Self::Chat => "Twitch Chat",
            Self::Alerts => "Twitch Alerts",
            Self::Viewers => "Twitch Viewers",
            Self::Voice => "Discord Voice",
            Self::Browser => "Browser (web widget)",
            Self::Color => "Color Source",
            Self::Scene => "Scene",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Window => "app-window",
            Self::Camera => "camera",
            Self::Slideshow => "images",
            Self::Music => "music",
            Self::Mic => "mic",
            Self::Desktop => "volume-2",
            Self::App => "audio-lines",
            Self::Display => "monitor",
            Self::Image => "image",
            Self::Video => "film",
            Self::Text => "type",
            Self::Countdown => "timer",
            Self::Avatar => "user-round",
            Self::Chat => "message-square",
            Self::Alerts => "bell",
            Self::Viewers => "eye",
            Self::Voice => "headphones",
            Self::Browser => "globe",
            Self::Color => "palette",
            Self::Scene => "clapperboard",
        }
    }

    fn matches(self, kind: &SourceKind) -> bool {
        self.icon() == source_icon(kind)
    }
}

const COLORS: [(&str, u32); 5] = [("Black", 0x000000), ("Dark gray", 0x18191b), ("Red", 0xe5484d), ("Green screen", 0x00ff00), ("White", 0xffffff)];
const WEIGHTS: [(&str, u16); 4] = [("Light", 300), ("Regular", 400), ("Bold", 700), ("Black", 900)];
const TEXT_COLORS: [u32; 6] = [0xffffff, 0x000000, 0xe5484d, 0xffd166, 0x3fb950, 0x4ea1ff];
/// Font rows shown at once; typing in the filter narrows the list.
const FONT_ROWS: usize = 40;
const SLIDE_SECONDS: [u32; 4] = [5, 8, 15, 30];
const ALERT_SECONDS: [u32; 4] = [4, 6, 8, 10];
/// How long a chat message can stay on screen.
const CHAT_SECONDS: [(&str, u32); 6] = [("Never", 0), ("10 s", 10), ("20 s", 20), ("30 s", 30), ("1 min", 60), ("2 min", 120)];
/// Common widget sizes.
const PAGE_SIZES: [(u32, u32); 5] = [(800, 600), (1920, 600), (800, 1080), (500, 500), (1920, 1080)];

/// Which file field a "Browse" button fills.
#[derive(Clone, Copy)]
enum Slot {
    Main,
    Talking,
    Blink,
    Happy,
    Follow,
    Subscribe,
    Bits,
    Raid,
    Sound,
    Empty,
}

/// Which list of files a multiple choice fills.
#[derive(Clone, Copy)]
enum Many {
    Files,
    Mouths,
    MouthBlinks,
}

pub struct AddSourceDialog {
    engine: Arc<Engine>,
    fade: Motion,
    /// Width and height of a web page.
    page: Option<(Entity<InputState>, Entity<InputState>)>,
    /// A countdown's length or end time, as typed.
    time: Option<Entity<InputState>>,
    /// Whether the list of fonts is unfolded.
    font_open: bool,
    /// Set on open or type change: text fields must be refilled (needs a `Window`, so done in render).
    refill: bool,
    kind: Type,
    name: Option<Entity<InputState>>,
    /// Text content or chat channel, depending on the type.
    value: Option<Entity<InputState>>,
    /// Web address, hidden as typed because widget addresses carry a secret token.
    address: Option<Entity<InputState>>,
    windows: Vec<live_capture::WindowInfo>,
    monitors: Vec<live_capture::MonitorInfo>,
    /// Selected row in the window, display or scene list.
    selected: Option<usize>,
    path: Option<String>,
    talking: Option<String>,
    /// Files of a slideshow or playlist, and the cameras found.
    files: Vec<String>,
    cameras: Vec<String>,
    /// The avatar's optional pictures and behaviour.
    blink: Option<String>,
    happy: Option<String>,
    mouths: Vec<String>,
    mouth_blinks: Vec<String>,
    threshold: f32,
    motion: u16,
    /// The alerts' pictures and sound, and the chat's picture while empty.
    look: AlertLook,
    empty_image: String,
    /// Seconds a chat message stays; 0 keeps it.
    hide_after: u32,
    /// Custom style sheet of a web page.
    css: Option<Entity<EditorState>>,
    looping: bool,
    /// Whether the viewer count fades out while nobody is watching.
    hide_empty: bool,
    /// Recording or playback devices, and programs, offered by the audio types.
    devices: Vec<live_engine::AudioDevice>,
    apps: Vec<String>,
    /// Whether adding a window capture also adds its program's sound.
    own_audio: bool,
    /// Selected preset (color, countdown length or avatar threshold).
    preset: usize,
    /// Font settings for the types that draw text.
    style: TextStyle,
    fonts: Vec<String>,
    font_filter: Option<Entity<InputState>>,
    editing: Option<SourceId>,
    /// Countdown settings other than the style and end text.
    countdown: Countdown,
    error: Option<String>,
    _watch: Subscription,
}

impl AddSourceDialog {
    pub fn new(engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_global::<AddSourceRequest>(|this, cx| {
            this.fade.show();
            this.fonts = live_engine::font_families();
            match cx.global::<AddSourceRequest>().edit {
                Some(source) => this.load(source),
                None => {
                    this.editing = None;
                    this.select(Type::Window);
                }
            }
            cx.notify();
        });
        // The avatar's settings show the microphone level as it is now.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                let alive = this.update(cx, |this, cx| {
                    if this.fade.visible() && matches!(this.kind, Type::Avatar | Type::Countdown) {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            engine,
            fade: Motion::default(),
            page: None,
            time: None,
            font_open: false,
            refill: false,
            kind: Type::Window,
            name: None,
            value: None,
            address: None,
            windows: vec![],
            monitors: vec![],
            selected: None,
            path: None,
            talking: None,
            files: vec![],
            cameras: vec![],
            blink: None,
            happy: None,
            mouths: vec![],
            mouth_blinks: vec![],
            threshold: -35.0,
            motion: 100,
            look: AlertLook::default(),
            empty_image: String::new(),
            hide_after: 0,
            css: None,
            looping: true,
            hide_empty: false,
            own_audio: false,
            devices: vec![],
            apps: vec![],
            preset: 0,
            style: TextStyle::default(),
            fonts: vec![],
            font_filter: None,
            editing: None,
            countdown: Countdown::default(),
            error: None,
            _watch: watch,
        }
    }

    fn select(&mut self, kind: Type) {
        self.kind = kind;
        self.own_audio = false;
        self.hide_empty = false;
        self.refill = true;
        self.font_open = false;
        self.selected = None;
        self.path = None;
        self.talking = None;
        self.files.clear();
        (self.blink, self.happy) = (None, None);
        self.mouths.clear();
        self.mouth_blinks.clear();
        (self.threshold, self.motion) = (-35.0, 100);
        self.error = None;
        self.look = AlertLook::default();
        self.empty_image.clear();
        self.hide_after = 0;
        let preset = match kind {
            Type::Chat => Some(SourceKind::chat()),
            Type::Alerts => Some(SourceKind::alerts()),
            Type::Viewers => Some(SourceKind::viewers()),
            Type::Voice => Some(SourceKind::discord_voice()),
            _ => None,
        };
        self.style = preset.as_ref().and_then(SourceKind::text_style).cloned().unwrap_or_default();
        self.preset = 0;
        self.countdown = Countdown::default();
        match kind {
            Type::Mic | Type::Desktop => {
                self.devices = live_engine::audio_devices(kind == Type::Mic);
                self.selected = Some(0);
            }
            Type::App => {
                self.apps = vec![WEB_AUDIO.to_string()];
                self.apps.extend(live_engine::playing_applications());
                // Discord only shows up as playing during a call, so it is always offered.
                if !self.apps.iter().any(|a| a.eq_ignore_ascii_case("Discord.exe")) {
                    self.apps.push("Discord.exe".into());
                }
            }
            Type::Camera => self.cameras = live_engine::cameras(),
            Type::Window => self.windows = live_capture::enumerate_windows().into_iter().filter(|w| !live_capture::is_noise(w)).collect(),
            Type::Display => {
                self.monitors = live_capture::enumerate_monitors();
                self.selected = (!self.monitors.is_empty()).then_some(0);
            }
            _ => {}
        }
    }

    /// Open on an existing source, with its current settings.
    fn load(&mut self, source: SourceId) {
        let Some(found) = self.engine.studio().collection.sources.get(&source).cloned() else {
            self.fade = Motion::default();
            return;
        };
        let Some(kind) = Type::ALL.into_iter().find(|t| t.matches(&found.kind)) else {
            self.fade = Motion::default();
            return;
        };
        self.select(kind);
        self.editing = Some(source);
        if let Some(style) = found.kind.text_style() {
            self.style = style.clone();
        }
        match found.kind {
            SourceKind::WindowCapture { title, exe, .. } => self.selected = self.windows.iter().position(|w| w.exe == exe && w.title == title),
            SourceKind::MonitorCapture { index } => self.selected = Some(index as usize),
            SourceKind::Camera { device } => self.selected = self.cameras.iter().position(|c| *c == device),
            SourceKind::Image { path } => self.path = Some(path),
            SourceKind::Video { path, looping } => (self.path, self.looping) = (Some(path), looping),
            SourceKind::Slideshow { files, seconds } => {
                self.files = files;
                self.preset = SLIDE_SECONDS.iter().position(|s| *s == seconds).unwrap_or(SLIDE_SECONDS.len());
            }
            SourceKind::MusicPlaylist { files } => self.files = files,
            // 0 is the Windows default; a device that is unplugged stays chosen.
            SourceKind::AudioInput { device } | SourceKind::AudioOutput { device } => {
                self.selected = if device.is_empty() { Some(0) } else { self.devices.iter().position(|d| d.id == device).map(|i| i + 1) };
            }
            SourceKind::AppAudio { exe } => {
                self.selected = self.apps.iter().position(|a| a.eq_ignore_ascii_case(&exe));
                if self.selected.is_none() {
                    self.selected = Some(self.apps.len());
                    self.apps.push(exe);
                }
            }
            SourceKind::Alerts { look, .. } => self.look = look,
            SourceKind::TwitchViewers { hide_empty, .. } => self.hide_empty = hide_empty,
            SourceKind::TwitchChat { empty_image, hide_after, .. } => (self.empty_image, self.hide_after) = (empty_image, hide_after),
            SourceKind::Countdown(spec) => self.countdown = spec,
            SourceKind::Color { rgba } => {
                let current = rgba.iter().take(3).fold(0u32, |v, c| v << 8 | *c as u32);
                self.preset = COLORS.iter().position(|c| c.1 == current).unwrap_or(COLORS.len());
            }
            SourceKind::Avatar { idle, talking, threshold_db, blink, mouths, talking_blinks, happy, motion } => {
                let some = |s: String| Some(s).filter(|s| !s.is_empty());
                (self.path, self.talking) = (Some(idle), Some(talking));
                (self.blink, self.happy) = (some(blink), some(happy));
                (self.mouths, self.mouth_blinks) = (mouths, talking_blinks);
                (self.threshold, self.motion) = (threshold_db, motion);
            }
            _ => {}
        }
    }

    /// The settings the edited source has now.
    fn current(&self) -> Option<SourceKind> {
        let id = self.editing?;
        self.engine.studio().collection.sources.get(&id).map(|s| s.kind.clone())
    }

    /// "Image", "Image 2", ...
    fn default_name(&self) -> String {
        let studio = self.engine.studio();
        let base = match self.kind {
            Type::Mic => "Mic",
            Type::Desktop => "Desktop",
            kind => kind.title(),
        };
        let taken = |n: &str| studio.collection.sources.values().any(|s| s.name == n);
        std::iter::once(base.to_string()).chain((2..).map(|i| format!("{base} {i}"))).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
    }

    /// Scenes that can be embedded in the active one.
    fn other_scenes(&self) -> Vec<(SceneId, String)> {
        let studio = self.engine.studio();
        studio.collection.scenes.iter().filter(|s| s.id != studio.active_scene).map(|s| (s.id, s.name.clone())).collect()
    }

    fn build(&self, value: &str, address: &str, page: Option<(u32, u32)>) -> Result<SourceKind, &'static str> {
        Ok(match self.kind {
            Type::Window => match self.selected.and_then(|i| self.windows.get(i)) {
                Some(w) => SourceKind::WindowCapture { title: w.title.clone(), class: w.class.clone(), exe: w.exe.clone() },
                // Editing a source whose window is closed keeps it.
                None => self.current().ok_or("Choose a window.")?,
            },
            Type::Display => SourceKind::MonitorCapture { index: self.selected.ok_or("Choose a display.")? as u32 },
            Type::Image => SourceKind::Image { path: self.path.clone().ok_or("Choose an image file.")? },
            Type::Video => SourceKind::Video { path: self.path.clone().ok_or("Choose a video file.")?, looping: self.looping },
            Type::Camera => match self.selected.and_then(|i| self.cameras.get(i)) {
                Some(device) => SourceKind::Camera { device: device.clone() },
                None => self.current().ok_or("Choose a camera.")?,
            },
            Type::Slideshow | Type::Music if self.files.is_empty() => return Err("Choose the files."),
            Type::Slideshow => {
                let kept = match self.current() {
                    Some(SourceKind::Slideshow { seconds, .. }) => seconds,
                    _ => SLIDE_SECONDS[0],
                };
                SourceKind::Slideshow { files: self.files.clone(), seconds: SLIDE_SECONDS.get(self.preset).copied().unwrap_or(kept) }
            }
            Type::Music => SourceKind::MusicPlaylist { files: self.files.clone() },
            Type::Mic | Type::Desktop => {
                let device = match self.selected {
                    Some(0) => Some(String::new()),
                    Some(i) => self.devices.get(i - 1).map(|d| d.id.clone()),
                    None => match self.current() {
                        Some(SourceKind::AudioInput { device } | SourceKind::AudioOutput { device }) => Some(device),
                        _ => None,
                    },
                };
                let device = device.ok_or("Choose a device.")?;
                if self.kind == Type::Mic { SourceKind::AudioInput { device } } else { SourceKind::AudioOutput { device } }
            }
            Type::App => SourceKind::AppAudio { exe: self.selected.and_then(|i| self.apps.get(i)).ok_or("Choose a program.")?.clone() },
            Type::Text => {
                if value.trim().is_empty() {
                    return Err("Write the text to show.");
                }
                SourceKind::Text { text: value.to_string(), style: self.style.clone() }
            }
            Type::Countdown => SourceKind::Countdown(Countdown { style: self.style.clone(), end_text: value.trim().to_string(), ..self.countdown.clone() }),
            Type::Avatar => SourceKind::Avatar {
                idle: self.path.clone().ok_or("Choose the silent image.")?,
                talking: self.talking.clone().ok_or("Choose the talking image.")?,
                threshold_db: self.threshold,
                blink: self.blink.clone().unwrap_or_default(),
                mouths: self.mouths.clone(),
                talking_blinks: self.mouth_blinks.clone(),
                happy: self.happy.clone().unwrap_or_default(),
                motion: self.motion,
            },
            Type::Chat => {
                // Editing keeps the size of the box (an imported chat has the widget's size).
                let current = self.editing.and_then(|id| self.engine.studio().collection.sources.get(&id).map(|s| s.kind.clone()));
                let mut kind = current.unwrap_or_else(SourceKind::chat);
                if let SourceKind::TwitchChat { width, height, style, empty_image, hide_after } = &mut kind {
                    *hide_after = self.hide_after;
                    *style = self.style.clone();
                    *empty_image = self.empty_image.clone();
                    // A new box takes the shape of its picture.
                    if let (None, Ok(size)) = (self.editing, image::image_dimensions(&self.empty_image)) {
                        (*width, *height) = size;
                    }
                }
                kind
            }
            Type::Alerts => {
                // Editing keeps the size of the box.
                let current = self.editing.and_then(|id| self.engine.studio().collection.sources.get(&id).map(|s| s.kind.clone()));
                let mut kind = current.unwrap_or_else(SourceKind::alerts);
                if let SourceKind::Alerts { width, height, style, look } = &mut kind {
                    *style = self.style.clone();
                    *look = self.look.clone();
                    if let (None, Ok(size)) = (self.editing, image::image_dimensions(&self.look.follow)) {
                        (*width, *height) = size;
                    }
                }
                kind
            }
            Type::Voice => {
                let mut kind = self.current().unwrap_or_else(SourceKind::discord_voice);
                if let SourceKind::DiscordVoice { style, .. } = &mut kind {
                    *style = self.style.clone();
                }
                kind
            }
            Type::Viewers => {
                let mut kind = self.current().unwrap_or_else(SourceKind::viewers);
                if let SourceKind::TwitchViewers { style, hide_empty, .. } = &mut kind {
                    *style = self.style.clone();
                    *hide_empty = self.hide_empty;
                }
                kind
            }
            Type::Browser => {
                // When editing, an empty address keeps the one the source has.
                let (mut url, mut css) = (String::new(), String::new());
                if let Some(SourceKind::Browser { url: u, css: c, .. }) = self.current() {
                    (url, css) = (u, c);
                }
                if !address.trim().is_empty() {
                    url = address.trim().to_string();
                }
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return Err("Paste the widget address (https://\u{2026}).");
                }
                let (width, height) = page.ok_or("Write the page width and height in pixels.")?;
                SourceKind::Browser { url, width, height, css }
            }
            Type::Color => match COLORS.get(self.preset) {
                Some((_, hex)) => {
                    let [_, r, g, b] = hex.to_be_bytes();
                    SourceKind::Color { rgba: vec![r, g, b, 255] }
                }
                // A color that is not one of the choices stays.
                None => self.current().ok_or("Choose a color.")?,
            },
            Type::Scene => SourceKind::NestedScene { scene: self.selected.and_then(|i| self.other_scenes().get(i).map(|s| s.0)).ok_or("Choose a scene.")? },
        })
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let read = |i: &Option<Entity<InputState>>| i.as_ref().map(|n| n.read(cx).value().to_string()).unwrap_or_default();
        let (name, value) = (read(&self.name).trim().to_string(), read(&self.value));
        let address = read(&self.address);
        let css = self.css.as_ref().map(|c| c.read(cx).value().to_string()).unwrap_or_default();
        let page = self.page.as_ref().and_then(|(w, h)| Some((w.read(cx).value().trim().parse().ok()?, h.read(cx).value().trim().parse().ok()?)));
        if self.kind == Type::Countdown {
            let typed = read(&self.time);
            let understood = match self.countdown.until {
                Some(_) => parse_clock(&typed).map(|t| self.countdown.until = Some(t)),
                None => parse_duration(&typed).map(|s| self.countdown.seconds = s),
            };
            if understood.is_none() {
                self.error = Some(if self.countdown.until.is_some() { "Write the time as 21:30." } else { "Write the length in minutes, or as 5:30." }.into());
                return cx.notify();
            }
        }
        let chat = self.kind == Type::Chat;
        let editing = self.editing;
        let own_audio = self.own_audio;
        let built = self.build(&value, &address, page).map(|mut kind| {
            if let SourceKind::Browser { css: own, .. } = &mut kind {
                *own = css;
            }
            kind
        });
        // A nested scene has nothing but its name to change.
        if let Some(id) = editing.filter(|_| self.kind == Type::Scene) {
            match self.engine.edit(|s| s.rename_source(id, &name)) {
                Ok(()) => self.dismiss(cx),
                Err(e) => self.error = Some(e),
            }
            return cx.notify();
        }
        let result = match built {
            _ if name.is_empty() => Err("Give the source a name.".to_string()),
            _ if chat && value.trim().is_empty() => Err("Write the channel name.".to_string()),
            Ok(kind) => self.engine.edit(|s| {
                if chat {
                    s.set_twitch_channel(&value)?;
                }
                let sound = match &kind {
                    SourceKind::WindowCapture { exe, .. } if own_audio && editing.is_none() => Some(exe.clone()),
                    _ => None,
                };
                // A program's sound is named after it unless a name was written.
                let name = match &kind {
                    SourceKind::AppAudio { exe } if editing.is_none() && name.starts_with(Type::App.title()) => channel_name(exe),
                    _ => name.clone(),
                };
                if let Some(exe) = sound {
                    // Already there is fine.
                    let _ = s.add_source(None, &channel_name(&exe), SourceKind::AppAudio { exe });
                }
                match editing {
                    Some(id) => {
                        s.update_source(id, kind)?;
                        s.rename_source(id, &name)
                    }
                    None => s.add_source(None, &name, kind).map(|_| ()),
                }
            }),
            Err(e) => Err(e.to_string()),
        };
        match result {
            Ok(()) => self.dismiss(cx),
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    /// Place a source that already exists (shared with other scenes) in the active scene.
    fn add_existing(&mut self, source: live_engine::scene::SourceId, cx: &mut Context<Self>) {
        let result = self.engine.edit(|s| s.add_existing(None, source).map(|_| ()));
        match result {
            Ok(()) => self.dismiss(cx),
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn browse_many(&mut self, into: Many, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    // By name, so that "a, b, c" files keep their order.
                    let mut chosen: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                    chosen.sort();
                    match into {
                        Many::Files => this.files = chosen,
                        Many::Mouths => this.mouths = chosen,
                        Many::MouthBlinks => this.mouth_blinks = chosen,
                    }
                    this.error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn browse(&mut self, slot: Slot, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    let path = paths.first().map(|p| p.to_string_lossy().into_owned());
                    match slot {
                        Slot::Main => this.path = path,
                        Slot::Talking => this.talking = path,
                        Slot::Blink => this.blink = path,
                        Slot::Happy => this.happy = path,
                        Slot::Follow => this.look.follow = path.unwrap_or_default(),
                        Slot::Subscribe => this.look.subscribe = path.unwrap_or_default(),
                        Slot::Bits => this.look.bits = path.unwrap_or_default(),
                        Slot::Raid => this.look.raid = path.unwrap_or_default(),
                        Slot::Sound => this.look.sound = path.unwrap_or_default(),
                        Slot::Empty => this.empty_image = path.unwrap_or_default(),
                    }
                    this.error = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// The chosen file (or what is expected), and the button to pick one.
    fn picker(&self, id: &'static str, chosen: Option<String>, hint: &'static str) -> (Div, gpui_kit::Stateful<Div>) {
        let empty = chosen.is_none();
        let text = div()
            .flex_1()
            .min_w(px(0.))
            .h(px(28.))
            .px(px(10.))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .rounded(px(6.))
            .bg(rgb(0x17181a))
            .text_color(rgb(if empty { components::MUTED } else { 0xe3e4e7 }))
            .child(chosen.unwrap_or_else(|| hint.to_string()));
        (div().flex().items_center().gap(px(6.)).child(text), chip(id, "Browse\u{2026}").h(px(28.)).rounded(px(6.)))
    }

    fn file_field(&self, id: &'static str, slot: Slot, hint: &'static str, cx: &mut Context<Self>) -> Div {
        let some = |s: &String| Some(s.clone()).filter(|s| !s.is_empty());
        let current = match slot {
            Slot::Main => self.path.clone(),
            Slot::Talking => self.talking.clone(),
            Slot::Blink => self.blink.clone(),
            Slot::Happy => self.happy.clone(),
            Slot::Follow => some(&self.look.follow),
            Slot::Subscribe => some(&self.look.subscribe),
            Slot::Bits => some(&self.look.bits),
            Slot::Raid => some(&self.look.raid),
            Slot::Sound => some(&self.look.sound),
            Slot::Empty => some(&self.empty_image),
        };
        let (row, button) = self.picker(id, current.as_deref().map(file_name), hint);
        row.child(button.on_click(cx.listener(move |this, _, _, cx| this.browse(slot, cx))))
    }

    fn files_field(&self, id: &'static str, into: Many, hint: &'static str, cx: &mut Context<Self>) -> Div {
        let files = match into {
            Many::Files => &self.files,
            Many::Mouths => &self.mouths,
            Many::MouthBlinks => &self.mouth_blinks,
        };
        let chosen = match files.len() {
            0 => None,
            1..=3 => Some(files.iter().map(|f| file_name(f)).collect::<Vec<_>>().join(", ")),
            n => Some(format!("{n} files")),
        };
        let (row, button) = self.picker(id, chosen, hint);
        row.child(button.on_click(cx.listener(move |this, _, _, cx| this.browse_many(into, cx))))
    }

    /// When the avatar counts as talking, and how much it moves.
    fn avatar_behavior(&self, cx: &mut Context<Self>) -> Div {
        let level = self.engine.snapshot().mic_db;
        let status = match level {
            Some(db) => format!("Mic now {db:.0} dB \u{00b7} {}", if db >= self.threshold { "talking" } else { "quiet" }),
            None => "Add a Microphone source for the avatar to hear you.".to_string(),
        };
        let nudge = |id: &'static str, glyph: &'static str, by: f32, cx: &mut Context<Self>| {
            components::step_button(id, glyph).on_click(cx.listener(move |this, _, _, cx| {
                this.threshold = (this.threshold + by).clamp(-80.0, -5.0);
                cx.notify();
            }))
        };
        let threshold = components::stepper(nudge("db-less", "minus", -3.0, cx), format!("{:.0} dB", self.threshold), nudge("db-more", "plus", 3.0, cx));
        let mut movement = components::segments();
        for (i, (label, strength)) in [("Still", 0), ("Soft", 50), ("Normal", 100), ("Lively", 170), ("Wild", 260)].into_iter().enumerate() {
            movement = movement.child(components::segment(("move", i), label, self.motion == strength).on_click(cx.listener(move |this, _, _, cx| {
                this.motion = strength;
                cx.notify();
            })));
        }
        components::section("Behavior")
            .child(components::row("Talks above", threshold))
            .child(components::row("", components::note(status)))
            .child(components::row("Movement", movement))
    }

    /// Pause, reset and adjust a countdown that is already running.
    fn countdown_running(&self, cx: &mut Context<Self>) -> Option<Div> {
        let source = self.editing?;
        let snap = self.engine.snapshot();
        let c = snap.countdowns.iter().find(|c| c.source == source)?;
        let actions = [
            (if c.running { "Pause" } else { "Resume" }, CountdownAction::Toggle),
            ("Reset", CountdownAction::Reset),
            ("\u{2212}1 min", CountdownAction::Add(-60)),
            ("+1 min", CountdownAction::Add(60)),
        ];
        let left = format_duration(c.seconds_left as u32);
        let mut row = div().flex().items_center().gap(px(4.)).child(components::heading(left).flex_1().text_size(px(22.)));
        for (i, (label, action)) in actions.into_iter().enumerate() {
            row = row.child(chip(("dlg-count", i), label).h(px(26.)).rounded(px(6.)).on_click(cx.listener(move |this, _, _, _| this.engine.send(Command::Countdown { source, action }))));
        }
        Some(components::section("Left right now").child(row))
    }

    /// Duration or time of day, and what happens at zero.
    fn countdown_timer(&self, end_text: &Entity<InputState>, cx: &mut Context<Self>) -> Div {
        let timed = self.countdown.until.is_some();
        let mut mode = components::segments();
        for (i, (label, until)) in [("A length of time", false), ("Until a time of day", true)].into_iter().enumerate() {
            mode = mode.child(components::segment(("cd-mode", i), label, timed == until).on_click(cx.listener(move |this, _, window, cx| {
                if this.countdown.until.is_some() != until {
                    this.countdown.until = until.then_some((20, 0));
                    let text = if until { "20:00".to_string() } else { format_duration(this.countdown.seconds) };
                    if let Some(time) = &this.time {
                        time.update(cx, |s, cx| s.set_value(text, window, cx));
                    }
                    cx.notify();
                }
            })));
        }
        let mut amount = div().flex().items_center().gap(px(8.));
        if let Some(time) = &self.time {
            amount = amount.child(div().w(px(110.)).child(Input::new(time)));
        }
        if timed {
            amount = amount.child(components::note("24-hour clock"));
        } else {
            for (i, minutes) in [5u32, 10, 15, 30].into_iter().enumerate() {
                amount = amount.child(chip(("cd-quick", i), format!("{minutes} min")).on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(time) = &this.time {
                        time.update(cx, |s, cx| s.set_value(format_duration(minutes * 60), window, cx));
                    }
                })));
            }
        }
        let scenes: Vec<(SceneId, String)> = self.engine.studio().collection.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
        let then = self.countdown.next_scene.and_then(|id| scenes.iter().find(|s| s.0 == id)).map_or("Stay on this scene".to_string(), |s| format!("Go to {}", s.1));
        let me = cx.entity().downgrade();
        let at_zero = crate::menu::dropdown(components::select("cd-next", then), move |_| {
            let choices = std::iter::once((None, "Stay on this scene".to_string())).chain(scenes.iter().map(|(id, name)| (Some(*id), format!("Go to {name}"))));
            choices
                .map(|(next, label)| {
                    let me = me.clone();
                    crate::menu::item(label, move |_, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.countdown.next_scene = next;
                            cx.notify();
                        });
                    })
                })
                .collect()
        });
        components::section("Timer")
            .child(components::row("Counts", mode))
            .child(components::row(if timed { "Ends at" } else { "Length" }, amount))
            .child(components::row("At zero", at_zero))
            .child(components::row("Then shows", Input::new(end_text)))
    }

    /// Font family (shown in its own face), size, weight, italic and color.
    fn text_style(&self, filter: &Entity<InputState>, cx: &mut Context<Self>) -> Div {
        let chosen = self.style.font.clone();
        let current = div().font_family(SharedString::from(chosen.clone())).child(chosen.clone());
        let font = components::select("dlg-font-box", current).on_click(cx.listener(|this, _, _, cx| {
            this.font_open = !this.font_open;
            cx.notify();
        }));
        let mut block = components::section("Style").child(components::row("Font", font));
        if self.font_open {
            let needle = filter.read(cx).value().to_lowercase();
            let mut list = div().id("dlg-fonts").h(px(160.)).overflow_y_scroll().flex().flex_col().rounded(px(6.)).bg(rgb(0x17181a));
            let matches = self.fonts.iter().filter(|f| f.to_lowercase().contains(&needle)).take(FONT_ROWS);
            for (i, name) in matches.enumerate() {
                let pick = name.clone();
                list = list.child(
                    list_row(("dlg-font", i), *name == chosen)
                        .flex_shrink_0()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.style.font = pick.clone();
                            this.font_open = false;
                            cx.notify();
                        }))
                        .child(div().font_family(SharedString::from(name.clone())).text_size(px(14.)).child(name.clone())),
                );
            }
            block = block.child(Input::new(filter)).child(list);
        }
        let resize = |id: &'static str, glyph: &'static str, by: i32, cx: &mut Context<Self>| {
            components::step_button(id, glyph).on_click(cx.listener(move |this, _, _, cx| {
                this.style.size = this.style.size.saturating_add_signed(by).clamp(8, 400);
                cx.notify();
            }))
        };
        let size = components::stepper(resize("size-less", "minus", -4, cx), format!("{} px", self.style.size), resize("size-more", "plus", 4, cx));
        let mut weights = components::segments();
        for (i, (label, weight)) in WEIGHTS.into_iter().enumerate() {
            weights = weights.child(components::segment(("weight", i), label, self.style.weight == weight).on_click(cx.listener(move |this, _, _, cx| {
                this.style.weight = weight;
                cx.notify();
            })));
        }
        let italic = components::switch("italic", self.style.italic).on_click(cx.listener(|this, _, _, cx| {
            this.style.italic = !this.style.italic;
            cx.notify();
        }));
        let [r, g, b] = self.style.color;
        let now = u32::from_be_bytes([0, r, g, b]);
        // A color that is not one of the usual ones is offered too.
        let colors = (!TEXT_COLORS.contains(&now)).then_some(now).into_iter().chain(TEXT_COLORS);
        let mut inks = div().flex().items_center().gap(px(6.));
        for (i, hex) in colors.enumerate() {
            let [_, r, g, b] = hex.to_be_bytes();
            inks = inks.child(components::swatch(("ink", i), hex, hex == now).on_click(cx.listener(move |this, _, _, cx| {
                this.style.color = [r, g, b];
                cx.notify();
            })));
        }
        block
            .child(components::row("Size", size))
            .child(components::row("Weight", weights))
            .child(components::row("Italic", div().flex().child(italic)))
            .child(components::row("Color", inks))
    }

    /// Selectable list used for windows, displays, cameras and scenes.
    fn choices(&self, rows: Vec<(String, String)>, empty: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div().id("dlg-list").h(px(240.)).overflow_y_scroll().flex().flex_col().rounded(px(6.)).bg(rgb(0x17181a));
        if rows.is_empty() {
            list = list.child(div().p(px(10.)).text_color(rgb(components::MUTED)).child(empty));
        }
        for (i, (label, detail)) in rows.into_iter().enumerate() {
            list = list.child(
                list_row(("dlg-choice", i), self.selected == Some(i))
                    .flex_shrink_0()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(i);
                        this.error = None;
                        cx.notify();
                    }))
                    .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(label))
                    .child(div().text_size(px(11.)).text_color(rgb(components::MUTED)).child(detail)),
            );
        }
        list.into_any_element()
    }

    /// The blocks of fields of the chosen type.
    fn settings(&self, value: &Entity<InputState>, filter: &Entity<InputState>, cx: &mut Context<Self>) -> Vec<Div> {
        match self.kind {
            Type::Window => {
                let rows = self.windows.iter().map(|w| (w.title.clone(), w.exe.clone())).collect();
                let own_audio = components::switch("dlg-own-audio", self.own_audio).on_click(cx.listener(|this, _, _, cx| {
                    this.own_audio = !this.own_audio;
                    cx.notify();
                }));
                let mut blocks = vec![components::section("Window").child(self.choices(rows, "No capturable windows are open.", cx))];
                if self.editing.is_none() {
                    blocks.push(
                        components::section("Sound")
                            .child(components::row("Add its sound", div().flex().child(own_audio)))
                            .child(components::note("Also adds an Application Audio source for this program to the scene.")),
                    );
                }
                blocks
            }
            Type::Mic | Type::Desktop => {
                let mut rows = vec![("Windows default".to_string(), String::new())];
                rows.extend(self.devices.iter().map(|d| (d.name.clone(), String::new())));
                let mut blocks = vec![components::section("Device").child(self.choices(rows, "No devices found.", cx))];
                if self.kind == Type::Desktop {
                    blocks.push(components::section("").child(components::note("Programs that have their own Application Audio source are left out, so nothing is heard twice.")));
                }
                blocks
            }
            Type::App => {
                let rows = self.apps.iter().map(|a| (channel_name(a), if a == WEB_AUDIO { String::new() } else { a.clone() })).collect();
                vec![components::section("Program").child(self.choices(rows, "No program is playing sound.", cx))]
            }
            Type::Display => {
                let rows = self.monitors.iter().enumerate().map(|(i, m)| (format!("Display {}", i + 1), format!("{}\u{00d7}{}", m.width, m.height))).collect();
                vec![components::section("Display").child(self.choices(rows, "No displays found.", cx))]
            }
            Type::Camera => {
                let rows = self.cameras.iter().map(|n| (n.clone(), String::new())).collect();
                vec![components::section("Camera").child(self.choices(rows, "No camera found (FFmpeg is needed).", cx))]
            }
            Type::Scene => {
                let rows = self.other_scenes().into_iter().map(|(_, n)| (n, String::new())).collect();
                vec![components::section("Scene").child(self.choices(rows, "Create a second scene first.", cx))]
            }
            Type::Image => vec![components::section("Picture").child(components::row("File", self.file_field("dlg-file", Slot::Main, "PNG, JPG or BMP", cx)))],
            Type::Video => {
                let looping = components::switch("dlg-loop", self.looping).on_click(cx.listener(|this, _, _, cx| {
                    this.looping = !this.looping;
                    cx.notify();
                }));
                vec![components::section("Video")
                    .child(components::row("File", self.file_field("dlg-file", Slot::Main, "WebM, MP4, MOV\u{2026}", cx)))
                    .child(components::row("Loop", div().flex().child(looping)))
                    .child(components::note("Decoded with FFmpeg. Its sound goes to the \"Media\" channel (viewers hear it, you do not)."))]
            }
            Type::Slideshow => {
                let mut times = components::segments();
                for (i, seconds) in SLIDE_SECONDS.into_iter().enumerate() {
                    times = times.child(components::segment(("slide", i), format!("{seconds} s"), self.preset == i).on_click(cx.listener(move |this, _, _, cx| {
                        this.preset = i;
                        cx.notify();
                    })));
                }
                vec![components::section("Slideshow")
                    .child(components::row("Pictures", self.files_field("dlg-slides", Many::Files, "PNG, JPG or BMP", cx)))
                    .child(components::row("Each one", times))]
            }
            Type::Music => vec![components::section("Playlist")
                .child(components::row("Songs", self.files_field("dlg-songs", Many::Files, "MP3, M4A, OGG, WAV\u{2026}", cx)))
                .child(components::note("Plays in order, over and over, while its scene is on screen. It goes to the \"Media\" channel (viewers hear it, you do not)."))],
            Type::Text => vec![components::section("Content").child(components::row("Text", Input::new(value))), self.text_style(filter, cx)],
            Type::Countdown => {
                let mut blocks: Vec<Div> = self.countdown_running(cx).into_iter().collect();
                blocks.push(self.countdown_timer(value, cx));
                blocks.push(self.text_style(filter, cx));
                blocks
            }
            Type::Avatar => vec![
                components::section("Pictures")
                    .child(components::row("Quiet", self.file_field("dlg-idle", Slot::Main, "Eyes open, mouth closed", cx)))
                    .child(components::row("Talking", self.file_field("dlg-talk", Slot::Talking, "Mouth open", cx)))
                    .child(components::row("More mouths", self.files_field("dlg-mouths", Many::Mouths, "Optional, alternate as you speak", cx)))
                    .child(components::row("Blink", self.file_field("dlg-blink", Slot::Blink, "Eyes closed", cx)))
                    .child(components::row("Talk blinks", self.files_field("dlg-mblinks", Many::MouthBlinks, "Optional, one per mouth", cx)))
                    .child(components::row("Smile", self.file_field("dlg-happy", Slot::Happy, "Optional, shown now and then", cx))),
                self.avatar_behavior(cx),
            ],
            Type::Chat => {
                let mut times = components::segments();
                for (i, (label, seconds)) in CHAT_SECONDS.into_iter().enumerate() {
                    times = times.child(components::segment(("chat-time", i), label, self.hide_after == seconds).on_click(cx.listener(move |this, _, _, cx| {
                        this.hide_after = seconds;
                        cx.notify();
                    })));
                }
                vec![
                    components::section("Chat")
                        .child(components::row("Channel", Input::new(value)))
                        .child(components::row("While empty", self.file_field("dlg-empty", Slot::Empty, "Optional picture", cx)))
                        .child(components::row("Hide after", times))
                        .child(components::note("Read-only, no sign-in needed. Hidden messages stay in the Chat panel.")),
                    self.text_style(filter, cx),
                ]
            }
            Type::Alerts => {
                let mut times = components::segments();
                for (i, seconds) in ALERT_SECONDS.into_iter().enumerate() {
                    times = times.child(components::segment(("alert-time", i), format!("{seconds} s"), self.look.seconds == seconds).on_click(cx.listener(move |this, _, _, cx| {
                        this.look.seconds = seconds;
                        cx.notify();
                    })));
                }
                vec![
                    components::section("Alerts")
                        .child(components::row("Follow", self.file_field("dlg-follow", Slot::Follow, "Optional picture", cx)))
                        .child(components::row("Subscription", self.file_field("dlg-sub", Slot::Subscribe, "Optional picture", cx)))
                        .child(components::row("Bits", self.file_field("dlg-bits", Slot::Bits, "Optional picture", cx)))
                        .child(components::row("Raid", self.file_field("dlg-raid", Slot::Raid, "Optional picture", cx)))
                        .child(components::row("Sound", self.file_field("dlg-sound", Slot::Sound, "Optional, MP3 or WAV", cx)))
                        .child(components::row("Each one", times))
                        .child(components::note("The name is written on the picture; without one, the alert is plain text. Connect Twitch in the Stream settings.")),
                    self.text_style(filter, cx),
                ]
            }
            Type::Voice => vec![
                components::section("Discord voice").child(components::note("Everyone in your voice channel, with who is speaking, muted or deafened. Connect Discord in the settings.")),
                self.text_style(filter, cx),
            ],
            Type::Viewers => {
                let hide = components::switch("dlg-hide-empty", self.hide_empty).on_click(cx.listener(|this, _, _, cx| {
                    this.hide_empty = !this.hide_empty;
                    cx.notify();
                }));
                vec![
                    components::section("Viewers")
                        .child(components::row("Hide at zero", div().flex().child(hide)))
                        .child(components::note("How many are watching, from your Twitch account. A dash while you are not live. \"Hide at zero\" fades it out while nobody is watching, also when you are not live.")),
                    self.text_style(filter, cx),
                ]
            }
            Type::Browser => {
                let help = if self.editing.is_some() { "Empty keeps the current one." } else { "From your widget's dashboard, e.g. Streamlabs." };
                let mut page = components::section("Page");
                if let Some(address) = &self.address {
                    page = page.child(components::row("Address", Input::new(address))).child(components::row("", components::note(format!("{help} Hidden because it carries a secret token."))));
                }
                if let Some((width, height)) = &self.page {
                    let me = cx.entity().downgrade();
                    let usual = crate::menu::dropdown(components::select("dlg-sizes", "Usual sizes"), move |_| {
                        PAGE_SIZES
                            .into_iter()
                            .map(|(w, h)| {
                                let me = me.clone();
                                crate::menu::item(format!("{w} \u{00d7} {h}"), move |window, cx| {
                                    let _ = me.update(cx, |this, cx| {
                                        if let Some((width, height)) = &this.page {
                                            width.update(cx, |s, cx| s.set_value(w.to_string(), window, cx));
                                            height.update(cx, |s, cx| s.set_value(h.to_string(), window, cx));
                                        }
                                    });
                                })
                            })
                            .collect()
                    });
                    let size = div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().w(px(76.)).child(Input::new(width)))
                        .child(components::note("\u{00d7}"))
                        .child(div().w(px(76.)).child(Input::new(height)))
                        .child(div().flex_1().child(usual));
                    page = page.child(components::row("Size", size));
                }
                let mut blocks = vec![page];
                if let Some(css) = &self.css {
                    blocks.push(components::section("Custom CSS").child(Editor::new(css).h(px(230.))));
                }
                blocks
            }
            Type::Color => {
                let mut colors = div().flex().items_center().gap(px(8.));
                for (i, (_, hex)) in COLORS.into_iter().enumerate() {
                    colors = colors.child(components::swatch(("dlg-color", i), hex, self.preset == i).on_click(cx.listener(move |this, _, _, cx| {
                        this.preset = i;
                        cx.notify();
                    })));
                }
                let name = COLORS.get(self.preset).map_or("Its own color", |c| c.0);
                vec![components::section("Color").child(components::row("Color", colors)).child(components::row("", components::note(name)))]
            }
        }
    }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path).to_string()
}

/// "5:00", or "1:00:00" from an hour up.
fn format_duration(seconds: u32) -> String {
    let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// "10" (minutes), "10:30" or "1:00:00", in seconds.
fn parse_duration(text: &str) -> Option<u32> {
    let parts: Vec<u32> = text.trim().split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    let seconds = match parts[..] {
        [m] => m.checked_mul(60)?,
        [m, s] if s < 60 => m.checked_mul(60)?.checked_add(s)?,
        [h, m, s] if m < 60 && s < 60 => h.checked_mul(3600)?.checked_add(m * 60 + s)?,
        _ => return None,
    };
    (1..=86_400).contains(&seconds).then_some(seconds)
}

/// "21:30" on a 24-hour clock.
fn parse_clock(text: &str) -> Option<(u8, u8)> {
    let (h, m) = text.trim().split_once(':')?;
    let (h, m): (u8, u8) = (h.trim().parse().ok()?, m.trim().parse().ok()?);
    (h < 24 && m < 60).then_some((h, m))
}

impl Modal for AddSourceDialog {
    fn motion(&mut self) -> &mut Motion {
        &mut self.fade
    }
}

impl Render for AddSourceDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.fade.visible() {
            return div().into_any_element();
        }
        let name = self.name.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx))).clone();
        let value = self.value.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx))).clone();
        let filter = self.font_filter.get_or_insert_with(|| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search fonts"));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            input
        });
        let filter = filter.clone();
        let address = self.address.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("https://\u{2026}"))).clone();
        let css = self.css.get_or_insert_with(|| cx.new(|cx| EditorState::new(window, cx).language("css").line_number(true).soft_wrap(true).folding(false))).clone();
        let page = self.page.get_or_insert_with(|| {
            let mut input = || {
                let input = cx.new(|cx| InputState::new(window, cx));
                // The shortcut that matches what is typed is marked.
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                input
            };
            (input(), input())
        });
        let (width, height_field) = page.clone();
        let time = self.time.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx))).clone();
        if std::mem::take(&mut self.refill) {
            let typed = match self.countdown.until {
                Some((h, m)) => format!("{h:02}:{m:02}"),
                None => format_duration(self.countdown.seconds),
            };
            time.update(cx, |s, cx| s.set_value(typed, window, cx));
            let (w, h) = match self.current() {
                Some(SourceKind::Browser { width, height, .. }) => (width, height),
                _ => PAGE_SIZES[0],
            };
            width.update(cx, |s, cx| s.set_value(w.to_string(), window, cx));
            height_field.update(cx, |s, cx| s.set_value(h.to_string(), window, cx));
            address.update(cx, |s, cx| s.set_value("", window, cx));
            let sheet = match self.current() {
                Some(SourceKind::Browser { css, .. }) => css,
                _ => String::new(),
            };
            css.update(cx, |s, cx| s.set_value(sheet, window, cx));
            let studio = self.engine.studio();
            let current = self.editing.and_then(|id| studio.collection.sources.get(&id));
            let default: SharedString = current.map(|s| s.name.clone()).unwrap_or_else(|| self.default_name()).into();
            name.update(cx, |s, cx| s.set_value(default, window, cx));
            let initial: SharedString = match (self.kind, current.map(|s| &s.kind)) {
                (Type::Chat, _) => studio.twitch_channel.clone().into(),
                (_, Some(SourceKind::Text { text, .. })) => text.clone().into(),
                (_, Some(SourceKind::Countdown(c))) => c.end_text.clone().into(),
                _ => "".into(),
            };
            value.update(cx, |s, cx| s.set_value(initial, window, cx));
            filter.update(cx, |s, cx| s.set_value("", window, cx));
        }

        let mut types = div().id("dlg-types").w(px(200.)).flex_shrink_0().overflow_y_scroll().flex().flex_col().border_r_1().border_color(rgb(LINE)).py(px(4.));
        let types_shown: &[Type] = if self.editing.is_some() { std::slice::from_ref(&self.kind) } else { &Type::ALL };
        for (i, kind) in types_shown.iter().copied().enumerate() {
            types = types.child(
                list_row(("dlg-type", i), self.kind == kind)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.editing.is_none() {
                            this.select(kind);
                            cx.notify();
                        }
                    }))
                    .child(icon(kind.icon()))
                    .child(kind.title()),
            );
        }

        // Sources of this type that live in other scenes and can be reused here.
        let studio = self.engine.studio();
        let here: Vec<_> = studio.active().items.iter().map(|i| i.source).collect();
        let existing: Vec<_> = studio.collection.sources.values().filter(|s| self.editing.is_none() && self.kind.matches(&s.kind) && !here.contains(&s.id)).map(|s| (s.id, s.name.clone(), source_icon(&s.kind))).collect();

        let mut right = div()
            .id("dlg-body")
            .min_w(px(0.))
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(14.))
            .child(components::section("").child(components::row("Name", Input::new(&name))))
            .children(self.settings(&value, &filter, cx));
        if !existing.is_empty() {
            let mut row = div().flex().flex_wrap().items_center().gap(px(6.));
            for (i, (id, label, type_icon)) in existing.into_iter().enumerate() {
                row = row.child(chip(("dlg-existing", i), label).gap(px(6.)).child(icon(type_icon)).on_click(cx.listener(move |this, _, _, cx| this.add_existing(id, cx))));
            }
            right = right.child(components::section("Or reuse one from another scene").child(row));
        }
        let editing = self.editing.is_some();
        let (title, subtitle) = if editing {
            let title = self.editing.and_then(|id| studio.collection.sources.get(&id)).map(|s| s.name.clone()).unwrap_or_default();
            (title, format!("{} \u{00b7} Properties", self.kind.title()))
        } else {
            ("Add source".to_string(), self.kind.title().to_string())
        };
        let mut footer = modal::footer();
        if let Some(e) = &self.error {
            footer = footer.child(div().flex_1().text_color(rgb(components::ACCENT)).child(e.clone()));
        }
        let footer = footer
            .child(components::button("dlg-cancel", "Cancel").on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))))
            .child(primary_button("dlg-ok", if editing { "Save" } else { "Add source" }).on_click(cx.listener(|this, _, _, cx| this.create(cx))));
        // Properties are as tall as their fields; adding needs room for the list of types.
        let body = if editing {
            right.into_any_element()
        } else {
            div().flex_1().min_h(px(0.)).flex().child(types).child(right.flex_1()).into_any_element()
        };
        let frame = Frame {
            glyph: self.kind.icon(),
            title: title.into(),
            subtitle: subtitle.into(),
            width: if editing { 520. } else { 740. },
            height: (!editing).then_some(640.),
            shade: modal::SHADE,
            body,
            footer: Some(footer),
        };
        self.present(frame, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countdown_times_read_back() {
        assert_eq!(parse_duration("10"), Some(600));
        assert_eq!(parse_duration("1:00:05"), Some(3605));
        assert_eq!(parse_duration(&format_duration(90)), Some(90));
        assert_eq!(parse_duration("0"), None);
        assert_eq!(parse_clock("21:30"), Some((21, 30)));
        assert_eq!(parse_clock("24:00"), None);
    }
}
