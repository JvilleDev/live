//! OBS-style Settings: sections on the left, their options on the right. Changes apply at once.
//! Only settings the engine really honors are listed.

use crate::components::{Help as _, ACCENT, LINE,MUTED, chip, code_text, error_text, heading, icon, primary_button, select, switch, wrap_row};
use crate::menu::{Entry, dropdown, item};
use crate::modal::{self, Frame, Modal, Motion};
use crate::panels::{LAN, MCP_URL};
use crate::updates::Updates;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::{App,Context, Div, ElementId, Entity, FontWeight, Global, KeyDownEvent, IntoElement, PathPromptOptions, Render, SharedString, Stateful, Subscription, Window, div, prelude::*, px, rgb, rgba};
use live_engine::discord::Link;
use live_engine::{Engine, EncoderChoice, Service, StreamState, Studio, Transition, VideoPatch, hotkeys, platforms, secrets, twitch::Login};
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
    Hotkeys,
    General,
}

const SECTIONS: [(Section, &str, &str); 5] = [
    (Section::General, "General", "sliders-horizontal"),
    (Section::Video, "Video", "monitor"),
    (Section::Output, "Output", "film"),
    (Section::Connections, "Connections", "radio"),
    (Section::Hotkeys, "Hotkeys", "keyboard"),
];

const CANVAS: [(u32, u32); 3] = [(1280, 720), (1920, 1080), (2560, 1440)];
const OUTPUT: [(u32, u32); 4] = [(1280, 720), (1664, 936), (1920, 1080), (2560, 1440)];
/// The width of the control at the right of a setting.
const CONTROL: f32 = 320.0;

#[derive(Clone, Copy, PartialEq)]
enum Connection {
    Twitch,
    Discord,
    Account(Service),
    Destination(Service),
}

pub struct SettingsDialog {
    selected_connection: Connection,
    pending_connections: Vec<Connection>,
    engine: Arc<Engine>,
    updates: Entity<Updates>,
    motion: Motion,
    section: Section,
    /// Name and reply of the chat command being written.
    command_inputs: Option<(Entity<InputState>, Entity<InputState>)>,
    /// Application ID and client secret.
    discord_inputs: Option<(Entity<InputState>, Entity<InputState>)>,
    /// The same for Kick and YouTube.
    account_inputs: HashMap<&'static str, (Entity<InputState>, Entity<InputState>)>,
    title_input: Option<Entity<InputState>>,
    category_input: Option<Entity<InputState>>,
    /// The title and category last copied from Twitch into the inputs.
    info_filled: Option<(String, String)>,
    bitrate_input: Option<(Entity<InputState>, Subscription)>,
    /// The bitrate last copied into its input.
    bitrate_filled: Option<u32>,
    sliders: HashMap<&'static str, (Entity<SliderState>, Subscription)>,
    error: Option<String>,
    /// Server and key fields of each destination.
    destination_inputs: HashMap<live_engine::scene::SourceId, DestinationInputs>,
    /// The action waiting for its keys.
    capturing: Option<String>,
    _watch: Subscription,
    _watch_updates: Subscription,
}

struct DestinationInputs {
    server: Entity<InputState>,
    key: Entity<InputState>,
    _watch: [Subscription; 2],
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
            command_inputs: None,
            selected_connection: Connection::Destination(Service::Restream),
            pending_connections: Vec::new(),
            discord_inputs: None,
            account_inputs: HashMap::new(),
            title_input: None,
            category_input: None,
            info_filled: None,
            bitrate_input: None,
            bitrate_filled: None,
            sliders: HashMap::new(),
            destination_inputs: HashMap::new(),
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
        let low_power = button("low-power", "Apply 720p30").on_click(cx.listener(|this, _, _, cx| {
            if this.outputting() {
                this.error = Some("Stop streaming and recording to change output settings.".into());
                cx.notify();
                return;
            }
            this.apply(cx, |s| {
                s.apply_low_power();
                Ok(())
            });
        }));
        let card = card(
            "Resolution and frame rate",
            vec![
                setting("Base (canvas) resolution", "Where you place your sources. Changing it does not move them.", canvas),
                setting("Output resolution", "What your viewers and recordings get.", output),
                setting("Frame rate", "", fps),
                setting("Integrated graphics", "Automatic encoder, 3500 kbps and 360p preview. Keeps your canvas size.", low_power),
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
        let delay_label = |seconds: u32| if seconds == 0 { "Off".to_string() } else { format!("{seconds} s") };
        let delay = self.picker("set-stream-delay", delay_label(v.stream_delay_secs), [0, 5, 10, 15, 30, 45, 60, 90, 120].map(|s| (delay_label(s), s)).to_vec(), cx, |this, seconds, cx| {
            this.set_video(VideoPatch { stream_delay_secs: Some(seconds), ..Default::default() }, cx)
        });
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
                setting("Stream delay", "Delay audio and video to prevent stream sniping. Stopping discards buffered content. Recordings stay in real time.", delay),
                setting("Video bitrate (kbps)", "Drag, or type a number and press Enter.", bitrate),
                setting("Preset", "Slower presets look better and use more of the encoder.", preset),
                setting("Keyframe interval", "Twitch asks for 2 s.", keyframe),
                setting("Adaptive quantization", "Spends more bits where the eye notices. NVENC only.", aq),
            ],
        );
        let folder = if studio.record_dir.is_empty() { "Videos\\Live (default)".to_string() } else { studio.record_dir.clone() };
        let choose = button("rec-dir", "Choose\u{2026}").help("Pick the folder where recordings are saved").on_click(cx.listener(|_, _, _, cx| {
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
            button("rec-default", "Use default").help("Save recordings in Videos\\Live again").on_click(cx.listener(|this, _, _, cx| {
                this.apply(cx, |s| {
                    s.record_dir.clear();
                    Ok(())
                })
            }))
        });
        let recording = card(
            "Recording",
            vec![setting("Folder for recordings", folder, div().flex().gap(px(8.)).children(reset).child(choose))],
        );
        let profile = hint(format!("These belong to the profile \"{}\".", studio.profile));
        let snap = self.engine.snapshot();
        let gpu = snap.gpu_name.clone().unwrap_or_else(|| "unknown GPU".into());
        let running = snap.encoder_name.clone().unwrap_or_else(|| format!("H.264 ({})", v.encoder.label()));
        let hardware = hint(format!("{running} \u{00b7} {gpu} \u{00b7} AAC 48 kHz 160 kbps"));
        self.locked_note().into_iter().chain([encoder, recording, hardware, profile]).collect()
    }

    fn connections(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let discord = self.engine.discord().state();
        let mut accounts = vec![
            (Connection::Twitch, "Twitch".to_string(), !matches!(self.engine.twitch().state().login, Login::SignedOut)),
            (Connection::Discord, "Discord".to_string(), discord.waiting || !matches!(discord.link, Link::Off)),
        ];
        for service in platforms::PLATFORMS {
            let state = self.engine.accounts().state(service);
            accounts.push((Connection::Account(service), format!("{} account", service.label()), state.has_keys || !matches!(state.link, platforms::Link::Off)));
        }
        let mut choices: Vec<_> = accounts.iter()
            .filter(|(kind, _, active)| !active && !self.pending_connections.contains(kind))
            .map(|(kind, name, _)| (name.clone(), *kind))
            .collect();
        choices.extend(Service::ALL.map(|service| (format!("{} stream", service.label()), Connection::Destination(service))));
        let (label, selected) = choices.iter().find(|(_, kind)| *kind == self.selected_connection).unwrap_or(&choices[0]).clone();
        let picker = self.picker("connection-type", label, choices, cx, |this, kind, cx| {
            this.selected_connection = kind;
            cx.notify();
        });
        let add = primary_button("connection-add", "Add").on_click(cx.listener(move |this, _, _, cx| {
            if let Connection::Destination(service) = selected {
                this.apply(cx, |s| {
                    s.add_destination(service);
                    Ok(())
                });
            } else {
                this.pending_connections.push(selected);
                this.selected_connection = Connection::Destination(Service::Restream);
                cx.notify();
            }
        }));
        let mut cards = vec![wrap_row().child(picker).child(add)];
        if !studio.destinations.is_empty() {
            cards.extend(self.destinations(studio, window, cx));
        }
        for (i, (kind, name, active)) in accounts.into_iter().enumerate() {
            if active {
                self.pending_connections.retain(|k| *k != kind);
            } else if !self.pending_connections.contains(&kind) {
                continue;
            }
            let mut header = div().flex().items_center().justify_between().child(heading(name));
            if !active {
                header = header.child(button(("connection-cancel", i), "Cancel").on_click(cx.listener(move |this, _, _, cx| {
                    this.pending_connections.retain(|k| *k != kind);
                    match kind {
                        Connection::Discord => this.discord_inputs = None,
                        Connection::Account(service) => {
                            this.account_inputs.remove(if service == Service::Youtube { "yt-id" } else { "kick-id" });
                        }
                        _ => {}
                    }
                    cx.notify();
                })));
            }
            cards.push(header);
            match kind {
                Connection::Twitch => {
                    cards.push(self.twitch_destination(studio, cx));
                    cards.extend(self.twitch(studio, window, cx));
                    cards.extend(self.chat_commands(studio, window, cx));
                }
                Connection::Discord => cards.extend(self.discord(window, cx)),
                Connection::Account(service) => cards.extend(self.account(service, window, cx)),
                Connection::Destination(_) => unreachable!(),
            }
        }
        cards
    }

    /// A Kick or YouTube account, for changing the title and category from Stream Info.
    fn account(&mut self, service: Service, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let account = self.engine.accounts().state(service);
        let name = service.label();
        let youtube = service == Service::Youtube;
        let (id_key, secret_key, connect_key, off_key, portal_key) = if youtube {
            ("yt-id", "yt-secret", "yt-connect", "yt-off", "yt-portal")
        } else {
            ("kick-id", "kick-secret", "kick-connect", "kick-off", "kick-portal")
        };
        let mut cards = vec![hint(format!("Lets Stream Info change what {name} shows. To send video there, add it above with its stream key."))];
        let forget = |label: &'static str, cx: &mut Context<Self>| button(off_key, label).help("Forget the sign-in and your application's ID and secret").on_click(cx.listener(move |this, _, _, cx| {
            this.engine.accounts().disconnect(service);
            cx.notify();
        }));
        match account.link {
            platforms::Link::Connected { name } => cards.push(card("Account", vec![setting(name, "Connected", forget("Disconnect", cx))])),
            platforms::Link::Waiting { url } => {
                let open = button(connect_key, "Open again").help("Open the sign-in page in your browser again").on_click(move |_, _, cx| cx.open_url(&url));
                cards.push(card("Account", vec![setting("Waiting", "Accept in the browser window that opened.", div().flex().gap(px(8.)).child(open).child(forget("Cancel", cx)))]));
            }
            platforms::Link::Off => {
                let (id, secret) = self
                    .account_inputs
                    .entry(id_key)
                    .or_insert_with(|| {
                        let id = cx.new(|cx| InputState::new(window, cx).placeholder("Client ID"));
                        let secret = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Client secret"));
                        (id, secret)
                    })
                    .clone();
                let (i, s) = (id.clone(), secret.clone());
                let connect = primary_button(secret_key, "Connect").on_click(cx.listener(move |this, _, window, cx| {
                    let (typed_id, typed_secret) = (i.read(cx).value().to_string(), s.read(cx).value().to_string());
                    match this.engine.accounts().connect(service, &typed_id, &typed_secret) {
                        Ok(url) => {
                            this.error = None;
                            s.update(cx, |s, cx| s.set_value("", window, cx));
                            cx.open_url(&url);
                        }
                        Err(e) => this.error = Some(e),
                    }
                    cx.notify();
                }));
                let (address, steps): (&str, Vec<String>) = if youtube {
                    ("https://console.cloud.google.com/apis/credentials", vec![
                        "1. In Google Cloud, create a project and enable \"YouTube Data API v3\".".into(),
                        "2. Set up the consent screen as External and add your account as a test user.".into(),
                        "3. Create an OAuth client of type \"Desktop app\" and copy its ID and secret here.".into(),
                        "While the app is in \"Testing\", Google ends the sign-in every 7 days.".into(),
                    ])
                } else {
                    ("https://kick.com/settings/developer", vec![
                        "1. In Kick's developer settings, create an application.".into(),
                        format!("2. Set its redirect URL to {} and allow reading and editing the channel.", platforms::REDIRECT_URI),
                        "3. Copy its Client ID and Client Secret here, then accept in the browser.".into(),
                    ])
                };
                let portal = button(portal_key, "Open developer page").on_click(move |_, _, cx| cx.open_url(address));
                let mut help = block();
                for step in steps {
                    help = help.child(hint(step));
                }
                let mut rows = vec![
                    help.child(wrap_row().child(portal)),
                    block().child(about("Client ID", "")).child(Input::new(&id)),
                    block().child(about("Client secret", "")).child(Input::new(&secret)),
                ];
                if account.has_keys {
                    rows.push(block().child(hint("The application is saved: leave both empty to sign in with it again.")));
                }
                rows.push(block().items_end().child(connect));
                cards.push(card("Your application (once)", rows));
            }
        }
        cards.extend(account.error.map(error_text));
        cards
    }

    fn twitch_destination(&self, studio: &Studio, cx: &mut Context<Self>) -> Div {
        let twitch_on = !studio.twitch_off;
        let signed_in = matches!(self.engine.twitch().state().login, Login::SignedIn(_));
        let toggle = switch("dest-twitch", twitch_on).on_click(cx.listener(move |this, _, _, cx| {
            this.apply(cx, |s| {
                s.twitch_off = twitch_on;
                Ok(())
            })
        }));
        let about_twitch = if signed_in { "Uses the connected account's key." } else { "Connect the account below to use it." };
        card("Stream output", vec![setting("Stream to Twitch", about_twitch, toggle)])
    }

    fn destinations(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let mut cards = vec![
            heading("Stream to"),
            hint("Every destination that is on receives the stream at once, and each one needs its own share of your upload speed. Changes apply the next time you start streaming."),
        ];
        for (i, d) in studio.destinations.iter().enumerate() {
            let (id, on) = (d.id, d.enabled);
            let inputs = self.destination_inputs.entry(id).or_insert_with(|| {
                let server = cx.new(|cx| InputState::new(window, cx).placeholder("rtmps://server/app"));
                server.update(cx, |s, cx| s.set_value(d.server.clone(), window, cx));
                let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("Paste the stream key"));
                let watch_server = cx.subscribe(&server, move |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                        let typed = input.read(cx).value().to_string();
                        this.apply(cx, |s| s.set_destination_server(id, &typed));
                    }
                });
                let watch_key = cx.subscribe_in(&key, window, move |this, input, event, window, cx| {
                    let typed = input.read(cx).value().trim().to_string();
                    if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) && !typed.is_empty() {
                        this.error = secrets::save_destination_key(id, &typed).err();
                        if this.error.is_none() {
                            input.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        cx.notify();
                    }
                });
                DestinationInputs { server, key, _watch: [watch_server, watch_key] }
            });
            let (server, key) = (inputs.server.clone(), inputs.key.clone());
            let toggle = switch(("dest-on", i), on).help(if on { "On: the stream is sent here. Click to leave it out" } else { "Off. Click to send the stream here too" }).on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |s| s.set_destination_enabled(id, !on))));
            let remove = button(("dest-remove", i), "Remove").help("Delete this destination and its saved stream key").on_click(cx.listener(move |this, _, _, cx| {
                this.apply(cx, |s| s.remove_destination(id));
                if this.error.is_none() {
                    secrets::delete_destination_key(id);
                    this.destination_inputs.remove(&id);
                }
            }));
            let key_help = if secrets::has_destination_key(id) { "A key is saved. Paste another to replace it." } else { "No key saved yet." };
            cards.push(card(
                d.service.label(),
                vec![
                    setting(d.name.clone(), d.service.help(), div().flex().items_center().gap(px(10.)).child(remove).child(toggle)),
                    block().child(about("Server URL", "")).child(Input::new(&server)),
                    block().child(about("Stream key", key_help)).child(Input::new(&key)),
                ],
            ));
        }
        cards
    }

    /// Replies the connected account writes when a viewer asks with `!name`.
    fn chat_commands(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let (name, reply) = self
            .command_inputs
            .get_or_insert_with(|| {
                let name = cx.new(|cx| InputState::new(window, cx).placeholder("discord"));
                let reply = cx.new(|cx| InputState::new(window, cx).placeholder("What Live answers"));
                (name, reply)
            })
            .clone();
        let mut rows = Vec::new();
        for (i, command) in studio.chat_commands.iter().enumerate() {
            let gone = command.name.clone();
            let remove = button(("command-remove", i), "Remove").help("Delete this chat command").on_click(cx.listener(move |this, _, _, cx| {
                this.apply(cx, |s| {
                    s.remove_chat_command(&gone);
                    Ok(())
                })
            }));
            rows.push(setting(format!("!{}", command.name), command.reply.clone(), remove));
        }
        let add = button("command-add", "Save command").on_click(cx.listener(|this, _, window, cx| {
            let Some((name, reply)) = this.command_inputs.clone() else { return };
            let (typed_name, typed_reply) = (name.read(cx).value().to_string(), reply.read(cx).value().to_string());
            this.apply(cx, |s| s.set_chat_command(&typed_name, &typed_reply));
            if this.error.is_none() {
                name.update(cx, |s, cx| s.set_value("", window, cx));
                reply.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }));
        rows.push(
            block()
                .child(about("New command", "Answered in your own chat, at most once every 10 s. A name that exists is replaced."))
                .child(Input::new(&name))
                .child(Input::new(&reply))
                .child(div().flex().justify_end().child(add)),
        );
        vec![card("Chat commands", rows)]
    }

    fn twitch(&mut self, _studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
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
            let test = button("set-test-alert", "Test alert").on_click(cx.listener(|this, _, _, _| this.engine.twitch().test_alert()));
            let missing = twitch.alerts_unavailable;
            let help = if missing.is_empty() { "Shows a made-up one, marked as a test.".to_string() } else { format!("Not available for this channel: {missing}") };
            cards.push(card("Alerts", vec![setting("Try an alert", help, test)]));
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
        cards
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
        let forget = |label: &'static str, cx: &mut Context<Self>| button("dc-off", label).help("Forget the sign-in and your Discord application").on_click(cx.listener(|this, _, _, _| this.engine.discord().disconnect()));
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
            // The application is already set up: just say what is missing.
            Link::Off if state.waiting => {
                let why = state.error.clone().unwrap_or_else(|| "Discord is not running.".into());
                cards.push(card("Account", vec![setting(why, "Live connects by itself when it is back.", forget("Forget application", cx))]));
            }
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
        cards.extend(state.error.filter(|_| !state.waiting).map(error_text));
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
            .help("Click, then press the new keys (Esc cancels)")
            .on_click(cx.listener(move |this, _, window, cx| {
                this.capturing = Some(set.clone());
                this.error = None;
                this.motion.focus(window, cx);
                cx.notify();
            }));
        // Keeps its place when there is nothing to clear, so the boxes line up.
        let remove = div().w(px(40.)).flex_shrink_0().children(current.is_some().then(|| button(("hotkey-clear", i), "\u{00d7}").help("Clear this shortcut").on_click(cx.listener(move |this, _, _, cx| this.apply(cx, |s| s.set_hotkey(&clear, ""))))));
        setting(label, "", div().w_full().flex().gap(px(8.)).child(keys).child(remove))
    }

    fn hotkeys(&mut self, studio: &Studio, cx: &mut Context<Self>) -> Vec<Div> {
        let output = vec![(hotkeys::STREAM.to_string(), "Start / stop streaming".to_string()), (hotkeys::RECORD.to_string(), "Start / stop recording".to_string())];
        let sounds = studio.channel_names();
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
        let copy = button("set-copy-url", "Copy").help("Copy the address, to give it to an AI agent (MCP)").on_click(|_, _, cx| {
            if let Some(url) = MCP_URL.get() {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url.clone()));
            }
        });
        let library = button("set-library", "Open\u{2026}").on_click(cx.listener(|this, _, _, cx| {
            this.dismiss(cx);
            crate::library::request(cx);
        }));
        let remote = self.remote_control(cx);
        let mut cards = vec![
            card("Updates", vec![setting(
                concat!("Live v", env!("CARGO_PKG_VERSION")),
                "Stable releases from GitHub",
                div().children(Updates::controls(&self.updates, false, cx)),
            )]),
            card("Preview", vec![setting("Preview quality", "Only what you see here, not the stream. Full costs more.", preview)]),
            card("Scenes", transition),
            card("Agent (MCP)", vec![
                setting("Address", MCP_URL.get().cloned().unwrap_or_else(|| "Not running".into()), copy),
                setting("May start and stop the stream", "For agents and paired phones.", allow),
            ]),
            card("Library", vec![setting("Scene collections, profiles and OBS import", "", library)]),
        ];
        // Next to the other way in from outside.
        cards.splice(4..4, remote);
        cards
    }

    /// Phones on the local network: the switch and who has been let in.
    fn remote_control(&self, cx: &mut Context<Self>) -> Option<Div> {
        let lan = LAN.get()?;
        let status = lan.status();
        let on = status.enabled;
        let allow = switch("set-lan", on).on_click(cx.listener(move |this, _, _, cx| {
            this.error = lan.set_enabled(!on).err();
            cx.notify();
        }));
        let help = "Phones on this network can ask to connect; you approve each one here. Windows may ask to let Live through the firewall.";
        let mut rows = vec![setting("Allow on this network", help, allow)];
        if on {
            let problem = status.error.map(|e| format!("Not listening: {e}. Switch off and on to retry."));
            let address = status.address.unwrap_or_else(|| "No network".into());
            rows.push(setting("Address", problem.unwrap_or_else(|| "Encrypted. The phone finds it by itself.".into()), hint(address)));
        }
        for (i, (id, name)) in status.devices.into_iter().enumerate() {
            let remove = button(("lan-remove", i), "Remove").help("Unpair this device: it has to ask to connect again").on_click(cx.listener(move |this, _, _, cx| {
                this.error = lan.revoke(&id).err();
                cx.notify();
            }));
            rows.push(setting(name, "Paired device", remove));
        }
        Some(card("Remote control", rows))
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
