use crate::components::{Help as _, AMBER,LINE, TEXT, chip, icon, muted_text};
use gpui_kit::{
    App, Context, Div, Entity, MouseButton, PathBuilder, Window, canvas, div, point, prelude::*,
    px, rgb,
};
use live_engine::{Engine, StreamState};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

const REPO: &str = "JvilleDev/live";
const INSTALLER: &str = "live-setup-windows-x64.exe";
const MAX_SIZE: u64 = 1024 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Clone)]
struct Update {
    version: Version,
    size: u64,
    sha256: String,
}

enum State {
    Checking,
    Current,
    Available(Update),
    Downloading(Update, Arc<AtomicU64>),
    Ready(Update, PathBuf),
    Installing,
    Failed(String),
}

pub(crate) struct Updates {
    engine: Arc<Engine>,
    state: State,
    error: Option<String>,
}

impl Updates {
    pub fn new(engine: Arc<Engine>, cx: &mut Context<Self>) -> Self {
        std::thread::spawn(clean_cache);
        let mut this = Self {
            engine,
            state: State::Current,
            error: None,
        };
        this.check(cx);
        this
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.state, State::Current | State::Failed(_)) {
            return;
        }
        self.state = State::Checking;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { latest() }).await;
            let _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(Some(update)) => State::Available(update),
                    Ok(None) => State::Current,
                    Err(error) => State::Failed(error),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn download(&mut self, update: Update, cx: &mut Context<Self>) {
        if !matches!(&self.state, State::Available(available) if available.version == update.version)
        {
            return;
        }
        let bytes = Arc::new(AtomicU64::new(0));
        self.state = State::Downloading(update.clone(), bytes.clone());
        self.error = None;
        let (send, receive) = mpsc::channel();
        let job = update.clone();
        std::thread::spawn(move || {
            let _ = send.send(download(&job, &bytes));
        });
        cx.spawn(async move |this, cx| {
            loop {
                let result = match receive.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Empty) => None,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Some(Err("The download was interrupted.".into()))
                    }
                };
                let done = result.is_some();
                let update = update.clone();
                if this
                    .update(cx, move |this, cx| {
                        if let Some(result) = result {
                            this.state = match result {
                                Ok(path) => State::Ready(update, path),
                                Err(error) => {
                                    this.error = Some(error);
                                    State::Available(update)
                                }
                            };
                        }
                        cx.notify();
                    })
                    .is_err()
                    || done
                {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        })
        .detach();
        cx.notify();
    }

    fn outputting(&self) -> bool {
        let snapshot = self.engine.snapshot();
        snapshot.recording.is_some()
            || matches!(
                snapshot.stream,
                StreamState::Live | StreamState::Connecting | StreamState::Reconnecting
            )
    }

    fn install(&mut self, update: Update, path: PathBuf, cx: &mut Context<Self>) {
        if !matches!(&self.state, State::Ready(_, ready) if *ready == path) {
            return;
        }
        if self.outputting() {
            self.error = Some("Stop streaming and recording before updating.".into());
            cx.notify();
            return;
        }
        self.error = None;
        self.state = State::Installing;
        let check_path = path.clone();
        let check_update = update.clone();
        cx.spawn(async move |this, cx| {
            let verified = cx
                .background_executor()
                .spawn(async move {
                    let result = (|| -> std::io::Result<bool> {
                        let file = File::open(&check_path)?;
                        let mut digest = Sha256::new();
                        let bytes =
                            std::io::copy(&mut file.take(check_update.size + 1), &mut digest)?;
                        Ok(bytes == check_update.size
                            && format!("{:x}", digest.finalize()) == check_update.sha256)
                    })();
                    if !matches!(result, Ok(true)) {
                        let _ = fs::remove_file(check_path);
                    }
                    matches!(result, Ok(true))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !verified {
                    this.state = State::Available(update);
                    this.error = Some(
                        "The installer changed after download. Download it again.".into(),
                    );
                } else if this.outputting() {
                    this.state = State::Ready(update, path);
                    this.error =
                        Some("Stop streaming and recording before updating.".into());
                } else {
                    let result = std::env::current_exe().and_then(|exe| {
                        Command::new(&path)
                            .arg("--update")
                            .arg(exe)
                            .creation_flags(CREATE_NO_WINDOW)
                            .spawn()
                    });
                    match result {
                        Ok(_) => cx.quit(),
                        Err(error) => {
                            this.state = State::Ready(update, path);
                            this.error = Some(format!("Could not launch the installer: {error}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn controls(entity: &Entity<Self>, compact: bool, cx: &App) -> Option<Div> {
        let this = entity.read(cx);
        let row = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.))
            .whitespace_nowrap();
        let action = |id, label: String| {
            let button = chip(id, label);
            if compact {
                button
                    .occlude()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            } else {
                button
            }
        };
        let row = match &this.state {
            State::Checking if !compact => row.child(muted_text("Checking for updates…")),
            State::Installing => row.child(muted_text("Preparing to install…")),
            State::Current | State::Failed(_) if !compact => {
                let target = entity.clone();
                let label = if matches!(this.state, State::Failed(_)) {
                    "Check Again"
                } else {
                    "Check for Updates"
                };
                row.child(
                    action("update-check", label.into())
                        .on_click(move |_, _, cx| target.update(cx, |this, cx| this.check(cx))),
                )
            }
            State::Available(update) => {
                let target = entity.clone();
                let update = update.clone();
                let label = if compact {
                    "Update Available".into()
                } else {
                    format!("Download v{}", update.version)
                };
                let tip = format!("Download Live v{}. Nothing is installed yet", update.version);
                row.child(
                    action("update-download", label)
                        .child(icon("download"))
                        .help(tip)
                        .on_click(move |_, _, cx| {
                            target.update(cx, |this, cx| this.download(update.clone(), cx))
                        }),
                )
            }
            State::Downloading(update, bytes) => {
                let progress = (bytes.load(Ordering::Relaxed) as f32 / update.size as f32).min(1.0);
                row.child(progress_ring(progress))
                    .child(format!("{:.0}%", progress * 100.0))
            }
            State::Ready(update, path) => {
                let target = entity.clone();
                let update = update.clone();
                let path = path.clone();
                let label = if compact {
                    "Install".into()
                } else {
                    format!("Install v{}", update.version)
                };
                let tip = format!("Close Live and install v{}", update.version);
                row.child(
                    action("update-install", label)
                        .child(icon("circle-arrow-up"))
                        .help(tip)
                        .on_click(move |_, _, cx| {
                            target.update(cx, |this, cx| {
                                this.install(update.clone(), path.clone(), cx)
                            })
                        }),
                )
            }
            _ => return None,
        };
        let error = this.error.as_deref().or(match &this.state {
            State::Failed(error) => Some(error.as_str()),
            _ => None,
        });
        if let Some(error) = error {
            if compact {
                return Some(row.child(icon("triangle-alert").text_color(rgb(AMBER))));
            }
            return Some(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(4.))
                    .child(row)
                    .child(div().w_full().text_right().whitespace_normal().text_color(rgb(AMBER)).child(error.to_owned())),
            );
        }
        Some(row)
    }
}

fn progress_ring(progress: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, _| {
            let center = bounds.center();
            for (fraction, color) in [(1.0, LINE), (progress, TEXT)] {
                let steps = (fraction * 48.0).ceil() as u32;
                if steps == 0 {
                    continue;
                }
                let mut arc = PathBuilder::stroke(px(2.));
                for i in 0..=steps {
                    let angle = std::f32::consts::TAU * fraction * i as f32 / steps as f32;
                    let at = point(
                        center.x + px(7. * angle.sin()),
                        center.y - px(7. * angle.cos()),
                    );
                    if i == 0 {
                        arc.move_to(at);
                    } else {
                        arc.line_to(at);
                    }
                }
                if let Ok(path) = arc.build() {
                    window.paint_path(path, rgb(color));
                }
            }
        },
    )
    .size(px(18.))
}

fn agent(timeout: Duration) -> Result<ureq::Agent, String> {
    let tls = native_tls::TlsConnector::new().map_err(|error| error.to_string())?;
    Ok(ureq::AgentBuilder::new()
        .tls_connector(Arc::new(tls))
        .timeout(timeout)
        .timeout_connect(Duration::from_secs(10))
        .user_agent(concat!("Live/", env!("CARGO_PKG_VERSION")))
        .build())
}

fn latest() -> Result<Option<Update>, String> {
    let response = agent(Duration::from_secs(15))?
        .get(&format!(
            "https://api.github.com/repos/{REPO}/releases/latest"
        ))
        .set("Accept", "application/vnd.github+json")
        .call();
    let release: Release = match response {
        Ok(response) => response
            .into_json()
            .map_err(|_| "GitHub returned unreadable release data.")?,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        // GitHub allows each address 60 anonymous requests an hour.
        Err(ureq::Error::Status(403 | 429, response)) => {
            let wait = response
                .header("x-ratelimit-reset")
                .and_then(|reset| reset.parse::<u64>().ok())
                .zip(SystemTime::now().duration_since(UNIX_EPOCH).ok())
                .map_or(60, |(reset, now)| reset.saturating_sub(now.as_secs()).div_ceil(60).max(1));
            return Err(format!("GitHub is limiting update checks from your network. Try again in {wait} min."));
        }
        Err(error) => return Err(format!("Could not check for updates: {error}")),
    };
    let tag = release
        .tag_name
        .strip_prefix('v')
        .ok_or("The GitHub release tag must use the vX.Y.Z format.")?;
    let version =
        Version::parse(tag).map_err(|_| "The GitHub release version is invalid.")?;
    let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version");
    if !version.pre.is_empty() || !version.build.is_empty() || version <= current {
        return Ok(None);
    }
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == INSTALLER && (1..=MAX_SIZE).contains(&asset.size))
        .ok_or("The GitHub release is missing a valid Windows x64 installer.")?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("GitHub did not publish a SHA-256 checksum for the installer.")?;
    Ok(Some(Update {
        version,
        size: asset.size,
        sha256: sha256.to_ascii_lowercase(),
    }))
}

fn cache() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Live")
            .join("updates"),
    )
}

fn download(update: &Update, progress: &AtomicU64) -> Result<PathBuf, String> {
    let cache = cache().ok_or("Could not locate the local updates folder.")?;
    let id = Uuid::new_v4();
    let part = cache.join(format!("{id}.part"));
    let exe = cache.join(format!("{id}.exe"));
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir_all(&cache)?;
        let url = format!(
            "https://github.com/{REPO}/releases/download/v{}/{INSTALLER}",
            update.version
        );
        let mut reader = agent(Duration::from_secs(600))?
            .get(&url)
            .call()?
            .into_reader()
            .take(update.size + 1);
        let mut file = File::options().write(true).create_new(true).open(&part)?;
        let mut digest = Sha256::new();
        let mut bytes = 0;
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let len = reader.read(&mut buffer)?;
            if len == 0 {
                break;
            }
            bytes += len as u64;
            if bytes > update.size {
                return Err("The installer exceeds the published file size.".into());
            }
            file.write_all(&buffer[..len])?;
            digest.update(&buffer[..len]);
            progress.store(bytes, Ordering::Relaxed);
        }
        if bytes != update.size || format!("{:x}", digest.finalize()) != update.sha256 {
            return Err("The installer does not match the published SHA-256 checksum.".into());
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&part, &exe)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&part);
        return Err(format!("Could not download the update: {error}"));
    }
    Ok(exe)
}

fn clean_cache() {
    let Some(cache) = cache() else { return };
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--update-cleanup") {
        if let Some(id) = args.next().and_then(|id| Uuid::parse_str(&id).ok()) {
            let path = cache.join(format!("{id}.exe"));
            // Windows holds the updater executable open until its process finishes.
            for _ in 0..40 {
                match fs::remove_file(&path) {
                    Ok(()) => break,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(_) => std::thread::sleep(Duration::from_millis(250)),
                }
            }
        }
    }
    if let Ok(entries) = fs::read_dir(cache) {
        for entry in entries.flatten() {
            let path = entry.path();
            if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("part" | "exe")
            ) && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| Uuid::parse_str(stem).is_ok())
                && entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .ok()
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age >= Duration::from_secs(7 * 86400))
            {
                let _ = fs::remove_file(path);
            }
        }
    }
}
