//! The editable document: scenes, sources and output settings. Shared by the UI and the MCP server
//! and rendered by the engine. Every mutation is validated here and persisted atomically.

use crate::transitions::Custom;
use live_core::VideoOutputConfig;
use live_scene::{Filter, FilterKind, GroupId, ItemId, Scene, SceneCollection, SceneId, SourceKind};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Studio {
    pub collection: SceneCollection,
    pub active_scene: SceneId,
    #[serde(default)]
    pub video: VideoOutputConfig,
    /// Whether external agents (MCP) may start a stream. Off unless the user enables it.
    #[serde(default)]
    pub allow_agent_stream_control: bool,
    #[serde(default)]
    pub transition: Transition,
    /// Transitions added next to the built-in cut and fade, and the name of the one in use. All of
    /// them last `transition.duration_ms`, except a stinger, which lasts as long as its video.
    #[serde(default)]
    pub custom_transitions: Vec<Custom>,
    #[serde(default)]
    pub custom_in_use: Option<String>,
    #[serde(default)]
    pub mic_filters: MicFilters,
    #[serde(default)]
    pub audio: AudioSettings,
    /// Sound comes from sources in the scenes; false only in files saved before that.
    #[serde(default)]
    pub sound_as_sources: bool,
    /// System-wide shortcuts: action to combination (see the `hotkeys` module).
    #[serde(default)]
    pub hotkeys: BTreeMap<String, String>,
    /// Twitch channel whose chat is shown (read-only, no sign-in).
    #[serde(default)]
    pub twitch_channel: String,
    /// Name of the output profile in use (the collection in use is `collection.name`).
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Where recordings go; empty means the Videos\Live folder.
    #[serde(default)]
    pub record_dir: String,
    /// A change of what is on air is under way, so another one is not taken yet. Kept by the engine.
    #[serde(skip)]
    pub transitioning: bool,
    /// A scene drawn on top of whichever scene is active (OBS's "downstream keyer").
    #[serde(default)]
    pub overlay_scene: Option<SceneId>,
    /// Height of the preview picture inside the app (it does not affect the output).
    #[serde(default = "default_preview")]
    pub preview_height: u32,
    /// Studio mode: what the stream shows, apart from the scenes being edited. `None` while the
    /// mode is off, and then every change goes out at once.
    #[serde(default)]
    pub program: Option<Program>,
    /// Where the stream goes besides Twitch. Their keys are kept apart, encrypted.
    #[serde(default)]
    pub destinations: Vec<crate::destinations::Destination>,
    /// Destinations this version does not understand, written back untouched.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread_destinations: Vec<serde_json::Value>,
    /// Why the saved document was not opened, to tell the user.
    #[serde(skip)]
    pub load_warning: Option<String>,
    #[serde(default)]
    pub chat_commands: Vec<crate::chat_commands::ChatCommand>,
    /// Leave Twitch out even while its account is connected.
    #[serde(default)]
    pub twitch_off: bool,
    /// Reading `!tts` lines aloud.
    #[serde(default)]
    pub tts: crate::tts::TtsSettings,
    #[serde(skip)]
    pub revision: u64,
}

/// The scenes as they were when they were last sent out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Program {
    pub collection: SceneCollection,
    pub active_scene: SceneId,
    pub overlay_scene: Option<SceneId>,
    /// Counts the sends, so that the engine transitions on each one.
    pub take: u64,
}

fn default_profile() -> String {
    crate::library::DEFAULT_NAME.into()
}

fn default_preview() -> u32 {
    720
}


/// How a scene change is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub fade: bool,
    pub duration_ms: u32,
}

impl Default for Transition {
    fn default() -> Self {
        Self { fade: true, duration_ms: 300 }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct MicFilters {
    /// Noise gate threshold in dBFS; `None` disables the gate.
    pub gate_db: Option<f32>,
    pub compressor: bool,
}

/// A device choice of old files that leaves the channel out of the mix.
pub const DEVICE_OFF: &str = "off";
/// The "application" that stands for the sound of web widgets.
pub const WEB_AUDIO: &str = "web";

/// Mixer channel of the sound of alerts.
pub const ALERTS: &str = "Alerts";
/// Mixer channel of the sound of the stinger transition.
pub const STINGER: &str = "Stinger";
/// Mixer channel of the voice that reads the chat.
pub const TTS: &str = "TTS";
/// The one channel every video, playlist, alert and stinger shared before each had its own. Its
/// saved level is what theirs start from.
const SHARED_MEDIA: &str = "Media";

/// How loud each audio source is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// The three below are only read from old files, to turn them into sources.
    #[serde(skip_serializing)]
    pub mic_device: String,
    #[serde(skip_serializing)]
    pub desktop_device: String,
    #[serde(skip_serializing)]
    pub apps: Vec<String>,
    /// By channel name.
    pub levels: BTreeMap<String, Level>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Level {
    /// Linear; 1 is unchanged.
    pub gain: f32,
    pub muted: bool,
    /// Goes down while somebody talks into a microphone.
    #[serde(default)]
    pub duck: bool,
    /// The streamer also hears it on the default output. It does not change what goes out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub monitor: bool,
}

impl Default for Level {
    fn default() -> Self {
        Self { gain: 1.0, muted: false, duck: false, monitor: false }
    }
}

impl AudioSettings {
    pub fn level(&self, channel: &str) -> Level {
        self.levels.get(channel).copied().unwrap_or_default()
    }
}

/// Mixer channel name of an application.
pub fn channel_name(app: &str) -> String {
    if app == WEB_AUDIO {
        return "Web widgets".into();
    }
    let stem = app.len().checked_sub(4).filter(|&i| app.get(i..).is_some_and(|e| e.eq_ignore_ascii_case(".exe"))).map_or(app, |i| &app[..i]);
    stem.trim_end_matches("-Win64-Shipping").to_string()
}

/// Partial update of a scene item; `None` leaves the value unchanged.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ItemPatch {
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub opacity: Option<f32>,
    /// Degrees clockwise.
    pub rotation: Option<f32>,
    pub visible: Option<bool>,
    /// A locked item cannot be moved with the pointer.
    pub locked: Option<bool>,
    /// Pixels cut from the source's own edges.
    pub crop_left: Option<u32>,
    pub crop_top: Option<u32>,
    pub crop_right: Option<u32>,
    pub crop_bottom: Option<u32>,
    /// Radius of the rounded corners, in source pixels.
    pub crop_radius: Option<u32>,
    /// Drop explicit position/size and fit the source to the canvas again.
    pub fit_to_canvas: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct VideoPatch {
    pub stream_delay_secs: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub fps: Option<u32>,
    pub output_width: Option<u32>,
    pub output_height: Option<u32>,
    pub canvas_width: Option<u32>,
    pub canvas_height: Option<u32>,
    pub keyframe_interval_secs: Option<u32>,
    /// 1 (fastest) to 7 (best quality).
    pub nvenc_preset: Option<u8>,
    pub adaptive_quantization: Option<bool>,
    pub encoder: Option<live_core::EncoderChoice>,
}

/// `%APPDATA%\Live`, overridable with `LIVE_CONFIG_DIR` (used by tests).
pub fn config_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("LIVE_CONFIG_DIR") {
        return Some(d.into());
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("Live"))
}

impl Default for Studio {
    fn default() -> Self {
        let mut collection = SceneCollection::new("Default");
        let active_scene = collection.add_scene("Scene 1");
        Self {
            collection,
            active_scene,
            video: VideoOutputConfig::default(),
            allow_agent_stream_control: false,
            transition: Transition::default(),
            custom_transitions: Vec::new(),
            custom_in_use: None,
            mic_filters: MicFilters::default(),
            audio: AudioSettings::default(),
            sound_as_sources: true,
            hotkeys: BTreeMap::new(),
            twitch_channel: String::new(),
            transitioning: false,
            overlay_scene: None,
            profile: default_profile(),
            record_dir: String::new(),
            preview_height: default_preview(),
            program: None,
            destinations: Vec::new(),
            unread_destinations: Vec::new(),
            load_warning: None,
            chat_commands: Vec::new(),
            twitch_off: false,
            tts: Default::default(),
            revision: 0,
        }
    }
}

impl Studio {
    fn fresh(low_power: bool) -> Self {
        let mut studio = Self::default();
        if low_power {
            studio.apply_low_power();
            (studio.video.canvas_width, studio.video.canvas_height) = (1280, 720);
        }
        studio
    }

    /// Keep existing scene coordinates intact when applying this to a saved studio.
    pub fn apply_low_power(&mut self) {
        let v = &mut self.video;
        (v.output_width, v.output_height) = (1280, 720);
        v.fps = 30;
        v.bitrate_kbps = 3500;
        v.encoder = live_core::EncoderChoice::Auto;
        self.preview_height = 360;
    }

    /// Load the saved document; a missing or unreadable file yields the default. An unreadable one
    /// is kept aside under its own name, which nothing writes over.
    pub fn load() -> Self {
        let Some(path) = config_dir().map(|d| d.join("studio.json")) else { return Self::fresh(live_capture::D3dContext::prefer_low_power()) };
        let Ok(bytes) = std::fs::read(&path) else { return Self::fresh(live_capture::D3dContext::prefer_low_power()) };
        Self::read(&bytes).unwrap_or_else(|| {
            let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let name = format!("studio-unreadable-{seconds}.json");
            let kept = std::fs::copy(&path, path.with_file_name(&name)).is_ok();
            tracing::warn!("studio.json is unreadable or from another version; copy kept: {kept}");
            let mut fresh = Self::fresh(live_capture::D3dContext::prefer_low_power());
            fresh.load_warning = Some(if kept {
                format!("Your scenes could not be opened, so this is an empty studio. They are saved as {name} in %APPDATA%\\Live.")
            } else {
                "Your scenes could not be opened, so this is an empty studio.".into()
            });
            fresh
        })
    }

    /// The document in `bytes`, if this version can open it. A destination of a service it does not
    /// know is set aside rather than losing everything else with it.
    fn read(bytes: &[u8]) -> Option<Self> {
        let mut document: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let object = document.as_object_mut()?;
        let mut all = Vec::new();
        for key in ["destinations", "unread_destinations"] {
            if let Some(serde_json::Value::Array(list)) = object.remove(key) {
                all.extend(list);
            }
        }
        let (known, unknown): (Vec<_>, Vec<_>) = all.into_iter().partition(|d| serde_json::from_value::<crate::destinations::Destination>(d.clone()).is_ok());
        object.insert("destinations".into(), known.into());
        object.insert("unread_destinations".into(), unknown.into());
        let mut s: Self = serde_json::from_value(document).ok()?;
        if s.collection.format_version != live_scene::COLLECTION_FORMAT_VERSION || !s.collection.scenes.iter().any(|x| x.id == s.active_scene) {
            return None;
        }
        s.migrate_sound();
        s.migrate_mic_filters();
        if s.program.as_ref().is_some_and(|p| !p.collection.scenes.iter().any(|x| x.id == p.active_scene)) {
            s.program = None;
        }
        Some(s)
    }

    pub fn save(&self) -> Result<(), String> {
        let (tmp, path) = self.stage_save("studio.json.tmp")?;
        std::fs::rename(tmp, path).map_err(|e| e.to_string())
    }

    pub(crate) fn stage_save(&self, name: &str) -> Result<(PathBuf, PathBuf), String> {
        let dir = config_dir().ok_or("no configuration directory")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let tmp = dir.join(name);
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        Ok((tmp, dir.join("studio.json")))
    }

    /// Old files mixed fixed devices and applications everywhere: make them sources of every scene.
    fn migrate_sound(&mut self) {
        if self.sound_as_sources {
            return;
        }
        self.sound_as_sources = true;
        let mut sounds = Vec::new();
        let old = std::mem::take(&mut self.audio.mic_device);
        if old != DEVICE_OFF {
            sounds.push(("Mic".to_string(), SourceKind::AudioInput { device: old }));
        }
        let old = std::mem::take(&mut self.audio.desktop_device);
        if old != DEVICE_OFF {
            sounds.push(("Desktop".to_string(), SourceKind::AudioOutput { device: old }));
        }
        for exe in std::mem::take(&mut self.audio.apps) {
            sounds.push((channel_name(&exe), SourceKind::AppAudio { exe }));
        }
        self.add_sound_everywhere(&sounds);
    }

    /// Put audio sources in every scene that is shown by itself (not inside another or as overlay).
    pub(crate) fn add_sound_everywhere(&mut self, sounds: &[(String, SourceKind)]) {
        let nested: Vec<SceneId> = self
            .collection
            .sources
            .values()
            .filter_map(|s| match s.kind {
                SourceKind::NestedScene { scene } => Some(scene),
                _ => None,
            })
            .collect();
        // Scenes left empty on purpose (titles in the list) stay empty.
        let used = self.collection.scenes.iter().any(|s| !s.items.is_empty());
        let scenes: Vec<SceneId> = self.collection.scenes.iter().filter(|s| !nested.contains(&s.id) && Some(s.id) != self.overlay_scene && (!used || !s.items.is_empty())).map(|s| s.id).collect();
        for scene in scenes {
            for (name, kind) in sounds {
                // At the bottom, out of the way of what is drawn.
                if let Ok(item) = self.add_source(Some(scene), name, kind.clone()) {
                    let _ = self.reorder_item(item, 0);
                }
            }
        }
    }

    /// The level of a mixer channel.
    pub fn level(&self, channel: &str) -> Level {
        if let Some(level) = self.audio.levels.get(channel) {
            return *level;
        }
        // The streamer hears what answers the chat.
        let alerts = channel == ALERTS || channel == TTS;
        let player = alerts || channel == STINGER || self.collection.sources.values().any(|s| s.kind.plays_file() && s.name == channel);
        if !player {
            return Level::default();
        }
        let mut level = self.audio.level(SHARED_MEDIA);
        // Alerts were always heard by the streamer.
        level.monitor |= alerts;
        level
    }

    /// Every channel the mixer can have, whether or not it is on screen.
    pub fn channel_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.collection.sources.values().filter(|s| s.kind.has_sound() || s.kind.plays_file()).map(|s| s.name.clone()).collect();
        names.sort();
        names.dedup();
        names.extend([ALERTS.to_string(), STINGER.to_string(), TTS.to_string()]);
        names
    }

    /// A name no other audio source has: volumes and shortcuts go by name.
    fn free_sound_name(&self, wanted: &str, except: Option<live_scene::SourceId>) -> String {
        let taken = |n: &str| [SHARED_MEDIA, ALERTS, STINGER, TTS].contains(&n) || self.collection.sources.values().any(|s| (s.kind.has_sound() || s.kind.plays_file()) && Some(s.id) != except && s.name == n);
        std::iter::once(wanted.to_string()).chain((2..).map(|i| format!("{wanted} {i}"))).find(|n| !taken(n)).unwrap_or_else(|| wanted.to_string())
    }

    pub fn active(&self) -> &Scene {
        self.collection.scenes.iter().find(|s| s.id == self.active_scene).unwrap_or(&self.collection.scenes[0])
    }

    /// The scene the stream shows.
    pub fn program_scene(&self) -> SceneId {
        self.program.as_ref().map_or(self.active_scene, |p| p.active_scene)
    }

    /// The document as the stream shows it. Only where items are and which scenes are on screen is
    /// held back: the settings and names of a source are the same everywhere, as in OBS.
    pub fn on_air(&self) -> Studio {
        let mut air = self.clone();
        let Some(program) = &self.program else { return air };
        air.collection = program.collection.clone();
        for (id, source) in &mut air.collection.sources {
            if let Some(now) = self.collection.sources.get(id) {
                *source = now.clone();
            }
        }
        air.active_scene = program.active_scene;
        air.overlay_scene = program.overlay_scene;
        air
    }

    /// Send what is being edited to the stream.
    fn publish(&mut self) {
        let take = self.program.as_ref().map_or(0, |p| p.take + 1);
        self.program = Some(Program { collection: self.collection.clone(), active_scene: self.active_scene, overlay_scene: self.overlay_scene, take });
    }

    /// Choose the scene to edit and preview, leaving the stream as it is.
    pub fn select_preview(&mut self, scene: SceneId) -> Result<(), String> {
        if self.program.is_none() {
            return Err("studio mode is off".into());
        }
        self.set_active(scene)
    }

    /// Studio mode's "Transition": send what is being edited to the stream, and leave the scene
    /// that was on air in the preview. With the same scene on both sides only the edits go out.
    pub fn studio_transition(&mut self) -> Result<(), String> {
        let was_on_air = self.program.as_ref().ok_or("studio mode is off")?.active_scene;
        self.publish();
        // It may have been removed from the scenes being edited.
        if self.collection.scenes.iter().any(|s| s.id == was_on_air) {
            self.active_scene = was_on_air;
        }
        Ok(())
    }

    pub fn set_studio_mode(&mut self, on: bool) {
        if on {
            if self.program.is_none() {
                self.publish();
            }
        } else if let Some(program) = self.program.take() {
            // Stay on the scene the viewers are seeing.
            if self.collection.scenes.iter().any(|s| s.id == program.active_scene) {
                self.active_scene = program.active_scene;
            }
        }
    }

    /// A scene change that goes straight to the stream: shortcuts, countdowns and agents. In studio
    /// mode the scene being edited stays, and so do the unsent changes of what is on screen.
    pub fn cut_to(&mut self, scene: SceneId) -> Result<(), String> {
        if self.program.is_none() {
            return self.set_active(scene);
        }
        if !self.collection.scenes.iter().any(|s| s.id == scene) {
            return Err("unknown scene".into());
        }
        let Some(program) = self.program.as_mut().filter(|p| p.active_scene != scene) else { return Ok(()) };
        // The scene and the ones inside it, as they are now.
        let (mut todo, mut done) = (vec![scene], Vec::new());
        while let Some(id) = todo.pop() {
            if done.contains(&id) {
                continue;
            }
            done.push(id);
            let Some(new) = self.collection.scenes.iter().find(|s| s.id == id) else { continue };
            for item in &new.items {
                let Some(source) = self.collection.sources.get(&item.source) else { continue };
                if let SourceKind::NestedScene { scene } = source.kind {
                    todo.push(scene);
                }
                program.collection.sources.insert(source.id, source.clone());
            }
            match program.collection.scenes.iter_mut().find(|s| s.id == id) {
                Some(old) => *old = new.clone(),
                None => program.collection.scenes.push(new.clone()),
            }
        }
        program.active_scene = scene;
        program.take += 1;
        Ok(())
    }

    pub fn add_scene(&mut self, name: &str) -> Result<SceneId, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("scene name is empty".into());
        }
        Ok(self.collection.add_scene(name))
    }

    pub fn set_active(&mut self, scene: SceneId) -> Result<(), String> {
        self.collection.scenes.iter().find(|s| s.id == scene).ok_or("unknown scene")?;
        self.active_scene = scene;
        Ok(())
    }

    pub fn remove_scene(&mut self, scene: SceneId) -> Result<(), String> {
        if self.collection.scenes.len() == 1 {
            return Err("cannot remove the only scene".into());
        }
        let i = self.collection.scenes.iter().position(|s| s.id == scene).ok_or("unknown scene")?;
        self.collection.scenes.remove(i);
        // Drop placements of the removed scene inside other scenes.
        let nested: Vec<_> = self.collection.sources.values().filter(|s| s.kind == SourceKind::NestedScene { scene }).map(|s| s.id).collect();
        for sc in &mut self.collection.scenes {
            sc.items.retain(|it| !nested.contains(&it.source));
        }
        if self.active_scene == scene {
            self.active_scene = self.collection.scenes[0].id;
        }
        if self.overlay_scene == Some(scene) {
            self.overlay_scene = None;
        }
        self.drop_orphan_sources();
        Ok(())
    }

    pub fn rename_scene(&mut self, scene: SceneId, name: &str) -> Result<(), String> {
        let name = valid_name(name)?;
        self.collection.scenes.iter_mut().find(|s| s.id == scene).ok_or("unknown scene")?.name = name;
        Ok(())
    }

    /// Move a scene one place up or down the list (see `SceneCollection::step_scene`).
    pub fn step_scene(&mut self, scene: SceneId, up: bool) -> Result<(), String> {
        self.collection.step_scene(scene, up).map_err(|e| e.to_string())
    }

    pub fn add_group(&mut self, name: &str) -> Result<GroupId, String> {
        Ok(self.collection.add_group(valid_name(name)?))
    }

    pub fn rename_group(&mut self, group: GroupId, name: &str) -> Result<(), String> {
        self.collection.rename_group(group, valid_name(name)?).map_err(|e| e.to_string())
    }

    /// Delete a group, not the scenes in it.
    pub fn remove_group(&mut self, group: GroupId) -> Result<(), String> {
        self.collection.remove_group(group).map_err(|e| e.to_string())
    }

    pub fn set_scene_group(&mut self, scene: SceneId, group: Option<GroupId>) -> Result<(), String> {
        self.collection.set_scene_group(scene, group).map_err(|e| e.to_string())
    }

    pub fn set_group_collapsed(&mut self, group: GroupId, collapsed: bool) -> Result<(), String> {
        self.collection.set_group_collapsed(group, collapsed).map_err(|e| e.to_string())
    }

    pub fn step_group(&mut self, group: GroupId, up: bool) -> Result<(), String> {
        self.collection.step_group(group, up).map_err(|e| e.to_string())
    }

    /// A copy right after the original. The sources are shared, as in OBS.
    pub fn duplicate_scene(&mut self, scene: SceneId) -> Result<SceneId, String> {
        let at = self.collection.scenes.iter().position(|s| s.id == scene).ok_or("unknown scene")?;
        let original = self.collection.scenes[at].clone();
        let mut number = 2;
        let name = loop {
            let name = format!("{} {number}", original.name);
            if !self.collection.scenes.iter().any(|s| s.name == name) {
                break name;
            }
            number += 1;
        };
        let id = self.collection.add_scene(name);
        let mut copy = self.collection.scenes.pop().ok_or("unknown scene")?;
        copy.group = original.group;
        copy.items = original.items.into_iter().map(|i| live_scene::SceneItem { id: uuid::Uuid::new_v4(), ..i }).collect();
        self.collection.scenes.insert(at + 1, copy);
        Ok(id)
    }

    pub fn rename_source(&mut self, source: live_scene::SourceId, name: &str) -> Result<(), String> {
        let name = valid_name(name)?;
        let found = self.collection.sources.get(&source).ok_or("unknown source")?;
        let (before, sound) = (found.name.clone(), found.kind.has_sound() || found.kind.plays_file());
        if sound && name != before {
            if self.free_sound_name(&name, Some(source)) != name {
                return Err("another audio source has that name".into());
            }
            let level = self.level(&before);
            if self.audio.levels.remove(&before).is_some() || level != Level::default() {
                self.audio.levels.insert(name.clone(), level);
            }
            if let Some(keys) = self.hotkeys.remove(&format!("mute:{before}")) {
                self.hotkeys.insert(format!("mute:{name}"), keys);
            }
        }
        self.collection.sources.get_mut(&source).ok_or("unknown source")?.name = name;
        Ok(())
    }

    /// The color of the source in every list it appears in, or none.
    pub fn set_source_color(&mut self, source: live_scene::SourceId, color: Option<[u8; 3]>) -> Result<(), String> {
        self.collection.sources.get_mut(&source).ok_or("unknown source")?.color = color;
        Ok(())
    }

    /// Place a source that already exists on top of `scene` (the active scene if `None`).
    pub fn add_existing(&mut self, scene: Option<SceneId>, source: live_scene::SourceId) -> Result<ItemId, String> {
        self.collection.add_item(scene.unwrap_or(self.active_scene), source).map_err(|e| e.to_string())
    }

    /// Create a source and place it on top of `scene` (the active scene if `None`).
    pub fn add_source(&mut self, scene: Option<SceneId>, name: &str, kind: SourceKind) -> Result<ItemId, String> {
        validate(&kind)?;
        let scene = scene.unwrap_or(self.active_scene);
        if !self.collection.scenes.iter().any(|s| s.id == scene) {
            return Err("unknown scene".into());
        }
        let mut name = name.to_string();
        if kind.is_audio() {
            // The same sound in another scene is the same source, with the same volume.
            let same = self.collection.sources.values().find(|s| same_sound(&s.kind, &kind)).map(|s| s.id);
            if let Some(source) = same {
                let there = self.collection.scenes.iter().any(|s| s.id == scene && s.items.iter().any(|i| i.source == source));
                if there {
                    return Err("that sound is already in this scene".into());
                }
                return self.add_existing(Some(scene), source);
            }
        }
        if kind.has_sound() || kind.plays_file() {
            name = self.free_sound_name(&name, None);
        }
        let source = self.collection.add_source(name, kind);
        self.collection.add_item(scene, source).map_err(|e| e.to_string())
    }

    /// Change the settings of an existing source (text, countdown length, ...). The type is fixed.
    pub fn update_source(&mut self, source: live_scene::SourceId, kind: SourceKind) -> Result<(), String> {
        validate(&kind)?;
        let s = self.collection.sources.get_mut(&source).ok_or("unknown source")?;
        if std::mem::discriminant(&s.kind) != std::mem::discriminant(&kind) || matches!(kind, SourceKind::NestedScene { .. }) {
            return Err("the type of a source cannot change".into());
        }
        let gains_sound = !s.kind.has_sound() && kind.has_sound();
        s.kind = kind;
        // A window that starts to be heard needs a channel name of its own.
        if gains_sound {
            let name = s.name.clone();
            let free = self.free_sound_name(&name, Some(source));
            self.collection.sources.get_mut(&source).ok_or("unknown source")?.name = free;
        }
        Ok(())
    }

    /// Show a scene over all the others, or none.
    pub fn set_overlay_scene(&mut self, scene: Option<SceneId>) -> Result<(), String> {
        if scene.is_some_and(|id| !self.collection.scenes.iter().any(|s| s.id == id)) {
            return Err("unknown scene".into());
        }
        self.overlay_scene = scene;
        Ok(())
    }

    pub fn set_transition(&mut self, t: Transition) -> Result<(), String> {
        self.set_duration(t.duration_ms)?;
        self.transition = t;
        // Choosing a cut or a fade puts the added transition aside (it keeps its settings).
        self.custom_in_use = None;
        Ok(())
    }

    pub fn set_duration(&mut self, ms: u32) -> Result<(), String> {
        if !(50..=5000).contains(&ms) {
            return Err("duration_ms must be 50..5000".into());
        }
        self.transition.duration_ms = ms;
        Ok(())
    }

    /// The added transition that scene changes use now, if any.
    pub fn current_custom(&self) -> Option<&Custom> {
        let name = self.custom_in_use.as_ref()?;
        self.custom_transitions.iter().find(|c| c.name == *name)
    }

    pub fn use_custom(&mut self, name: &str) -> Result<(), String> {
        self.custom_transitions.iter().find(|c| c.name == name).ok_or("unknown transition")?;
        self.custom_in_use = Some(name.to_string());
        Ok(())
    }

    /// Add a transition, or change the one called `old`, and use it.
    pub fn save_custom(&mut self, old: Option<&str>, mut custom: Custom) -> Result<(), String> {
        custom.name = valid_name(&custom.name)?;
        custom.effect.check()?;
        let name = custom.name.clone();
        // "Cut" and "Fade" are the built-in ones.
        if name == "Cut" || name == "Fade" || (old != Some(name.as_str()) && self.custom_transitions.iter().any(|c| c.name == name)) {
            return Err(format!("there is already a transition called \"{name}\""));
        }
        match old.and_then(|old| self.custom_transitions.iter().position(|c| c.name == old)) {
            Some(at) => self.custom_transitions[at] = custom,
            None => self.custom_transitions.push(custom),
        }
        self.custom_in_use = Some(name);
        Ok(())
    }

    pub fn remove_custom(&mut self, name: &str) -> Result<(), String> {
        self.custom_transitions.retain(|c| c.name != name);
        if self.custom_in_use.as_deref() == Some(name) {
            self.custom_in_use = None;
        }
        Ok(())
    }

    /// Set the noise gate and compressor of every microphone at once.
    pub fn set_mic_filters(&mut self, f: MicFilters) -> Result<(), String> {
        if f.gate_db.is_some_and(|v| !(-90.0..=0.0).contains(&v)) {
            return Err("gate_db must be -90..0".into());
        }
        let gate = f.gate_db.map(|threshold_db| FilterKind::NoiseGate { threshold_db });
        let compressor = f.compressor.then_some(FilterKind::Compressor { threshold_db: -18.0, ratio: 4.0 });
        for source in self.collection.sources.values_mut().filter(|s| matches!(s.kind, SourceKind::AudioInput { .. })) {
            for (wanted, is_gate) in [(gate, true), (compressor, false)] {
                let same = |k: &FilterKind| if is_gate { matches!(k, FilterKind::NoiseGate { .. }) } else { matches!(k, FilterKind::Compressor { .. }) };
                let at = source.filters.iter().position(|x| same(&x.kind));
                match (wanted, at) {
                    (Some(kind), Some(i)) => (source.filters[i].kind, source.filters[i].enabled) = (kind, true),
                    (Some(kind), None) => source.filters.push(Filter { id: uuid::Uuid::new_v4(), enabled: true, kind }),
                    (None, Some(i)) => {
                        source.filters.remove(i);
                    }
                    (None, None) => {}
                }
            }
        }
        Ok(())
    }

    /// Files from before filters had one setting for all microphones: it becomes their filters.
    pub(crate) fn migrate_mic_filters(&mut self) {
        let old = std::mem::take(&mut self.mic_filters);
        if old != MicFilters::default() {
            let _ = self.set_mic_filters(old);
        }
    }

    fn filtered(&mut self, source: live_scene::SourceId) -> Result<&mut Vec<Filter>, String> {
        Ok(&mut self.collection.sources.get_mut(&source).ok_or("unknown source")?.filters)
    }

    /// Put a filter at the end of a source's chain.
    pub fn add_filter(&mut self, source: live_scene::SourceId, kind: FilterKind) -> Result<(), String> {
        let of = &self.collection.sources.get(&source).ok_or("unknown source")?.kind;
        let fits = if kind.is_audio() { of.has_sound() } else { !of.is_audio() };
        if !fits {
            return Err(format!("{} does not fit this source", kind.label()));
        }
        self.filtered(source)?.push(Filter { id: uuid::Uuid::new_v4(), enabled: true, kind: kind.clamped() });
        Ok(())
    }

    /// Change a filter's values and whether it is on.
    pub fn set_filter(&mut self, source: live_scene::SourceId, filter: Filter) -> Result<(), String> {
        let found = self.filtered(source)?.iter_mut().find(|f| f.id == filter.id).ok_or("unknown filter")?;
        *found = Filter { kind: filter.kind.clamped(), ..filter };
        Ok(())
    }

    pub fn remove_filter(&mut self, source: live_scene::SourceId, id: uuid::Uuid) -> Result<(), String> {
        self.filtered(source)?.retain(|f| f.id != id);
        Ok(())
    }

    /// Move a filter one step earlier or later in the chain.
    pub fn move_filter(&mut self, source: live_scene::SourceId, id: uuid::Uuid, up: bool) -> Result<(), String> {
        let filters = self.filtered(source)?;
        let at = filters.iter().position(|f| f.id == id).ok_or("unknown filter")?;
        let to = if up { at.saturating_sub(1) } else { (at + 1).min(filters.len() - 1) };
        filters.swap(at, to);
        Ok(())
    }

    /// Whether a mixer channel goes down while somebody talks.
    pub fn set_duck(&mut self, channel: &str, duck: bool) -> Result<(), String> {
        let level = self.level(channel);
        self.audio.levels.insert(channel.to_string(), Level { duck, ..level });
        Ok(())
    }

    /// Whether the streamer hears a mixer channel on their own output.
    pub fn set_monitor(&mut self, channel: &str, monitor: bool) -> Result<(), String> {
        let level = self.level(channel);
        self.audio.levels.insert(channel.to_string(), Level { monitor, ..level });
        Ok(())
    }

    /// Change a mixer channel; `None` leaves a value as it is.
    pub fn set_level(&mut self, channel: &str, gain: Option<f32>, muted: Option<bool>) -> Result<(), String> {
        if gain.is_some_and(|g| !g.is_finite()) {
            return Err("gain must be a number".into());
        }
        let mut level = self.level(channel);
        level.gain = gain.map_or(level.gain, |g| g.clamp(0.0, 4.0));
        level.muted = muted.unwrap_or(level.muted);
        self.audio.levels.insert(channel.to_string(), level);
        Ok(())
    }

    /// Give an action a shortcut, or remove it with an empty one. A combination has one action.
    pub fn set_hotkey(&mut self, action: &str, combo: &str) -> Result<(), String> {
        if combo.is_empty() {
            self.hotkeys.remove(action);
            return Ok(());
        }
        crate::hotkeys::parse(combo)?;
        self.hotkeys.retain(|_, used| used != combo);
        self.hotkeys.insert(action.to_string(), combo.to_string());
        Ok(())
    }

    /// Set (or clear, with an empty string) the channel whose chat is shown.
    pub fn set_twitch_channel(&mut self, channel: &str) -> Result<(), String> {
        let c = channel.trim().trim_start_matches('#').to_ascii_lowercase();
        if c.len() > 25 || !c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
            return Err("that is not a Twitch channel name".into());
        }
        self.twitch_channel = c;
        Ok(())
    }

    fn locate(&self, item: ItemId) -> Result<(usize, usize), String> {
        self.collection
            .scenes
            .iter()
            .enumerate()
            .find_map(|(s, sc)| sc.items.iter().position(|i| i.id == item).map(|i| (s, i)))
            .ok_or_else(|| "unknown item".into())
    }

    pub fn update_item(&mut self, item: ItemId, p: &ItemPatch) -> Result<(), String> {
        let (s, i) = self.locate(item)?;
        let all = [p.x, p.y, p.width, p.height, p.opacity, p.rotation];
        if all.iter().flatten().any(|v| !v.is_finite()) {
            return Err("values must be finite numbers".into());
        }
        if p.width.is_some_and(|v| v <= 0.0) || p.height.is_some_and(|v| v <= 0.0) {
            return Err("width and height must be positive".into());
        }
        let (cw, ch) = (self.video.canvas_width as f32, self.video.canvas_height as f32);
        let it = &mut self.collection.scenes[s].items[i];
        if p.fit_to_canvas == Some(true) {
            it.transform = live_scene::Transform { opacity: it.transform.opacity, crop: it.transform.crop, ..Default::default() };
        }
        if p.width.is_some() || p.height.is_some() {
            let (w, h) = it.transform.size.unwrap_or((cw, ch));
            it.transform.size = Some((p.width.unwrap_or(w), p.height.unwrap_or(h)));
        }
        if let Some(x) = p.x {
            it.transform.x = x;
        }
        if let Some(y) = p.y {
            it.transform.y = y;
        }
        if let Some(o) = p.opacity {
            it.transform.opacity = o.clamp(0.0, 1.0);
        }
        if let Some(r) = p.rotation {
            // An item not turned yet turns around its middle; an imported one keeps its own point.
            if it.transform.rotation == 0.0 {
                it.transform.origin = (0.5, 0.5);
            }
            it.transform.rotation = r.rem_euclid(360.0);
        }
        if let Some(v) = p.visible {
            it.visible = v;
        }
        if let Some(v) = p.locked {
            it.locked = v;
        }
        let c = &mut it.transform.crop;
        for (to, from) in [(&mut c.left, p.crop_left), (&mut c.top, p.crop_top), (&mut c.right, p.crop_right), (&mut c.bottom, p.crop_bottom), (&mut c.radius, p.crop_radius)] {
            if let Some(v) = from {
                *to = v.min(16384);
            }
        }
        Ok(())
    }

    /// Replace an item's whole placement.
    pub fn set_transform(&mut self, item: ItemId, t: live_scene::Transform) -> Result<(), String> {
        let (s, i) = self.locate(item)?;
        let finite = [t.x, t.y, t.scale_x, t.scale_y, t.opacity, t.rotation].iter().chain(t.size.iter().flat_map(|(w, h)| [w, h])).all(|v| v.is_finite());
        if !finite || self.collection.scenes[s].items[i].locked {
            return Err("the item is locked or the values are not numbers".into());
        }
        self.collection.scenes[s].items[i].transform = t;
        Ok(())
    }

    /// Move an item to `index` in its scene's draw order (0 = bottom).
    pub fn reorder_item(&mut self, item: ItemId, index: usize) -> Result<(), String> {
        let (s, i) = self.locate(item)?;
        let items = &mut self.collection.scenes[s].items;
        let it = items.remove(i);
        items.insert(index.min(items.len()), it);
        Ok(())
    }

    pub fn remove_item(&mut self, item: ItemId) -> Result<(), String> {
        let (s, i) = self.locate(item)?;
        self.collection.scenes[s].items.remove(i);
        self.drop_orphan_sources();
        Ok(())
    }

    fn drop_orphan_sources(&mut self) {
        let used: std::collections::HashSet<_> = self.collection.scenes.iter().flat_map(|s| s.items.iter().map(|i| i.source)).collect();
        self.collection.sources.retain(|id, _| used.contains(id));
    }

    pub fn set_video(&mut self, p: &VideoPatch) -> Result<(), String> {
        let mut v = self.video.clone();
        if let Some(delay) = p.stream_delay_secs {
            if delay > 120 {
                return Err("Stream delay must be 0..120 seconds".into());
            }
            v.stream_delay_secs = delay;
        }
        if let Some(b) = p.bitrate_kbps {
            if !(500..=20000).contains(&b) {
                return Err("bitrate_kbps must be 500..20000".into());
            }
            v.bitrate_kbps = b;
        }
        if let Some(f) = p.fps {
            if f != 30 && f != 60 {
                return Err("fps must be 30 or 60".into());
            }
            v.fps = f;
        }
        if p.output_width.is_some() || p.output_height.is_some() {
            let (w, h) = (p.output_width.unwrap_or(v.output_width), p.output_height.unwrap_or(v.output_height));
            if !(320..=3840).contains(&w) || !(180..=2160).contains(&h) || w % 2 != 0 || h % 2 != 0 {
                return Err("output size must be even, 320x180..3840x2160".into());
            }
            (v.output_width, v.output_height) = (w, h);
        }
        if p.canvas_width.is_some() || p.canvas_height.is_some() {
            let (w, h) = (p.canvas_width.unwrap_or(v.canvas_width), p.canvas_height.unwrap_or(v.canvas_height));
            if !(320..=3840).contains(&w) || !(180..=2160).contains(&h) || w % 2 != 0 || h % 2 != 0 {
                return Err("canvas size must be even, 320x180..3840x2160".into());
            }
            (v.canvas_width, v.canvas_height) = (w, h);
        }
        if let Some(k) = p.keyframe_interval_secs {
            if !(1..=10).contains(&k) {
                return Err("keyframe interval must be 1..10 s".into());
            }
            v.keyframe_interval_secs = k;
        }
        if let Some(n) = p.nvenc_preset {
            if !(1..=7).contains(&n) {
                return Err("the encoder preset must be 1..7".into());
            }
            v.nvenc_preset = n;
        }
        if let Some(a) = p.adaptive_quantization {
            v.adaptive_quantization = a;
        }
        if let Some(e) = p.encoder {
            v.encoder = e;
        }
        self.video = v;
        Ok(())
    }
}

fn valid_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 100 {
        return Err("the name must have 1 to 100 characters".into());
    }
    Ok(name.to_string())
}

fn valid_style(s: &live_scene::TextStyle) -> bool {
    (8..=400).contains(&s.size) && (100..=900).contains(&s.weight) && !s.font.is_empty() && s.font.len() <= 100
}

fn validate(kind: &SourceKind) -> Result<(), String> {
    let ok = match kind {
        SourceKind::WindowCapture { .. } | SourceKind::MonitorCapture { .. } | SourceKind::NestedScene { .. } => true,
        SourceKind::TwitchChat { mascot: Some(m), .. } if m.reaction.is_empty() || !(5..=3600).contains(&m.idle_after) => false,
        SourceKind::TwitchChat { width, height, style, .. } | SourceKind::TwitchViewers { width, height, style, .. } |SourceKind::DiscordVoice { width, height, style } => (64..=4096).contains(width) && (64..=4096).contains(height) && valid_style(style),
        SourceKind::Alerts { width, height, style, look } => (64..=4096).contains(width) && (64..=4096).contains(height) && valid_style(style) && (1..=60).contains(&look.seconds) && look.name_x <= 100 && look.name_y <= 100,
        SourceKind::Browser { url, width, height, css } => {
            (url.starts_with("https://") || url.starts_with("http://")) && url.len() <= 2000 && (16..=4096).contains(width) && (16..=4096).contains(height) && css.len() <= 100_000
        }
        SourceKind::Image { path } => !path.is_empty(),
        SourceKind::Video { path, .. } => !path.is_empty(),
        SourceKind::Camera { device } => !device.is_empty() && device.len() <= 300 && !device.contains(['"', ':']),
        SourceKind::ExternalCam { token, tune } => live_cam::valid_token(token) && tune.settings.len() <= 20 && tune.settings.values().all(|v| v.is_finite()),
        SourceKind::Slideshow { files, seconds } => (1..=100).contains(&files.len()) && (1..=3600).contains(seconds),
        SourceKind::AudioInput { device } | SourceKind::AudioOutput { device } => device.len() <= 512,
        SourceKind::LiveCaptions { microphone, .. } => !microphone.is_empty() && microphone.len() <= 512,
        SourceKind::AppAudio { exe } => !exe.trim().is_empty() && exe.len() <= 260 && !exe.contains(['/', '\\']),
        SourceKind::MusicPlaylist { files } => (1..=500).contains(&files.len()),
        SourceKind::Color { rgba } => rgba.len() == 4,
        SourceKind::Text { text, style } => !text.trim().is_empty() && text.len() <= 2000 && valid_style(style),
        SourceKind::Countdown(c) => {
            (c.until.is_some() || (1..=86_400).contains(&c.seconds))
                && c.until.is_none_or(|(h, m)| h < 24 && m < 60)
                && c.format.len() <= 100
                && c.end_text.len() <= 200
                && valid_style(&c.style)
        }
        SourceKind::Avatar { idle, talking, threshold_db, mouths, talking_blinks, motion, microphone, .. } => {
            !idle.is_empty() && !talking.is_empty() && (-90.0..=0.0).contains(threshold_db) && mouths.len() <= 12 && talking_blinks.len() <= 13 && *motion <= 300
                && microphone.as_ref().is_none_or(|id| !id.is_empty() && id.len() <= 512)
        }
        _ => return Err("this source type is not implemented yet".into()),
    };
    if ok { Ok(()) } else { Err("the source settings are incomplete or out of range".into()) }
}

/// Whether two audio sources would capture the same thing.
fn same_sound(a: &SourceKind, b: &SourceKind) -> bool {
    match (a, b) {
        (SourceKind::AppAudio { exe: a }, SourceKind::AppAudio { exe: b }) => a.eq_ignore_ascii_case(b),
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_destination_does_not_lose_the_document() {
        let mut saved = Studio::default();
        saved.add_scene("Kept").unwrap();
        saved.add_destination(crate::Service::Restream);
        let mut document = serde_json::to_value(&saved).unwrap();
        let mut newer = document["destinations"][0].clone();
        newer["service"] = "from_the_future".into();
        document["destinations"].as_array_mut().unwrap().push(newer.clone());
        let opened = Studio::read(&serde_json::to_vec(&document).unwrap()).unwrap();
        assert_eq!(opened.collection.scenes.len(), 2);
        assert_eq!(opened.destinations.len(), 1);
        assert_eq!(opened.unread_destinations, [newer]);
        // Saving keeps it for the version that knows it.
        let again = Studio::read(&serde_json::to_vec(&opened).unwrap()).unwrap();
        assert_eq!(again.unread_destinations, opened.unread_destinations);
        assert!(Studio::read(b"not json").is_none());
    }

    #[test]
    fn edit_items_and_drop_orphans() {
        let mut s = Studio::default();
        let a = s.add_source(None, "red", SourceKind::Color { rgba: vec![255, 0, 0, 255] }).unwrap();
        let b = s.add_source(None, "logo", SourceKind::Image { path: "x.png".into() }).unwrap();
        s.reorder_item(b, 0).unwrap();
        assert_eq!(s.active().items[0].id, b);
        s.update_item(a, &ItemPatch { width: Some(100.0), height: Some(50.0), x: Some(10.0), ..Default::default() }).unwrap();
        assert_eq!(s.active().items[1].transform.size, Some((100.0, 50.0)));
        assert!(s.update_item(a, &ItemPatch { width: Some(-1.0), ..Default::default() }).is_err());
        s.remove_item(a).unwrap();
        assert_eq!(s.collection.sources.len(), 1);
    }

    #[test]
    fn nested_scenes_follow_their_scene() {
        let mut s = Studio::default();
        let main = s.active_scene;
        let part = s.add_scene("Part").unwrap();
        s.add_source(Some(main), "part", SourceKind::NestedScene { scene: part }).unwrap();
        assert!(s.clone().add_source(Some(part), "loop", SourceKind::NestedScene { scene: main }).is_err());
        s.remove_scene(part).unwrap();
        assert!(s.active().items.is_empty() && s.collection.sources.is_empty());
    }

    #[test]
    fn scenes_are_renamed_ordered_and_duplicated() {
        let mut s = Studio::default();
        let first = s.active_scene;
        s.add_source(None, "red", SourceKind::Color { rgba: vec![255, 0, 0, 255] }).unwrap();
        let copy = s.duplicate_scene(first).unwrap();
        let (a, b) = (&s.collection.scenes[0], &s.collection.scenes[1]);
        assert_eq!((b.id, b.name.as_str()), (copy, "Scene 1 2"));
        assert!(a.items[0].source == b.items[0].source && a.items[0].id != b.items[0].id);
        s.step_scene(copy, true).unwrap();
        assert_eq!(s.collection.scenes[0].id, copy);
        s.rename_scene(copy, " Game ").unwrap();
        assert!(s.collection.scenes[0].name == "Game" && s.rename_scene(copy, "  ").is_err());
        let source = s.collection.scenes[0].items[0].source;
        s.add_existing(Some(first), source).unwrap();
        assert_eq!(s.collection.sources.len(), 1);
    }

    #[test]
    fn scene_groups() {
        let mut s = Studio::default();
        let first = s.active_scene;
        assert!(s.add_group("  ").is_err());
        let group = s.add_group(" Games ").unwrap();
        assert_eq!(s.collection.groups[0].name, "Games");
        assert!(s.rename_group(group, "").is_err());
        s.rename_group(group, "Play").unwrap();
        s.set_scene_group(first, Some(group)).unwrap();
        let copy = s.duplicate_scene(first).unwrap();
        assert!(s.collection.scenes.iter().any(|x| x.id == copy && x.group == Some(group)));
        s.remove_group(group).unwrap();
        assert_eq!(s.collection.scenes.len(), 2);
        assert!(s.collection.groups.is_empty());
    }

    #[test]
    fn audio_channels() {
        let mut s = Studio::default();
        let discord = |exe: &str| SourceKind::AppAudio { exe: exe.into() };
        s.add_source(None, "Discord", discord("Discord.exe")).unwrap();
        assert!(s.add_source(None, "Discord", discord("discord.exe")).is_err());
        let other = s.add_scene("two").unwrap();
        s.add_source(Some(other), "Discord", discord("discord.exe")).unwrap();
        assert_eq!(s.collection.sources.len(), 1);
        assert_eq!(channel_name("VALORANT-Win64-Shipping.exe"), "VALORANT");
        assert!(s.add_source(None, "x", discord("C:\\x\\a.exe")).is_err());
        s.set_level("Mic", Some(9.0), None).unwrap();
        s.set_level("Mic", None, Some(true)).unwrap();
        assert_eq!(s.audio.level("Mic"), Level { gain: 4.0, muted: true, duck: false, monitor: false });
        assert_eq!(s.audio.level("Desktop"), Level::default());
    }

    #[test]
    fn a_window_with_sound_is_a_channel() {
        let window = |audio| SourceKind::WindowCapture { title: "t".into(), class: "c".into(), exe: "game.exe".into(), audio };
        let mut s = Studio::default();
        s.add_source(None, "Mic", SourceKind::AudioInput { device: String::new() }).unwrap();
        s.add_source(None, "Mic", window(false)).unwrap();
        let id = s.collection.sources.values().find(|x| !x.kind.is_audio()).unwrap().id;
        assert!(s.add_filter(id, FilterKind::Limiter { threshold_db: -3.0 }).is_err());
        s.update_source(id, window(true)).unwrap();
        assert_eq!(s.collection.sources[&id].name, "Mic 2");
        // Both its picture and its sound can be filtered.
        s.add_filter(id, FilterKind::Limiter { threshold_db: -3.0 }).unwrap();
        s.add_filter(id, FilterKind::VIDEO[0]).unwrap();
        s.set_level("Mic 2", Some(0.5), None).unwrap();
        assert!(s.rename_source(id, "Mic").is_err());
        s.rename_source(id, "Game").unwrap();
        assert_eq!(s.audio.level("Game").gain, 0.5);
    }

    #[test]
    fn old_sound_settings_become_sources() {
        let mut s = Studio { sound_as_sources: false, ..Studio::default() };
        s.audio.desktop_device = DEVICE_OFF.into();
        s.audio.apps = vec!["Discord.exe".into()];
        s.migrate_sound();
        let names: Vec<_> = s.active().items.iter().map(|i| s.collection.sources[&i.source].name.clone()).collect();
        assert_eq!(names, ["Discord", "Mic"]);
        assert!(s.sound_as_sources && s.audio.apps.is_empty());
    }

    #[test]
    fn preview_and_transition_need_studio_mode() {
        let mut s = Studio::default();
        let first = s.active_scene;
        let second = s.add_scene("Second").unwrap();
        assert!(s.select_preview(second).is_err());
        assert!(s.studio_transition().is_err());
        assert_eq!(s.active_scene, first);
        s.set_studio_mode(true);
        s.select_preview(second).unwrap();
        assert_eq!((s.program_scene(), s.active_scene), (first, second));
        s.studio_transition().unwrap();
        assert_eq!((s.program_scene(), s.active_scene), (second, first));
        s.studio_transition().unwrap();
        assert_eq!((s.program_scene(), s.active_scene), (first, second));
    }

    #[test]
    fn transition_sends_edits_and_swaps_only_different_scenes() {
        let mut s = Studio::default();
        let first = s.active_scene;
        let item = s.add_source(None, "red", SourceKind::Color { rgba: vec![255, 0, 0, 255] }).unwrap();
        let second = s.add_scene("two").unwrap();
        s.set_studio_mode(true);
        // The same scene on both sides: the edit goes out and the preview stays.
        s.update_item(item, &ItemPatch { x: Some(50.0), ..Default::default() }).unwrap();
        s.studio_transition().unwrap();
        assert_eq!((s.program_scene(), s.active_scene), (first, first));
        assert_eq!(s.on_air().active().items[0].transform.x, 50.0);
        // Edits of the scene that leaves the air go out too, and it comes to the preview with them.
        s.update_item(item, &ItemPatch { x: Some(80.0), ..Default::default() }).unwrap();
        s.select_preview(second).unwrap();
        s.studio_transition().unwrap();
        assert_eq!((s.program_scene(), s.active_scene), (second, first));
        assert_eq!(s.active().items[0].transform.x, 80.0);
        assert_eq!(s.program.as_ref().unwrap().collection, s.collection);
        // A removed scene cannot come back to the preview.
        s.select_preview(first).unwrap();
        s.remove_scene(second).unwrap();
        s.studio_transition().unwrap();
        assert_eq!((s.program_scene(), s.active_scene), (first, first));
    }

    #[test]
    fn studio_mode_holds_changes_until_they_are_sent() {
        let mut s = Studio::default();
        let first = s.active_scene;
        let item = s.add_source(None, "red", SourceKind::Color { rgba: vec![255, 0, 0, 255] }).unwrap();
        let second = s.add_scene("two").unwrap();
        s.set_studio_mode(true);
        s.update_item(item, &ItemPatch { x: Some(50.0), ..Default::default() }).unwrap();
        assert_eq!(s.on_air().active().items[0].transform.x, 0.0);
        s.set_active(second).unwrap();
        assert_eq!((s.on_air().active_scene, s.program_scene()), (first, first));
        s.publish();
        assert_eq!(s.on_air().active_scene, second);
        // A shortcut goes out at once and leaves the edited scene alone.
        s.cut_to(first).unwrap();
        assert_eq!((s.program_scene(), s.active_scene), (first, second));
        assert_eq!(s.on_air().active().items[0].transform.x, 50.0);
        s.set_studio_mode(false);
        assert_eq!((s.active_scene, s.program.is_none()), (first, true));
    }

    #[test]
    fn guards() {
        let mut s = Studio::default();
        assert!(s.remove_scene(s.active_scene).is_err());
        assert!(s.add_source(None, "t", SourceKind::TwitchAlerts).is_err());
        assert!(s.add_source(None, "t", SourceKind::Countdown(live_scene::Countdown { seconds: 0, ..Default::default() })).is_err());
        assert!(s.set_twitch_channel("#Some_Channel").is_ok() && s.twitch_channel == "some_channel");
        assert!(s.set_twitch_channel("a b\r\nQUIT").is_err());
        assert!(s.set_video(&VideoPatch { fps: Some(144), ..Default::default() }).is_err());
        assert!(!s.allow_agent_stream_control);
    }
}

#[test]
fn stream_delay_is_optional_and_bounded() {
    let mut s = Studio::default();
    assert_eq!(s.video.stream_delay_secs, 0);
    let patch = |seconds| VideoPatch { stream_delay_secs: Some(seconds), ..Default::default() };
    s.set_video(&patch(120)).unwrap();
    assert!(s.set_video(&patch(121)).is_err());
    assert_eq!(s.video.stream_delay_secs, 120);
    s.set_video(&patch(0)).unwrap();
    assert_eq!(s.video.stream_delay_secs, 0);
}

#[test]
fn low_power_studio_starts_at_720p30() {
    let s = Studio::fresh(true);
    assert_eq!((s.video.canvas_width, s.video.canvas_height), (1280, 720));
    assert_eq!((s.video.output_width, s.video.output_height, s.video.fps), (1280, 720, 30));
    assert_eq!(s.video.encoder, live_core::EncoderChoice::Auto);
    assert_eq!(s.preview_height, 360);
    assert_eq!(Studio::fresh(false).video, VideoOutputConfig::default());
}

#[test]
fn low_power_preserves_existing_canvas() {
    let mut s = Studio::default();
    s.video.encoder = live_core::EncoderChoice::Nvenc;
    s.apply_low_power();
    assert_eq!((s.video.canvas_width, s.video.canvas_height), (1920, 1080));
    assert_eq!(s.video.encoder, live_core::EncoderChoice::Auto);
    assert_eq!(s.video.bitrate_kbps, 3500);
}
