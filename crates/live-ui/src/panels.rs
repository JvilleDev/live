use crate::menu::Entry;
use crate::components::{self, Help as _, ACCENT, AMBER,GREEN, HOVER, LINE, MUTED, PANEL, RAISED, TEXT, chip, control_button, icon, icon_button, list_row, muted_text, primary_button};
use futures::StreamExt;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Bounds, ClickEvent, Context, Div, MouseButton, MouseDownEvent, Pixels, Entity, EventEmitter, FocusHandle, FontWeight, ease_out_quint, Focusable, IntoElement, Render, RenderImage, Stateful, Subscription, Window, div,
    prelude::*, px, relative, rgb, rgba,
};
use live_core::Metric;
use live_engine::{Effect, Engine, ItemPatch, Service, StreamState, Studio, Transition, platforms, scene::{GroupId, Listed, Scene, SceneGroup, SceneId, SourceKind}, secrets, twitch::Login};
use crate::output_controls::OutputControls;
use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

/// The item picked in the Sources list or the preview.
#[derive(Default)]
pub(crate) struct SelectedItem(pub Option<live_engine::scene::ItemId>);
impl gpui_kit::Global for SelectedItem {}

pub(crate) fn selected(cx: &App) -> Option<live_engine::scene::ItemId> {
    cx.try_global::<SelectedItem>().and_then(|s| s.0)
}

/// MCP endpoint, or why it is not running (set once at startup).
pub static MCP_URL: OnceLock<Result<String, String>> = OnceLock::new();
/// Access from the local network, when it could be prepared (set once at startup).
pub static LAN: OnceLock<Arc<live_mcp::Lan>> = OnceLock::new();
/// Why `LAN` is empty.
pub static LAN_ERROR: OnceLock<String> = OnceLock::new();

/// Every dockable panel kind. `name()` is persisted in layouts: never rename a variant's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelKind {
    Preview,
    Program,
    Scenes,
    Sources,
    Components,
    AudioMixer,
    Transitions,
    StreamControls,
    Connections,
    TwitchChat,
    StreamInfo,
    ActivityFeed,
    DiscordVoice,
    AvatarController,
    MusicPlayer,
    GlobalOverlays,
    Performance,
}

impl PanelKind {
    pub const ALL: [PanelKind; 17] = [
        Self::Preview, Self::Program, Self::Scenes, Self::Sources, Self::Components,
        Self::AudioMixer, Self::Transitions, Self::StreamControls, Self::Connections, Self::TwitchChat, Self::StreamInfo,
        Self::ActivityFeed, Self::DiscordVoice, Self::AvatarController, Self::MusicPlayer,
        Self::GlobalOverlays, Self::Performance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Program => "program",
            Self::Scenes => "scenes",
            Self::Sources => "sources",
            Self::Components => "components",
            Self::AudioMixer => "audio_mixer",
            Self::Transitions => "transitions",
            Self::StreamControls => "stream_controls",
            Self::Connections => "connections",
            Self::TwitchChat => "twitch_chat",
            Self::StreamInfo => "stream_info",
            Self::ActivityFeed => "activity_feed",
            Self::DiscordVoice => "discord_voice",
            Self::AvatarController => "avatar_controller",
            Self::MusicPlayer => "music_player",
            Self::GlobalOverlays => "global_overlays",
            Self::Performance => "performance",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Preview => "Preview",
            Self::Program => "Program",
            Self::Scenes => "Scenes",
            Self::Sources => "Sources",
            Self::Components => "Components",
            Self::AudioMixer => "Audio Mixer",
            Self::Transitions => "Scene Transitions",
            Self::StreamControls => "Controls",
            Self::Connections => "Connections",
            Self::TwitchChat => "Chat",
            Self::StreamInfo => "Stream Info",
            Self::ActivityFeed => "Activity",
            Self::DiscordVoice => "Discord Voice",
            Self::AvatarController => "Avatar",
            Self::MusicPlayer => "Music",
            Self::GlobalOverlays => "Global Overlays",
            Self::Performance => "Performance",
        }
    }

    /// Panels without a body yet show a "coming soon" placeholder and are not in the default layout.
    fn implemented(self) -> bool {
        !matches!(
            self,
            Self::Program | Self::Components | Self::ActivityFeed | Self::DiscordVoice | Self::AvatarController | Self::MusicPlayer | Self::GlobalOverlays
        )
    }

    #[cfg(test)]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }
}

pub struct LivePanel {
    kind: PanelKind,
    pub(crate) focus: FocusHandle,
    pub(crate) engine: Arc<Engine>,
    pub(crate) image: Option<(u64, Arc<RenderImage>)>,
    /// The stream's picture, shown beside the editable one in studio mode.
    pub(crate) program_image: Option<(u64, Arc<RenderImage>)>,
    /// Where the preview was last drawn, to map the pointer onto the canvas.
    pub(crate) preview_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) dragging: Option<crate::preview::Dragging>,
    pub(crate) message: Option<String>,
    /// Smoothed meter levels in dBFS and when they were last advanced.
    levels: Vec<f32>,
    levels_at: Instant,
    faders: HashMap<String, (Entity<SliderState>, Subscription)>,
    /// The progress bar of each playlist, and the one being dragged.
    seekers: HashMap<live_engine::scene::SourceId, (Entity<SliderState>, Subscription)>,
    seeking: Option<live_engine::scene::SourceId>,
    channel_input: Option<Entity<InputState>>,
    chat_filter: Option<String>,
    message_input: Option<Entity<InputState>>,
    /// The platform chosen to write in.
    chat_to: Option<&'static str>,
    title_input: Option<Entity<InputState>>,
    category_input: Option<Entity<InputState>>,
    /// The category being typed, while suggestions for it are wanted.
    category_query: Option<String>,
    /// Counts keystrokes, to search only once typing pauses.
    category_typed: u64,
    /// Title and category last copied from Twitch into those inputs.
    info_filled: Option<(String, String)>,
    /// The fade's duration field, and what it was last filled with.
    duration: Option<(Entity<InputState>, Subscription)>,
    duration_for: Option<u32>,
    /// The scene or group whose name is being typed.
    renaming: Option<(Renaming, Entity<InputState>, Subscription)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Renaming {
    Scene(SceneId),
    Group(GroupId),
}

impl LivePanel {
    pub fn new(kind: PanelKind, engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        // Poll the engine; video and meters refresh faster than the rest.
        let period = if kind == PanelKind::AudioMixer { 33 } else { 150 };
        if matches!(kind, PanelKind::Preview | PanelKind::Program) {
            Self::follow_video(&engine, cx);
        } else if kind.implemented() {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_millis(period)).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        Self {
            kind,
            focus: cx.focus_handle(),
            engine,
            image: None,
            program_image: None,
            preview_bounds: Rc::default(),
            dragging: None,
            message: None,
            levels: vec![],
            levels_at: Instant::now(),
            faders: HashMap::new(),
            seekers: HashMap::new(),
            seeking: None,
            channel_input: None,
            chat_filter: None,
            message_input: None,
            chat_to: None,
            title_input: None,
            category_input: None,
            category_query: None,
            category_typed: 0,
            info_filled: None,
            duration: None,
            duration_for: None,
            renaming: None,
        }
    }

    /// Turn a row's name into a text field; Enter or clicking away keeps what was typed.
    fn rename(&mut self, what: Renaming, current: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx));
        input.update(cx, |s, cx| {
            s.set_value(current, window, cx);
            s.focus(window, cx);
        });
        let watch = cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) && this.renaming.take().is_some() {
                let name = input.read(cx).value().to_string();
                this.edit(cx, |s| match what {
                    Renaming::Scene(id) => s.rename_scene(id, &name),
                    Renaming::Group(id) => s.rename_group(id, &name),
                });
            }
        });
        self.renaming = Some((what, input, watch));
        cx.notify();
    }

    /// The name, or the field replacing it while it is edited.
    fn name_or_field(&self, what: Renaming, name: String) -> Div {
        let label = div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap();
        match &self.renaming {
            Some((w, input, _)) if *w == what => label.child(Input::new(input)),
            _ => label.child(name),
        }
    }

    /// Apply a document change; show the reason if it is rejected.
    pub(crate) fn edit<T>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut live_engine::Studio) -> Result<T, String>) {
        // A click during a transition is ignored, without a message that would stay on screen.
        self.message = self.engine.edit(f).err().filter(|e| e != live_engine::TRANSITION_RUNNING);
        cx.notify();
    }
}

impl BasePanel for LivePanel {
    fn panel_name(&self) -> &'static str {
        self.kind.name()
    }
}

impl Panel for LivePanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // In studio mode it holds the preview and the program. Only the shown title changes: the
        // name saved in layouts stays.
        let studio_mode = self.kind == PanelKind::Preview && self.engine.studio().program.is_some();
        components::heading(if studio_mode { "Studio" } else { self.kind.title() }).font_weight(FontWeight::MEDIUM)
    }

    /// On the preview, how sharp its picture is, one click away. The same setting as in Settings.
    fn title_suffix(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.kind != PanelKind::Preview {
            return None;
        }
        let current = self.engine.studio().preview_height;
        let chips = [360u32, 720, 1080].map(|height| {
            chip(("preview-height", height as usize), format!("{height}p"))
                .h(px(18.))
                .px(px(6.))
                .text_size(px(11.))
                // The chosen one by its text: a chip has its own background under the pointer.
                .when(height == current, |c| c.text_color(rgb(0xffffff)).border_1().border_color(rgb(ACCENT)))
                .help("Resolution of the preview inside the app; it does not affect the stream or recordings")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.edit(cx, |s| {
                        s.preview_height = height;
                        Ok(())
                    })
                }))
        });
        Some(div().flex().items_center().gap(px(4.)).children(chips))
    }
}

impl EventEmitter<PanelEvent> for LivePanel {}

impl Focusable for LivePanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

const FLOOR_DB: f32 = -60.0;
/// Top of the volume sliders.
const MAX_DB: f32 = 12.0;

fn gain_to_db(gain: f32) -> f32 {
    (20.0 * gain.max(1e-5).log10()).clamp(FLOOR_DB, MAX_DB)
}

/// The bottom of the slider is silence.
fn db_to_gain(db: f32) -> f32 {
    if db <= FLOOR_DB { 0.0 } else { 10f32.powf(db / 20.0) }
}

/// Meter fall speed; rises are nearly immediate.
const RELEASE_DB_PER_S: f32 = 30.0;

/// Fast attack, constant-rate release.
fn smooth(shown: f32, target: f32, dt: f32) -> f32 {
    if target > shown {
        shown + (target - shown) * (1.0 - (-dt / 0.03).exp())
    } else {
        (shown - RELEASE_DB_PER_S * dt).max(target)
    }
}

fn unavailable() -> Div {
    div().text_color(rgb(MUTED)).italic().child("Unavailable")
}

fn fmt(m: &Metric<f32>, unit: &str, decimals: usize) -> Div {
    match m {
        Metric::Value(v) => div().text_color(rgb(TEXT)).child(format!("{v:.decimals$} {unit}")),
        Metric::Unavailable => unavailable(),
    }
}

fn row(label: &str, value: Div) -> Div {
    div().flex().justify_between().gap(px(8.)).min_h(px(22.)).items_center().child(muted_text(label.to_string())).child(value)
}

/// Centered icon, title and hint for a panel with nothing to show.
fn empty_state(icon_name: &'static str, title: &'static str, hint: &'static str) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(12.))
        .text_center()
        .child(
            div()
                .w(px(44.))
                .h(px(44.))
                .rounded_full()
                .bg(rgb(RAISED))
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(MUTED))
                .child(icon(icon_name).size(px(20.))),
        )
        .child(components::heading(title).text_size(px(13.)))
        .child(div().text_size(px(11.)).text_color(rgb(MUTED)).child(hint))
}

fn add_source_button(id: &'static str) -> Stateful<Div> {
    primary_button(id, "Add source").flex_row_reverse().child(icon("plus")).on_click(|_, _, cx| crate::add_source::request(cx))
}

pub(crate) fn source_icon(kind: &SourceKind) -> &'static str {
    match kind {
        SourceKind::WindowCapture { .. } => "app-window",
        SourceKind::MonitorCapture { .. } => "monitor",
        SourceKind::Image { .. } => "image",
        SourceKind::Color { .. } => "palette",
        SourceKind::Video { .. } => "film",
        SourceKind::Camera { .. } => "camera",
        SourceKind::ExternalCam { .. } => "smartphone",
        SourceKind::Slideshow { .. } => "images",
        SourceKind::MusicPlaylist { .. } => "music",
        SourceKind::AudioInput { .. } => "mic",
        SourceKind::AudioOutput { .. } => "volume-2",
        SourceKind::AppAudio { .. } => "audio-lines",
        SourceKind::Text { .. } => "type",
        SourceKind::Countdown(_) => "timer",
        SourceKind::Avatar { .. } => "user-round",
        SourceKind::LiveCaptions { .. } => "captions",
        SourceKind::TwitchChat { .. } => "message-square",
        SourceKind::Alerts { .. } => "bell",
        SourceKind::TwitchViewers { .. } => "eye",
        SourceKind::DiscordVoice { .. } => "headphones",
        SourceKind::Browser { .. } => "globe",
        SourceKind::NestedScene { .. } => "clapperboard",
        _ => "layers",
    }
}

/// Minutes and seconds, with hours once there are any.
fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// The meter's zones: where each starts, ends, and its color.
const ZONES: [(f32, f32, u32); 3] = [(FLOOR_DB, -20.0, GREEN), (-20.0, -9.0, AMBER), (-9.0, 0.0, ACCENT)];
/// Levels written beside the meter.
const MARKS: [i32; 8] = [0, -6, -12, -18, -24, -36, -48, -60];
/// Room above and below the meter, so the numbers at its ends are not cut.
const METER_PAD: f32 = 6.;

/// Where a level sits, from the top of the meter (0) to its bottom (1).
fn from_top(db: f32) -> f32 {
    (db / FLOOR_DB).clamp(0.0, 1.0)
}

/// The numbers and their little lines.
fn db_scale() -> Div {
    let mut marks = div().relative().h_full().w(px(24.));
    for db in MARKS {
        marks = marks.child(
            div()
                .absolute()
                .right_0()
                .top(relative(from_top(db as f32)))
                .mt(px(-6.))
                .h(px(12.))
                .flex()
                .items_center()
                .gap(px(2.))
                .text_size(px(9.))
                .text_color(rgb(MUTED))
                .child(db.to_string())
                .child(div().w(px(4.)).h(px(1.)).bg(rgb(0x5a5b63))),
        );
    }
    div().h_full().flex_shrink_0().py(px(METER_PAD)).child(marks)
}

/// The level, over its zones shown dimly, crossed by a line every 3 dB.
fn db_meter(level: f32) -> Div {
    let band = |low: f32, high: f32| div().absolute().left_0().w_full().top(relative(from_top(high))).h(relative(from_top(low) - from_top(high)));
    let mut bar = div().relative().h_full().w(px(14.)).bg(rgb(0x121315));
    for (low, high, color) in ZONES {
        bar = bar.child(band(low, high).bg(rgb(color)).opacity(0.18));
        if level > low {
            bar = bar.child(band(low, level.min(high)).bg(rgb(color)));
        }
    }
    for step in 1..20 {
        let db = -3.0 * step as f32;
        // Every 6 dB the line crosses the whole bar.
        let width = if step % 2 == 0 { 14. } else { 5. };
        bar = bar.child(div().absolute().left_0().top(relative(from_top(db))).w(px(width)).h(px(1.)).bg(rgba(0x000000a0)));
    }
    div().h_full().flex_shrink_0().py(px(METER_PAD)).child(bar)
}

impl LivePanel {
    /// Redraw as each preview picture arrives. A plain 33 ms timer drifts against the engine's
    /// frames (Windows rounds it to ~47 ms), which shows as stutter.
    fn follow_video(engine: &Arc<Engine>, cx: &mut Context<Self>) {
        let (mut tx, mut rx) = futures::channel::mpsc::channel::<()>(1);
        // Weak, so this thread never keeps the engine running.
        let engine = Arc::downgrade(engine);
        std::thread::spawn(move || {
            let mut seen = 0;
            while !tx.is_closed() {
                std::thread::sleep(Duration::from_millis(4));
                let Some(engine) = engine.upgrade() else { break };
                let seq = engine.preview_seq();
                if seq != seen {
                    seen = seq;
                    let _ = tx.try_send(());
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn scenes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let studio = self.engine.studio();
        let mut list = div().id("scene-list").flex_1().overflow_y_scroll().flex().flex_col();
        // Counts the scene rows, for their element ids.
        let mut at = 0;
        for (j, line) in studio.collection.listed().into_iter().enumerate() {
            match line {
                Listed::Scene(scene) => {
                    list = list.child(self.scene_row(&studio, scene, at, cx));
                    at += 1;
                }
                Listed::Group(group, scenes) => {
                    list = list.child(self.group_row(&studio, group, &scenes, j, cx));
                    if !group.collapsed {
                        for scene in scenes {
                            list = list.child(self.scene_row(&studio, scene, at, cx));
                            at += 1;
                        }
                    }
                }
            }
        }
        let next = studio.collection.scenes.len() + 1;
        let next_group = studio.collection.groups.len() + 1;
        let active = studio.active_scene;
        let footer = div()
            .p(px(4.))
            .flex()
            .gap(px(2.))
            .child(icon_button("scene-add", "plus").help("Add a new scene and select it").on_click(cx.listener(move |this, _, _, cx| {
                this.edit(cx, |s| {
                    let id = s.add_scene(&format!("Scene {next}"))?;
                    s.set_active(id)
                })
            })))
            .child(icon_button("scene-group-add", "folder-plus").help("New group: a folder to keep scenes together").on_click(cx.listener(move |this, _, window, cx| this.new_group(next_group, None, window, cx))))
            .child(icon_button("scene-del", "trash").help("Remove the selected scene").on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.remove_scene(active)))))
            .child(icon_button("scene-up", "chevron-up").help("Move the selected scene up").on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.step_scene(active, true)))))
            .child(icon_button("scene-down", "chevron-down").help("Move the selected scene down").on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.step_scene(active, false)))));
        let mut col = div().size_full().flex().flex_col().child(list);
        for m in studio.load_warning.iter().chain(&self.message) {
            col = col.child(div().px(px(8.)).text_size(px(11.)).text_color(rgb(ACCENT)).child(m.clone()));
        }
        let locked = studio.transitioning;
        let content = components::disabled_when(col.child(footer), locked);
        if locked {
            let phase = if self.engine.snapshot().loading_scene { "Loading scene" } else { "Transition in progress" };
            return div().relative().size_full().child(content)
                .child(div().absolute().bottom(px(5.)).right(px(8.)).px(px(6.)).rounded(px(4.)).bg(rgb(PANEL))
                    .text_size(px(11.)).text_color(rgb(AMBER)).child(phase)).into_any_element();
        }
        content.into_any_element()
    }

    /// A new group, with `scene` already in it if one is given, and its name ready to be typed.
    fn new_group(&mut self, number: usize, scene: Option<SceneId>, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("Group {number}");
        let made = self.engine.edit(|s| {
            let group = s.add_group(&name)?;
            if let Some(scene) = scene {
                s.set_scene_group(scene, Some(group))?;
            }
            Ok(group)
        });
        match made {
            Ok(group) => {
                self.message = None;
                self.rename(Renaming::Group(group), name, window, cx);
            }
            Err(e) => {
                self.message = Some(e);
                cx.notify();
            }
        }
    }

    fn scene_row(&self, studio: &Studio, scene: &Scene, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = scene.id;
        let name = scene.name.clone();
        let menu_name = scene.name.clone();
        let group = studio.collection.group_of(scene).map(|g| g.id);
        let others: Vec<(GroupId, String)> = studio.collection.groups.iter().filter(|g| Some(g.id) != group).map(|g| (g.id, g.name.clone())).collect();
        let next_group = studio.collection.groups.len() + 1;
        let on_top = studio.overlay_scene == Some(id);
        // In studio mode the picked row is the one being edited, not always the one on air.
        let on_air = studio.program.is_some() && studio.program_scene() == id;
        let row = list_row(("scene", i), id == studio.active_scene);
        // Set in from the name of its group.
        let row = if group.is_some() { row.pl(px(24.)) } else { row };
        row.on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
            match this.engine.select_scene(id) {
                Ok(false) => return,
                Ok(true) => this.message = None,
                Err(e) => this.message = Some(e),
            }
            cx.notify();
            if e.click_count() == 2 {
                this.rename(Renaming::Scene(id), name.clone(), window, cx);
            }
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
            let engine = this.engine.clone();
            let panel = cx.weak_entity();
            let current = menu_name.clone();
            let mut entries = vec![
                crate::menu::item("Rename", move |window, cx| {
                    let current = current.clone();
                    let _ = panel.update(cx, |this, cx| this.rename(Renaming::Scene(id), current, window, cx));
                }),
                crate::menu::change("Duplicate", &engine, move |s| s.duplicate_scene(id).and_then(|new| s.set_active(new))),
                crate::menu::change(if on_top { "Stop showing over all scenes" } else { "Show over all scenes" }, &engine, move |s| s.set_overlay_scene((!on_top).then_some(id))),
                crate::menu::Entry::Separator,
                crate::menu::change("Move up", &engine, move |s| s.step_scene(id, true)),
                crate::menu::change("Move down", &engine, move |s| s.step_scene(id, false)),
                crate::menu::Entry::Separator,
                {
                    let (engine, others, panel) = (engine.clone(), others.clone(), cx.weak_entity());
                    crate::menu::item("Move to group\u{2026}", move |window, cx| {
                        let mut choices: Vec<_> = others
                            .iter()
                            .map(|(group, name)| {
                                let group = *group;
                                crate::menu::change(name.clone(), &engine, move |s| s.set_scene_group(id, Some(group)))
                            })
                            .collect();
                        if !choices.is_empty() {
                            choices.push(crate::menu::Entry::Separator);
                        }
                        let panel = panel.clone();
                        choices.push(crate::menu::item("New group", move |window, cx| {
                            let _ = panel.update(cx, |this, cx| this.new_group(next_group, Some(id), window, cx));
                        }));
                        crate::menu::open(window.mouse_position(), choices, cx);
                    })
                },
            ];
            if group.is_some() {
                entries.push(crate::menu::change("Remove from group", &engine, move |s| s.set_scene_group(id, None)));
            }
            entries.push(crate::menu::Entry::Separator);
            entries.push(crate::menu::change("Remove", &engine, move |s| s.remove_scene(id)));
            crate::menu::open(e.position, entries, cx);
        }))
        .child(self.name_or_field(Renaming::Scene(id), scene.name.clone()))
        .children((studio.transitioning && studio.program_scene() == id).then(|| icon("refresh-cw").text_color(rgb(AMBER))))
        .children(on_top.then(|| icon("pin").text_color(rgb(ACCENT))))
        .children(on_air.then(|| icon("radio").text_color(rgb(ACCENT))))
    }

    /// The line of a group: a click folds or unfolds it, a double click renames it.
    fn group_row(&self, studio: &Studio, group: &SceneGroup, scenes: &[&Scene], i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, collapsed, empty) = (group.id, group.collapsed, scenes.is_empty());
        let name = group.name.clone();
        let menu_name = group.name.clone();
        // While folded, the group shows the marks of the scenes it hides.
        let holds = |scene: SceneId| collapsed && scenes.iter().any(|s| s.id == scene);
        let on_top = studio.overlay_scene.is_some_and(holds);
        let on_air = studio.program.is_some() && holds(studio.program_scene());
        list_row(("scene-group", i), holds(studio.active_scene))
            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                // A click in the name being typed is for the field.
                if this.renaming.as_ref().is_some_and(|r| r.0 == Renaming::Group(id)) {
                    return;
                }
                let folded = this.engine.studio().collection.groups.iter().any(|g| g.id == id && g.collapsed);
                this.edit(cx, |s| s.set_group_collapsed(id, !folded));
                // The first of the two clicks folded it, and this one has just put it back.
                if e.click_count() == 2 {
                    this.rename(Renaming::Group(id), name.clone(), window, cx);
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                let engine = this.engine.clone();
                let panel = cx.weak_entity();
                let current = menu_name.clone();
                let mut entries = vec![
                    crate::menu::item("Rename", move |window, cx| {
                        let current = current.clone();
                        let _ = panel.update(cx, |this, cx| this.rename(Renaming::Group(id), current, window, cx));
                    }),
                    crate::menu::change(if collapsed { "Expand" } else { "Collapse" }, &engine, move |s| s.set_group_collapsed(id, !collapsed)),
                ];
                if !empty {
                    entries.push(crate::menu::Entry::Separator);
                    entries.push(crate::menu::change("Move up", &engine, move |s| s.step_group(id, true)));
                    entries.push(crate::menu::change("Move down", &engine, move |s| s.step_group(id, false)));
                }
                entries.push(crate::menu::Entry::Separator);
                entries.push(crate::menu::change("Delete group (keeps scenes)", &engine, move |s| s.remove_group(id)));
                crate::menu::open(e.position, entries, cx);
            }))
            .child(icon(if collapsed { "chevron-right" } else { "chevron-down" }).text_color(rgb(MUTED)))
            .child(self.name_or_field(Renaming::Group(id), group.name.clone()).font_weight(FontWeight::SEMIBOLD))
            .children(on_top.then(|| icon("pin").text_color(rgb(ACCENT))))
            .children(on_air.then(|| icon("radio").text_color(rgb(ACCENT))))
            .child(muted_text(scenes.len().to_string()))
    }

    fn sources(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // A right click that is not on a source offers to add one.
        let add_menu = |e: &MouseDownEvent, _: &mut Window, cx: &mut App| {
            crate::menu::open(e.position, vec![crate::menu::item("Add source\u{2026}", |_, cx| crate::add_source::request(cx))], cx);
        };
        let studio = self.engine.studio();
        let snap = self.engine.snapshot();
        let mut list = div().id("source-list").flex_1().overflow_y_scroll().flex().flex_col().on_mouse_down(MouseButton::Right, add_menu);
        let items = &studio.active().items;
        if items.is_empty() {
            return empty_state("layers", "No sources yet", "Everything you add shows up here.").child(add_source_button("sources-add")).on_mouse_down(MouseButton::Right, add_menu).into_any_element();
        }
        // Top of the list = top layer.
        for (i, item) in items.iter().enumerate().rev() {
            let (id, visible) = (item.id, item.visible);
            let source = studio.collection.sources.get(&item.source);
            let name = source.map(|s| s.name.clone()).unwrap_or_default();
            let type_icon = source.map_or("layers", |s| source_icon(&s.kind));
            let error = snap.sources.iter().find(|s| s.source == item.source).and_then(|s| s.error.clone());
            let (source_id, locked) = (item.source, item.locked);
            let mut label = div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(name);
            if !visible {
                label = label.text_color(rgb(MUTED));
            }
            if let Some(e) = error {
                label = label.child(div().text_size(px(11.)).text_color(rgb(AMBER)).child(e));
            }
            let picked_row = selected(cx) == Some(id);
            let mut row = list_row(("item", i), picked_row);
            // As in OBS, a color tints the whole row, more while it is picked.
            if let Some([r, g, b]) = source.and_then(|s| s.color) {
                row = row.bg(rgba(u32::from_be_bytes([r, g, b, if picked_row { 0x99 } else { 0x55 }])));
            }
            list = list.child(
                row
                    // As in OBS, a double click opens the properties and a right click the menu.
                    .on_click(cx.listener(move |_, e: &ClickEvent, _, cx| {
                        cx.set_global(SelectedItem(Some(id)));
                        if e.click_count() == 2 {
                            crate::add_source::edit(source_id, cx);
                        }
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.set_global(SelectedItem(Some(id)));
                        crate::menu::open(e.position, crate::menu::item_entries(&this.engine, id), cx);
                        // Or the list behind would replace this menu with its own.
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(icon(type_icon).text_color(rgb(if visible { TEXT } else { MUTED })))
                    .child(label)
                    .child(icon_button(("eye", i), if visible { "eye" } else { "eye-off" }).help(if visible { "Hide this source in this scene" } else { "Show this source in this scene" }).on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(cx, |s| s.update_item(id, &ItemPatch { visible: Some(!visible), ..Default::default() }))
                    })))
                    .child(
                        icon_button(("lock", i), if locked { "lock" } else { "lock-open" })
                            .when(locked, |b| b.text_color(rgb(AMBER)))
                            .help(if locked { "Unlock: allow moving and resizing it in the preview" } else { "Lock: keep it from being moved or resized in the preview" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.edit(cx, |s| s.update_item(id, &ItemPatch { locked: Some(!locked), ..Default::default() }))
                            })),
                    ),
            );
        }
        // The buttons act on the picked source.
        let picked = selected(cx).and_then(|id| items.iter().position(|i| i.id == id)).map(|at| (items[at].id, items[at].source, at));
        let dim = |b: Stateful<Div>| if picked.is_some() { b } else { b.opacity(0.4) };
        let footer = div()
            .p(px(4.))
            .flex()
            .gap(px(2.))
            .child(icon_button("source-add", "plus").help("Add a source to this scene").on_click(|_, _, cx| crate::add_source::request(cx)))
            .child(dim(icon_button("source-del", "trash").help("Remove the selected source from this scene")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some((id, ..)) = picked {
                    this.edit(cx, |s| s.remove_item(id));
                }
            })))
            .child(dim(icon_button("source-props", "settings").help("Properties of the selected source")).on_click(move |_, _, cx| {
                if let Some((_, source, _)) = picked {
                    crate::add_source::edit(source, cx);
                }
            }))
            .child(dim(icon_button("source-up", "chevron-up").help("Bring the selected source forward, over the others")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some((id, _, at)) = picked {
                    this.edit(cx, |s| s.reorder_item(id, at + 1));
                }
            })))
            .child(dim(icon_button("source-down", "chevron-down").help("Send the selected source back, behind the others")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some((id, _, at)) = picked {
                    this.edit(cx, |s| s.reorder_item(id, at.saturating_sub(1)));
                }
            })));
        let mut col = div().size_full().flex().flex_col().child(list);
        if let Some(m) = &self.message {
            col = col.child(div().px(px(8.)).text_size(px(11.)).text_color(rgb(ACCENT)).child(m.clone()));
        }
        col.child(footer).into_any_element()
    }

    /// OBS's "Scene Transitions": a selector, add / remove / properties, and the duration.
    fn transitions(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let studio = self.engine.studio();
        let t = studio.transition;
        let custom = studio.current_custom().map(|c| (c.name.clone(), c.effect.clone()));
        let chosen = custom.as_ref().map(|c| c.0.clone());
        let current = chosen.clone().unwrap_or_else(|| if t.fade { "Fade" } else { "Cut" }.to_string());

        let engine = self.engine.clone();
        let names: Vec<String> = studio.custom_transitions.iter().map(|c| c.name.clone()).collect();
        let shown = current.clone();
        let select = div()
            .id("tr-select")
            .h(px(30.))
            .flex()
            .items_center()
            .justify_between()
            .px(px(8.))
            .rounded(px(3.))
            .bg(rgb(RAISED))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(HOVER)))
            .child(current)
            .child(icon("chevron-down"))
            .help("How one scene gives way to the next");
        let select = crate::menu::dropdown(select, move |_| {
            let mark = |name: &str| if name == shown { format!("\u{2713} {name}") } else { name.to_string() };
            let mut entries = vec![
                crate::menu::change(mark("Cut"), &engine, move |s| s.set_transition(Transition { fade: false, ..t })),
                crate::menu::change(mark("Fade"), &engine, move |s| s.set_transition(Transition { fade: true, ..t })),
            ];
            for name in &names {
                let pick = name.clone();
                entries.push(crate::menu::change(mark(name), &engine, move |s| s.use_custom(&pick)));
            }
            entries
        });

        // Cut and Fade are built in: they cannot be removed and have nothing else to set.
        let dim = |b: Stateful<Div>| if chosen.is_some() { b } else { b.opacity(0.4) };
        let (removed, edited) = (chosen.clone(), chosen.clone());
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(4.))
            .child(icon_button("tr-add", "plus").bg(rgb(RAISED)).help("Add a transition: swipe, slide, fade to color, wipe or stinger").on_click(|e: &ClickEvent, _, cx| {
                let entries = Effect::kinds().into_iter().map(|kind| {
                    crate::menu::item(format!("{}\u{2026}", kind.label()), move |_, cx| crate::dialogs::new_transition(kind.clone(), cx))
                });
                crate::menu::open(e.position(), entries.collect(), cx);
            }))
            .child(dim(icon_button("tr-remove", "trash").bg(rgb(RAISED)).help(if chosen.is_some() { "Remove this transition" } else { "Cut and Fade are built in: they cannot be removed" })).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(name) = &removed {
                    this.edit(cx, |s| s.remove_custom(name));
                }
            })))
            .child(dim(icon_button("tr-props", "ellipsis-vertical").bg(rgb(RAISED)).help(if chosen.is_some() { "Properties of this transition" } else { "Cut and Fade have no properties" })).on_click(move |_, _, cx| {
                if let Some(name) = &edited {
                    crate::dialogs::edit_transition(name.clone(), cx);
                }
            }));

        let mut col = div().id("transitions").size_full().flex().flex_col().gap(px(6.)).p(px(6.)).overflow_y_scroll().child(select).child(buttons);
        // A stinger lasts as long as its video, and a cut takes no time.
        let timed = match &custom {
            Some((_, effect)) => !matches!(effect, Effect::Stinger { .. }),
            None => t.fade,
        };
        if timed {
            let input = self.duration_field(t.duration_ms, window, cx);
            col = col.child(div().flex().items_center().gap(px(8.)).child(muted_text("Duration (ms)")).child(div().flex_1().child(Input::new(&input))));
        }
        if let Some(m) = &self.message {
            col = col.child(div().text_size(px(11.)).text_color(rgb(ACCENT)).child(m.clone()));
        }
        col.into_any_element()
    }

    /// Typed duration of the fade; Enter or leaving the field applies it.
    fn duration_field(&mut self, now: u32, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if self.duration.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx));
            let watch = cx.subscribe_in(&input, window, |this, input, event, _, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let typed = input.read(cx).value().trim().parse::<u32>().ok();
                let now = this.engine.studio().transition.duration_ms;
                this.duration_for = None;
                if let Some(ms) = typed.filter(|v| *v != now) {
                    this.edit(cx, |s| s.set_duration(ms));
                }
                cx.notify();
            });
            self.duration = Some((input, watch));
        }
        let input = self.duration.as_ref().map(|(i, _)| i.clone()).expect("just created");
        // Refilled when it changes elsewhere, not while typing.
        if self.duration_for != Some(now) {
            self.duration_for = Some(now);
            input.update(cx, |s, cx| s.set_value(now.to_string(), window, cx));
        }
        input
    }

    /// Vertical channel strips: smoothed meter, volume fader, monitor and mute.
    fn mixer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.engine.snapshot();
        let studio = self.engine.studio();
        let now = Instant::now();
        let dt = now.duration_since(self.levels_at).as_secs_f32().min(0.25);
        self.levels_at = now;
        self.levels.resize(snap.audio.len(), FLOOR_DB);
        let mut strips = div().id("mixer").size_full().flex().gap(px(6.)).p(px(8.)).overflow_x_scroll();
        if snap.audio.is_empty() {
            strips = strips.child(muted_text("No sound in this scene \u{2014} add an audio source in Sources"));
        }
        for (i, a) in snap.audio.iter().enumerate() {
            // The document is what the engine follows, so the controls show it at once.
            let level = studio.level(&a.name);
            let muted = level.muted;
            let target = if muted { FLOOR_DB } else { a.peak_db.value().copied().unwrap_or(FLOOR_DB).max(FLOOR_DB) };
            self.levels[i] = smooth(self.levels[i], target, dt);
            let db = self.levels[i];
            let fader = self.fader(&a.name, gain_to_db(level.gain), window, cx);
            // Alerts and the stinger belong to no source.
            let source = a.source.and_then(|id| studio.collection.sources.get(&id));
            let microphone = source.is_some_and(|s| matches!(s.kind, SourceKind::AudioInput { .. }));
            let talking = microphone && muted && snap.talking_muted;
            let reading = match (&a.error, muted, db <= FLOOR_DB) {
                (Some(e), ..) => e.clone(),
                (None, true, _) if talking => "TALKING MUTED".to_string(),
                (None, true, _) => "muted".to_string(),
                (None, false, true) => "-\u{221e} dB".to_string(),
                _ => format!("{db:.0} dB"),
            };
            let glyph = source.map_or(if a.name == live_engine::ALERTS { "bell" } else if a.name == live_engine::TTS { "message-square" } else { "film" }, |s| source_icon(&s.kind));
            let name = a.name.clone();
            let volume = gain_to_db(level.gain);
            let volume = if volume <= FLOOR_DB { "off".to_string() } else { format!("{volume:+.0} dB") };
            let title = div().w_full().flex().items_center().justify_center().gap(px(4.)).overflow_hidden().whitespace_nowrap().child(icon(glyph)).child(a.name.clone());
            let now_db = div()
                .w_full()
                .flex()
                .justify_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(11.))
                .text_color(rgb(if a.error.is_some() || talking { AMBER } else if db > -9.0 { ACCENT } else { MUTED }))
                .child(reading);
            // Grey, so the volume control is not mistaken for a level.
            let slider = div().h_full().py(px(METER_PAD)).flex().child(Slider::new(&fader).vertical().h_full().bg(rgb(0x8d8f96)).text_color(rgb(0xf2f3f5)));
            let mute = icon_button(("mute", i), if muted { "volume-x" } else { "volume-2" })
                .bg(rgb(if muted { ACCENT } else { RAISED }))
                .text_color(rgb(if muted { 0xffffff } else { TEXT }))
                .w(px(28.))
                .tooltip(move |window, cx| Tooltip::new(if muted { "Unmute" } else { "Mute: silence it on the stream and recording" }).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.set_level(&name, None, Some(!muted)))));
            // Heard by the streamer alone; what goes out does not change.
            let (monitor, monitor_note) = {
                let (name, on) = (a.name.clone(), level.monitor);
                // Programs already play on the streamer's device, so this is a second copy.
                let twice = !microphone && source.is_some_and(|s| s.kind.has_sound());
                let tip = if twice {
                    "Monitor: you already hear this, so it will sound twice"
                } else if microphone {
                    "Monitor. Use headphones, or the microphone picks it up again"
                } else {
                    "Monitor: hear it on your default output. The stream does not change"
                };
                let note = match &a.monitor_error {
                    Some(e) => Some(e.clone()),
                    None => (on && twice).then(|| "heard twice".to_string()),
                };
                let button = icon_button(("monitor", i), "headphones")
                    .w(px(24.))
                    .bg(rgb(if on { ACCENT } else { RAISED }))
                    .text_color(rgb(if on { 0xffffff } else { TEXT }))
                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.set_monitor(&name, !on))));
                (button, note)
            };
            let filtered = source.filter(|s| s.kind.has_sound()).map(|s| s.id);
            // Ducking: a microphone is what the others make room for.
            let duck = (!microphone).then(|| {
                let (name, on) = (a.name.clone(), level.duck);
                icon_button(("duck", i), "arrow-down")
                    .w(px(24.))
                    .bg(rgb(if on { ACCENT } else { RAISED }))
                    .text_color(rgb(if on { 0xffffff } else { TEXT }))
                    .tooltip(|window, cx| Tooltip::new("Ducking: lower this channel while you talk into the microphone").build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.set_duck(&name, !on))))
            });
            let player = a.source.and_then(|id| snap.players.iter().find(|p| p.source == id));
            let channel_buttons = div()
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(3.))
                // Only captured sound has filters.
                .children(filtered.map(|source| {
                    icon_button(("filters", i), "sliders-horizontal")
                        .w(px(24.))
                        .tooltip(|window, cx| Tooltip::new("Audio filters").build(window, cx))
                        .on_click(move |_, _, cx| crate::filters::request(source, cx))
                }))
                .children(duck)
                .child(monitor)
                .child(mute);
            // Beside a player the strip is only meter and volume: its buttons go under the player's.
            let (below, player) = match player {
                Some(p) => (None, Some(self.transport(i, p, channel_buttons, window, cx))),
                None => (Some(channel_buttons), None),
            };
            let strip = div()
                    .w(px(if player.is_some() { 64. } else { 116. }))
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .child(now_db)
                    .children(monitor_note.map(|note| div().w_full().flex().justify_center().overflow_hidden().whitespace_nowrap().text_size(px(10.)).text_color(rgb(AMBER)).child(note)))
                    .child(div().flex_1().min_h(px(60.)).flex().justify_center().gap(px(4.)).child(db_scale()).child(db_meter(db)).child(slider))
                    .child(div().text_size(px(10.)).text_color(rgb(MUTED)).whitespace_nowrap().child(volume))
                    .children(below);
            // One card per channel; a playlist's widens to hold its player under the same title.
            strips = strips.child(
                div()
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .p(px(6.))
                    .rounded(px(8.))
                    .bg(rgb(0x25262a))
                    .child(title)
                    .child(div().flex_1().min_h(px(0.)).flex().gap(px(8.)).child(strip).children(player)),
            );
        }
        let gear = icon_button("mixer-options", "settings").on_click(move |e: &ClickEvent, _, cx| {
            let mut entries = Vec::new();
            entries.push(crate::menu::item("Add audio source\u{2026}", |_, cx| crate::add_source::request(cx)));
            crate::menu::open(e.position(), entries, cx);
        });
        // Keep the options beside the strips so it does not shorten the faders.
        div().size_full().flex()
            .child(div().flex_1().min_w(px(0.)).child(strips))
            .child(div().flex_shrink_0().flex().items_end().pr(px(6.)).pb(px(4.)).child(gear))
            .into_any_element()
    }

    /// The player of a playlist, the right half of its channel's card.
    fn transport(&mut self, i: usize, p: &live_engine::PlayerStatus, channel_buttons: Div, window: &mut Window, cx: &mut Context<Self>) -> Div {
        use live_engine::{MediaAction, PlayState};
        let (source, progress) = (p.source, &p.progress);
        let playing = progress.state == PlayState::Playing;
        let bar = self.seeker(source, progress, window, cx);
        let position = clock(progress.position_secs);
        let left = progress.duration_secs.map(|d| format!("-{}", clock(d - progress.position_secs))).unwrap_or_else(|| "--:--".into());
        let button = |id: &'static str, glyph: &'static str, tip: &'static str, action: MediaAction| {
            icon_button((id, i), glyph)
                .w(px(44.))
                .h(px(32.))
                .bg(rgb(RAISED))
                .text_color(rgb(TEXT))
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.engine.send(live_engine::Command::Media { source, action });
                    cx.notify();
                }))
        };
        let buttons = div()
            .flex()
            .justify_center()
            .gap(px(6.))
            .child(button("previous", "skip-back", "Previous track", MediaAction::Previous))
            .child(button("play", if playing { "pause" } else { "play" }, if playing { "Pause" } else { "Play" }, MediaAction::PlayPause).w(px(56.)).bg(rgb(ACCENT)).text_color(rgb(0xffffff)))
            .child(button("stop", "square", "Stop and go back to the start of the track", MediaAction::Stop))
            .child(button("next", "skip-forward", "Next track", MediaAction::Next));
        let small = |text: String| div().text_size(px(10.)).text_color(rgb(MUTED)).whitespace_nowrap().child(text);
        let state = match progress.state {
            PlayState::Playing => "",
            PlayState::Paused => " \u{00b7} paused",
            PlayState::Stopped => " \u{00b7} stopped",
        };
        let track = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().w_full().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(15.)).text_color(rgb(TEXT)).child(progress.title.clone()))
            .child(small(format!("Track {} of {}{state}", progress.track + 1, progress.tracks)));
        let timeline = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(Slider::new(&bar).horizontal().w_full().bg(rgb(ACCENT)).text_color(rgb(0xf2f3f5)))
            .child(div().flex().justify_between().child(small(position)).child(small(left)));
        // The last row is level with the buttons of the other channels.
        div()
            .w(px(250.))
            .h_full()
            .flex()
            .flex_col()
            .justify_between()
            .pl(px(10.))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(track)
            .child(timeline)
            .child(buttons)
            .child(channel_buttons)
    }

    /// The progress bar of a playlist, in thousandths of the track. It follows the player except
    /// while it is being dragged; letting go jumps there.
    fn seeker(&mut self, source: live_engine::scene::SourceId, progress: &live_engine::Progress, window: &mut Window, cx: &mut Context<Self>) -> Entity<SliderState> {
        if !self.seekers.contains_key(&source) {
            let state = cx.new(|_| SliderState::new().min(0.0).max(1000.0).step(1.0).default_value(0.0));
            let watch = cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| match event {
                SliderEvent::Change(_) => this.seeking = Some(source),
                SliderEvent::Release(v) => {
                    this.seeking = None;
                    let length = this.engine.snapshot().players.iter().find(|p| p.source == source).and_then(|p| p.progress.duration_secs);
                    if let Some(length) = length {
                        let to = length * f64::from(v.end()) / 1000.0;
                        this.engine.send(live_engine::Command::Media { source, action: live_engine::MediaAction::Seek(to) });
                        cx.notify();
                    }
                }
            });
            self.seekers.insert(source, (state, watch));
        }
        let state = self.seekers[&source].0.clone();
        let at = progress.duration_secs.map_or(0.0, |d| (progress.position_secs / d * 1000.0) as f32);
        if self.seeking != Some(source) && (state.read(cx).value().end() - at).abs() >= 1.0 {
            state.update(cx, |s, cx| s.set_value(at, window, cx));
        }
        state
    }

    /// The volume slider of a channel, kept in step with the document.
    fn fader(&mut self, channel: &str, db: f32, window: &mut Window, cx: &mut Context<Self>) -> Entity<SliderState> {
        if !self.faders.contains_key(channel) {
            let state = cx.new(|_| SliderState::new().min(FLOOR_DB).max(MAX_DB).step(1.0).default_value(db));
            let name = channel.to_string();
            let watch = cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = event;
                let gain = db_to_gain(v.end());
                this.edit(cx, |s| s.set_level(&name, Some(gain), None));
            });
            self.faders.insert(channel.to_string(), (state, watch));
        }
        let state = self.faders[channel].0.clone();
        // Changed elsewhere (agent, another panel): move the slider.
        if (state.read(cx).value().end() - db).abs() >= 1.0 {
            state.update(cx, |s, cx| s.set_value(db, window, cx));
        }
        state
    }

    fn performance(&mut self) -> AnyElement {
        let m = self.engine.snapshot().metrics;
        div()
            .flex()
            .gap(px(24.))
            .p(px(10.))
            .size_full()
            .child(div().flex_1().flex().flex_col()
                .child(row("Render FPS", fmt(&m.render_fps, "fps", 1)))
                .child(row("Capture FPS", fmt(&m.capture_fps, "fps", 1)))
                .child(row("Preview FPS", fmt(&m.preview_fps, "fps", 1)))
                .child(row("Composition GPU", fmt(&m.composition_gpu_ms, "ms", 2)))
                .child(row("Output FPS", fmt(&m.output_fps, "fps", 1))))
            .child(div().flex_1().flex().flex_col()
                .child(row("Encode (CPU submit)", fmt(&m.encode_cpu_ms, "ms", 2)))
                .child(row("Output bitrate", fmt(&m.output_kbps, "kbps", 0)))
                .child(row("Dropped (encoder)", div().child(m.dropped_encoder.to_string())))
                .child(row("Dropped (network v/a)", div().child(format!("{} / {}", m.dropped_network_video, m.dropped_network_audio)))))
            .child(div().flex_1().flex().flex_col()
                .child(row("Process CPU", fmt(&m.cpu_pct, "%", 1)))
                .child(row("Process RAM", fmt(&m.ram_mb, "MB", 0)))
                .child(row("GPU 3D / encoder", unavailable()))
                .child(row("A/V drift", fmt(&m.av_drift_ms, "ms", 0))))
            .into_any_element()
    }

    fn stream_controls(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use StreamState::*;
        let snap = self.engine.snapshot();
        let (label, color) = match &snap.stream {
            Idle => ("Idle".to_string(), MUTED),
            Connecting => ("Connecting\u{2026}".to_string(), AMBER),
            Live => ("Live".to_string(), ACCENT),
            Reconnecting => ("Reconnecting\u{2026}".to_string(), AMBER),
            Error(e) => (format!("Error: {e}"), ACCENT),
        };
        let up = snap.uptime_secs.map(|s| format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60));
        let output = OutputControls::shared(cx);
        let main = output.read(cx).stream_button(&snap);
        let mut c = div().id("stream-panel").flex().flex_col().gap(px(8.)).p(px(10.)).size_full().overflow_y_scroll().child(main).child(
            div().flex().items_center().gap(px(8.)).child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(color))).child(div().child(label)).child(muted_text(up.unwrap_or_default())),
        );
        if let Some(out) = &snap.restream_outputs {
            let line = |color: u32, text: String| div().text_color(rgb(color)).text_size(px(11.)).child(text);
            c = c.child(match () {
                _ if out.error.is_some() => line(AMBER, format!("Could not check Restream's outputs: {}", out.error.as_deref().unwrap_or_default())),
                _ if !out.sending.is_empty() => line(MUTED, format!("Restream is sending to {}", out.sending.join(", "))),
                _ if out.settled => line(ACCENT, "Restream is not sending to any platform. Turn its channels on in Restream.".into()),
                _ => line(MUTED, "Checking where Restream is sending\u{2026}".into()),
            });
            if out.settled && !out.sending.is_empty() && !out.missing.is_empty() {
                c = c.child(line(AMBER, format!("Off or failing in Restream: {}", out.missing.join(", "))));
            }
        }
        c = c.child(div().flex().child(chip("stream-history", "Stream history").help("The summary of each stream, to compare them").on_click(|_, _, cx| crate::report::request(cx))));
        c = c.child(output.read(cx).record_button(&snap));
        if let Some(r) = &snap.recording {
            c = c.child(muted_text(format!("{:.1} MB \u{00b7} {}", r.bytes as f64 / 1e6, r.path)).text_size(px(11.)));
        }
        c = c.child(output.read(cx).camera_button(&snap));
        if let Some(camera) = &snap.virtual_camera {
            let microphone = match &camera.microphone {
                Ok(name) => format!("Microphone: {name}"),
                Err(why) => format!("No microphone: {why}"),
            };
            c = c.child(muted_text("Camera: Live Virtual Camera").text_size(px(11.))).child(muted_text(microphone).text_size(px(11.)));
        }
        if let Some(e) = &snap.virtual_camera_error {
            c = c.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(e.clone()));
        }
        if let Some(e) = &output.read(cx).stream_error {
            c = c.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(e.clone()));
        }
        // A destination that failed while others are on air; a failure of all of them is the status above.
        if !matches!(snap.stream, Error(_)) {
            for d in &snap.destinations {
                if let Error(e) = &d.state {
                    c = c.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(format!("{}: {e}", d.name)));
                }
            }
        }
        if let Some(e) = &snap.record_error {
            c = c.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(e.clone()));
        }
        if let Some(m) = &self.message {
            c = c.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(m.clone()));
        }
        let studio_mode = self.engine.studio().program.is_some();
        c = c.child(control_button("studio-mode", "Studio Mode", false, studio_mode).flex_row_reverse().gap(px(8.)).child(icon("columns-2")).help(if studio_mode { "Back to one view, where every change goes straight to viewers" } else { "Edit a scene while viewers keep seeing another, then send it with Transition" }).on_click(cx.listener(move |this, _, _, cx| {
            this.edit(cx, |s| {
                s.set_studio_mode(!studio_mode);
                Ok(())
            })
        })));
        c = c.child(control_button("open-settings", "Settings", false, false).flex_row_reverse().gap(px(8.)).child(icon("settings")).on_click(|_, _, cx| crate::settings::request(cx)));
        c.into_any_element()
    }

    /// The networks the next stream goes to, and how each is doing on air.
    fn connections_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.engine.snapshot();
        // Only while there is something to do about the sign-in.
        let twitch = self.engine.twitch().state();
        let pending = !matches!(twitch.login, Login::SignedIn(_)) || twitch.error.is_some();
        let account = pending.then(|| self.twitch_account(cx));
        let manage = chip("manage-connections", "Add or set up").help("Accounts and stream keys, in Settings").on_click(|_, _, cx| crate::settings::request_connections(cx));
        div().id("connections-panel").flex().flex_col().gap(px(8.)).p(px(10.)).size_full().overflow_y_scroll().children(account).child(self.stream_to(&snap, cx)).child(div().flex().child(manage)).into_any_element()
    }

    /// Where the stream goes: each platform with its mark, and how it is doing.
    fn stream_to(&self, snap: &live_engine::Snapshot, cx: &mut Context<Self>) -> Div {
        use StreamState::*;
        let studio = self.engine.studio();
        let state = self.engine.twitch().state();
        let signed_in = matches!(state.login, Login::SignedIn(_));
        // Who is signed in, and the audience while live.
        let account = match &state.login {
            Login::SignedIn(user) => Some(match state.channel.as_ref().and_then(|c| c.viewers) {
                Some(viewers) => format!("{} \u{00b7} {viewers} viewers", user.name),
                None => user.name.clone(),
            }),
            _ => None,
        };
        let status = |state: &StreamState| match state {
            Live => ("Live", GREEN),
            Connecting => ("Connecting\u{2026}", AMBER),
            Reconnecting => ("Reconnecting\u{2026}", AMBER),
            Error(_) => ("Failed", ACCENT),
            Idle => ("Ready", MUTED),
        };
        let mark = |name: &str| match studio.available_destinations().find(|d| d.name == name) {
            Some(d) => crate::brands::logo(d.service),
            None if name == "Twitch" => crate::brands::twitch(),
            None => crate::brands::logo(Service::Custom),
        };
        // The encoder takes a snapshot of the enabled targets when starting.
        let active = OutputControls::shared(cx).read(cx).stream_active(snap);
        let mut rows = Vec::new();
        if active && !snap.destinations.is_empty() {
            for d in &snap.destinations {
                let (word, color) = status(&d.state);
                rows.push((d.name.clone(), word, color, None));
            }
        } else {
            if signed_in {
                let enabled = !studio.twitch_off;
                rows.push(("Twitch".to_string(), if enabled { "Ready" } else { "Off" }, MUTED, Some((None, enabled))));
            }
            for d in studio.available_destinations() {
                let (word, color) = if !d.enabled {
                    ("Off", MUTED)
                } else if d.server.is_empty() || !(secrets::has_destination_key(d.id) || self.engine.key_from_account(&studio, d.id)) {
                    ("Not set up", AMBER)
                } else {
                    ("Ready", MUTED)
                };
                rows.push((d.name.clone(), word, color, Some((Some(d.id), d.enabled))));
            }
        }
        let mut list = div().flex().flex_col().flex_shrink_0().gap(px(2.));
        for (i, (name, word, color, target)) in rows.into_iter().enumerate() {
            let toggle = target.filter(|_| !active).map(|(id, enabled)| {
                let help = if id.is_none() {
                    "Send directly to Twitch. Manage Twitch via Restream in your Restream dashboard.".to_string()
                } else {
                    format!("{} {name} for the next stream", if enabled { "Disable" } else { "Enable" })
                };
                components::switch(("stream-destination", i), enabled).flex_shrink_0().help(help)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(cx, |studio| match id {
                            Some(id) => studio.set_destination_enabled(id, !enabled),
                            None => {
                                studio.twitch_off = enabled;
                                Ok(())
                            }
                        });
                    }))
            });
            list = list.child(
                div().flex().items_center().gap(px(8.)).h(px(28.)).px(px(8.)).rounded(px(4.)).bg(rgb(0x25262a))
                    .child(mark(&name))
                    .child({
                        let detail = account.clone().filter(|_| name == "Twitch");
                        div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().flex().gap(px(6.)).child(name).children(detail.map(muted_text))
                    })
                    .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(color)))
                    .child(div().text_color(rgb(color)).child(word))
                    .children(toggle),
            );
        }
        list
    }

    /// Sign-in state: connect, approve a code, or who is signed in.
    fn twitch_account(&mut self, cx: &mut Context<Self>) -> Div {
        let state = self.engine.twitch().state();
        let col = div().flex().flex_col().gap(px(4.));
        let col = match state.login {
            Login::SignedOut => col.child(div().flex().child(chip("tw-connect", "Connect Twitch").gap(px(6.)).child(icon("log-in")).flex_row_reverse().on_click(cx.listener(|this, _, _, _| this.engine.twitch().sign_in())))),
            Login::Connecting => col.child(muted_text("Connecting to Twitch\u{2026}")),
            Login::Approve { code, url } => col.child(muted_text("Approve this code on Twitch:").text_size(px(11.))).child(
                div().flex().flex_wrap().items_center().gap(px(6.))
                    .child(components::code_text(code).text_size(px(18.)))
                    .child(primary_button("tw-open", "Open Twitch").on_click(move |_, _, cx| cx.open_url(&url)))
                    .child(chip("tw-cancel", "Cancel").on_click(cx.listener(|this, _, _, _| this.engine.twitch().sign_out()))),
            ),
            // Signed in, the account is named in its row of destinations.
            Login::SignedIn(_) => col,
        };
        match state.error {
            Some(e) => col.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(e)),
            None => col,
        }
    }

    fn stream_info(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.engine.snapshot();
        let twitch = self.engine.twitch().state();
        let mut col = div().id("stream-info").flex().flex_col().gap(px(8.)).p(px(8.)).size_full().overflow_y_scroll();
        let signed_in = matches!(twitch.login, Login::SignedIn(_));
        let accounts = platforms::PLATFORMS.map(|service| (service, self.engine.accounts().state(service)));
        let linked = |service: Service| accounts.iter().any(|(s, a)| *s == service && matches!(a.link, platforms::Link::Connected { .. }));
        let any = signed_in || platforms::PLATFORMS.into_iter().any(linked);
        if !any {
            let connect = primary_button("info-connect", "Connect an account\\u{2026}").on_click(|_, _, cx| crate::settings::request_connections(cx));
            col = col.child(
                components::section("Stream information")
                    .child(components::note("Sign in to Twitch, YouTube or Restream to change the title from here."))
                    .child(div().flex().child(connect)),
            );
        }
        if any {
            let title = self.title_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("new title"))).clone();
            let category = self
                .category_input
                .get_or_insert_with(|| {
                    let input = cx.new(|cx| InputState::new(window, cx).placeholder("new category, e.g. VALORANT"));
                    // Setting the value from here does not count as typing.
                    cx.subscribe_in(&input, window, |this, input, event, _, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.search_category(input.read(cx).value().trim().to_string(), cx);
                        }
                    })
                    .detach();
                    input
                })
                .clone();
            let (t, c) = (title.clone(), category.clone());
            // Fill in what Twitch has without overwriting what is being typed.
            let from_twitch = twitch.channel.as_ref().filter(|_| signed_in).map(|c| (c.title.clone(), c.category.clone()));
            if let Some(now) = from_twitch {
                if self.info_filled.as_ref() != Some(&now) {
                    title.update(cx, |s, cx| s.set_value(now.0.clone(), window, cx));
                    category.update(cx, |s, cx| s.set_value(now.1.clone(), window, cx));
                    self.info_filled = Some(now);
                    self.category_query = None;
                }
            }
            let found = twitch.categories.as_ref().filter(|(query, _)| self.category_query.as_ref() == Some(query));
            let suggestions = found.map(|(_, names)| {
                let mut list = div().flex().flex_col().rounded(px(5.)).bg(rgb(0x25262a)).border_1().border_color(rgb(LINE));
                if names.is_empty() {
                    list = list.child(div().px(px(8.)).py(px(4.)).child(muted_text("No category matches.")));
                }
                for (i, name) in names.iter().enumerate() {
                    let (chosen, input) = (name.clone(), category.clone());
                    list = list.child(
                        div().id(("category", i)).px(px(8.)).py(px(4.)).cursor_pointer().hover(|s| s.bg(rgb(0x34353a))).child(name.clone()).on_click(cx.listener(move |this, _, window, cx| {
                            input.update(cx, |s, cx| s.set_value(chosen.clone(), window, cx));
                            this.category_query = None;
                            cx.notify();
                        })),
                    );
                }
                list
            });
            let update = primary_button("tw-update", "Update stream info").help("Send this title and category to your connected accounts").on_click(cx.listener(move |this, _, _, cx| {
                let filled = |i: &Entity<InputState>, cx: &App| Some(i.read(cx).value().trim().to_string()).filter(|s| !s.is_empty());
                let (title, category) = (filled(&t, cx), filled(&c, cx));
                if matches!(this.engine.twitch().state().login, Login::SignedIn(_)) {
                    this.engine.twitch().set_channel(title.clone(), category.clone());
                }
                for service in platforms::PLATFORMS {
                    this.engine.accounts().set_info(service, title.clone(), category.clone());
                }
                cx.notify();
            }));
            col = col.child(
                components::section("Stream information")
                    .child(components::field("Title", Input::new(&title)))
                    .child(components::field("Category", Input::new(&category)))
                    .children(suggestions)
                    .child(div().flex().justify_end().child(update)),
            );
        }
        // Which platforms that reaches.
        let studio = self.engine.studio();
        let line = |mark: gpui_kit::component::Icon, name: String, what: String, color: u32| {
            div().flex().flex_col().gap(px(2.))
                .child(div().flex().items_center().gap(px(8.)).child(mark).child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().child(name)))
                .child(div().pl(px(24.)).text_color(rgb(color)).text_size(px(11.)).child(what))
        };
        let mut rows = Vec::new();
        if signed_in {
            rows.push(line(crate::brands::twitch(), "Twitch".into(), "Title and category".into(), GREEN));
        }
        for (service, account) in &accounts {
            let wanted = studio.available_destinations().any(|d| d.enabled && d.service == *service);
            let (what, color) = match (&account.link, &account.result) {
                (platforms::Link::Connected { .. }, Some(Ok(done))) => (done.clone(), GREEN),
                (platforms::Link::Connected { .. }, Some(Err(e))) => (e.clone(), ACCENT),
                (platforms::Link::Connected { .. }, None) => match account.error.clone() {
                    Some(e) => (e, ACCENT),
                    None if *service == Service::Youtube => ("Title only: YouTube has its own categories".into(), GREEN),
                    None if *service == Service::Restream => ("Title only, on each of its channels".into(), GREEN),
                    None => ("Title and category".into(), GREEN),
                },
                _ if wanted => (account.error.clone().unwrap_or_else(|| "Connect it in Settings".into()), AMBER),
                _ => continue,
            };
            rows.push(line(crate::brands::logo(*service), service.label().to_string(), what, color));
        }
        for d in studio.available_destinations().filter(|d| d.enabled && !platforms::PLATFORMS.contains(&d.service)) {
            rows.push(line(crate::brands::logo(d.service), d.name.clone(), "Set it on their site".into(), AMBER));
        }
        if !rows.is_empty() {
            let mut list = components::section("Platforms");
            for row in rows {
                list = list.child(row);
            }
            col = col.child(list);
        }
        // What has come in; trying one out is in Settings.
        if !snap.alerts.is_empty() {
            let mut alerts = components::section("Recent alerts");
            for (_, alert) in snap.alerts.iter().rev().take(5) {
                let line = div().px(px(8.)).py(px(5.)).rounded(px(5.)).bg(rgb(0x1b1c1f)).border_l_2().border_color(rgb(ACCENT));
                alerts = alerts.child(line.child(alert.text().replace('\n', " \u{00b7} ")));
            }
            col = col.child(alerts);
        }
        col.children(twitch.error.map(|e| div().text_color(rgb(ACCENT)).child(e)))
            .children(self.message.as_ref().map(|m| div().text_color(rgb(ACCENT)).child(m.clone())))
            .children(snap.engine_error.as_ref().map(|e| div().text_color(rgb(ACCENT)).child(e.clone())))
            .into_any_element()
    }

}

impl LivePanel {
    /// Ask Twitch for matches once typing pauses.
    fn search_category(&mut self, typed: String, cx: &mut Context<Self>) {
        self.category_typed += 1;
        let turn = self.category_typed;
        self.category_query = (typed.chars().count() >= 2).then(|| typed.clone());
        cx.notify();
        if self.category_query.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, _| {
                if this.category_typed == turn {
                    this.engine.twitch().search_categories(&typed);
                }
            });
        })
        .detach();
    }

    fn chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.engine.snapshot();
        let social = !snap.chat_sources.is_empty();
        let channel = snap.chat_channel.clone();
        if channel.is_none() && !social {
            let input = self.channel_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("channel name"))).clone();
            let read = input.clone();
            let mut col = empty_state("message-square", "Chat", "Read any Twitch channel's chat, no sign-in needed. Connect Restream or YouTube to read the others.")
                .child(div().w(px(220.)).child(Input::new(&input)))
                .child(primary_button("chat-connect", "Connect").help("Show this channel's chat here").on_click(cx.listener(move |this, _, _, cx| {
                    let name = read.read(cx).value().to_string();
                    this.edit(cx, |s| s.set_twitch_channel(&name));
                })))
                .child(chip("chat-accounts", "Connect Restream or YouTube").help("Open Settings > Connections").on_click(|_, _, cx| crate::settings::request_connections(cx)));
            if let Some(m) = &self.message {
                col = col.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(m.clone()));
            }
            return col.into_any_element();
        }
        let channel = channel.unwrap_or_default();
        let twitch = self.engine.twitch().state();
        // Writing and moderating need a signed-in account, and act on that account's own channel.
        let own = match &twitch.login {
            Login::SignedIn(u) if u.login.eq_ignore_ascii_case(&channel) => Some(u.id.clone()),
            _ => None,
        };
        let mut header = div()
            .px(px(8.))
            .py(px(4.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(6.))
            .when(!channel.is_empty(), |d| d.child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(rgb(if snap.chat_connected { GREEN } else { AMBER }))))
            .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(if channel.is_empty() { "All chats".to_string() } else { format!("#{channel}") }));
        let mut controls = div().flex_shrink_0().flex().flex_wrap().items_center().gap(px(4.)).px(px(8.)).pb(px(4.));
        if own.is_some() {
            // Shared chat filters change only the messages, not the broadcaster's audience.
            let viewers = twitch.channel.as_ref().and_then(|c| c.viewers);
            let count = viewers.map_or_else(|| "\u{2014}".to_string(), |n| n.to_string());
            let tip = match viewers {
                Some(_) => format!("Current Twitch viewers for #{channel}. Updates every 30 seconds."),
                None => format!("No live viewer count available for #{channel} on Twitch."),
            };
            header = header.child(
                div().id("chat-viewers").flex_shrink_0().flex().items_center().gap(px(5.))
                    .px(px(8.)).py(px(3.)).rounded(px(6.)).bg(rgb(0x30283e))
                    .text_color(rgb(if viewers.is_some() { 0xd8baff } else { MUTED }))
                    .child(icon("eye")).child(count).help(tip)
            );
            controls = controls.child(match twitch.moderation.clone() {
                Some(state) => {
                    let engine = self.engine.clone();
                    chip("chat-mod", "Moderate").help("Chat modes, Shield Mode, clear the chat and bans").on_click(move |_, window, cx| crate::menu::open(window.mouse_position(), crate::moderation::channel_entries(&engine, &state), cx))
                }
                // A sign-in made before moderation existed did not grant it.
                None => chip("chat-mod-enable", "Enable moderation").help("Sign in to Twitch again, this time allowing moderation").on_click(cx.listener(|this, _, _, cx| {
                    this.engine.twitch().sign_out();
                    this.engine.twitch().sign_in();
                    crate::settings::request_connections(cx);
                })),
            });
        }
        if let Some(count) = snap.tiktok_viewers {
            header = header.child(
                div().id("chat-tiktok-viewers").flex_shrink_0().flex().items_center().gap(px(5.))
                    .px(px(8.)).py(px(3.)).rounded(px(6.)).bg(rgb(0x25262a))
                    .child(crate::brands::logo(Service::Tiktok)).child(count.to_string()).help("Current TikTok LIVE viewers"),
            );
        }
        if let Some(user) = self.engine.tts().state().speaking {
            controls = controls.child(chip("chat-tts-skip", "Skip TTS").help(format!("Stop reading {user}'s message aloud")).on_click(cx.listener(|this, _, _, cx| {
                this.engine.tts().skip();
                cx.notify();
            })));
        }
        let header = if channel.is_empty() {
            header.child(chip("chat-accounts", "Accounts").help("Connect or disconnect Restream and YouTube in Settings").on_click(|_, _, cx| crate::settings::request_connections(cx)))
        } else {
            header.child(chip("chat-leave", "Disconnect").help("Stop reading this Twitch chat. Your Twitch sign-in stays").on_click(cx.listener(|this, _, _, cx| this.edit(cx, |s| s.set_twitch_channel("")))))
        };
        // The other platforms being read, and whether each one is up.
        let sources = social.then(|| {
            let mut row = div().flex_shrink_0().flex().flex_wrap().items_center().gap(px(10.)).px(px(8.)).pb(px(4.));
            for source in &snap.chat_sources {
                row = row.child(div().flex().items_center().gap(px(4.))
                    .child(div().size(px(6.)).rounded_full().bg(rgb(if source.connected { GREEN } else { AMBER })))
                    .child(muted_text(source.name)));
            }
            row
        });
        let participants = if own.is_some() { twitch.shared_chat.as_slice() } else { &[] };
        let mut rooms = vec![(String::new(), format!("#{channel}"))];
        for (id, name, host) in participants {
            let label = format!("#{name}{}", if *host { " (host)" } else { "" });
            if Some(id) == own.as_ref() {
                rooms[0].1 = label;
            } else {
                rooms.push((id.clone(), label));
            }
        }
        for id in snap.chat.iter().filter_map(|m| m.origin.as_ref()) {
            if !rooms.iter().any(|(room, _)| room == id) {
                rooms.push((id.clone(), format!("Room {id}")));
            }
        }
        let shared = !participants.is_empty() || rooms.len() > 1;
        if !shared || !rooms.iter().any(|(id, _)| Some(id) == self.chat_filter.as_ref()) {
            self.chat_filter = None;
        }
        if own.is_some() {
            let url = format!("https://dashboard.twitch.tv/u/{channel}/stream-manager");
            controls = controls.child(chip("shared-dashboard", "Shared Chat ↗").help("Manage the session in Twitch Stream Manager").on_click(move |_, _, cx| cx.open_url(&url)));
        }
        if shared {
            controls = controls.child(chip("shared-all", "All").when(self.chat_filter.is_none(), |d| d.bg(rgb(ACCENT))).on_click(cx.listener(|this, _, _, cx| {
                this.chat_filter = None;
                cx.notify();
            })));
            for (i, (id, label)) in rooms.iter().enumerate() {
                let selected = self.chat_filter.as_ref() == Some(id);
                let id = id.clone();
                controls = controls.child(chip(("shared-room", i), label.clone()).when(selected, |d| d.bg(rgb(ACCENT))).on_click(cx.listener(move |this, _, _, cx| {
                    this.chat_filter = Some(id.clone());
                    cx.notify();
                })));
            }
        }
        // Newest at the bottom, like a chat window; older lines scroll off the top.
        let mut lines = div().flex_1().min_h(px(0.)).overflow_hidden().flex().flex_col().justify_end().px(px(8.)).pb(px(6.)).gap(px(5.));
        // The room filters are Twitch's: picking one leaves only Twitch's lines.
        let mut visible = snap.chat.iter().filter(|m| self.chat_filter.as_deref().is_none_or(|id| m.source.is_none() && m.origin.as_deref().unwrap_or_default() == id)).peekable();
        if visible.peek().is_none() {
            lines = lines.child(div().flex_1().flex().items_center().justify_center().child(muted_text(if snap.chat_connected || snap.chat_sources.iter().any(|s| s.connected) { "No messages yet" } else { "Connecting\u{2026}" })));
        }
        let targets = self.engine.chat_targets();
        let to = chat_target(&targets, self.chat_to);
        if to.is_some() && self.message_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Send a message"));
            cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    if let Some(to) = chat_target(&this.engine.chat_targets(), this.chat_to) {
                        match this.engine.say(to, &input.read(cx).value()) {
                            Ok(()) => input.update(cx, |s, cx| s.set_value("", window, cx)),
                            Err(e) => tracing::warn!("could not write in {to}: {e}"),
                        }
                    }
                }
            })
            .detach();
            self.message_input = Some(input);
        }
        for m in visible {
            // The broadcaster cannot be moderated.
            let moderate = twitch.moderation.is_some() && !m.user_id.is_empty() && own.as_ref().is_some_and(|id| *id != m.user_id);
            // With several platforms together, each line says where it is from.
            let from = m.source.or(social.then_some("Twitch")).map(str::to_string);
            let room = m.origin.as_ref().and_then(|id| rooms.iter().find(|(room, _)| room == id).map(|r| r.1.clone()));
            let platform = m.source.unwrap_or("Twitch");
            let ready = targets.iter().find(|t| t.platform == platform && t.blocked.is_none()).map(|t| t.platform);
            let menu = {
                let (m, engine, input, panel) = (m.clone(), self.engine.clone(), self.message_input.clone(), cx.entity().downgrade());
                Rc::new(move || {
                    // Moderating starts with whom it is about; the reply goes right under that.
                    let mut entries = if moderate { crate::moderation::message_entries(&engine, &m) } else { vec![Entry::Header(m.user.clone().into()), Entry::Separator] };
                    let reply = match (ready, input.clone()) {
                        (Some(to), Some(input)) => {
                            let (user, panel) = (m.user.clone(), panel.clone());
                            crate::menu::item("Reply", move |window, cx| {
                                input.update(cx, |s, cx| {
                                    let draft = answering(&user, &s.value());
                                    s.set_value(draft, window, cx);
                                    s.focus(window, cx);
                                });
                                let _ = panel.update(cx, |this, cx| {
                                    this.chat_to = Some(to);
                                    cx.notify();
                                });
                            })
                        }
                        _ => Entry::Header(format!("Replying on {platform} is not available yet").into()),
                    };
                    entries.insert(2, reply);
                    entries
                }) as Rc<dyn Fn() -> Vec<Entry>>
            };
            lines = lines.child(chat_message(m, room.or(from), menu));
        }
        let mut col = div().size_full().flex().flex_col().child(header).children(sources).child(controls).child(lines);
        if shared && own.is_some() {
            col = col.child(muted_text("Filters only affect this view. Messages go to shared chat."));
        }
        // Where what is typed goes; only worth asking once there is more than one place.
        if targets.len() > 1 {
            let mut row = div().flex().flex_wrap().items_center().gap(px(4.)).px(px(8.)).pt(px(4.)).child(muted_text("Write in"));
            for t in &targets {
                let platform = t.platform;
                let choice = chip(("chat-to", platform.len()), platform);
                row = row.child(match t.blocked {
                    Some(why) => choice.text_color(rgb(MUTED)).opacity(0.5).help(why),
                    None => choice
                        .when(to == Some(platform), |d| d.bg(rgb(ACCENT)))
                        .help(format!("What you type goes to {platform}'s chat"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.chat_to = Some(platform);
                            cx.notify();
                        })),
                });
            }
            col = col.child(row);
        }
        if let Some(input) = to.and(self.message_input.as_ref()) {
            col = col.child(div().p(px(6.)).child(Input::new(input)));
        }
        let youtube = self.engine.accounts().state(Service::Youtube).said.and_then(|s| s.1.err());
        if let Some(e) = twitch.error.filter(|_| own.is_some()).or(youtube) {
            col = col.child(div().px(px(8.)).pb(px(4.)).text_color(rgb(ACCENT)).text_size(px(11.)).child(e));
        } else if let Some(done) = twitch.notice.filter(|_| own.is_some()) {
            col = col.child(div().px(px(8.)).pb(px(4.)).text_color(rgb(MUTED)).text_size(px(11.)).child(done));
        }
        col.into_any_element()
    }
}

/// A name color that stays readable on the dark panel.
fn readable(color: Option<[u8; 3]>) -> u32 {
    let Some([r, g, b]) = color else { return ACCENT };
    let brightness = (r as u32 * 3 + g as u32 * 6 + b as u32) / 10;
    let lift = |c: u8| if brightness < 110 { c + ((255 - c as u32) * (110 - brightness) / 160) as u8 } else { c };
    u32::from_be_bytes([0, lift(r), lift(g), lift(b)])
}

/// The chosen platform while it can be written to, else the first that can.
fn chat_target(targets: &[live_engine::ChatTarget], chosen: Option<&str>) -> Option<&'static str> {
    let ready = || targets.iter().filter(|t| t.blocked.is_none());
    ready().find(|t| Some(t.platform) == chosen).or_else(|| ready().next()).map(|t| t.platform)
}

/// What is typed, turned into an answer to `user`.
fn answering(user: &str, draft: &str) -> String {
    let rest = match draft.strip_prefix('@') {
        Some(named) => named.split_once(' ').map_or("", |(_, rest)| rest),
        None => draft,
    };
    format!("@{user} {}", rest.trim_start())
}

/// One message: the author's name, then the text. It slides in when it arrives. Clicking it offers
/// what can be done about it.
fn chat_message(m: &live_engine::ChatMessage, origin: Option<String>, menu: Rc<dyn Fn() -> Vec<Entry>>) -> impl IntoElement {
    let color = readable(m.color);
    let words = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child({
            let name = div().flex().items_center().gap(px(5.)).child(div().text_color(rgb(color)).text_size(px(11.)).font_weight(FontWeight::BOLD).child(m.user.clone()));
            let name = if let Some(label) = origin { name.child(muted_text(label)) } else { name };
            match m.role() {
                Some((label, [r, g, b])) => name.child(div().px(px(4.)).rounded(px(3.)).bg(rgb(u32::from_be_bytes([0, r, g, b]))).text_color(rgb(0xffffff)).text_size(px(9.)).font_weight(FontWeight::BOLD).child(label)),
                None => name,
            }
        })
        .child(div().when(m.deleted, |d| d.line_through().text_color(rgb(MUTED))).child(m.text.clone()))
        .when(m.deleted, |d| d.child(div().text_size(px(10.)).text_color(rgb(MUTED)).child("Message deleted")));
    let mut row = div()
        .id(("chat-row", m.id as usize))
        .flex_shrink_0()
        .relative()
        .flex()
        .gap(px(8.))
        .px(px(8.))
        .py(px(5.))
        .rounded(px(6.))
        .bg(rgb(RAISED))
        .border_l_2()
        .border_color(rgb(color))
        .hover(|d| d.bg(rgb(HOVER)))
        .child(words);
    let open = Rc::new(move |window: &mut Window, cx: &mut App| crate::menu::open(window.mouse_position(), menu(), cx));
    let right = open.clone();
    row = row.cursor_pointer().on_click(move |_, window, cx| open(window, cx)).on_mouse_down(MouseButton::Right, move |_, window, cx| right(window, cx));
    row.with_animation(("chat-message", m.id as usize), Animation::new(Duration::from_millis(320)).with_easing(ease_out_quint()), |d, t| d.left(px((1.0 - t) * 40.)).opacity(t))
}

impl Render for LivePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.kind {
            PanelKind::Preview | PanelKind::Program => self.preview(window, cx),
            PanelKind::Scenes => self.scenes(cx),
            PanelKind::Sources => self.sources(cx),
            PanelKind::AudioMixer => self.mixer(window, cx),
            PanelKind::Performance => self.performance(),
            PanelKind::StreamControls => self.stream_controls(window, cx),
            PanelKind::Connections => self.connections_panel(cx),
            PanelKind::StreamInfo => self.stream_info(window, cx),
            PanelKind::Transitions => self.transitions(window, cx),
            PanelKind::TwitchChat => self.chat(window, cx),
            _ => empty_state("hammer", self.kind.title(), "Coming soon").into_any_element(),
        };
        div().size_full().bg(rgb(PANEL)).text_color(rgb(TEXT)).text_size(px(12.)).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_unique_and_roundtrip() {
        let mut seen = std::collections::HashSet::new();
        for k in PanelKind::ALL {
            assert!(seen.insert(k.name()), "duplicate panel name {}", k.name());
            assert_eq!(PanelKind::from_name(k.name()), Some(k));
        }
    }
}
