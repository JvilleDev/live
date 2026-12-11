use crate::add_source::AddSourceDialog;
use crate::dialogs::Dialogs;
use crate::menu::ContextMenu;
use crate::output_controls::OutputControls;
use crate::library::LibraryDialog;
use crate::settings::SettingsDialog;
use crate::updates::Updates;
use crate::panels::{LivePanel, PanelKind};
use gpui_kit::component::dock::{DockArea, DockAreaState, DockLayout, DockSkin, PanelStyle, panel_handle, register_panel};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, KeyDownEvent, Render, Window, div, prelude::*, px,
};
use live_engine::{Command, Engine, StreamState};
use gpui_kit::component::TitleBar;
use crate::components::{ACCENT, AMBER, HOVER, LINE, MUTED, RAISED, TEXT, chip, icon, muted_text};
use gpui_kit::{Bounds, Div, Stateful, WindowControlArea, MouseButton, Image, ImageFormat, WindowBounds, WindowOptions, img, rgb, size};
use std::time::Duration;
use std::{path::PathBuf, sync::Arc};

/// Bump when the persisted workspace schema or panel set changes incompatibly.
const LAYOUT_VERSION: usize = 6;

fn layout_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(PathBuf::from(base).join("Live").join("workspace.json"))
}

/// Atomic write: temp file in the same directory, then rename over the target.
fn save_state(state: &DockAreaState) {
    let Some(path) = layout_path() else { return };
    let result = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, &path)
    })();
    if let Err(e) = result {
        tracing::warn!("could not save workspace layout: {e}");
    }
}

/// Returns None for a missing, unreadable, corrupt or wrong-version layout (caller uses default).
fn load_state() -> Option<DockAreaState> {
    let bytes = std::fs::read(layout_path()?).ok()?;
    match serde_json::from_slice::<DockAreaState>(&bytes) {
        Ok(s) if s.version == Some(LAYOUT_VERSION) => Some(s),
        Ok(_) => {
            tracing::info!("workspace layout version mismatch; using default layout");
            None
        }
        Err(e) => {
            tracing::warn!("corrupt workspace layout ignored: {e}");
            None
        }
    }
}

fn panel(kind: PanelKind, engine: &Arc<Engine>, window: &mut Window, cx: &mut gpui_kit::App) -> std::sync::Arc<dyn gpui_kit::base::dock::PanelView> {
    let _ = window;
    let engine = engine.clone();
    panel_handle(cx.new(|cx| LivePanel::new(kind, engine, cx)))
}


fn tabs(kinds: &[PanelKind], engine: &Arc<Engine>, window: &mut Window, cx: &mut gpui_kit::App) -> DockLayout {
    let mut l = DockLayout::tabs();
    for k in kinds {
        l = l.panel_view(panel(*k, engine, window, cx), cx);
    }
    l
}

fn default_layout(engine: &Arc<Engine>, window: &mut Window, cx: &mut gpui_kit::App) -> DockLayout {
    use PanelKind::*;
    let e = engine;
    // As OBS is laid out: scenes, preview and chat above; sources, mixer and controls below.
    let top = DockLayout::h_split()
        .child(tabs(&[Scenes], e, window, cx), Some(px(200.)))
        .child(tabs(&[Preview], e, window, cx), None)
        .child(tabs(&[TwitchChat, StreamInfo], e, window, cx), Some(px(320.)));
    let bottom = DockLayout::h_split()
        .child(tabs(&[Sources], e, window, cx), Some(px(380.)))
        .child(tabs(&[AudioMixer], e, window, cx), None)
        .child(tabs(&[StreamControls, Transitions], e, window, cx), Some(px(320.)));
    DockLayout::v_split().child(top, None).child(bottom, Some(px(290.)))
}

/// Minimize, maximize or close. Windows itself acts on them, from the area they declare.
fn window_button(id: &'static str, glyph: &'static str, area: WindowControlArea, closes: bool) -> impl IntoElement {
    let (hover, pressed) = if closes { (0xc42b1c, 0xa82418) } else { (HOVER, RAISED) };
    div()
        .id(id)
        .w(px(46.))
        .h_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(TEXT))
        .hover(move |s| s.bg(rgb(hover)).text_color(rgb(0xffffff)))
        .active(move |s| s.bg(rgb(pressed)).text_color(rgb(0xffffff)))
        // The bar behind drags the window.
        .occlude()
        .window_control_area(area)
        .child(icon(glyph).size(px(if glyph == "square" || glyph == "copy" { 13. } else { 16. })))
}

struct Workspace {
    area: Entity<DockArea>,
    engine: Arc<Engine>,
    logo: Arc<Image>,
    add_source: Entity<AddSourceDialog>,
    library: Entity<LibraryDialog>,
    settings: Entity<SettingsDialog>,
    updates: Entity<Updates>,
    _watch_updates: gpui_kit::Subscription,
    _watch_output: gpui_kit::Subscription,
    dialogs: Entity<Dialogs>,
    menu: Entity<ContextMenu>,
}

impl Workspace {
    fn new(area: Entity<DockArea>, engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        // Keep the title-bar status current.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let logo = Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../../assets/logo.png").to_vec()));
        let add_source = cx.new(|cx| AddSourceDialog::new(engine.clone(), cx));
        let library = cx.new(|cx| LibraryDialog::new(engine.clone(), cx));
        let updates = cx.new(|cx| Updates::new(engine.clone(), cx));
        let watch_updates = cx.observe(&updates, |_, _, cx| cx.notify());
        let watch_output = cx.observe(&OutputControls::shared(cx), |_, _, cx| cx.notify());
        let settings = cx.new(|cx| SettingsDialog::new(engine.clone(), updates.clone(), cx));
        let dialogs = cx.new(|cx| Dialogs::new(engine.clone(), cx));
        let menu = cx.new(ContextMenu::new);
        Self { area, engine, logo, add_source, library, settings, updates, _watch_updates: watch_updates, _watch_output: watch_output, dialogs, menu }
    }

    fn output_bar(&self, cx: &Context<Self>) -> Div {
        let output = OutputControls::shared(cx);
        let controls = output.read(cx);
        let snap = self.engine.snapshot();
        let stream_error = controls.stream_error.as_ref().or(match &snap.stream {
            StreamState::Error(error) => Some(error),
            _ => None,
        });
        div().flex().flex_shrink_0().items_center().justify_end().gap(px(8.)).px(px(12.)).py(px(6.))
            .border_b_1().border_color(rgb(LINE)).text_size(px(12.))
            .child(div().flex_1().min_w(px(0.)).text_color(rgb(ACCENT)).children(
                stream_error.into_iter().chain(snap.record_error.as_ref()).map(|error| div().child(error.clone())),
            ))
            .child(controls.record_button(&snap, true))
            .child(controls.stream_button(&snap, true))
    }

    /// The studio's menu and settings on the left; on the right only what matters right now.
    fn title_bar(&self, window: &Window, cx: &Context<Self>) -> TitleBar {
        let snap = self.engine.snapshot();
        let studio = self.engine.studio();
        // Pressing a button must not start dragging the window.
        let button = |b: Stateful<Div>| b.occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        // One menu for the scene collection and the profile.
        let names = button(chip("menu-studio", studio.collection.name.clone()).h(px(30.)).px(px(10.)).gap(px(8.)).rounded(px(6.)))
            .child(muted_text(studio.profile.clone()))
            .child(icon("chevron-down"))
            .on_click(|_, _, cx| crate::library::request(cx));

        let left = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .text_size(px(13.))
            .child(img(self.logo.clone()).w(px(22.)).h(px(22.)))
            .child(names)
            .child(div().w(px(1.)).h(px(18.)).bg(rgb(LINE)))
            .child(
                button(div().id("menu-settings").h(px(30.)).px(px(10.)).flex().items_center().gap(px(6.)).rounded(px(6.)).bg(rgb(RAISED)).font_weight(gpui_kit::FontWeight::MEDIUM).cursor_pointer().hover(|s| s.bg(rgb(HOVER))).child(icon("settings")).child("Settings"))
                    .on_click(|_, _, cx| crate::settings::request(cx)),
            )
            .children(Updates::controls(&self.updates, true, cx));

        let (state, color) = match snap.stream {
            StreamState::Live => ("Live", ACCENT),
            StreamState::Connecting => ("Connecting", AMBER),
            StreamState::Reconnecting => ("Reconnecting", AMBER),
            StreamState::Error(_) => ("Error", ACCENT),
            StreamState::Idle => ("Offline", MUTED),
        };
        let dot = |color: u32| div().w(px(8.)).h(px(8.)).rounded_full().bg(rgb(color));
        let mut status = div().flex().items_center().gap(px(10.)).pr(px(12.)).text_size(px(12.));
        let metric = |glyph, label: String, color| {
            div().flex().flex_shrink_0().items_center().gap(px(5.)).whitespace_nowrap()
                .text_color(rgb(color)).child(icon(glyph)).child(label)
        };
        let target = studio.video.fps;
        // With nothing to draw or send the engine deliberately idles at a lower rate.
        let working = !studio.active().items.is_empty() || snap.recording.is_some() || matches!(snap.stream, StreamState::Live);
        let fps = snap.metrics.render_fps.value();
        let (fps_label, fps_color) = match fps {
            Some(fps) if working && *fps < target as f32 - 2.0 => (format!("{fps:.0} / {target} FPS"), AMBER),
            Some(fps) => (format!("{fps:.0} FPS"), MUTED),
            None => ("— FPS".into(), MUTED),
        };
        let cpu = snap.metrics.cpu_pct.value().map_or_else(|| "CPU —".into(), |cpu| format!("CPU {cpu:.1}%"));
        let ram = snap.metrics.ram_mb.value().map_or_else(|| "RAM —".into(), |ram| format!("RAM {ram:.0} MB"));
        status = status
            .child(metric("gauge", fps_label, fps_color))
            .child(metric("cpu", cpu, MUTED))
            .child(metric("memory-stick", ram, MUTED));
        if let Some(target) = snap.metrics.output_target_kbps {
            let actual = snap.metrics.output_kbps.value().map_or_else(|| "—".into(), |kbps| format!("{kbps:.0}"));
            let dropped_video = snap.metrics.dropped_network_video;
            let dropped_audio = snap.metrics.dropped_network_audio;
            let reconnects = snap.metrics.reconnects;
            let drops_color = if dropped_video > 0 || dropped_audio > 0 { AMBER } else { MUTED };
            status = status
                .child(metric("activity", format!("{actual}/{target} kbps"), color))
                .child(metric("triangle-alert", format!("Drops {dropped_video} V / {dropped_audio} A"), drops_color));
            if reconnects > 0 {
                status = status.child(metric("refresh-cw", format!("{reconnects}"), AMBER));
            }
        }
        if snap.recording.is_some() {
            status = status.child(div().flex().items_center().gap(px(6.)).child(dot(ACCENT)).child("REC"));
        }
        let mut stream = div().flex().items_center().gap(px(6.)).child(dot(color)).child(state);
        if let Some(s) = snap.uptime_secs {
            stream = stream.child(muted_text(format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)));
        }
        let maximize = if window.is_maximized() { "copy" } else { "square" };
        let controls = div()
            .h_full()
            .flex()
            .child(window_button("window-min", "minus", WindowControlArea::Min, false))
            .child(window_button("window-max", maximize, WindowControlArea::Max, false))
            .child(window_button("window-close", "x", WindowControlArea::Close, true));
        // Our own window buttons: the library's are narrower than the bar is tall.
        TitleBar::new()
            .window_controls(false)
            .h(px(46.))
            .child(left)
            .child(div().h_full().flex().items_center().child(status.child(stream)).child(controls))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            // Ctrl+Z / Ctrl+Y; text fields handle their own before it gets here.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                let forward = match (k.modifiers.control, k.key.as_str()) {
                    (true, "z") => k.modifiers.shift,
                    (true, "y") => true,
                    _ => return,
                };
                if let Err(e) = this.engine.undo(forward) {
                    tracing::warn!("undo failed: {e}");
                }
                cx.notify();
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .child(self.title_bar(window, cx))
            .child(self.output_bar(cx))
            .child(div().flex_1().min_h(px(0.)).child(self.area.clone()))
            .child(self.add_source.clone())
            .child(self.settings.clone())
            .child(self.library.clone())
            .child(self.dialogs.clone())
            .child(self.menu.clone())
    }
}

pub fn run() {
    let engine = Arc::new(Engine::start());
    live_engine::hotkeys::start(&engine);
    match live_mcp::start(engine.clone()) {
        Ok(info) => {
            let _ = crate::panels::MCP_URL.set(info.url);
        }
        Err(e) => tracing::warn!("MCP server not started: {e}"),
    }
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        crate::theme::apply(cx);
        OutputControls::init(engine.clone(), cx);
        for kind in PanelKind::ALL {
            let e = engine.clone();
            register_panel(cx, kind.name(), move |_ctx, window, cx| panel(kind, &e, window, cx));
        }
        let engine2 = engine.clone();
        let options = WindowOptions {
            // Never take focus: the app may be (re)started while the user is in a game.
            // Windowed, because maximizing activates the window; this size clears the taskbar.
            focus: false,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1400.), px(860.)), cx))),
            window_min_size: Some(size(px(960.), px(600.))),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("Live");
            let engine = engine2;
            let (area, skin) = DockSkin::dock_area("live-workspace", Some(LAYOUT_VERSION), window, cx);
            skin.set_panel_style(PanelStyle::TabBar, cx);
            let restored = load_state().is_some_and(|state| {
                area.update(cx, |a, cx| a.load(state, window, cx)).is_ok()
            });
            if !restored {
                let layout = default_layout(&engine, window, cx);
                area.update(cx, |a, cx| a.set_center(layout, window, cx));
            }
            // Persist the layout when the window closes.
            let area_for_close = area.clone();
            let engine_close = engine.clone();
            window.on_window_should_close(cx, move |_, cx| {
                engine_close.send(Command::StopStream);
                engine_close.send(Command::StopRecording);
                save_state(&area_for_close.read(cx).dump(cx));
                true
            });
            cx.new(|cx| Workspace::new(area, engine, cx))
        })
        .detach_and_log_err(cx);
    });
}
