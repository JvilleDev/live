use crate::components::{Help as _, control_button, icon};
use gpui_kit::{App, Context, Div, Entity, Global, Role, Stateful, prelude::*, px};
use live_engine::{Command, Engine, Snapshot, StreamState, Target};
use std::sync::Arc;

pub(crate) struct OutputControls {
    engine: Arc<Engine>,
    pending: Option<gpui_kit::Task<()>>,
    pub stream_error: Option<String>,
}

struct SharedControls(Entity<OutputControls>);
impl Global for SharedControls {}

impl OutputControls {
    pub fn init(engine: Arc<Engine>, cx: &mut App) {
        let controls = cx.new(|_| Self {
            engine,
            pending: None,
            stream_error: None,
        });
        cx.set_global(SharedControls(controls));
    }

    pub fn shared(cx: &App) -> Entity<Self> {
        cx.global::<SharedControls>().0.clone()
    }

    fn toggle_stream(&mut self, cx: &mut Context<Self>) {
        self.stream_error = None;
        if self.pending.take().is_some() || streaming(&self.engine.snapshot().stream) {
            self.engine.send(Command::StopStream);
        } else if let Ok(url) = std::env::var("LIVE_RTMP_URL") {
            self.engine.send(Command::StartStream { targets: vec![Target { name: "RTMP".into(), url }] });
        } else if !self.engine.has_destination() {
            crate::settings::request_connections(cx);
        } else {
            let engine = self.engine.clone();
            let targets = cx
                .background_executor()
                .spawn(async move { engine.stream_targets() });
            self.pending = Some(cx.spawn(async move |this, cx| {
                let result = targets.await;
                let _ = this.update(cx, |this, cx| {
                    match result {
                        Ok(targets) => this.engine.send(Command::StartStream { targets }),
                        Err(error) => this.stream_error = Some(error),
                    }
                    this.pending = None;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub fn stream_active(&self, snap: &Snapshot) -> bool {
        streaming(&snap.stream) || self.pending.is_some()
    }

    pub fn stream_button(&self, snap: &Snapshot) -> Stateful<Div> {
        let active = self.stream_active(snap);
        let label = if active { "Stop Streaming" } else { "Start Streaming" };
        let mut button = control_button("toggle-stream", label, !active, active)
            .role(Role::Button)
            .focusable()
            .tab_index(0);
        button = button.gap(px(8.)).child(icon(if active { "square" } else { "radio" }));
        // The icon leads.
        button = button.flex_row_reverse();
        button.on_click(|_, _, cx| Self::shared(cx).update(cx, |this, cx| this.toggle_stream(cx)))
    }

    /// Turns the camera for meeting apps on and off; its microphone follows it.
    pub fn camera_button(&self, snap: &Snapshot) -> Stateful<Div> {
        let active = snap.virtual_camera.is_some();
        let label = if active { "Stop Virtual Camera" } else { "Start Virtual Camera" };
        let mut button = control_button("toggle-virtual-camera", label, false, active)
            .role(Role::Button)
            .focusable()
            .tab_index(0);
        button = button.gap(px(8.)).child(icon(if active { "square" } else { "video" }));
        button = button.flex_row_reverse();
        button
            .help("Use the stream as a camera and microphone in Zoom, Meet or Discord")
            .on_click(|_, _, cx| {
                let controls = Self::shared(cx);
                let engine = &controls.read(cx).engine;
                engine.send(if engine.snapshot().virtual_camera.is_some() {
                    Command::StopVirtualCamera
                } else {
                    Command::StartVirtualCamera
                });
            })
    }

    pub fn record_button(&self, snap: &Snapshot) -> Stateful<Div> {
        let active = snap.recording.is_some();
        let label = match &snap.recording {
            None => "Start Recording".to_owned(),
            Some(r) => format!(
                "Stop Recording  {:02}:{:02}:{:02}",
                r.secs / 3600,
                r.secs / 60 % 60,
                r.secs % 60
            ),
        };
        let mut button = control_button("toggle-record", label, false, active)
            .role(Role::Button)
            .focusable()
            .tab_index(0);
        button = button.gap(px(8.)).child(icon(if active { "square" } else { "circle" }));
        button = button.flex_row_reverse();
        button.on_click(|_, _, cx| {
            let controls = Self::shared(cx);
            let engine = &controls.read(cx).engine;
            engine.send(if engine.snapshot().recording.is_some() {
                Command::StopRecording
            } else {
                Command::StartRecording
            });
        })
    }
}

fn streaming(state: &StreamState) -> bool {
    matches!(
        state,
        StreamState::Live | StreamState::Connecting | StreamState::Reconnecting
    )
}
