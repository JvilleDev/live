use crate::components::{self, ACCENT, AMBER, GREEN, HOVER, MUTED, PANEL, RAISED, TEXT, chip, control_button, icon, icon_button, list_row, muted_text, primary_button};
use futures::StreamExt;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::{
    Animation, AnimationExt, AnyElement, App, Bounds, ClickEvent, Context, Div, MouseButton, MouseDownEvent, Pixels, Entity, EventEmitter, FocusHandle, FontWeight, ease_out_quint, Focusable, IntoElement, Render, RenderImage, Stateful, Subscription, Window, div,
    prelude::*, px, relative, rgb, rgba,
};
use live_core::Metric;
use live_engine::{Command, Effect, Engine, ItemPatch, MicFilters, StreamState, Transition, VideoPatch, scene::SourceKind, secrets, twitch::Login};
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

/// MCP endpoint shown in Stream Info (set once at startup).
pub static MCP_URL: OnceLock<String> = OnceLock::new();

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
    pub const ALL: [PanelKind; 16] = [
        Self::Preview, Self::Program, Self::Scenes, Self::Sources, Self::Components,
        Self::AudioMixer, Self::Transitions, Self::StreamControls, Self::TwitchChat, Self::StreamInfo,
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
    /// Where the preview was last drawn, to map the pointer onto the canvas.
    pub(crate) preview_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) dragging: Option<crate::preview::Dragging>,
    key_input: Option<Entity<InputState>>,
    pub(crate) message: Option<String>,
    /// Smoothed meter levels in dBFS and when they were last advanced.
    levels: Vec<f32>,
    levels_at: Instant,
    faders: HashMap<String, (Entity<SliderState>, Subscription)>,
    channel_input: Option<Entity<InputState>>,
    message_input: Option<Entity<InputState>>,
    title_input: Option<Entity<InputState>>,
    category_input: Option<Entity<InputState>>,
    /// Title and category last copied from Twitch into those inputs.
    info_filled: Option<(String, String)>,
    /// The fade's duration field, and what it was last filled with.
    duration: Option<(Entity<InputState>, Subscription)>,
    duration_for: Option<u32>,
    /// The scene whose name is being typed.
    renaming: Option<(Renaming, Entity<InputState>, Subscription)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Renaming {
    Scene(live_engine::scene::SceneId),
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
            preview_bounds: Rc::default(),
            dragging: None,
            key_input: None,
            message: None,
            levels: vec![],
            levels_at: Instant::now(),
            faders: HashMap::new(),
            channel_input: None,
            message_input: None,
            title_input: None,
            category_input: None,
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
                let Renaming::Scene(id) = what;
                this.edit(cx, |s| s.rename_scene(id, &name));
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
        self.message = self.engine.edit(f).err();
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
        components::heading(self.kind.title()).font_weight(FontWeight::MEDIUM)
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
        SourceKind::Slideshow { .. } => "images",
        SourceKind::MusicPlaylist { .. } => "music",
        SourceKind::AudioInput { .. } => "mic",
        SourceKind::AudioOutput { .. } => "volume-2",
        SourceKind::AppAudio { .. } => "audio-lines",
        SourceKind::Text { .. } => "type",
        SourceKind::Countdown(_) => "timer",
        SourceKind::Avatar { .. } => "user-round",
        SourceKind::TwitchChat { .. } => "message-square",
        SourceKind::Alerts { .. } => "bell",
        SourceKind::TwitchViewers { .. } => "eye",
        SourceKind::DiscordVoice { .. } => "headphones",
        SourceKind::Browser { .. } => "globe",
        SourceKind::NestedScene { .. } => "clapperboard",
        _ => "layers",
    }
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
        for (i, scene) in studio.collection.scenes.iter().enumerate() {
            let id = scene.id;
            let name = scene.name.clone();
            let menu_name = scene.name.clone();
            let on_top = studio.overlay_scene == Some(id);
            let row = list_row(("scene", i), id == studio.active_scene)
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    this.edit(cx, |s| s.set_active(id));
                    if e.click_count() == 2 {
                        this.rename(Renaming::Scene(id), name.clone(), window, cx);
                    }
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    let engine = this.engine.clone();
                    let panel = cx.weak_entity();
                    let current = menu_name.clone();
                    let entries = vec![
                        crate::menu::item("Rename", move |window, cx| {
                            let current = current.clone();
                            let _ = panel.update(cx, |this, cx| this.rename(Renaming::Scene(id), current, window, cx));
                        }),
                        crate::menu::change("Duplicate", &engine, move |s| s.duplicate_scene(id).and_then(|new| s.set_active(new))),
                        crate::menu::change(if on_top { "Stop showing over all scenes" } else { "Show over all scenes" }, &engine, move |s| s.set_overlay_scene((!on_top).then_some(id))),
                        crate::menu::Entry::Separator,
                        crate::menu::change("Move up", &engine, move |s| s.move_scene(id, i.saturating_sub(1))),
                        crate::menu::change("Move down", &engine, move |s| s.move_scene(id, i + 1)),
                        crate::menu::Entry::Separator,
                        crate::menu::change("Remove", &engine, move |s| s.remove_scene(id)),
                    ];
                    crate::menu::open(e.position, entries, cx);
                }))
                .child(self.name_or_field(Renaming::Scene(id), scene.name.clone()))
                .children(on_top.then(|| icon("pin").text_color(rgb(ACCENT))));
            list = list.child(row);
        }
        let next = studio.collection.scenes.len() + 1;
        let active = studio.active_scene;
        let position = studio.collection.scenes.iter().position(|s| s.id == active).unwrap_or(0);
        let footer = div()
            .p(px(4.))
            .flex()
            .gap(px(2.))
            .child(icon_button("scene-add", "plus").on_click(cx.listener(move |this, _, _, cx| {
                this.edit(cx, |s| {
                    let id = s.add_scene(&format!("Scene {next}"))?;
                    s.set_active(id)
                })
            })))
            .child(icon_button("scene-del", "trash").on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.remove_scene(active)))))
            .child(icon_button("scene-up", "chevron-up").on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.move_scene(active, position.saturating_sub(1))))))
            .child(icon_button("scene-down", "chevron-down").on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.move_scene(active, position + 1)))));
        let mut col = div().size_full().flex().flex_col().child(list);
        if let Some(m) = &self.message {
            col = col.child(div().px(px(8.)).text_size(px(11.)).text_color(rgb(ACCENT)).child(m.clone()));
        }
        col.child(footer).into_any_element()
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
                    .child(icon_button(("eye", i), if visible { "eye" } else { "eye-off" }).on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(cx, |s| s.update_item(id, &ItemPatch { visible: Some(!visible), ..Default::default() }))
                    })))
                    .child(icon_button(("lock", i), if locked { "lock" } else { "lock-open" }).on_click(cx.listener(move |this, _, _, cx| {
                        this.edit(cx, |s| s.update_item(id, &ItemPatch { locked: Some(!locked), ..Default::default() }))
                    }))),
            );
        }
        // The buttons act on the picked source.
        let picked = selected(cx).and_then(|id| items.iter().position(|i| i.id == id)).map(|at| (items[at].id, items[at].source, at));
        let dim = |b: Stateful<Div>| if picked.is_some() { b } else { b.opacity(0.4) };
        let footer = div()
            .p(px(4.))
            .flex()
            .gap(px(2.))
            .child(icon_button("source-add", "plus").on_click(|_, _, cx| crate::add_source::request(cx)))
            .child(dim(icon_button("source-del", "trash")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some((id, ..)) = picked {
                    this.edit(cx, |s| s.remove_item(id));
                }
            })))
            .child(dim(icon_button("source-props", "settings")).on_click(move |_, _, cx| {
                if let Some((_, source, _)) = picked {
                    crate::add_source::edit(source, cx);
                }
            }))
            .child(dim(icon_button("source-up", "chevron-up")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some((id, _, at)) = picked {
                    this.edit(cx, |s| s.reorder_item(id, at + 1));
                }
            })))
            .child(dim(icon_button("source-down", "chevron-down")).on_click(cx.listener(move |this, _, _, cx| {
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
            .child(icon("chevron-down"));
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
            .child(icon_button("tr-add", "plus").bg(rgb(RAISED)).on_click(|e: &ClickEvent, _, cx| {
                let entries = Effect::kinds().into_iter().map(|kind| {
                    crate::menu::item(format!("{}\u{2026}", kind.label()), move |_, cx| crate::dialogs::new_transition(kind.clone(), cx))
                });
                crate::menu::open(e.position(), entries.collect(), cx);
            }))
            .child(dim(icon_button("tr-remove", "trash").bg(rgb(RAISED))).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(name) = &removed {
                    this.edit(cx, |s| s.remove_custom(name));
                }
            })))
            .child(dim(icon_button("tr-props", "ellipsis-vertical").bg(rgb(RAISED))).on_click(move |_, _, cx| {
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

    /// Vertical channel strips: smoothed meter, volume fader and mute.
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
            let level = studio.audio.level(&a.name);
            let muted = level.muted;
            let target = if muted { FLOOR_DB } else { a.peak_db.value().copied().unwrap_or(FLOOR_DB).max(FLOOR_DB) };
            self.levels[i] = smooth(self.levels[i], target, dt);
            let db = self.levels[i];
            let fader = self.fader(&a.name, gain_to_db(level.gain), window, cx);
            let reading = match (&a.error, muted, db <= FLOOR_DB) {
                (Some(e), ..) => e.clone(),
                (None, true, _) => "muted".to_string(),
                (None, false, true) => "-\u{221e} dB".to_string(),
                _ => format!("{db:.0} dB"),
            };
            let source = studio.collection.sources.values().find(|s| s.kind.is_audio() && s.name == a.name);
            let glyph = source.map_or("film", |s| source_icon(&s.kind));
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
                .text_color(rgb(if a.error.is_some() { AMBER } else if db > -9.0 { ACCENT } else { MUTED }))
                .child(reading);
            // Grey, so the volume control is not mistaken for a level.
            let slider = div().h_full().py(px(METER_PAD)).flex().child(Slider::new(&fader).vertical().h_full().bg(rgb(0x8d8f96)).text_color(rgb(0xf2f3f5)));
            let mute = icon_button(("mute", i), if muted { "volume-x" } else { "volume-2" })
                .bg(rgb(if muted { ACCENT } else { RAISED }))
                .text_color(rgb(if muted { 0xffffff } else { TEXT }))
                .w(px(28.))
                .on_click(cx.listener(move |this, _, _, cx| this.edit(cx, |s| s.set_level(&name, None, Some(!muted)))));
            strips = strips.child(
                div()
                    .w(px(108.))
                    .flex_shrink_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.))
                    .p(px(6.))
                    .rounded(px(8.))
                    .bg(rgb(0x25262a))
                    .child(title)
                    .child(now_db)
                    .child(div().flex_1().min_h(px(60.)).flex().justify_center().gap(px(4.)).child(db_scale()).child(db_meter(db)).child(slider))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(10.)).text_color(rgb(MUTED)).whitespace_nowrap().child(volume))
                            .child(mute),
                    ),
            );
        }
        let f = studio.mic_filters;
        let has_mic = studio.collection.sources.values().any(|s| matches!(s.kind, SourceKind::AudioInput { .. }));
        let engine = self.engine.clone();
        let gear = icon_button("mixer-options", "settings").on_click(move |e: &ClickEvent, _, cx| {
            let mut entries = Vec::new();
            if has_mic {
                let mark = |on: bool, s: String| if on { format!("\u{2713} {s}") } else { s };
                for gate in [None, Some(-45.0), Some(-35.0)] {
                    let label = gate.map_or("Mic noise gate: off".to_string(), |db: f32| format!("Mic noise gate: {db:.0} dB"));
                    entries.push(crate::menu::change(mark(f.gate_db == gate, label), &engine, move |s| s.set_mic_filters(MicFilters { gate_db: gate, ..f })));
                }
                entries.push(crate::menu::change(mark(f.compressor, "Mic compressor".to_string()), &engine, move |s| s.set_mic_filters(MicFilters { compressor: !f.compressor, ..f })));
                entries.push(crate::menu::Entry::Separator);
            }
            entries.push(crate::menu::item("Add audio source\u{2026}", |_, cx| crate::add_source::request(cx)));
            crate::menu::open(e.position(), entries, cx);
        });
        // Keep the options beside the strips so it does not shorten the faders.
        div().size_full().flex()
            .child(div().flex_1().min_w(px(0.)).child(strips))
            .child(div().flex_shrink_0().flex().items_end().pr(px(6.)).pb(px(4.)).child(gear))
            .into_any_element()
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

    fn stream_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use StreamState::*;
        let snap = self.engine.snapshot();
        let (label, color) = match &snap.stream {
            Idle => ("Idle".to_string(), MUTED),
            Connecting => ("Connecting\u{2026}".to_string(), AMBER),
            Live => ("Live".to_string(), ACCENT),
            Reconnecting => ("Reconnecting\u{2026}".to_string(), AMBER),
            Error(e) => (format!("Error: {e}"), ACCENT),
        };
        let streaming = matches!(snap.stream, Live | Connecting | Reconnecting);
        let up = snap.uptime_secs.map(|s| format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60));
        let profile = self.engine.studio().profile;
        let key_saved = secrets::has_stream_key(&profile);
        let twitch = self.engine.twitch().state();
        let signed_in = matches!(twitch.login, Login::SignedIn(_));
        let have_key = key_saved || signed_in || std::env::var_os("LIVE_RTMP_URL").is_some();
        let main = if streaming {
            control_button("stop", "Stop Streaming", false, true).on_click(cx.listener(|this, _, _, _| this.engine.send(Command::StopStream)))
        } else {
            let b = control_button("start", "Start Streaming", true, false);
            if have_key {
                b.on_click(cx.listener(|this, _, _, cx| this.go_live(cx)))
            } else {
                b.opacity(0.45)
            }
        };
        let account = self.twitch_account(cx);
        let mut c = div().id("stream-panel").flex().flex_col().gap(px(8.)).p(px(10.)).size_full().overflow_y_scroll().child(account).child(main).child(
            div().flex().items_center().gap(px(8.)).child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(color))).child(div().child(label)).child(muted_text(up.unwrap_or_default())),
        );
        if !streaming {
            if key_saved {
                c = c.child(div().flex().items_center().justify_between().child(muted_text("Twitch key saved (encrypted)").text_size(px(11.))).child(chip("key-del", "Remove").on_click(cx.listener(|this, _, _, cx| {
                    secrets::delete_stream_key(&this.engine.studio().profile);
                    this.message = None;
                    cx.notify();
                }))));
            } else if !signed_in {
                let input = self.key_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Twitch stream key (live_...)"))).clone();
                let input2 = input.clone();
                c = c.child(Input::new(&input)).child(div().flex().child(chip("key-save", "Save key").on_click(cx.listener(move |this, _, window, cx| {
                    let text = input2.read(cx).value().to_string();
                    match secrets::save_stream_key(&this.engine.studio().profile, &text) {
                        Ok(()) => {
                            this.message = None;
                            input2.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        Err(e) => this.message = Some(format!("Not saved: {e}")),
                    }
                    cx.notify();
                }))));
            }
        }
        c = match &snap.recording {
            Some(r) => c
                .child(control_button("rec-stop", format!("Stop Recording  {:02}:{:02}:{:02}", r.secs / 3600, r.secs / 60 % 60, r.secs % 60), false, true)
                    .on_click(cx.listener(|this, _, _, _| this.engine.send(Command::StopRecording))))
                .child(muted_text(format!("{:.1} MB \u{00b7} {}", r.bytes as f64 / 1e6, r.path)).text_size(px(11.))),
            None => c.child(control_button("rec-start", "Start Recording", false, false).on_click(cx.listener(|this, _, _, _| this.engine.send(Command::StartRecording)))),
        };
        if let Some(e) = &snap.record_error {
            c = c.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(e.clone()));
        }
        if let Some(m) = &self.message {
            c = c.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(m.clone()));
        }
        c = c.child(control_button("open-settings", "Settings", false, false).on_click(|_, _, cx| crate::settings::request(cx)));
        c.into_any_element()
    }

    /// Start publishing; fetching the key from Twitch happens off the UI thread.
    fn go_live(&mut self, cx: &mut Context<Self>) {
        if let Ok(url) = std::env::var("LIVE_RTMP_URL") {
            self.engine.send(Command::StartStream { url });
            return;
        }
        let engine = self.engine.clone();
        let url = cx.background_executor().spawn(async move { engine.stream_url() });
        cx.spawn(async move |this, cx| {
            let url = url.await;
            let _ = this.update(cx, |this, cx| {
                match url {
                    Ok(url) => {
                        this.message = None;
                        this.engine.send(Command::StartStream { url });
                    }
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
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
            Login::SignedIn(user) => {
                let viewers = match state.channel.as_ref().map(|c| c.viewers) {
                    Some(Some(n)) => format!("{n} viewers"),
                    Some(None) => "offline".to_string(),
                    None => String::new(),
                };
                col.child(
                    div().flex().items_center().gap(px(6.))
                        .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(0x9146ff)))
                        .child(div().child(user.name))
                        .child(div().flex_1().child(muted_text(viewers)))
                        .child(chip("tw-out", "Sign out").on_click(cx.listener(|this, _, _, _| this.engine.twitch().sign_out()))),
                )
            }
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
        if !signed_in {
            let connect = primary_button("info-connect", "Connect Twitch\u{2026}").on_click(|_, _, cx| crate::settings::request_connections(cx));
            col = col.child(
                components::section("Channel")
                    .child(components::note("Sign in to change the title and category from here."))
                    .child(div().flex().child(connect)),
            );
        }
        if signed_in {
            let title = self.title_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("new title"))).clone();
            let category = self.category_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("new category, e.g. VALORANT"))).clone();
            let (t, c) = (title.clone(), category.clone());
            // Fill in what Twitch has, without overwriting what is being typed.
            if let Some(now) = twitch.channel.as_ref().map(|c| (c.title.clone(), c.category.clone())) {
                if self.info_filled.as_ref() != Some(&now) {
                    title.update(cx, |s, cx| s.set_value(now.0.clone(), window, cx));
                    category.update(cx, |s, cx| s.set_value(now.1.clone(), window, cx));
                    self.info_filled = Some(now);
                }
            }
            let update = primary_button("tw-update", "Update on Twitch").on_click(cx.listener(move |this, _, _, cx| {
                let filled = |i: &Entity<InputState>, cx: &App| Some(i.read(cx).value().trim().to_string()).filter(|s| !s.is_empty());
                this.engine.twitch().set_channel(filled(&t, cx), filled(&c, cx));
            }));
            col = col.child(
                components::section("Channel")
                    .child(components::field("Title", Input::new(&title)))
                    .child(components::field("Category", Input::new(&category)))
                    .child(div().flex().justify_end().child(update)),
            );
        }
        let test = chip("tw-test", "Test alert").on_click(cx.listener(|this, _, _, _| this.engine.twitch().test_alert()));
        let mut alerts = components::section("").child(div().flex().items_center().justify_between().child(muted_text("Alerts")).child(test));
        if twitch.alerts.is_empty() {
            alerts = alerts.child(components::note("None yet."));
        }
        for (_, alert) in twitch.alerts.iter().rev().take(5) {
            let line = div().px(px(8.)).py(px(5.)).rounded(px(5.)).bg(rgb(0x1b1c1f)).border_l_2().border_color(rgb(ACCENT));
            alerts = alerts.child(line.child(alert.text().replace('\n', " \u{00b7} ")));
        }
        if !twitch.alerts_unavailable.is_empty() {
            alerts = alerts.child(components::note(format!("Not available for this channel: {}", twitch.alerts_unavailable)));
        }
        let output = self.output_settings(cx);
        let url = MCP_URL.get().cloned();
        let agent = components::section("Agent (MCP)").child(match url {
            Some(url) => {
                let copied = url.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(components::code_text(url).flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_size(px(11.)))
                    .child(chip("info-copy", "Copy").on_click(move |_, _, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(copied.clone()))))
            }
            None => unavailable(),
        });
        let gpu = snap.gpu_name.clone().unwrap_or_else(|| "unknown GPU".into());
        let encoder = snap.encoder_name.clone().unwrap_or_else(|| format!("H.264 ({})", self.engine.studio().video.encoder.label()));
        let fixed = components::note(format!("{encoder} \u{00b7} {gpu} \u{00b7} AAC 48 kHz 160 kbps"));
        col.child(output)
            .child(alerts)
            .child(agent)
            .child(fixed)
            .children(self.message.as_ref().map(|m| div().text_color(rgb(ACCENT)).child(m.clone())))
            .children(snap.engine_error.as_ref().map(|e| div().text_color(rgb(ACCENT)).child(e.clone())))
            .into_any_element()
    }

}

impl LivePanel {
    /// What goes out: changed here, locked while streaming or recording.
    fn output_settings(&mut self, cx: &mut Context<Self>) -> Div {
        const SIZES: [(u32, u32); 4] = [(1280, 720), (1664, 936), (1920, 1080), (2560, 1440)];
        let v = self.engine.studio().video;
        let snap = self.engine.snapshot();
        let busy = snap.recording.is_some() || !matches!(snap.stream, StreamState::Idle | StreamState::Error(_));
        let block = components::section("Output");
        if busy {
            return block
                .child(row("Resolution", div().child(format!("{}\u{00d7}{}", v.output_width, v.output_height))))
                .child(row("Frame rate", div().child(format!("{} fps", v.fps))))
                .child(row("Bitrate", div().child(format!("{} kbps", v.bitrate_kbps))))
                .child(components::note("Stop streaming and recording to change these."));
        }
        let me = cx.entity().downgrade();
        let size = crate::menu::dropdown(components::select("info-size", format!("{}\u{00d7}{}", v.output_width, v.output_height)), move |_| {
            SIZES
                .into_iter()
                .map(|(w, h)| {
                    let me = me.clone();
                    crate::menu::item(format!("{w} \u{00d7} {h}"), move |_, cx| {
                        let _ = me.update(cx, |this, cx| this.edit(cx, |s| s.set_video(&VideoPatch { output_width: Some(w), output_height: Some(h), ..Default::default() })));
                    })
                })
                .collect()
        });
        let mut fps = components::segments();
        for (i, f) in [30u32, 60].into_iter().enumerate() {
            fps = fps.child(components::segment(("info-fps", i), format!("{f} fps"), v.fps == f).on_click(cx.listener(move |this, _, _, cx| {
                this.edit(cx, |s| s.set_video(&VideoPatch { fps: Some(f), ..Default::default() }));
            })));
        }
        let rate = |id: &'static str, glyph: &'static str, kbps: u32, cx: &mut Context<Self>| {
            components::step_button(id, glyph).on_click(cx.listener(move |this, _, _, cx| {
                this.edit(cx, |s| s.set_video(&VideoPatch { bitrate_kbps: Some(kbps), ..Default::default() }));
            }))
        };
        let less = rate("info-less", "minus", v.bitrate_kbps.saturating_sub(500).max(500), cx);
        let more = rate("info-more", "plus", (v.bitrate_kbps + 500).min(20_000), cx);
        block
            .child(components::row("Resolution", size))
            .child(components::row("Frame rate", fps))
            .child(components::row("Bitrate", components::stepper(less, format!("{} kbps", v.bitrate_kbps), more)))
    }

    fn chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let snap = self.engine.snapshot();
        let Some(channel) = snap.chat_channel.clone() else {
            let input = self.channel_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("channel name"))).clone();
            let read = input.clone();
            let mut col = empty_state("message-square", "Twitch chat", "Read any channel's chat. No sign-in needed.")
                .child(div().w(px(220.)).child(Input::new(&input)))
                .child(primary_button("chat-connect", "Connect").on_click(cx.listener(move |this, _, _, cx| {
                    let name = read.read(cx).value().to_string();
                    this.edit(cx, |s| s.set_twitch_channel(&name));
                })));
            if let Some(m) = &self.message {
                col = col.child(div().text_color(rgb(ACCENT)).text_size(px(11.)).child(m.clone()));
            }
            return col.into_any_element();
        };
        let twitch = self.engine.twitch().state();
        // Writing and moderating need a signed-in account, and act on that account's own channel.
        let own = match &twitch.login {
            Login::SignedIn(u) if u.login == channel => Some(u.id.clone()),
            _ => None,
        };
        let mut header = div()
            .px(px(8.))
            .py(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(if snap.chat_connected { GREEN } else { AMBER })))
            .child(div().flex_1().child(format!("#{channel}")));
        if own.is_some() {
            header = header.child(match twitch.moderation.clone() {
                Some(state) => {
                    let engine = self.engine.clone();
                    chip("chat-mod", "Moderate").on_click(move |_, window, cx| crate::menu::open(window.mouse_position(), crate::moderation::channel_entries(&engine, &state), cx))
                }
                // A sign-in made before moderation existed did not grant it.
                None => chip("chat-mod-enable", "Enable moderation").on_click(cx.listener(|this, _, _, cx| {
                    this.engine.twitch().sign_out();
                    this.engine.twitch().sign_in();
                    crate::settings::request_connections(cx);
                })),
            });
        }
        let header = header.child(chip("chat-leave", "Disconnect").on_click(cx.listener(|this, _, _, cx| this.edit(cx, |s| s.set_twitch_channel("")))));
        // Newest at the bottom, like a chat window; older lines scroll off the top.
        let mut lines = div().flex_1().min_h(px(0.)).overflow_hidden().flex().flex_col().justify_end().px(px(8.)).pb(px(6.)).gap(px(5.));
        if snap.chat.is_empty() {
            lines = lines.child(div().flex_1().flex().items_center().justify_center().child(muted_text(if snap.chat_connected { "No messages yet" } else { "Connecting\u{2026}" })));
        }
        for m in snap.chat.iter() {
            // The broadcaster cannot be moderated.
            let moderate = twitch.moderation.is_some() && !m.user_id.is_empty() && own.as_ref().is_some_and(|id| *id != m.user_id);
            lines = lines.child(chat_message(m, moderate.then(|| self.engine.clone())));
        }
        let mut col = div().size_full().flex().flex_col().child(header).child(lines);
        if own.is_some() {
            if self.message_input.is_none() {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Send a message"));
                cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.engine.twitch().send_chat(&input.read(cx).value());
                        input.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                })
                .detach();
                self.message_input = Some(input);
            }
            if let Some(input) = &self.message_input {
                col = col.child(div().p(px(6.)).child(Input::new(input)));
            }
            if let Some(e) = twitch.error {
                col = col.child(div().px(px(8.)).pb(px(4.)).text_color(rgb(ACCENT)).text_size(px(11.)).child(e));
            } else if let Some(done) = twitch.notice {
                col = col.child(div().px(px(8.)).pb(px(4.)).text_color(rgb(MUTED)).text_size(px(11.)).child(done));
            }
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

/// One message: the author's name, then the text. It slides in when it arrives. With `moderate`,
/// clicking it offers what can be done about it.
fn chat_message(m: &live_engine::ChatMessage, moderate: Option<Arc<Engine>>) -> impl IntoElement {
    let color = readable(m.color);
    let words = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child({
            let name = div().flex().items_center().gap(px(5.)).child(div().text_color(rgb(color)).text_size(px(11.)).font_weight(FontWeight::BOLD).child(m.user.clone()));
            match m.role() {
                Some((label, [r, g, b])) => name.child(div().px(px(4.)).rounded(px(3.)).bg(rgb(u32::from_be_bytes([0, r, g, b]))).text_color(rgb(0xffffff)).text_size(px(9.)).font_weight(FontWeight::BOLD).child(label)),
                None => name,
            }
        })
        .child(div().child(m.text.clone()));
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
    if let Some(engine) = moderate {
        let open = Rc::new({
            let m = m.clone();
            move |window: &mut Window, cx: &mut App| crate::menu::open(window.mouse_position(), crate::moderation::message_entries(&engine, &m), cx)
        });
        let right = open.clone();
        row = row.cursor_pointer().on_click(move |_, window, cx| open(window, cx)).on_mouse_down(MouseButton::Right, move |_, window, cx| right(window, cx));
    }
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
