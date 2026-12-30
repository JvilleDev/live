//! OBS-style Settings: sections on the left, their options on the right. Changes apply at once.
//! Only settings the engine really honors are listed.

use crate::components::{Help as _, ACCENT, LINE,MUTED, chip, code_text, error_text, heading, icon, primary_button, select, step_button, stepper, switch, wrap_row};
/// How many voices the text-to-speech model has.
const VOICES: u32 = 10;
use live_engine::SpeechModel;
use crate::menu::{Entry, dropdown, item};
use crate::modal::{self, Frame, Modal, Motion};
use crate::panels::{LAN, LAN_ERROR, MCP_URL};
use crate::updates::Updates;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::{App,Context, Div, ElementId, Entity, FontWeight, Global, KeyDownEvent, IntoElement, PathPromptOptions, Render, SharedString, Stateful, Subscription, Window, div, prelude::*, px, rgb, rgba};
use live_engine::discord::Link;
use live_engine::{Destination, Engine, EncoderChoice, Service, StreamState, Studio, Transition, VideoPatch, hotkeys, platforms, secrets, twitch::Login};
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
    Streaming,
    Recording,
    Connections,
    Commands,
    Remote,
    Hotkeys,
    General,
}

const SECTIONS: &[(Section, &str, &str, &str)] = &[
    (Section::General, "General", "sliders-horizontal", "Workspace"),
    (Section::Hotkeys, "Hotkeys", "keyboard", "Workspace"),
    (Section::Video, "Video", "monitor", "Broadcast"),
    (Section::Streaming, "Streaming", "radio", "Broadcast"),
    (Section::Recording, "Recording", "film", "Broadcast"),
    (Section::Connections, "Connections", "globe", "Broadcast"),
    (Section::Commands, "Chat commands", "message-square", "Community"),
    (Section::Remote, "Remote access", "smartphone", "Advanced"),
];

const CANVAS: [(u32, u32); 3] = [(1280, 720), (1920, 1080), (2560, 1440)];
const OUTPUT: [(u32, u32); 4] = [(1280, 720), (1664, 936), (1920, 1080), (2560, 1440)];
/// The width of the control at the right of a setting.
const CONTROL: f32 = 320.0;

/// A network, with everything Live can do with it: its account and where it is streamed to.
#[derive(Clone, Copy, PartialEq)]
enum Network {
    Twitch,
    Youtube,
    Restream,
    Custom,
    Discord,
    /// Only its sign-in, to read a LIVE; Live does not stream there by itself.
    Tiktok,
}

impl Network {
    const ALL: [Network; 6] = [Self::Twitch, Self::Youtube, Self::Restream, Self::Custom, Self::Discord, Self::Tiktok];

    /// The kind of stream destination it takes; Twitch's comes with its account.
    fn service(self) -> Option<Service> {
        match self {
            Self::Youtube => Some(Service::Youtube),
            Self::Restream => Some(Service::Restream),
            Self::Custom => Some(Service::Custom),
            Self::Twitch | Self::Discord | Self::Tiktok => None,
        }
    }

    fn account(self) -> Option<Service> {
        self.service().filter(|s| platforms::ACCOUNTS.contains(s))
    }

    fn label(self) -> &'static str {
        match self {
            Self::Twitch => "Twitch",
            Self::Discord => "Discord",
            Self::Tiktok => Service::Tiktok.label(),
            Self::Youtube => Service::Youtube.label(),
            Self::Restream => Service::Restream.label(),
            Self::Custom => Service::Custom.label(),
        }
    }

    fn logo(self) -> gpui_kit::component::Icon {
        match self.service() {
            Some(service) => crate::brands::logo(service),
            None if self == Self::Discord => crate::brands::discord(),
            None if self == Self::Tiktok => crate::brands::logo(Service::Tiktok),
            None => crate::brands::twitch(),
        }
    }

    fn row(self) -> Div {
        div().w_full().flex().items_center().gap(px(10.)).child(self.logo()).child(div().flex_1().child(self.label()))
    }
}

pub struct SettingsDialog {
    selected_connection: Network,
    /// Added while the program runs, newest first: they are listed before the rest.
    added: Vec<Network>,
    engine: Arc<Engine>,
    updates: Entity<Updates>,
    motion: Motion,
    section: Section,
    /// Name and reply of the chat command being written.
    command_edit: Option<(String, Entity<InputState>)>,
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
    let body = panel(rows);
    div().flex_shrink_0().flex().flex_col().gap(px(8.)).child(heading(title).text_size(px(12.)).text_color(rgb(MUTED))).child(body)
}

fn panel(rows: Vec<Div>) -> Div {
    let mut body = div().flex_shrink_0().flex().flex_col().rounded(px(10.)).bg(rgb(0x25262a)).border_1().border_color(rgb(LINE));
    for (i, row) in rows.into_iter().enumerate() {
        body = body.child(if i == 0 { row } else { row.border_t_1().border_color(rgb(LINE)) });
    }
    body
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
            command_edit: None,
            command_inputs: None,
            selected_connection: Network::Restream,
            added: Vec::new(),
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
                setting("Output resolution", "Stream resolution. Recordings use this size unless customized.", output),
                setting("Frame rate", "Shared by streaming and recording.", fps),
                setting("Integrated graphics", "Automatic encoder, 3500 kbps and 360p preview. Keeps your canvas size.", low_power),
            ],
        );
        self.locked_note().into_iter().chain([crate::components::disabled_when(card, self.outputting())]).collect()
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
        let profile = hint(format!("These belong to the profile \"{}\".", studio.profile));
        let snap = self.engine.snapshot();
        let gpu = snap.gpu_name.clone().unwrap_or_else(|| "unknown GPU".into());
        let running = snap.encoder_name.clone().unwrap_or_else(|| format!("H.264 ({})", v.encoder.label()));
        let hardware = hint(format!("{running} \u{00b7} {gpu} \u{00b7} AAC 48 kHz 160 kbps"));
        self.locked_note().into_iter().chain([crate::components::disabled_when(encoder, self.outputting()), hardware, profile]).collect()
    }

    fn change_recording(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut live_core::VideoOutputConfig)) {
        if self.outputting() {
            self.error = Some("Stop streaming and recording to change output settings.".into());
            cx.notify();
            return;
        }
        self.apply(cx, |studio| {
            change(&mut studio.video);
            Ok(())
        });
    }

    fn recording(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let v = &studio.video;
        let shared = v.recording.is_none();
        let toggle = switch("rec-match", shared).on_click(cx.listener(move |this, _, _, cx| {
            this.change_recording(cx, |video| video.recording = shared.then(|| video.stream_video()));
        }));
        let mut rows = vec![setting("Use stream settings", "Follow changes to stream quality automatically.", toggle)];
        if let Some(custom) = v.recording {
            let size = |(w, h): (u32, u32)| format!("{w} x {h}");
            let resolution = self.picker("rec-size", size(custom.size), OUTPUT.map(|s| (size(s), s)).to_vec(), cx, |this, size, cx| {
                this.change_recording(cx, |v| if let Some(r) = &mut v.recording { r.size = size });
            });
            let backend = self.picker("rec-encoder", custom.encoder.label(), EncoderChoice::ALL.map(|e| (e.label().to_string(), e)).to_vec(), cx, |this, encoder, cx| {
                this.change_recording(cx, |v| if let Some(r) = &mut v.recording { r.encoder = encoder });
            });
            let rate = self.slider("rec-bitrate", (500., 50000., 100.), custom.bitrate_kbps as f32, |this, value, cx| {
                this.change_recording(cx, |v| if let Some(r) = &mut v.recording { r.bitrate_kbps = value.round() as u32 });
            }, window, cx);
            rows.push(setting("Resolution", "Scaled from the same canvas.", resolution));
            rows.push(setting("Video encoder", "H.264", backend));
            rows.push(setting("Video bitrate", "Higher rates increase file size.", ranged(&rate, format!("{} kbps", custom.bitrate_kbps))));
        }
        let quality = v.recording.unwrap_or_else(|| v.stream_video());
        let mode = if v.separate_recording().is_some() {
            "Simultaneous streaming and recording will use two video encoders. Audio stays shared."
        } else {
            "Streaming and recording share one video encoder and one audio encoder."
        };
        rows.push(block().child(about(format!("{} x {}  /  {} fps  /  {} kbps", quality.size.0, quality.size.1, v.fps, quality.bitrate_kbps), mode)));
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
        let file = card("Files", vec![
            setting("Recording folder", folder, div().flex().gap(px(8.)).children(reset).child(choose)),
            block().child(hint("Live records to MKV and converts to MP4 without re-encoding when you stop.")),
        ]);
        self.locked_note().into_iter().chain([crate::components::disabled_when(card("Recording quality", rows), self.outputting()), file, hint(format!("Profile: {}", studio.profile))]).collect()
    }

    fn connections(&mut self, studio: &Studio, window: &mut Window, cx: &mut Context<Self>) -> Vec<Div> {
        let discord = self.engine.discord().state();
        let signed_out = matches!(self.engine.twitch().state().login, Login::SignedOut);
        let connected: Vec<Network> = Network::ALL.into_iter().filter(|network| match network {
            Network::Twitch => !signed_out,
            Network::Discord => discord.waiting || !matches!(discord.link, Link::Off),
            Network::Tiktok => self.engine.tiktok().state().link != live_engine::TikTokLink::Off,
            _ => network.account().is_some_and(|service| {
                let state = self.engine.accounts().state(service);
                state.has_keys || !matches!(state.link, platforms::Link::Off)
            }),
        }).collect();
        let has_stream = |network: Network| network.service().is_some_and(|s| studio.available_destinations().any(|d| d.service == s));
        let shown = |network: Network| self.added.contains(&network) || connected.contains(&network) || has_stream(network);
        // Another stream can always be added; an account only once.
        let choices: Vec<Network> = Network::ALL.into_iter().filter(|n| n.service().is_some() || !shown(*n)).collect();
        let order: Vec<Network> = self.added.iter().copied().chain(Network::ALL.into_iter().filter(|n| !self.added.contains(n) && shown(*n))).collect();

        let selected = if choices.contains(&self.selected_connection) { self.selected_connection } else { choices[0] };
        let me = cx.entity().downgrade();
        let trigger = select("connection-type", selected.row()).w(px(CONTROL)).h(px(34.));
        let picker = dropdown(trigger, move |_| {
            choices.iter().copied().map(|network| {
                let me = me.clone();
                Entry::Custom(
                    std::rc::Rc::new(move || network.row()),
                    std::rc::Rc::new(move |_, cx| {
                        let _ = me.update(cx, |this, cx| {
                            this.selected_connection = network;
                            cx.notify();
                        });
                    }),
                )
            }).collect()
        });
        // A network that is not listed yet opens its card; one that is gets one more stream.
        let new = !shown(selected);
        let add = primary_button("connection-add", "Add").help("Show this network at the top, to set it up").on_click(cx.listener(move |this, _, _, cx| {
            this.added.retain(|n| *n != selected);
            this.added.insert(0, selected);
            if let Some(service) = selected.service().filter(|_| !new || selected.account().is_none()) {
                this.apply(cx, |s| {
                    s.add_destination(service);
                    Ok(())
                });
            }
            cx.notify();
        }));
        let mut cards = vec![wrap_row().child(picker).child(add)];
        if studio.available_destinations().next().is_some() {
            cards.push(hint("Each enabled destination uses upload bandwidth. Changes apply to your next stream."));
        }
        for (i, network) in order.into_iter().enumerate() {
            let mut header = div().flex_shrink_0().flex().items_center().gap(px(10.)).child(network.logo()).child(heading(network.label()).flex_1());
            if !connected.contains(&network) && !has_stream(network) {
                header = header.child(button(("connection-cancel", i), "Cancel").help("Take this network off the list").on_click(cx.listener(move |this, _, _, cx| {
                    this.added.retain(|n| *n != network);
                    match network {
                        Network::Discord => this.discord_inputs = None,
                        Network::Youtube => {
                            this.account_inputs.remove("yt-id");
                        }
                        Network::Restream => {
                            this.account_inputs.remove("rs-id");
                        }
                        _ => {}
                    }
                    cx.notify();
                })));
            }
            cards.push(header);
            match network {
                Network::Twitch => cards.extend(self.twitch(studio, window, cx)),
                Network::Discord => cards.extend(self.discord(window, cx)),
                Network::Tiktok => cards.extend(self.tiktok(cx)),
                _ => {}
            }
            if let Some(service) = network.service() {
                let (mut rows, error) = match network.account() {
                    Some(account) => self.account(account, window, cx),
                    None => (Vec::new(), None),
                };
                for (n, d) in studio.available_destinations().enumerate().filter(|(_, d)| d.service == service) {
                    rows.push(self.destination(studio, n, d, window, cx));
                }
                if network.account().is_some() && !has_stream(network) {
                    let stream = button(("connection-stream", i), "Add").help("Send video there too").on_click(cx.listener(move |this, _, _, cx| {
                        this.apply(cx, |s| {
                            s.add_destination(service);
                            Ok(())
                        })
                    }));
                    rows.push(setting("Direct stream", "Not streaming there yet.", stream));
                }
                if !rows.is_empty() {
                    cards.push(panel(rows));
                }
                cards.extend(error.map(error_text));
            }
        }
        cards
    }

    /// The TikTok sign-in, only for reading the chat and viewers of a LIVE.
    fn tiktok(&mut self, cx: &mut Context<Self>) -> Vec<Div> {
        use live_engine::TikTokLink::*;
        let tiktok = self.engine.tiktok().state();
        let forget = |label: &'static str, help: &'static str, cx: &mut Context<Self>| button("tiktok-off", label).help(help).on_click(cx.listener(|this, _, _, cx| {
            this.engine.tiktok().disconnect();
            cx.notify();
        }));
        let row = match tiktok.link {
            Off => {
                let connect = primary_button("tiktok-connect", "Connect").help("Open TikTok's sign-in page in a window").on_click(cx.listener(|this, _, _, cx| {
                    this.engine.tiktok().sign_in();
                    cx.notify();
                }));
                setting("Chat and viewers", "Reads them from your LIVE monitor page. Unofficial: it can stop working, and TikTok's terms may not allow it.", connect)
            }
            SigningIn => setting("Waiting", "Sign in to TikTok in the window that opened. It closes by itself.", forget("Cancel", "Close the sign-in window", cx)),
            Connected => {
                let about = if tiktok.receiving { "Reading your LIVE." } else { "Connected. Waiting for your LIVE." };
                setting("Chat and viewers", about, forget("Disconnect", "Stop reading and forget the TikTok sign-in", cx))
            }
        };
        let mut cards = vec![panel(vec![row])];
        cards.extend(tiktok.error.map(error_text));
        cards
    }

    /// A Kick or YouTube account, for changing the title and category from Stream Info, or the
    /// Restream one, for reading its chat.
    ///
    /// Gives the rows of its card, and why the sign-in failed.
    fn account(&mut self, service: Service, window: &mut Window, cx: &mut Context<Self>) -> (Vec<Div>, Option<String>) {
        let account = self.engine.accounts().state(service);
        let (id_key, secret_key, connect_key, off_key, portal_key) = match service {
            Service::Youtube => ("yt-id", "yt-secret", "yt-connect", "yt-off", "yt-portal"),
            Service::Restream => ("rs-id", "rs-secret", "rs-connect", "rs-off", "rs-portal"),
            _ => ("kick-id", "kick-secret", "kick-connect", "kick-off", "kick-portal"),
        };
        let forget = |label: &'static str, cx: &mut Context<Self>| button(off_key, label).help("Forget the sign-in and your application's ID and secret").on_click(cx.listener(move |this, _, _, cx| {
            this.engine.accounts().disconnect(service);
            cx.notify();
        }));
        let does = match service {
            Service::Restream => "Shows the chat of your Restream channels and takes its stream key.",
            Service::Youtube => "Changes the title from Stream Info and shows the live chat.",
            _ => "Changes the title and category from Stream Info.",
        };
        let rows = match account.link {
            platforms::Link::Connected { name } => vec![setting(name, "Connected", forget("Disconnect", cx))],
            platforms::Link::Waiting { url } => {
                let open = button(connect_key, "Open again").help("Open the sign-in page in your browser again").on_click(move |_, _, cx| cx.open_url(&url));
                vec![setting("Waiting", "Accept in the browser window that opened.", div().flex().gap(px(8.)).child(open).child(forget("Cancel", cx)))]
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
                let (address, steps): (&str, Vec<String>) = if service == Service::Restream {
                    ("https://developers.restream.io/apps", vec![
                        "1. In Restream's developer page, open your application or create one.".into(),
                        format!("2. Add {} to its Redirect URIs and select the scopes chat.read, channels.read, channels.write, profile.read and stream.read.", platforms::REDIRECT_URI),
                        "3. Copy its Client ID and Client Secret here, then accept in the browser.".into(),
                    ])
                } else if service == Service::Youtube {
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
                let portal = button(portal_key, "Open developer page").help("Open the platform's developer page in your browser").on_click(move |_, _, cx| cx.open_url(address));
                if platforms::has_built_in(service) {
                    // The program brings its own application: there is nothing to type.
                    return (vec![setting("Not connected", does, connect)], account.error);
                }
                let mut help = block().child(about("Your application (once)", does));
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
                rows
            }
        };
        (rows, account.error)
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
        let about_twitch = if signed_in { "Uses the connected account's key." } else { "Sign in to send video here." };
        setting("Direct stream", about_twitch, toggle)
    }

    /// Where one stream goes: its server, its key and whether it is on.
    fn destination(&mut self, studio: &Studio, i: usize, d: &Destination, window: &mut Window, cx: &mut Context<Self>) -> Div {
        const SAVED_KEY: &str = "************************";
        let (id, on) = (d.id, d.enabled);
        let inputs = self.destination_inputs.entry(id).or_insert_with(|| {
            let server = cx.new(|cx| InputState::new(window, cx).placeholder("rtmps://server/app"));
            server.update(cx, |s, cx| s.set_value(d.server.clone(), window, cx));
            let placeholder = if secrets::has_destination_key(id) { SAVED_KEY } else { "Paste the stream key" };
            let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(placeholder));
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
                        input.update(cx, |s, cx| {
                            s.set_placeholder(SAVED_KEY, window, cx);
                            s.set_value("", window, cx);
                        });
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
        // The card already carries the network's logo and name.
        let title = if d.name == d.service.label() { "Direct stream".to_string() } else { d.name.clone() };
        let from_account = self.engine.key_from_account(studio, id);
        let about_stream = if from_account { "Uses the connected account's key." } else { d.service.help() };
        let row = setting(title, about_stream, div().flex().items_center().gap(px(10.)).child(remove).child(toggle));
        let stream = div().flex().flex_col().child(row);
        if from_account {
            return stream;
        }
        let key_error = (studio.account_destination() == Some(id)).then(|| self.engine.accounts().state(d.service).key_error).flatten();
        stream.child(block().pt(px(0.))
            .child(div().flex().gap(px(14.))
                .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(6.))
                    .child(hint("Server URL")).child(Input::new(&server)))
                .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(6.))
                    .child(hint("Stream key")).child(Input::new(&key))))
            .children(key_error.map(|e| error_text(format!("{e}. Allow the stream.read scope in your Restream application, then disconnect and connect again.")))))
    }

    /// `!tts`: whether the chat is read aloud, with which voice and how often.
    fn tts(&mut self, studio: &Studio, cx: &mut Context<Self>) -> Div {
        let settings = studio.tts;
        let toggle = switch("tts-on", settings.enabled).help("Read aloud what viewers write after !tts").on_click(cx.listener(move |this, _, _, cx| {
            this.apply(cx, |s| {
                s.tts.enabled = !settings.enabled;
                s.revision += 1;
                Ok(())
            })
        }));
        let mut rows = vec![setting("Read !tts aloud", "Anyone in any chat can write !tts followed by a message. Its volume is the TTS channel of the mixer.", toggle)];
        let download = |label: &'static str, cx: &mut Context<Self>| {
            primary_button("tts-download", label).help("Download the voice, about 145 MB, once").on_click(cx.listener(|_, _, _, cx| {
                live_engine::download_voice_model();
                cx.notify();
            }))
        };
        let installed = match live_engine::voice_model() {
            SpeechModel::Installed => true,
            SpeechModel::Missing => {
                rows.push(setting("Voice", "It is generated on this PC. Download it once, about 145 MB.", download("Download voice", cx)));
                false
            }
            SpeechModel::Downloading { done, total } => {
                rows.push(setting("Voice", "You can close this window.", hint(format!("Downloading\u{2026} {}%", done * 100 / total.max(1)))));
                false
            }
            SpeechModel::Failed(error) => {
                rows.push(setting("Voice", error, download("Try again", cx)));
                false
            }
        };
        if installed {
            let pick = |id: &'static str, glyph: &'static str, voice: u32, tip: &'static str, cx: &mut Context<Self>| {
                step_button(id, glyph).help(tip).on_click(cx.listener(move |this, _, _, cx| {
                    this.apply(cx, |s| {
                        s.tts.voice = voice;
                        s.revision += 1;
                        Ok(())
                    })
                }))
            };
            let previous = pick("tts-voice-previous", "chevron-left", (settings.voice + VOICES - 1) % VOICES, "Previous voice", cx);
            let next = pick("tts-voice-next", "chevron-right", (settings.voice + 1) % VOICES, "Next voice", cx);
            let label = if self.engine.tts().state().speaking.is_some() { "Speaking\u{2026}" } else { "Test" };
            let test = button("tts-test", label).help("Say a sentence with this voice").on_click(cx.listener(|this, _, _, _| this.engine.tts().test()));
            let voice = div().flex().items_center().gap(px(10.)).child(stepper(previous, format!("Voice {}", settings.voice % VOICES + 1), next)).child(test);
            rows.push(setting("Voice", "", voice));
        }
        let choices = |id: &'static str, values: [u32; 3], chosen: u32, unit: &'static str, tip: &'static str, set: fn(&mut Studio, u32), cx: &mut Context<Self>| {
            let mut row = div().flex().gap(px(6.));
            for (i, value) in values.into_iter().enumerate() {
                row = row.child(button((id, i), format!("{value}{unit}")).when(value == chosen, |d| d.bg(rgb(ACCENT))).help(tip).on_click(cx.listener(move |this, _, _, cx| {
                    this.apply(cx, |s| {
                        set(s, value);
                        s.revision += 1;
                        Ok(())
                    })
                })));
            }
            row
        };
        rows.push(setting("Wait per viewer", "How long before the same person is read again.", choices("tts-wait", [10, 30, 60], settings.cooldown_secs, " s", "Set the wait between one viewer's messages", |s, v| s.tts.cooldown_secs = v, cx)));
        rows.push(setting("Longest message", "In characters. Longer ones are cut.", choices("tts-length", [100, 200, 300], settings.max_chars, "", "Set how much of a message is read", |s, v| s.tts.max_chars = v, cx)));
        let state = self.engine.tts().state();
        if let Some(user) = state.speaking {
            let skip = button("tts-skip", "Skip").help("Stop this message").on_click(cx.listener(|this, _, _, _| this.engine.tts().skip()));
            rows.push(setting(format!("Reading {user}"), format!("{} waiting", state.waiting), skip));
        } else if let Some(error) = state.error {
            rows.push(block().child(error_text(error)));
        }
        card("Text to speech", rows)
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
            let key = command.name.clone();
            let label = code_text(format!("!{key}")).text_color(rgb(0xd1b8ff));
            let mut row = div().flex().items_center().px(px(16.)).py(px(12.)).gap(px(10.));
            if let Some((_, input)) = self.command_edit.as_ref().filter(|(editing, _)| editing == &key) {
                let save = primary_button(("command-save", i), "Save").on_click(cx.listener(|this, _, _, cx| {
                    let Some((key, input)) = this.command_edit.clone() else { return };
                    let reply = input.read(cx).value().to_string();
                    this.apply(cx, |s| s.set_chat_command(&key, &reply));
                    if this.error.is_none() {
                        this.command_edit = None;
                    }
                }));
                let cancel = button(("command-cancel", i), "Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.command_edit = None;
                    this.error = None;
                    cx.notify();
                }));
                row = row.child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(6.)).child(label).child(Input::new(input)))
                    .child(cancel).child(save);
            } else {
                let current = command.reply.clone();
                let edit = button(("command-edit", i), "Edit").on_click(cx.listener(move |this, _, window, cx| {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    input.update(cx, |s, cx| s.set_value(current.clone(), window, cx));
                    this.command_edit = Some((key.clone(), input));
                    this.error = None;
                    cx.notify();
                }));
                let gone = command.name.clone();
                let remove = button(("command-remove", i), "Remove").on_click(cx.listener(move |this, _, _, cx| {
                    this.apply(cx, |s| {
                        s.remove_chat_command(&gone);
                        Ok(())
                    })
                }));
                row = row.child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(4.)).child(label).child(command.reply.clone()))
                    .child(edit).child(remove);
            }
            rows.push(row);
        }
        let add = primary_button("command-add", "Add command").on_click(cx.listener(|this, _, window, cx| {
            let Some((name, reply)) = this.command_inputs.clone() else { return };
            let (typed_name, typed_reply) = (name.read(cx).value().to_string(), reply.read(cx).value().to_string());
            this.apply(cx, |s| {
                let normalized = typed_name.trim().trim_start_matches('!').to_lowercase();
                if s.chat_commands.iter().any(|c| c.name == normalized) {
                    return Err("This command already exists. Use Edit to change its reply.".into());
                }
                s.set_chat_command(&typed_name, &typed_reply)
            });
            if this.error.is_none() {
                name.update(cx, |s, cx| s.set_value("", window, cx));
                reply.update(cx, |s, cx| s.set_value("", window, cx));
            }
        }));
        let composer = block()
            .child(div().flex().items_center().gap(px(8.)).child(crate::brands::twitch()).child(heading("New command")))
            .child(hint("Live replies in your Twitch chat at most once every 10 seconds."))
            .child(div().flex().items_end().gap(px(12.))
                .child(div().w(px(150.)).flex().flex_col().gap(px(6.)).child(hint("Command"))
                    .child(div().flex().items_center().gap(px(6.)).child(code_text("!")).child(div().flex_1().min_w(px(0.)).child(Input::new(&name)))))
                .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(6.)).child(hint("Reply")).child(Input::new(&reply))))
            .child(div().flex().items_center().justify_between().child(hint("Up to 500 characters")).child(add));
        let mut cards = vec![self.tts(studio, cx), panel(vec![composer])];
        if !matches!(self.engine.twitch().state().login, Login::SignedIn(_)) {
            cards.push(hint("Connect Twitch in Connections to activate your commands."));
        }
        if rows.is_empty() {
            cards.push(block().items_center().child(icon("message-square").size(px(22.)).text_color(rgb(MUTED)))
                .child(hint("Your saved commands will appear here.")));
        } else {
            cards.push(heading(format!("Saved commands ({})", rows.len())));
            cards.push(panel(rows));
        }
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
        let mut cards = vec![panel(vec![account, self.twitch_destination(studio, cx)])];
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
                cards.push(panel(vec![setting(user.clone(), "Connected", forget("Disconnect", cx))]));
                let channel = state.channel.clone().unwrap_or_else(|| "Not in a voice channel".into());
                let mut rows = vec![block().child(about(channel, ""))];
                for m in &state.members {
                    let status = if m.speaking { "speaking" } else if m.deafened { "deafened" } else if m.muted { "muted" } else { "" };
                    rows.push(setting(m.name.clone(), "", hint(status)));
                }
                cards.push(card("Voice channel", rows));
            }
            Link::Connecting => cards.push(panel(vec![setting("Connecting\u{2026}", "", forget("Cancel", cx))])),
            Link::Approve => cards.push(panel(vec![setting("Waiting", "Accept the permission window in Discord.", forget("Cancel", cx))])),
            // The application is already set up: just say what is missing.
            Link::Off if state.waiting => {
                let why = state.error.clone().unwrap_or_else(|| "Discord is not running.".into());
                cards.push(panel(vec![setting(why, "Live connects by itself when it is back.", forget("Forget application", cx))]));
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
        let library = button("set-library", "Open\u{2026}").on_click(cx.listener(|this, _, _, cx| {
            this.dismiss(cx);
            crate::library::request(cx);
        }));
        vec![
            card("Updates", vec![setting(
                concat!("Live v", env!("CARGO_PKG_VERSION")),
                "Stable releases from GitHub",
                div().children(Updates::controls(&self.updates, false, cx)),
            )]),
            card("Preview", vec![setting("Preview quality", "Only what you see here, not the stream. Full costs more.", preview)]),
            card("Scenes", transition),
            card("Library", vec![setting("Scene collections, profiles and OBS import", "", library)]),
        ]
    }

    fn remote_access(&self, studio: &Studio, cx: &mut Context<Self>) -> Vec<Div> {
        let agent = studio.allow_agent_stream_control;
        let allow = switch("set-agent", agent).on_click(cx.listener(move |this, _, _, cx| {
            this.apply(cx, |s| {
                s.allow_agent_stream_control = !agent;
                Ok(())
            })
        }));
        let copy = button("set-copy-url", "Copy").help("Copy the address, to give it to an AI agent (MCP)").on_click(|_, _, cx| {
            if let Some(Ok(url)) = MCP_URL.get() {
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url.clone()));
            }
        });
        let (address, running) = match MCP_URL.get() {
            Some(Ok(url)) => (url.clone(), true),
            Some(Err(e)) => (format!("Not running: {e}. Close other copies of Live and open it again."), false),
            None => ("Not running".into(), false),
        };
        let mut cards = vec![
            card("Agent (MCP)", vec![
                setting("Address", address, div().children(running.then_some(copy))),
                setting("May start and stop the stream", "For agents and paired phones.", allow),
            ]),
        ];
        cards.extend(self.remote_control(cx));
        cards
    }

    /// Phones on the local network: the switch and who has been let in.
    fn remote_control(&self, cx: &mut Context<Self>) -> Option<Div> {
        let Some(lan) = LAN.get() else {
            let why = LAN_ERROR.get()?;
            return Some(card("Remote control", vec![setting("Not available", why.clone(), div())]));
        };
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
        let mut menu = div().id("settings-nav").min_h(px(0.)).overflow_y_scroll().w(px(190.)).flex_shrink_0().flex().flex_col().gap(px(2.)).p(px(10.)).border_r_1().border_color(rgb(LINE)).bg(rgb(0x1a1b1e)).text_size(px(13.));
        for (i, &(section, label, glyph, group)) in SECTIONS.iter().enumerate() {
            if i == 0 || SECTIONS[i - 1].3 != group {
                menu = menu.child(hint(group.to_uppercase()).text_size(px(10.)).px(px(12.)).pt(px(14.)).pb(px(5.)));
            }
            let on = self.section == section;
            menu = menu.child(
                div()
                    .id(("set-section", i))
                    .flex_shrink_0().h(px(34.))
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
            Section::Streaming => self.output(&studio, window, cx),
            Section::Recording => self.recording(&studio, window, cx),
            Section::Connections => self.connections(&studio, window, cx),
            Section::Commands => self.chat_commands(&studio, window, cx),
            Section::Remote => self.remote_access(&studio, cx),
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
