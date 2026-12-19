//! The installer window: one view that walks the five steps (or the uninstall screens) and
//! shows what the background install/uninstall thread really reports.

use crate::{fonts, install, payload, system};
use futures::StreamExt;
use gpui_kit::component::TitleBar;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, ElementId, Entity, FontWeight, Image, ImageFormat, IntoElement, PathPromptOptions,
    Render, SharedString, Stateful, Window, WindowBounds, WindowControlArea, WindowOptions, div, img, prelude::*, px, relative,
    rgb, size,
};
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

const VERSION: &str = env!("CARGO_PKG_VERSION");

// ---- palette (the published design)
const WINDOW_BG: u32 = 0x1B1C20;
const WINDOW_BORDER: u32 = 0x34353A;
const TITLEBAR_BG: u32 = 0x141518;
const SIDEBAR_BG: u32 = 0x16171A;
const SEPARATOR: u32 = 0x2A2B30;
const CARD_BG: u32 = 0x222328;
const CARD_BORDER: u32 = 0x2E2F35;
const INPUT_BG: u32 = 0x141518;
const INPUT_BORDER: u32 = 0x3A3B42;
const TEXT: u32 = 0xE3E4E7;
const SECONDARY: u32 = 0xB6B8BE;
const MUTED: u32 = 0x9A9CA3;
const DIM: u32 = 0x8C8E95;
const ACCENT: u32 = 0xE5484D;
const ACCENT_TEXT: u32 = 0xF0585D;
const PRIMARY: u32 = 0xC93A3F;
const PRIMARY_HOVER: u32 = 0xD84A4F;
const NEUTRAL_BG: u32 = 0x26272C;
const DISABLED_BG: u32 = 0x2E2F35;
const OK: u32 = 0x4CD3A8;
const OK_BG: u32 = 0x13302A;
const OK_BORDER: u32 = 0x1F5C4C;
const WARN: u32 = 0xE2C08A;
const WARN_BG: u32 = 0x2A2320;
const DANGER_BG: u32 = 0x3A2224;

const STEPS: [&str; 5] = ["Bienvenida", "Ubicación", "Requisitos", "Instalación", "Listo"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Install,
    Uninstall,
}

pub fn run(mode: Mode) {
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        apply_theme(cx);
        let options = WindowOptions {
            focus: true,
            is_resizable: false,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(820.), px(560.)), cx))),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(if mode == Mode::Install { "Instalar Live" } else { "Desinstalar Live" });
            cx.new(|cx| Installer::new(mode, window, cx))
        })
        .detach_and_log_err(cx);
    });
}

fn apply_theme(cx: &mut App) {
    use gpui_kit::component::theme::{Theme, ThemeMode};
    if let Err(e) = cx.text_system().add_fonts(fonts::files().map(Cow::Borrowed).collect()) {
        eprintln!("bundled fonts not loaded: {e}");
    }
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.font_family = fonts::TEXT.into();
        t.mono_font_family = fonts::MONO.into();
        let k = &mut t.colors;
        k.background = rgb(INPUT_BG).into();
        k.foreground = rgb(TEXT).into();
        k.border = rgb(INPUT_BORDER).into();
        k.input = rgb(INPUT_BORDER).into();
        k.caret = rgb(ACCENT).into();
        k.ring = rgb(ACCENT).into();
        k.selection = gpui_kit::Hsla::from(rgb(ACCENT)).opacity(0.35);
    });
}

struct Installer {
    mode: Mode,
    /// 0..=4. In uninstall mode: 0 confirm, 3 working, 4 done.
    step: usize,
    dir_input: Entity<InputState>,
    /// A folder to put into the input at the next render (it needs the window).
    pending_dir: Option<String>,
    desktop: bool,
    start_menu: bool,
    mcp: bool,
    checks: Option<Vec<system::Check>>,
    checks_gen: u32,
    /// live.exe is running from the chosen folder (measured with the checks).
    blocked_by_running: bool,
    // The job.
    install_dir: PathBuf,
    task: usize,
    progress: f32,
    running: bool,
    finished: bool,
    error: Option<String>,
    // Finish screen.
    launch: bool,
    readme: bool,
    remove_data: bool,
    logo: Arc<Image>,
}

impl Installer {
    fn new(mode: Mode, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir_input = cx.new(|cx| InputState::new(window, cx));
        let install_dir = match mode {
            Mode::Install => system::installed_dir().unwrap_or_else(system::default_install_dir),
            // The registry key disappears with the uninstall: remember the folder now.
            Mode::Uninstall => system::installed_dir()
                .or_else(|| std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())))
                .unwrap_or_else(system::default_install_dir),
        };
        let logo = Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../../../assets/logo.png").to_vec()));
        Self {
            mode,
            step: 0,
            dir_input,
            pending_dir: Some(install_dir.display().to_string()),
            desktop: true,
            start_menu: true,
            mcp: false,
            checks: None,
            checks_gen: 0,
            blocked_by_running: false,
            install_dir,
            task: 0,
            progress: 0.0,
            running: false,
            finished: false,
            error: None,
            launch: true,
            readme: false,
            remove_data: false,
            logo,
        }
    }

    fn dir(&self, cx: &App) -> PathBuf {
        PathBuf::from(self.dir_input.read(cx).value().trim())
    }

    fn tasks(&self) -> &'static [&'static str] {
        match self.mode {
            Mode::Install => &install::INSTALL_TASKS,
            Mode::Uninstall => &install::UNINSTALL_TASKS,
        }
    }

    fn goto(&mut self, step: usize, cx: &mut Context<Self>) {
        self.step = step;
        if self.mode == Mode::Install && step == 2 {
            self.start_checks(cx);
        }
        cx.notify();
    }

    /// Run the system checks off the UI thread.
    fn start_checks(&mut self, cx: &mut Context<Self>) {
        self.checks = None;
        self.blocked_by_running = false;
        self.checks_gen += 1;
        let generation = self.checks_gen;
        let dir = self.dir(cx);
        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let checks = system::run_checks();
            let running = system::live_running_in(&dir);
            let _ = tx.send((checks, running));
        });
        cx.spawn(async move |this, cx| {
            if let Ok((checks, running)) = rx.await {
                let _ = this.update(cx, |this, cx| {
                    if this.checks_gen == generation {
                        this.checks = Some(checks);
                        this.blocked_by_running = running;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Start (or restart) the install/uninstall thread and listen to its events.
    fn start_job(&mut self, cx: &mut Context<Self>) {
        self.running = true;
        self.finished = false;
        self.error = None;
        self.progress = 0.0;
        self.task = 0;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<install::Event>();
        match self.mode {
            Mode::Install => {
                let opts = install::Options {
                    dir: self.install_dir.clone(),
                    desktop_shortcut: self.desktop,
                    start_menu: self.start_menu,
                    mcp_shortcut: self.mcp,
                };
                std::thread::spawn(move || {
                    install::install(opts, move |e| {
                        let _ = tx.unbounded_send(e);
                    })
                });
            }
            Mode::Uninstall => {
                let remove = self.remove_data;
                std::thread::spawn(move || {
                    install::uninstall(remove, move |e| {
                        let _ = tx.unbounded_send(e);
                    })
                });
            }
        }
        cx.spawn(async move |this, cx| {
            while let Some(ev) = rx.next().await {
                if this.update(cx, |this, cx| this.on_event(ev, cx)).is_err() {
                    return;
                }
            }
            // The thread ended without a final event.
            let _ = this.update(cx, |this, cx| {
                if this.running {
                    this.running = false;
                    this.error = Some("El proceso terminó de forma inesperada.".to_string());
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn on_event(&mut self, ev: install::Event, cx: &mut Context<Self>) {
        match ev {
            install::Event::Task(i) => self.task = i,
            install::Event::Progress(p) => self.progress = p.clamp(0.0, 1.0),
            install::Event::Done => {
                self.running = false;
                self.finished = true;
                self.progress = 1.0;
                if self.mode == Mode::Uninstall {
                    self.step = 4;
                }
            }
            install::Event::Failed(msg) => {
                self.running = false;
                self.error = Some(msg);
            }
        }
        cx.notify();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                if let Some(p) = paths.first() {
                    this.pending_dir = Some(p.display().to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Label and whether the primary button works at this point.
    fn primary(&self, cx: &App) -> (&'static str, bool) {
        match (self.mode, self.step) {
            (_, 3) if self.error.is_some() => ("Reintentar", true),
            (Mode::Install, 3) if self.finished => ("Siguiente", true),
            (Mode::Install, 3) => ("Instalando…", false),
            (Mode::Uninstall, 3) => ("Desinstalando…", false),
            (Mode::Install, 0) => ("Siguiente", true),
            (Mode::Install, 1) => ("Siguiente", !self.dir(cx).as_os_str().is_empty()),
            (Mode::Install, 2) => ("Instalar", self.can_install()),
            (Mode::Install, _) => ("Finalizar", true),
            (Mode::Uninstall, 0) => ("Desinstalar", true),
            (Mode::Uninstall, _) => ("Cerrar", true),
        }
    }

    fn can_install(&self) -> bool {
        self.checks.as_deref().is_some_and(system::can_install) && payload::live_exe().is_some() && !self.blocked_by_running
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        let (_, enabled) = self.primary(cx);
        if !enabled {
            return;
        }
        match (self.mode, self.step) {
            (Mode::Install, 0) => self.goto(1, cx),
            (Mode::Install, 1) => self.goto(2, cx),
            (Mode::Install, 2) => {
                self.install_dir = self.dir(cx);
                self.step = 3;
                self.start_job(cx);
            }
            (Mode::Uninstall, 0) => {
                self.step = 3;
                self.start_job(cx);
            }
            (_, 3) if self.error.is_some() => self.start_job(cx),
            (Mode::Install, 3) => self.goto(4, cx),
            (Mode::Install, _) => {
                if self.launch {
                    if let Err(e) = install::launch_live(&self.install_dir) {
                        self.error = Some(format!("No se pudo abrir Live: {e}"));
                        cx.notify();
                        return;
                    }
                }
                if self.readme {
                    cx.open_url(install::RELEASE_NOTES_URL);
                }
                cx.quit();
            }
            (Mode::Uninstall, _) => {
                install::schedule_dir_removal(&self.install_dir);
                cx.quit();
            }
        }
    }

    // ---------------------------------------------------------------- pieces

    fn title_bar(&self) -> TitleBar {
        let title = match self.mode {
            Mode::Install => format!("Instalar Live {VERSION}"),
            Mode::Uninstall => format!("Desinstalar Live {VERSION}"),
        };
        let left = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .text_size(px(13.))
            .text_color(rgb(SECONDARY))
            .child(img(self.logo.clone()).w(px(18.)).h(px(18.)))
            .child(title);
        let controls = div()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .pr(px(8.))
            .child(window_button("setup-min", "minus", WindowControlArea::Min, false))
            .child(window_button("setup-close", "x", WindowControlArea::Close, true));
        TitleBar::new()
            .window_controls(false)
            .h(px(40.))
            .pl(px(16.))
            .bg(rgb(TITLEBAR_BG))
            .border_color(rgb(SEPARATOR))
            .child(left)
            .child(controls)
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let brand = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(img(self.logo.clone()).w(px(40.)).h(px(40.)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child("LIVE"))
                    .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child("Estudio de streaming")),
            );
        let mut list = div().flex().flex_col().gap(px(4.));
        if self.mode == Mode::Install {
            for (i, label) in STEPS.iter().enumerate() {
                let (done, cur) = (i < self.step, i == self.step);
                let dot = div()
                    .w(px(22.))
                    .h(px(22.))
                    .flex_shrink_0()
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .map_dot(cur, done)
                    .child(if done { "✓".to_string() } else { (i + 1).to_string() });
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .text_size(px(14.))
                    .text_color(rgb(if cur { 0xF4F4F6 } else if done { 0xC4C6CC } else { DIM }));
                if cur {
                    row = row.bg(rgb(NEUTRAL_BG)).font_weight(FontWeight::SEMIBOLD);
                }
                list = list.child(row.child(dot).child(*label));
            }
        } else {
            list = list.child(div().px(px(10.)).py(px(8.)).text_size(px(14.)).text_color(rgb(0xF4F4F6)).child("Desinstalación"));
        }
        let footer = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(rgb(DIM))
            .child(div().font_family(fonts::MONO).child(format!("v{VERSION} · Windows x64")))
            .child(
                div()
                    .id("setup-repo")
                    .cursor_pointer()
                    .text_color(rgb(ACCENT_TEXT))
                    .hover(|s| s.text_color(rgb(0xFF8A8E)))
                    .child("github.com/JvilleDev/live")
                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(install::REPO_URL))),
            );
        div()
            .w(px(232.))
            .h_full()
            .flex_shrink_0()
            .px(px(20.))
            .py(px(28.))
            .bg(rgb(SIDEBAR_BG))
            .border_r_1()
            .border_color(rgb(SEPARATOR))
            .flex()
            .flex_col()
            .justify_between()
            .child(div().flex().flex_col().gap(px(28.)).child(brand).child(list))
            .child(footer)
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let (label, enabled) = self.primary(cx);
        let busy = self.running;
        let mut left = div();
        if self.step != 4 {
            let mut b = button("setup-cancel", "Cancelar", Kind::Ghost, !busy);
            if !busy {
                b = b.on_click(cx.listener(|_, _, _, cx| cx.quit()));
            }
            left = left.child(b);
        }
        let mut right = div().flex().gap(px(10.));
        if self.mode == Mode::Install && (self.step == 1 || self.step == 2) {
            right = right.child(
                button("setup-back", "Atrás", Kind::Secondary, true).on_click(cx.listener(|this, _, _, cx| {
                    let to = this.step - 1;
                    this.goto(to, cx);
                })),
            );
        }
        let mut primary = button("setup-next", label, Kind::Primary, enabled);
        if enabled {
            primary = primary.on_click(cx.listener(|this, _, _, cx| this.next(cx)));
        }
        right = right.child(primary);
        div()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(40.))
            .pt(px(18.))
            .pb(px(22.))
            .child(left)
            .child(right)
    }

    fn welcome(&self) -> Div {
        let card = |title: &'static str, text: &'static str| {
            div()
                .flex_1()
                .min_w(px(0.))
                .p(px(14.))
                .rounded(px(10.))
                .bg(rgb(CARD_BG))
                .border_1()
                .border_color(rgb(CARD_BORDER))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_size(px(12.)).line_height(relative(1.45)).text_color(rgb(0xA4A6AD)).child(text))
        };
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(eyebrow("Bienvenida"))
            .child(
                div()
                    .text_size(px(30.))
                    .line_height(relative(1.15))
                    .font_weight(FontWeight::BOLD)
                    .child("Transmite tus partidas desde la GPU, sin hooks ni inyección."),
            )
            .child(
                div()
                    .max_w(px(470.))
                    .text_size(px(15.))
                    .line_height(relative(1.55))
                    .text_color(rgb(SECONDARY))
                    .child("Live es un estudio de streaming nativo para Windows, escrito en Rust. Captura con Windows Graphics Capture, compone en D3D11 y codifica en H.264 por GPU o CPU para emitir en Twitch."),
            )
            .child(
                div()
                    .mt(px(4.))
                    .flex()
                    .gap(px(12.))
                    .child(card("Seguro con anti-cheat", "Solo captura de ventana de Windows."))
                    .child(card("Importa de OBS", "Escenas, perfiles y widgets web."))
                    .child(card("Control por agente", "Servidor MCP local, solo loopback.")),
            );
        if payload::live_exe().is_none() {
            col = col.child(notice(
                "Este instalador se compiló sin live.exe (LIVE_SETUP_PAYLOAD); no puede instalar.",
                WARN,
                WARN_BG,
            ));
        }
        col
    }

    fn location(&self, cx: &mut Context<Self>) -> Div {
        let mb = payload::install_size_bytes() as f64 / 1_048_576.0;
        let field = div()
            .flex_1()
            .min_w(px(0.))
            .h(px(40.))
            .px(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(INPUT_BORDER))
            .bg(rgb(INPUT_BG))
            .flex()
            .items_center()
            .font_family(fonts::MONO)
            .text_size(px(13.))
            .child(Input::new(&self.dir_input).appearance(false).bordered(false).w_full());
        let browse = button("setup-browse", "Examinar…", Kind::Secondary, true)
            .h(px(40.))
            .px(px(16.))
            .font_weight(FontWeight::NORMAL)
            .on_click(cx.listener(|this, _, _, cx| this.browse(cx)));
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(eyebrow("Ubicación y opciones"))
            .child(heading2("¿Dónde instalamos Live?"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(rgb(SECONDARY))
                            .child("Carpeta de instalación (solo para tu usuario, no requiere administrador)"),
                    )
                    .child(div().flex().gap(px(8.)).child(field).child(browse))
                    .child(div().text_size(px(12.)).text_color(rgb(DIM)).child(format!("Espacio necesario: {mb:.1} MB"))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        check_row("opt-desktop", self.desktop, "Crear acceso directo en el escritorio", "Abre live.exe con un doble clic.")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.desktop = !this.desktop;
                                cx.notify();
                            })),
                    )
                    .child(
                        check_row("opt-start", self.start_menu, "Añadir al menú Inicio", "Incluye el desinstalador.").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.start_menu = !this.start_menu;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        check_row(
                            "opt-mcp",
                            self.mcp,
                            "Acceso «Conectar con Claude Code»",
                            "Registra el servidor MCP de Live (127.0.0.1:47800) con Live abierto.",
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mcp = !this.mcp;
                            cx.notify();
                        })),
                    ),
            )
    }

    fn requirements(&self) -> Div {
        let mut list = div().flex().flex_col().rounded(px(10.)).border_1().border_color(rgb(CARD_BORDER)).overflow_hidden();
        match &self.checks {
            None => {
                list = list.child(
                    div()
                        .px(px(16.))
                        .py(px(13.))
                        .bg(rgb(0x1F2024))
                        .text_size(px(14.))
                        .text_color(rgb(MUTED))
                        .child("Comprobando…"),
                );
            }
            Some(checks) => {
                for c in checks {
                    let ok = c.status == system::Status::Ok;
                    let (fg, bg) = if ok {
                        (OK, OK_BG)
                    } else if c.requirement == system::Requirement::Required {
                        (ACCENT_TEXT, DANGER_BG)
                    } else {
                        (WARN, WARN_BG)
                    };
                    let kind = match c.requirement {
                        system::Requirement::Required => "Obligatorio",
                        system::Requirement::Recommended => "Recomendado",
                        system::Requirement::Optional => "Opcional",
                    };
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.))
                            .px(px(16.))
                            .py(px(13.))
                            .bg(rgb(0x1F2024))
                            .border_b_1()
                            .border_color(rgb(SEPARATOR))
                            .child(
                                div()
                                    .w(px(28.))
                                    .h(px(28.))
                                    .flex_shrink_0()
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(rgb(bg))
                                    .text_color(rgb(fg))
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(if ok { "✓" } else { "!" }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(div().text_size(px(14.)).child(c.label))
                                    .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(c.hint.clone())),
                            )
                            .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rgb(SECONDARY)).child(kind)),
                    );
                }
            }
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(eyebrow("Requisitos"))
            .child(heading2("Comprobando tu equipo"))
            .child(list)
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(relative(1.5))
                    .text_color(rgb(MUTED))
                    .child("Sin FFmpeg puedes instalar igual; las fuentes de video, cámara y playlist quedarán desactivadas hasta que lo añadas al PATH o definas LIVE_FFMPEG_DIR."),
            );
        if let Some(checks) = &self.checks {
            if !system::can_install(checks) {
                col = col.child(notice("Falta un requisito obligatorio: no se puede instalar en este equipo.", ACCENT_TEXT, DANGER_BG));
            }
            if self.blocked_by_running {
                col = col.child(notice("Live está abierto en esa carpeta. Ciérralo para continuar.", WARN, WARN_BG));
            }
            if payload::live_exe().is_none() {
                col = col.child(notice("Este instalador se compiló sin live.exe (LIVE_SETUP_PAYLOAD); no puede instalar.", WARN, WARN_BG));
            }
        }
        col
    }

    fn progress_view(&self) -> Div {
        let installing = self.mode == Mode::Install;
        let tasks = self.tasks();
        let (eyebrow_text, title) = match (installing, self.error.is_some(), self.finished) {
            (true, true, _) => ("Instalando", "La instalación falló"),
            (true, false, true) => ("Instalando", "Instalación completada"),
            (true, false, false) => ("Instalando", "Instalando Live…"),
            (false, true, _) => ("Desinstalando", "La desinstalación falló"),
            (false, false, true) => ("Desinstalando", "Desinstalación completada"),
            (false, false, false) => ("Desinstalando", "Desinstalando Live…"),
        };
        let current = if self.finished { "Hecho" } else { tasks.get(self.task).copied().unwrap_or("") };
        let pct = (self.progress * 100.0).round() as u32;
        let bar = div().h(px(8.)).rounded(px(4.)).bg(rgb(SEPARATOR)).overflow_hidden().child(
            div().h_full().w(relative(self.progress)).rounded(px(4.)).bg(rgb(ACCENT)),
        );
        let mut list = div().flex().flex_col().gap(px(10.));
        for (i, label) in tasks.iter().enumerate() {
            let done = self.finished || i < self.task;
            let cur = !self.finished && i == self.task;
            let mut dot = div().w(px(10.)).h(px(10.)).flex_shrink_0().rounded_full();
            dot = if done {
                dot.bg(rgb(OK))
            } else if cur {
                dot.bg(rgb(ACCENT))
            } else {
                dot.border_1().border_color(rgb(0x4A4B52))
            };
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(px(14.))
                    .text_color(rgb(if cur { 0xF4F4F6 } else if done { SECONDARY } else { DIM }))
                    .child(dot)
                    .child(*label),
            );
        }
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(20.))
            .child(eyebrow(eyebrow_text))
            .child(heading2(title))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(bar)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .font_family(fonts::MONO)
                            .text_size(px(12.))
                            .text_color(rgb(MUTED))
                            .child(current)
                            .child(format!("{pct}%")),
                    ),
            )
            .child(list);
        if let Some(e) = &self.error {
            col = col.child(notice(e.clone(), ACCENT_TEXT, DANGER_BG));
        }
        col
    }

    fn done(&self, cx: &mut Context<Self>) -> Div {
        let badge = div()
            .w(px(56.))
            .h(px(56.))
            .rounded(px(16.))
            .bg(rgb(OK_BG))
            .border_1()
            .border_color(rgb(OK_BORDER))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(OK))
            .child(gpui_kit::component::Icon::default().path(SharedString::from("icons/check.svg")).size(px(28.)));
        let mut col = div().flex().flex_col().gap(px(18.)).child(badge);
        match self.mode {
            Mode::Install => {
                col = col
                    .child(div().text_size(px(28.)).font_weight(FontWeight::BOLD).child("Live está listo"))
                    .child(
                        div()
                            .max_w(px(460.))
                            .text_size(px(15.))
                            .line_height(relative(1.55))
                            .text_color(rgb(SECONDARY))
                            .child("Tu configuración se guarda en %APPDATA%\\Live y las grabaciones en Videos\\Live. Puedes importar tus escenas de OBS desde el panel Escenas."),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                check_row("fin-launch", self.launch, "Abrir Live ahora", "Empieza con el espacio de trabajo por defecto.")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.launch = !this.launch;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                check_row(
                                    "fin-readme",
                                    self.readme,
                                    "Ver las notas de la versión en GitHub",
                                    "Qué funciona y qué falta en esta versión.",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.readme = !this.readme;
                                    cx.notify();
                                })),
                            ),
                    );
                if let Some(e) = &self.error {
                    col = col.child(notice(e.clone(), ACCENT_TEXT, DANGER_BG));
                }
            }
            Mode::Uninstall => {
                col = col.child(div().text_size(px(28.)).font_weight(FontWeight::BOLD).child("Live se desinstaló")).child(
                    div()
                        .max_w(px(460.))
                        .text_size(px(15.))
                        .line_height(relative(1.55))
                        .text_color(rgb(SECONDARY))
                        .child("Los archivos de la carpeta de instalación se borrarán al cerrar este programa."),
                );
            }
        }
        col
    }

    fn confirm_uninstall(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(eyebrow("Desinstalar"))
            .child(heading2("Desinstalar Live"))
            .child(
                div()
                    .max_w(px(470.))
                    .text_size(px(15.))
                    .line_height(relative(1.55))
                    .text_color(rgb(SECONDARY))
                    .child("Se quitarán Live, sus accesos directos y su registro en Windows de:"),
            )
            .child(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(INPUT_BORDER))
                    .bg(rgb(INPUT_BG))
                    .font_family(fonts::MONO)
                    .text_size(px(13.))
                    .child(self.install_dir.display().to_string()),
            )
            .child(
                check_row(
                    "un-data",
                    self.remove_data,
                    "Borrar también mi configuración (%APPDATA%\\Live)",
                    "Escenas, perfiles y ajustes. Las grabaciones de Videos\\Live no se tocan.",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.remove_data = !this.remove_data;
                    cx.notify();
                })),
            )
    }
}

impl Render for Installer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(p) = self.pending_dir.take() {
            self.dir_input.update(cx, |s, cx| s.set_value(p, window, cx));
        }
        let content: AnyElement = match (self.mode, self.step) {
            (Mode::Install, 0) => self.welcome().into_any_element(),
            (Mode::Install, 1) => self.location(cx).into_any_element(),
            (Mode::Install, 2) => self.requirements().into_any_element(),
            (Mode::Uninstall, 0) => self.confirm_uninstall(cx).into_any_element(),
            (_, 3) => self.progress_view().into_any_element(),
            _ => self.done(cx).into_any_element(),
        };
        let main = div()
            .flex_1()
            .min_w(px(0.))
            .flex()
            .flex_col()
            .child(div().id("setup-content").flex_1().min_h(px(0.)).px(px(40.)).pt(px(36.)).overflow_y_scroll().child(content))
            .child(self.footer(cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(fonts::TEXT)
            .text_color(rgb(TEXT))
            .bg(rgb(WINDOW_BG))
            .border_1()
            .border_color(rgb(WINDOW_BORDER))
            .child(self.title_bar())
            .child(div().flex_1().min_h(px(0.)).flex().child(self.sidebar(cx)).child(main))
    }
}

// ---------------------------------------------------------------- free helpers

trait DotStyle {
    fn map_dot(self, current: bool, done: bool) -> Self;
}

impl DotStyle for Div {
    /// The numbered circle of a step: current, done or upcoming.
    fn map_dot(self, current: bool, done: bool) -> Self {
        if current {
            self.bg(rgb(PRIMARY)).text_color(rgb(0xFFFFFF))
        } else if done {
            self.bg(rgb(DANGER_BG)).text_color(rgb(ACCENT_TEXT))
        } else {
            self.border_1().border_color(rgb(INPUT_BORDER)).text_color(rgb(DIM))
        }
    }
}

fn eyebrow(text: &str) -> Div {
    div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(ACCENT_TEXT)).child(text.to_uppercase())
}

fn heading2(text: impl Into<SharedString>) -> Div {
    div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(text.into())
}

fn notice(text: impl Into<SharedString>, fg: u32, bg: u32) -> Div {
    div().px(px(14.)).py(px(10.)).rounded(px(8.)).bg(rgb(bg)).text_color(rgb(fg)).text_size(px(13.)).line_height(relative(1.45)).child(text.into())
}

#[derive(Clone, Copy)]
enum Kind {
    Primary,
    Secondary,
    Ghost,
}

/// A button; attach `on_click` only when `enabled`.
fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind, enabled: bool) -> Stateful<Div> {
    let b = div()
        .id(id)
        .h(px(44.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .text_size(px(14.));
    let b = match (kind, enabled) {
        (Kind::Primary, true) => b
            .min_w(px(120.))
            .px(px(22.))
            .font_weight(FontWeight::SEMIBOLD)
            .bg(rgb(PRIMARY))
            .text_color(rgb(0xFFFFFF))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(PRIMARY_HOVER))),
        (Kind::Primary, false) => b.min_w(px(120.)).px(px(22.)).font_weight(FontWeight::SEMIBOLD).bg(rgb(DISABLED_BG)).text_color(rgb(DIM)),
        (Kind::Secondary, _) => b
            .px(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .border_1()
            .border_color(rgb(INPUT_BORDER))
            .bg(rgb(NEUTRAL_BG))
            .text_color(rgb(TEXT))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x2E2F35))),
        (Kind::Ghost, true) => b.px(px(16.)).text_color(rgb(SECONDARY)).cursor_pointer().hover(|s| s.text_color(rgb(TEXT))),
        (Kind::Ghost, false) => b.px(px(16.)).text_color(rgb(0x5E6068)),
    };
    b.child(label.into())
}

/// A hand-drawn checkbox with a label and a hint; the whole row is the click target.
fn check_row(id: &'static str, on: bool, label: &'static str, hint: &'static str) -> Stateful<Div> {
    let mut boxed = div().w(px(18.)).h(px(18.)).mt(px(2.)).flex_shrink_0().rounded(px(4.)).flex().items_center().justify_center();
    boxed = if on {
        boxed
            .bg(rgb(ACCENT))
            .text_color(rgb(0xFFFFFF))
            .child(gpui_kit::component::Icon::default().path(SharedString::from("icons/check.svg")).size(px(13.)))
    } else {
        boxed.border_1().border_color(rgb(0x4A4B52))
    };
    div()
        .id(id)
        .flex()
        .items_start()
        .gap(px(12.))
        .py(px(10.))
        .border_t_1()
        .border_color(rgb(SEPARATOR))
        .cursor_pointer()
        .child(boxed)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().text_size(px(14.)).child(label))
                .child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(hint)),
        )
}

/// Minimize or close; Windows acts on them from the area they declare.
fn window_button(id: &'static str, glyph: &'static str, area: WindowControlArea, closes: bool) -> impl IntoElement {
    let hover = if closes { 0xC42B1C } else { 0x2A2B30 };
    div()
        .id(id)
        .w(px(40.))
        .h(px(32.))
        .flex_shrink_0()
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(MUTED))
        .hover(move |s| s.bg(rgb(hover)).text_color(rgb(0xFFFFFF)))
        // The bar behind drags the window.
        .occlude()
        .window_control_area(area)
        .child(gpui_kit::component::Icon::default().path(SharedString::from(format!("icons/{glyph}.svg"))).size(px(14.)))
}
