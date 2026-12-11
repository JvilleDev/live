//! OBS-style Settings: sections on the left, their options on the right. Changes apply at once.
//! Only settings the engine really honors are listed.

use crate::components::{ACCENT, LINE, MUTED, chip, code_text, error_text, heading, icon, primary_button, select, switch, wrap_row};
use crate::menu::{Entry, dropdown, item};
use crate::modal::{self, Frame, Modal, Motion};
use crate::panels::MCP_URL;
use crate::updates::Updates;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::{App,Context, Div, ElementId, Entity, FontWeight, Global, KeyDownEvent, IntoElement, PathPromptOptions, Render, SharedString, Stateful, Subscription, Window, div, prelude::*, px, rgb, rgba};
use live_engine::discord::Link;
use live_engine::{Engine, EncoderChoice, MicFilters, StreamState, Studio, Transition, VideoPatch, hotkeys, secrets, twitch::Login};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
struct SettingsRequest(u64, Option<Section>);
impl Global for SettingsRequest {}

fn open_at(section: Option<Section>, cx: &mut App) {
    let next = cx.try_global::<SettingsRequest>().map_or(0, |r| r.0) + 1;
    cx.set_global(SettingsRequest(next, section));
}

pub fn request(cx: &mut App) {
    open_at(None, cx);
}

pub fn request_connections(cx: &mut App) {
    open_at(Some(Section::Connections), cx);
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    Video,
    Output,
    Connections,
    Audio,
    Hotkeys,
    General,
}

const SECTIONS: [(Section, &str, &str); 6] = [
    (Section::General, "General", "sliders-horizontal"),
    (Section::Video, "Video", "monitor"),
    (Section::Output, "Output", "film"),
    (Section::Connections, "Conexiones", "radio"),
    (Section::Audio, "Audio", "mic"),
    (Section::Hotkeys, "Hotkeys", "keyboard"),
];

const CANVAS: [(u32, u32); 3] = [(1280, 720), (1920, 1080), (2560, 1440)];
const OUTPUT: [(u32, u32); 4] = [(1280, 720), (1664, 936), (1920, 1080), (2560, 1440)];
/// The width of the control at the right of a setting.
const CONTROL: f32 = 320.0;

pub struct SettingsDialog {
    engine: Arc<Engine>,
    updates: Entity<Updates>,
    motion: Motion,
    section: Section,
    key_input: Option<Entity<InputState>>,
    /// Application ID and client secret.
    discord_inputs: Option<(Entity<InputState>, Entity<InputState>)>,
    title_input: Option<Entity<InputState>>,
    category_input: Option<Entity<InputState>>,
    /// The title and category last copied from Twitch into the inputs.
    info_filled: Option<(String, String)>,
    bitrate_input: Option<(Entity<InputState>, Subscription)>,
    /// The bitrate last copied into its input.
    bitrate_filled: Option<u32>,
    sliders: HashMap<&'static str, (Entity<SliderState>, Subscription)>,
    error: Option<String>,
    /// The action waiting for its keys.
    capturing: Option<String>,
    _watch: Subscription,
    _watch_updates: Subscription,
}

// ---- layout

/// A titled card of settings.
fn card(title: &'static str, rows: Vec<Div>) -> Div {
    let mut body = div().flex().flex_col().rounded(px(10.)).bg(rgb(0x25262a)).border_1().border_color(rgb(LINE));
    for (i, row) in rows.into_iter().enumerate() {
        body = body.child(if i == 0 { row } else { row.border_t_1().border_color(rgb(LINE)) });
    }
    div().flex_shrink_0().flex().flex_col().gap(px(8.)).child(heading(title).text_size(px(12.)).text_color(rgb(MUTED))).child(body)
}

fn hint(text: impl Into<SharedString>) -> Div {
    div().flex_shrink_0().text_size(px(12.)).text_color(rgb(MUTED)).child(text.into())
}

/// The name of a setting and what it does.
fn about(name: impl Into<SharedString>, help: impl Into<SharedString>) -> Div {
    let help: SharedString = help.into();
    div().flex().flex_col().gap(px(2.)).child(div().font_weight(FontWeight::MEDIUM).child(name.into())).children((!help.is_empty()).then(|| hint(help)))
}

/// One setting: what it is on the left, its control on the right.
fn setting(name: impl Into<SharedString>, help: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(20.))
        .px(px(16.))
        .py(px(12.))
        .child(about(name, help).flex_1().min_w(px(0.)))
        .child(div().w(px(CONTROL)).flex_shrink_0().flex().items_center().justify_end().gap(px(10.)).child(control))
}

/// Content that takes the whole width of its card.
fn block() -> Div {
    div().flex().flex_col().gap(px(8.)).px(px(16.)).py(px(12.))
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    chip(id, label).h(px(34.)).px(px(14.)).rounded(px(6.))
}

/// A slider with its current value beside it.
fn ranged(state: &Entity<SliderState>, value: impl Into<SharedString>) -> Div {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().flex_1().min_w(px(0.)).child(Slider::new(state)))
        .child(div().w(px(64.)).flex_shrink_0().flex().justify_end().child(value.into()))
}

impl SettingsDialog {
    pub fn new(engine: Arc<Engine>, updates: Entity<Updates>, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe_global::<SettingsRequest>(|this, cx| {
            this.motion.show();
            this.error = None;
            this.capturing = None;
            // Drop edits that were never sent.
            this.info_filled = None;
            this.bitrate_filled = None;
            if let Some(section) = cx.global::<SettingsRequest>().1 {
                this.section = section;
            }
            // Keep account and key status current while open.
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                    if !this.update(cx, |this, cx| {
                        cx.notify();
                        this.motion.visible()
                    })
                    .unwrap_or(false)
                    {
                        break;
                    }
                }
            })
            .detach();
            cx.notify();
        });
        let watch_updates = cx.observe(&updates, |_, _, cx| cx.notify());
        Self {
            engine,
            updates,
            motion: Motion::default(),
            section: Section::General,
            key_input: None,
            discord_inputs: None,
            title_input: None,
            category_input: None,
            info_filled: None,
            bitrate_input: None,
            bitrate_filled: None,
            sliders: HashMap::new(),
            error: None,
            capturing: None,
            _watch: watch,
            _watch_updates: watch_updates,
        }
    }

    fn outputting(&self) -> bool {
        let snap = self.engine.snapshot();
        snap.recording.is_some() || !matches!(snap.stream, StreamState::Idle | StreamState::Error(_))
    }

    fn apply(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Studio) -> Result<(), String>) {
        self.error = self.engine.edit(change).err();
        cx.notify();
    }

    /// An output setting, refused while streaming or recording.
    fn set_video(&mut self, patch: VideoPatch, cx: &mut Context<Self>) {
        if self.outputting() {
            self.error = Some("Stop streaming and recording to change output settings.".into());
            cx.notify();
        } else {
            self.apply(cx, |s| s.set_video(&patch));
        }
    }

    /// A box with the current choice; a click lists the others.
    fn picker<T: Clone + 'static>(&self, id: &'static str, current: impl Into<SharedString>, choices: Vec<(String, T)>, cx: &mut Context<Self>, choose: fn(&mut Self, T, &mut Context<Self>)) -> Div {
        let me = cx.entity().downgrade();
        let current: SharedString = current.into();
        dropdown(select(id, current).w(px(CONTROL)).h(px(34.)), move |_| {
            choices
                .iter()
                .map(|(label, value)| {
                    let (me, value) = (me.clone(), value.clone());
                    item(label.clone(), move |_, cx| {
                        let _ = me.update(cx, |this, cx| choose(this, value.clone(), cx));
                    })
                })
                .collect::<Vec<Entry>>()
        })
    }

    /// The slider of one setting, kept in step with the document.
    fn slider(&mut self, key: &'static str, (min, max, step): (f32, f32, f32), value: f32, change: fn(&mut Self, f32, &mut Context<Self>), window: &mut Window, cx: &mut Context<Self>) -> Entity<SliderState> {
        if !self.sliders.contains_key(key) {
            let state = cx.new(|_| SliderState::new().min(min).max(max).step(step).default_value(value));
            let watch = cx.subscribe(&state, move |this, _, event: &SliderEvent, cx| {
                let (SliderEvent::Change(v) | SliderEvent::Release(v)) = event;
                change(this, v.end(), cx);
            });
            self.sliders.insert(key, (state, watch));
        }
        let state = self.sliders[key].0.clone();
        // Changed elsewhere (typed, or by the agent): move the slider.
        if (state.read(cx).value().end() - value).abs() >= 0.5 {
            state.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        state
    }

    fn locked_note(&self) -> Option<Div> {
        self.outputting().then(|| div().flex_shrink_0().text_color(rgb(ACCENT)).child("Stop streaming and recording to change these."))
    }

    fn video(&mut self, studio: &Studio, cx: &mut Context<Self>) -> Vec<Div> {
        let v = &studio.video;
        let size = |(w, h): (u32, u32)| format!("{w} \u{00d7} {h}");
        let canvas = self.picker("set-canvas", size((v.canvas_width, v.canvas_height)), CANVAS.map(|c| (size(c), c)).to_vec(), cx, |this, (w, h), cx| {
            this.set_video(VideoPatch { canvas_width: Some(w), canvas_height: Some(h), ..Default::default() }, cx)
        });
        let output = self.picker("set-output", size((v.output_width, v.output_height)), OUTPUT.map(|c| (size(c), c)).to_vec(), cx, |this, (w, h), cx| {
            this.set_video(VideoPatch { output_width: Some(w), output_height: Some(h), ..Default::default() }, cx)
        });
        let fps = self.picker("set-fps", format!("{} fps", v.fps), [30, 60].map(|f| (format!("{f} fps"), f)).to_vec(), cx, |this, f, cx| this.set_video(VideoPatch { fps: Some(f), ..Default::default() }, cx));
        let card = card(
            "Resolution and frame rate",
            vec![
                setting("Base (canvas) resolution", "Where you place your sources. Changing it does not move them.", canvas),
                setting("Output resolution", "What your viewers and recordings get.", output),
                setting("Frame rate", "", fps),
            ],
        );
        self.locked_note().into_iter().chain([card]).collect()
    }

    fn output(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let v = &studio.video;
        let rate = self.slider(
            "bitrate",
            (500.0, 20_000.0, 100.0),
            v.bitrate_kbps as f32,
            |this, k, cx| this.set_video(VideoPatch { bitrate_kbps: Some(k.round() as u32), ..Default::default() }, cx),
            window,
            cx,
        );
        if self.bitrate_input.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx));
            let watch = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    return;
                }
                let typed = input.read(cx).value().trim().to_string();
                if this.bitrate_filled.is_some_and(|k| k.to_string() == typed) {
                    return;
                }
                match typed.parse() {
                    Ok(k) => this.set_video(VideoPatch { bitrate_kbps: Some(k), ..Default::default() }, cx),
                    Err(_) => {
                        this.error = Some("The bitrate is a number of kbps.".into());
                        cx.notify();
                    }
                }
            });
            self.bitrate_input = Some((input, watch));
        }
        let typed = self.bitrate_input.as_ref().map(|(input, _)| input.clone());
        if let Some(input) = &typed {
            if self.bitrate_filled != Some(v.bitrate_kbps) {
                input.update(cx, |s, cx| s.set_value(v.bitrate_kbps.to_string(), window, cx));
                self.bitrate_filled = Some(v.bitrate_kbps);
            }
        }
        let bitrate = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(div().flex_1().min_w(px(0.)).child(Slider::new(&rate).disabled(self.outputting())))
            .children(typed.map(|input| div().w(px(88.)).flex_shrink_0().child(Input::new(&input))));
        let preset_name = |p: u8| match p {
            1 => "P1 \u{00b7} fastest".to_string(),
            4 => "P4 \u{00b7} balanced".to_string(),
            7 => "P7 \u{00b7} best quality".to_string(),
            p => format!("P{p}"),
        };
        let preset = self.picker("set-preset", preset_name(v.nvenc_preset), (1..=7u8).map(|p| (preset_name(p), p)).collect(), cx, |this, p, cx| this.set_video(VideoPatch { nvenc_preset: Some(p), ..Default::default() }, cx));
        let keyframe = self.picker("set-keyframe", format!("{} s", v.keyframe_interval_secs), [1, 2, 3, 4].map(|k| (format!("{k} s"), k)).to_vec(), cx, |this, k, cx| {
            this.set_video(VideoPatch { keyframe_interval_secs: Some(k), ..Default::default() }, cx)
        });
        let aq = v.adaptive_quantization;
        let aq = switch("set-aq", aq).on_click(cx.listener(move |this, _, _, cx| this.set_video(VideoPatch { adaptive_quantization: Some(!aq), ..Default::default() }, cx)));
        let backend = self.picker("set-encoder", v.encoder.label(), EncoderChoice::ALL.map(|c| (c.label().to_string(), c)).to_vec(), cx, |this, c, cx| this.set_video(VideoPatch { encoder: Some(c), ..Default::default() }, cx));
        let encoder = card(
            "Encoder \u{00b7} H.264, constant bitrate",
            vec![
                setting("Video encoder", "Automatic uses the graphics card, else the CPU. On the CPU, prefer 1280\u{00d7}720 at 30 fps.", backend),
                setting("Video bitrate (kbps)", "Drag, or type a number and press Enter.", bitrate),
                setting("Preset", "Slower presets look better and use more of the encoder.", preset),
                setting("Keyframe interval", "Twitch asks for 2 s.", keyframe),
                setting("Adaptive quantization", "Spends more bits where the eye notices. NVENC only.", aq),
            ],
        );
        let folder = if studio.record_dir.is_empty() { "Videos\\Live (default)".to_string() } else { studio.record_dir.clone() };
        let choose = button("rec-dir", "Choose\u{2026}").on_click(cx.listener(|_, _, _, cx| {
            let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else { return };
                let _ = this.update(cx, |this, cx| {
                    let Some(path) = paths.first() else { return };
                    let path = path.display().to_string();
                    this.apply(cx, |s| {
                        s.record_dir = path;
                        Ok(())
                    });
                });
            })
            .detach();
        }));
        let reset = (!studio.record_dir.is_empty()).then(|| {
            button("rec-default", "Use default").on_click(cx.listener(|this, _, _, cx| {
                this.apply(cx, |s| {
                    s.record_dir.clear();
                    Ok(())
                })
            }))
        });
        let recording = card("Recording", vec![setting("Folder for FLV files", folder, div().flex().gap(px(8.)).children(reset).child(choose))]);
        let profile = hint(format!("These belong to the profile \"{}\".", studio.profile));
        self.locked_note().into_iter().chain([encoder, recording, profile]).collect()
    }

    fn connections(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = vec![heading("Twitch")];
        cards.extend(self.twitch(studio, window, cx));
        cards.push(heading("Discord"));
        cards.extend(self.discord(window, cx));
        cards
    }

    fn twitch(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let twitch = self.engine.twitch().state();
        let signed_in = matches!(twitch.login, Login::SignedIn(_));
        let channel = twitch.channel.filter(|_| signed_in);
        let account = match twitch.login {
            Login::SignedOut => setting("Not connected", "Connect to use chat, alerts and your channel's key.", primary_button("set-connect", "Connect Twitch").on_click(cx.listener(|this, _, _, _| this.engine.twitch().sign_in()))),
            Login::Connecting => setting("Connecting\u{2026}", "", div()),
            Login::Approve { code, url } => setting(
                "Approve this code on Twitch",
                "",
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(code_text(code).text_size(px(20.)))
                    .child(primary_button("set-open", "Open Twitch").on_click(move |_, _, cx| cx.open_url(&url)))
                    .child(button("set-cancel", "Cancel").on_click(cx.listener(|this, _, _, _| this.engine.twitch().sign_out()))),
            ),
            Login::SignedIn(user) => setting(user.name, "Connected", button("set-out", "Sign out").on_click(cx.listener(|this, _, _, _| this.engine.twitch().sign_out()))),
        };
        let mut cards = vec![card("Twitch account (RTMPS)", vec![account])];
        if let Some(e) = twitch.error {
            cards.push(error_text(e));
        }
        if signed_in {
            let title = self.title_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("new title"))).clone();
            let category = self.category_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("new category, e.g. VALORANT"))).clone();
            // Fill in what Twitch has, without overwriting what is being typed.
            if let Some(now) = channel.map(|c| (c.title, c.category)) {
                if self.info_filled.as_ref() != Some(&now) {
                    title.update(cx, |s, cx| s.set_value(now.0.clone(), window, cx));
                    category.update(cx, |s, cx| s.set_value(now.1.clone(), window, cx));
                    self.info_filled = Some(now);
                }
            }
            let (t, c) = (title.clone(), category.clone());
            let update = primary_button("set-tw-update", "Update on Twitch").on_click(cx.listener(move |this, _, _, cx| {
                let filled = |i: &Entity<InputState>, cx: &App| Some(i.read(cx).value().trim().to_string()).filter(|s| !s.is_empty());
                this.engine.twitch().set_channel(filled(&t, cx), filled(&c, cx));
            }));
            cards.push(card(
                "Channel",
                vec![block().child(about("Title", "")).child(Input::new(&title)), block().child(about("Category", "")).child(Input::new(&category)), block().items_end().child(update)],
            ));
        }
        let saved = secrets::has_stream_key(&studio.profile);
        let input = self.key_input.get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("live_\u{2026}"))).clone();
        let read = input.clone();
        let help = match (saved, signed_in) {
            (true, true) => "This saved key is used instead of your account's. Remove it to take the key from Twitch.",
            (true, false) => "A key is saved. Type a new one to replace it.",
            (false, true) => "Taken from your Twitch account when you go live. Save one here only to use a different key.",
            (false, false) => "",
        };
        let save = button("set-key-save", "Save key").on_click(cx.listener(move |this, _, window, cx| {
            let text = read.read(cx).value().to_string();
            match secrets::save_stream_key(&this.engine.studio().profile, &text) {
                Ok(()) => {
                    this.error = None;
                    read.update(cx, |s, cx| s.set_value("", window, cx));
                }
                Err(e) => this.error = Some(format!("Not saved: {e}")),
            }
            cx.notify();
        }));
        let remove = saved.then(|| {
            button("set-key-del", "Remove saved key").on_click(cx.listener(|this, _, _, cx| {
                secrets::delete_stream_key(&this.engine.studio().profile);
                cx.notify();
            }))
        });
        cards.push(card(
            "Stream key",
            vec![block().child(about("Key of this profile (stored encrypted)", help)).child(Input::new(&input)).child(wrap_row().justify_end().children(remove).child(save))],
        ));
        cards
    }

    fn audio(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let f = studio.mic_filters;
        let gate = switch("set-gate", f.gate_db.is_some()).on_click(cx.listener(move |this, _, _, cx| {
            let gate_db = if f.gate_db.is_some() { None } else { Some(-45.0) };
            this.apply(cx, |s| s.set_mic_filters(MicFilters { gate_db, ..f }));
        }));
        let mut rows = vec![setting("Noise gate", "Silences the microphone below a level.", gate)];
        if let Some(db) = f.gate_db {
            let level = self.slider(
                "gate",
                (-90.0, 0.0, 1.0),
                db,
                |this, db, cx| {
                    let filters = this.engine.studio().mic_filters;
                    // A slider that is still moving must not turn the gate back on.
                    if filters.gate_db.is_some() {
                        this.apply(cx, |s| s.set_mic_filters(MicFilters { gate_db: Some(db), ..filters }));
                    }
                },
                window,
                cx,
            );
            rows.push(setting("Gate threshold", "Higher cuts more.", ranged(&level, format!("{db:.0} dB"))));
        }
        let compressor = switch("set-comp", f.compressor).on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |s| s.set_mic_filters(MicFilters { compressor: !f.compressor, ..f }))));
        rows.push(setting("Compressor", "Evens out loud and quiet speech.", compressor));
        vec![card("Microphone", rows), hint("Microphones, desktop audio and applications are added as sources in each scene.")]
    }

    fn discord(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let state = self.engine.discord().state();
        let (id, secret) = self
            .discord_inputs
            .get_or_insert_with(|| {
                let id = cx.new(|cx| InputState::new(window, cx).placeholder("Application ID"));
                let secret = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Client secret"));
                (id, secret)
            })
            .clone();
        let mut cards = vec![hint("Shows who is in your voice channel and who is speaking, straight from the Discord app on this PC.")];
        let forget = |label: &'static str, cx: &mut Context<Self>| button("dc-off", label).on_click(cx.listener(|this, _, _, _| this.engine.discord().disconnect()));
        match &state.link {
            Link::Connected(user) => {
                cards.push(card("Account", vec![setting(user.clone(), "Connected", forget("Disconnect", cx))]));
                let channel = state.channel.clone().unwrap_or_else(|| "Not in a voice channel".into());
                let mut rows = vec![block().child(about(channel, ""))];
                for m in &state.members {
                    let status = if m.speaking { "speaking" } else if m.deafened { "deafened" } else if m.muted { "muted" } else { "" };
                    rows.push(setting(m.name.clone(), "", hint(status)));
                }
                cards.push(card("Voice channel", rows));
            }
            Link::Connecting => cards.push(card("Account", vec![setting("Connecting\u{2026}", "", forget("Cancel", cx))])),
            Link::Approve => cards.push(card("Account", vec![setting("Waiting", "Accept the permission window in Discord.", forget("Cancel", cx))])),
            Link::Off => {
                let (i, s) = (id.clone(), secret.clone());
                let connect = primary_button("dc-connect", "Connect").on_click(cx.listener(move |this, _, window, cx| {
                    let (typed_id, typed_secret) = (i.read(cx).value().to_string(), s.read(cx).value().to_string());
                    this.error = this.engine.discord().connect(&typed_id, &typed_secret).err();
                    if this.error.is_none() {
                        s.update(cx, |s, cx| s.set_value("", window, cx));
                    }
                    cx.notify();
                }));
                let portal = button("dc-portal", "Open developer portal").on_click(|_, _, cx| cx.open_url("https://discord.com/developers/applications"));
                cards.push(card(
                    "Your Discord application (once)",
                    vec![
                        block()
                            .child(hint("1. Open the developer portal and create an application."))
                            .child(hint(format!("2. In OAuth2, add the redirect {} and save.", live_engine::discord::REDIRECT_URI)))
                            .child(hint("3. Copy its Client ID and Client Secret here, then accept the window in Discord."))
                            .child(wrap_row().child(portal)),
                        block().child(about("Application ID", "")).child(Input::new(&id)),
                        block().child(about("Client secret", "")).child(Input::new(&secret)),
                        block().items_end().child(connect),
                    ],
                ));
            }
        }
        cards.extend(state.error.map(error_text));
        cards
    }

    /// One action and the box with its keys.
    fn hotkey(&self, i: usize, action: String, label: String, studio: &Studio, cx: &mut Context<Self>) -> Div {
        let waiting = self.capturing.as_ref() == Some(&action);
        let current = studio.hotkeys.get(&action).cloned();
        let shown = if waiting { "Press keys\u{2026}".to_string() } else { current.clone().unwrap_or_else(|| "Not set".into()) };
        let (set, clear) = (action.clone(), action);
        let keys = div()
            .id(("hotkey", i))
            .flex_1()
            .h(px(34.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(if waiting { ACCENT } else { LINE }))
            .bg(rgb(0x17181a))
            .text_color(rgb(if current.is_some() || waiting { 0xe3e4e7 } else { MUTED }))
            .cursor_pointer()
            .child(shown)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.capturing = Some(set.clone());
                this.error = None;
                this.motion.focus(window, cx);
                cx.notify();
            }));
        // Keeps its place when there is nothing to clear, so the boxes line up.
        let remove = div().w(px(40.)).flex_shrink_0().children(current.is_some().then(|| button(("hotkey-clear", i), "\u{00d7}").on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |s| s.set_hotkey(&clear, ""))))));
        setting(label, "", div().w_full().flex().gap(px(8.)).child(keys).child(remove))
    }

    fn hotkeys(&mut self, studio: &Studio, cx: &mut Context<Self>) -> Vec<Div> {
        let output = vec![(hotkeys::STREAM.to_string(), "Start / stop streaming".to_string()), (hotkeys::RECORD.to_string(), "Start / stop recording".to_string())];
        let mut sounds: Vec<&str> = studio.collection.sources.values().filter(|s| s.kind.is_audio()).map(|s| s.name.as_str()).collect();
        sounds.sort();
        let sounds: Vec<_> = sounds.into_iter().map(|n| (format!("mute:{n}"), format!("Mute / unmute {n}"))).collect();
        let scenes: Vec<_> = studio.collection.scenes.iter().map(|s| (format!("scene:{}", s.id), format!("Show scene {}", s.name))).collect();
        let mut cards = vec![hint("They work while a game has focus. Click a box, then press the keys (Esc cancels).")];
        let failed = self.engine.hotkey_failures();
        if !failed.is_empty() {
            cards.push(error_text(format!("In use by another program: {}", failed.join(", "))));
        }
        let mut i = 0;
        for (title, actions) in [("Stream and recording", output), ("Sound", sounds), ("Scenes", scenes)] {
            if actions.is_empty() {
                continue;
            }
            let mut rows = Vec::new();
            for (action, label) in actions {
                rows.push(self.hotkey(i, action, label, studio, cx));
                i += 1;
            }
            cards.push(card(title, rows));
        }
        cards
    }

    fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(action) = self.capturing.clone() else { return };
        cx.stop_propagation();
        let k = &e.keystroke;
        if matches!(k.key.as_str(), "control" | "alt" | "shift" | "platform" | "win") {
            return;
        }
        self.capturing = None;
        if k.key == "escape" {
            return cx.notify();
        }
        let mut combo = String::new();
        for (held, name) in [(k.modifiers.control, "Ctrl+"), (k.modifiers.alt, "Alt+"), (k.modifiers.shift, "Shift+"), (k.modifiers.platform, "Win+")] {
            if held {
                combo.push_str(name);
            }
        }
        combo.push_str(&k.key.to_uppercase());
        self.apply(cx, |s| s.set_hotkey(&action, &combo));
    }

    fn general(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        const PREVIEW: [(&str, u32); 3] = [("Low (360p)", 360), ("Sharp (720p)", 720), ("Full (1080p)", 1080)];
        let quality = PREVIEW.iter().find(|p| p.1 == studio.preview_height).map_or_else(|| format!("{}p", studio.preview_height), |p| p.0.to_string());
        let preview = self.picker("set-preview", quality, PREVIEW.map(|(label, h)| (label.to_string(), h)).to_vec(), cx, |this, h, cx| {
            this.apply(cx, |s| {
                s.preview_height = h;
                Ok(())
            })
        });
        let t = studio.transition;
        let custom = studio.custom_in_use.clone();
        let current = custom.clone().unwrap_or_else(|| if t.fade { "Fade".into() } else { "Cut".into() });
        // `Err` is cut or fade, `Ok` one of the added transitions.
        let mut choices: Vec<(String, Result<String, bool>)> = vec![("Cut".into(), Err(false)), ("Fade".into(), Err(true))];
        choices.extend(studio.custom_transitions.iter().map(|c| (c.name.clone(), Ok(c.name.clone()))));
        let kind = self.picker("set-transition", current, choices, cx, |this, choice, cx| {
            this.apply(cx, |s| match choice {
                Ok(name) => s.use_custom(&name),
                Err(fade) => {
                    let duration_ms = s.transition.duration_ms;
                    s.set_transition(Transition { fade, duration_ms })
                }
            })
        });
        let mut transition = vec![setting("Transition", "How one scene gives way to the next.", kind)];
        if t.fade && custom.is_none() {
            let length = self.slider("fade", (50.0, 5000.0, 50.0), t.duration_ms as f32, |this, ms, cx| this.apply(cx, |s| s.set_duration(ms.round() as u32)), window, cx);
            transition.push(setting("Fade duration", "", ranged(&length, format!("{} ms", t.duration_ms))));
        }
        let agent = studio.allow_agent_stream_control;
        let allow = switch("set-agent", agent).on_click(cx.listener(move |this, _, _, cx| {
            this.apply(cx, |s| {
                s.allow_agent_stream_control = !agent;
                Ok(())
            })
        }));
        let library = button("set-library", "Open\u{2026}").on_click(cx.listener(|this, _, _, cx| {
            this.dismiss(cx);
            crate::library::request(cx);
        }));
        vec![
            card("Actualizaciones", vec![setting(
                concat!("Live v", env!("CARGO_PKG_VERSION")),
                "Versiones estables de GitHub",
                div().children(Updates::controls(&self.updates, false, cx)),
            )]),
            card("Preview", vec![setting("Preview quality", "Only what you see here, not the stream. Full costs more.", preview)]),
            card("Scenes", transition),
            card("Agent (MCP)", vec![setting("May start and stop the stream", MCP_URL.get().cloned().unwrap_or_default(), allow)]),
            card("Library", vec![setting("Scene collections, profiles and OBS import", "", library)]),
        ]
    }
}

impl Modal for SettingsDialog {
    fn motion(&mut self) -> &mut Motion {
        &mut self.motion
    }

    /// While an action waits for its keys they all go to it, Esc included.
    fn key_down(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let capturing = self.capturing.is_some();
        self.key(e, cx);
        capturing
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.motion.visible() {
            return div().into_any_element();
        }
        let studio = self.engine.studio();
        let mut menu = div().w(px(210.)).flex_shrink_0().flex().flex_col().gap(px(2.)).p(px(10.)).border_r_1().border_color(rgb(LINE)).bg(rgb(0x1a1b1e)).text_size(px(13.));
        for (i, (section, label, glyph)) in SECTIONS.into_iter().enumerate() {
            let on = self.section == section;
            menu = menu.child(
                div()
                    .id(("set-section", i))
                    .h(px(38.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if on { 0xffffff } else { MUTED }))
                    .bg(rgba(if on { 0xe5484d2e } else { 0x00000000 }))
                    .hover(|s| s.bg(rgb(0x2e2f34)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        (this.section, this.error, this.capturing) = (section, None, None);
                        cx.notify();
                    }))
                    .child(icon(glyph).size(px(16.)))
                    .child(label),
            );
        }
        let cards = match self.section {
            Section::Video => self.video(&studio, cx),
            Section::Output => self.output(&studio, window, cx),
            Section::Connections => self.connections(&studio, window, cx),
            Section::Audio => self.audio(&studio, window, cx),
            Section::Hotkeys => self.hotkeys(&studio, cx),
            Section::General => self.general(&studio, window, cx),
        };
        let at = SECTIONS.iter().position(|s| s.0 == self.section).unwrap_or(0);
        // One id per section, so each one starts scrolled to its top.
        let content = div().id(("set-body", at)).flex_1().min_h(px(0.)).overflow_y_scroll().flex().flex_col().gap(px(18.)).p(px(24.)).children(cards);
        let error = self.error.clone().map(|e| div().flex_shrink_0().px(px(24.)).py(px(10.)).border_t_1().border_color(rgb(LINE)).text_color(rgb(ACCENT)).child(e));
        let right = div().flex_1().min_w(px(0.)).flex().flex_col().text_size(px(13.)).child(content).children(error);
        let view = window.viewport_size();
        let frame = Frame {
            glyph: "settings",
            title: "Settings".into(),
            subtitle: SECTIONS[at].1.into(),
            width: (f32::from(view.width) - 80.0).min(1040.0),
            height: Some((f32::from(view.height) - 80.0).min(780.0)),
            shade: modal::SHADE,
            body: div().flex_1().min_h(px(0.)).flex().child(menu).child(right).into_any_element(),
            footer: None,
        };
        self.present(frame, window, cx)
    }
}
