use crate::{
    audio::{self, AudioShared},
    chat_commands::Responder,
    feed::{Feed, ProgramWatch},
    output::{self, Output, SessionSlot},
    snapshot::*,
    sources::Sources,
    stage::{self, Stage},
    studio::Studio,
    sysmetrics::ProcSampler,
    virtual_camera::Camera,
};
use live_audio::SAMPLE_RATE;
use live_capture::{D3dContext, enumerate_windows};
use live_core::{Metric, VideoOutputConfig};
use live_encoder::{EncodeError, EncoderSettings, VideoEncoder, aac::audio_specific_config};
use live_renderer::{Compositor, PreviewReader};
use crate::stream_log::{Sample, StreamReport, Tracker};
use live_stream::{ChatClient, Publisher, PublisherConfig, PublisherStats};
use live_twitch::{Login, Twitch};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{Receiver, Sender, TryRecvError, channel},
};
use std::time::{Duration, Instant};


/// 16:9 size of the preview picture for a chosen height.
fn preview_size(height: u32) -> (u32, u32) {
    let height = height.clamp(360, 1080);
    ((height * 16 / 9) & !1, height & !1)
}

/// Size of the pictures for remote viewers: as tall as the preview, in the canvas's shape.
fn remote_size(preview_height: u32, canvas: (u32, u32)) -> (u32, u32) {
    let height = preview_size(preview_height).1;
    (((height as u64 * canvas.0 as u64 / canvas.1 as u64) as u32).max(2) & !1, height)
}

/// Why a scene change is refused while the previous one is still on its way.
pub const TRANSITION_RUNNING: &str = "Wait for the transition to end.";

/// Whether going from `before` to `after` changes the scene on air, or sends one to it.
fn changes_air(before: &Studio, after: &Studio) -> bool {
    before.program_scene() != after.program_scene() || matches!((&before.program, &after.program), (Some(a), Some(b)) if a.take != b.take)
}

/// Apply a change the engine itself makes to the document.
fn edit_document(studio: &Mutex<Studio>, change: impl FnOnce(&mut Studio) -> Result<(), String>) {
    let mut current = studio.lock().unwrap();
    let mut next = current.clone();
    if change(&mut next).is_ok() {
        next.revision += 1;
        match next.save() {
            Ok(()) => *current = next,
            Err(e) => tracing::warn!("could not save the studio: {e}"),
        }
    }
}

/// What undo restores: the scenes, which one was active and which one was shown over all.
type Moment = (live_scene::SceneCollection, live_scene::SceneId, Option<live_scene::SceneId>);

#[derive(Default)]
struct History {
    undo: Vec<Moment>,
    redo: Vec<Moment>,
}

impl History {
    const DEPTH: usize = 50;

    fn remember(&mut self, studio: &Studio) {
        self.undo.push((studio.collection.clone(), studio.active_scene, studio.overlay_scene));
        if self.undo.len() > Self::DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Go back (or forward again) one step, if there is one for this collection.
    fn step(&mut self, studio: &mut Studio, forward: bool) -> bool {
        let (from, to) = if forward { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some((collection, active, overlay)) = from.pop() else { return false };
        to.push((studio.collection.clone(), studio.active_scene, studio.overlay_scene));
        // Stay on the scene being looked at, if it still exists.
        if !collection.scenes.iter().any(|s| s.id == studio.active_scene) {
            studio.active_scene = active;
        }
        let mut collection = collection;
        collection.keep_folds(&studio.collection);
        studio.collection = collection;
        studio.overlay_scene = overlay;
        true
    }
}

// Scene selection changes no sources or history. Stage the document on a
// worker and never replace a newer edit with an earlier selection.
fn save_selection(studio: &Mutex<Studio>) -> Result<(), String> {
    let copy = studio.lock().unwrap().clone();
    let (tmp, path) = copy.stage_save("studio.selection.tmp")?;
    let current = studio.lock().unwrap();
    if current.revision == copy.revision {
        std::fs::rename(tmp, path).map_err(|e| e.to_string())
    } else {
        drop(current);
        let _ = std::fs::remove_file(tmp);
        Ok(())
    }
}

pub struct Engine {
    save_scene: Option<std::sync::mpsc::SyncSender<()>>,
    scene_writer: Option<std::thread::JoinHandle<()>>,
    history: Mutex<History>,
    hotkey_failures: Mutex<Vec<String>>,
    studio: Arc<Mutex<Studio>>,
    twitch: Arc<Twitch>,
    accounts: Arc<crate::platforms::Accounts>,
    discord: Arc<live_discord::Discord>,
    tiktok: Arc<crate::tiktok::TikTok>,
    tts: Arc<crate::tts::Tts>,
    tx: Sender<Command>,
    feed: Arc<Feed>,
    snap: Arc<Mutex<Snapshot>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    pub fn start() -> Self {
        let (tx, rx) = channel();
        let snap = Arc::new(Mutex::new(Snapshot::default()));
        let s2 = snap.clone();
        let studio = Arc::new(Mutex::new(Studio::load()));
        let st2 = studio.clone();
        let twitch = Arc::new(Twitch::start(Arc::new(crate::secrets::SessionStore)));
        let tw2 = twitch.clone();
        let discord = Arc::new(live_discord::Discord::start(Arc::new(crate::secrets::DiscordStore)));
        let dc2 = discord.clone();
        let feed = Arc::new(Feed::default());
        let fd2 = feed.clone();
        let accounts = Arc::new(crate::platforms::Accounts::start());
        let ac2 = accounts.clone();
        let tiktok = Arc::new(crate::tiktok::TikTok::start(crate::studio::config_dir().unwrap_or_else(std::env::temp_dir).join("tiktok-browser")));
        let tk2 = tiktok.clone();
        let audio = Arc::new(AudioShared::default());
        let tts = crate::tts::Tts::start(audio.clone());
        let tts2 = tts.clone();
        let thread = std::thread::Builder::new()
            .name("live-engine".into())
            .spawn(move || run(rx, s2, st2, tw2, dc2, fd2, ac2, tk2, tts2, audio))
            .expect("spawn engine thread");
        let (save_scene, requests) = std::sync::mpsc::sync_channel(1);
        let (document, status) = (studio.clone(), snap.clone());
        let scene_writer = std::thread::Builder::new().name("live-scene-save".into()).spawn(move || {
            while requests.recv().is_ok() {
                let error = save_selection(&document).err();
                status.lock().unwrap().scene_save_error = error;
            }
        }).expect("spawn scene writer");
        Self { save_scene: Some(save_scene), scene_writer: Some(scene_writer), history: Mutex::default(), hotkey_failures: Mutex::default(), studio, twitch, accounts, discord, tiktok, tts, tx, feed, snap, thread: Some(thread) }
    }

    /// The connection to the Discord app on this PC.
    pub fn discord(&self) -> &live_discord::Discord {
        &self.discord
    }

    /// The Kick, YouTube and Restream accounts.
    pub fn accounts(&self) -> &crate::platforms::Accounts {
        &self.accounts
    }

    /// The TikTok sign-in that reads its LIVE chat and viewers.
    pub fn tts(&self) -> &crate::tts::Tts {
        &self.tts
    }

    pub fn tiktok(&self) -> &crate::tiktok::TikTok {
        &self.tiktok
    }

    /// The Twitch account connection.
    pub fn twitch(&self) -> &Twitch {
        &self.twitch
    }

    /// Whether there is anywhere to stream to.
    pub fn has_destination(&self) -> bool {
        let studio = self.studio.lock().unwrap();
        (!studio.twitch_off && matches!(self.twitch.state().login, Login::SignedIn(_))) || studio.available_destinations().any(|d| d.enabled)
    }

    /// Whether the connected account gives this destination its stream key.
    pub fn key_from_account(&self, studio: &Studio, id: uuid::Uuid) -> bool {
        let account = self.accounts.state(crate::Service::Restream);
        studio.account_destination() == Some(id) && matches!(account.link, crate::platforms::Link::Connected { .. }) && account.key_error.is_none()
    }

    /// Where to publish: Twitch's ingest for the signed-in account and every destination that is
    /// turned on. May wait on the network.
    pub fn stream_targets(&self) -> Result<Vec<Target>, String> {
        let studio = self.studio();
        let mut targets = Vec::new();
        if !studio.twitch_off && matches!(self.twitch.state().login, Login::SignedIn(_)) {
            let key = self.twitch.stream_key().map_err(|e| format!("Twitch: {e}"))?;
            targets.push(Target { name: "Twitch".into(), url: format!("{}/{key}", crate::secrets::TWITCH_INGEST) });
        }
        for d in studio.available_destinations().filter(|d| d.enabled) {
            let saved = crate::secrets::load_destination_key(d.id);
            let account = (studio.account_destination() == Some(d.id)).then(|| self.accounts.stream_key()).flatten();
            let key = match account {
                Some(Ok(key)) => key,
                // A typed key still works when the account does not give one.
                Some(Err(e)) => saved.ok_or_else(|| format!("{}: {e}", d.name))?,
                None => saved.ok_or_else(|| format!("{}: save its stream key first", d.name))?,
            };
            let url = d.publish_url(&key).map_err(|e| format!("{}: {e}", d.name))?;
            targets.push(Target { name: d.name.clone(), url });
        }
        if targets.is_empty() {
            return Err("connect Twitch or add a destination in Settings > Connections".into());
        }
        Ok(targets)
    }

    /// A copy of the current document (scenes, sources, settings).
    pub fn studio(&self) -> Studio {
        self.studio.lock().unwrap().clone()
    }

    /// Reject clicks during a transition, including ones before the next UI refresh.
    pub fn select_scene(&self, id: live_scene::SceneId) -> Result<bool, String> {
        let mut studio = self.studio.lock().unwrap();
        if studio.transitioning {
            return Ok(false);
        }
        if studio.active_scene == id {
            return Ok(true);
        }
        studio.set_active(id)?;
        if studio.program.is_none() {
            studio.transitioning = true;
        }
        studio.revision += 1;
        // A full channel means a save of the latest state is already scheduled.
        if let Some(writer) = &self.save_scene {
            if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = writer.try_send(()) {
                return Err("Could not save the selected scene.".into());
            }
        }
        Ok(true)
    }

    /// Apply a validated change to the document and persist it. Nothing changes if `f` fails.
    pub fn edit<T>(&self, f: impl FnOnce(&mut Studio) -> Result<T, String>) -> Result<T, String> {
        let mut cur = self.studio.lock().unwrap();
        let mut next = cur.clone();
        let out = f(&mut next)?;
        if changes_air(&cur, &next) {
            if cur.transitioning {
                return Err(TRANSITION_RUNNING.into());
            }
            // At once, so that a second change cannot slip in before the engine sees this one.
            next.transitioning = true;
        }
        next.revision += 1;
        next.save()?;
        // Folding a group alone leaves nothing to undo.
        let mut before = cur.collection.clone();
        before.keep_folds(&next.collection);
        if next.collection != before {
            let mut history = self.history.lock().unwrap();
            if next.collection.name == cur.collection.name {
                history.remember(&cur);
            } else {
                // Another collection: its past is not this one's.
                *history = History::default();
            }
        }
        *cur = next;
        Ok(out)
    }

    /// Undo the last change to scenes and sources, or redo it with `forward`.
    pub fn undo(&self, forward: bool) -> Result<(), String> {
        let mut current = self.studio.lock().unwrap();
        if self.history.lock().unwrap().step(&mut current, forward) {
            current.revision += 1;
            current.save()?;
        }
        Ok(())
    }

    /// Call before the first `drag_item` of a drag, so that it can be undone in one step.
    pub fn begin_drag(&self) {
        let current = self.studio.lock().unwrap();
        self.history.lock().unwrap().remember(&current);
    }

    /// Shortcuts that Windows refused, usually because another program has them.
    pub fn hotkey_failures(&self) -> Vec<String> {
        self.hotkey_failures.lock().unwrap().clone()
    }

    pub(crate) fn set_hotkey_failures(&self, failed: Vec<String>) {
        *self.hotkey_failures.lock().unwrap() = failed;
    }

    /// Place an item while it is being dragged: shown at once, written to disk by `save`.
    pub fn drag_item(&self, item: live_scene::ItemId, transform: live_scene::Transform) {
        let mut current = self.studio.lock().unwrap();
        if current.set_transform(item, transform).is_ok() {
            current.revision += 1;
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.studio.lock().unwrap().save()
    }

    /// Render the program output and return its pixels (blocks the caller, not the UI thread's job).
    pub fn screenshot(&self, max_width: u32) -> Result<crate::Screenshot, String> {
        let (reply, rx) = std::sync::mpsc::sync_channel(1);
        self.send(Command::Screenshot { max_width, reply });
        rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "engine did not answer".to_string())?
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }

    /// Watch what is on air, for somebody who is not looking at the window.
    pub fn watch_program(&self) -> ProgramWatch {
        self.feed.watch()
    }

    /// Number of the newest preview picture, cheap enough to poll between frames.
    pub fn preview_seq(&self) -> u64 {
        let snap = self.snap.lock().unwrap();
        snap.preview.iter().chain(&snap.program).map(|p| p.seq).max().unwrap_or(0)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snap.lock().unwrap().clone()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.save_scene.take();
        if let Some(writer) = self.scene_writer.take() {
            let _ = writer.join();
        }
        let _ = self.tx.send(Command::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Everybody watching, from whichever platforms tell.
pub fn audience(twitch: Option<u32>, tiktok: Option<u32>) -> Option<u32> {
    match (twitch, tiktok) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (a, b) => a.or(b),
    }
}

fn db(x: f32) -> Metric<f32> {
    Metric::Value((20.0 * x.max(1e-5).log10()).max(-96.0))
}

fn run(rx: Receiver<Command>, snap: Arc<Mutex<Snapshot>>, studio: Arc<Mutex<Studio>>, twitch: Arc<Twitch>, discord: Arc<live_discord::Discord>, feed: Arc<Feed>, accounts: Arc<crate::platforms::Accounts>, tiktok: Arc<crate::tiktok::TikTok>, tts: Arc<crate::tts::Tts>, audio: Arc<AudioShared>) {
    let mut cfg: VideoOutputConfig = studio.lock().unwrap().video.clone();
    let d3d = match D3dContext::new_preferring_nvidia() {
        Ok(d) => Arc::new(d),
        Err(e) => {
            snap.lock().unwrap().engine_error = Some(format!("D3D11: {e}"));
            return;
        }
    };
    let mut comp = match Compositor::new(&d3d.device, &d3d.context) {
        Ok(c) => c,
        Err(e) => {
            snap.lock().unwrap().engine_error = Some(format!("compositor: {e}"));
            return;
        }
    };
    let mut preview: Option<PreviewReader> = None;
    // The stream's picture inside the app, only needed while studio mode is on.
    let mut program_preview: Option<PreviewReader> = None;
    // Pictures for remote viewers: the program's reader and the edited scene's, the next time they
    // are due and their number.
    let mut remote: Option<PreviewReader> = None;
    let mut remote_edit: Option<PreviewReader> = None;
    let (mut remote_due, mut remote_seq) = (Instant::now(), 0u64);
    let codecs: Vec<String> = Vec::new();
    let windows = list_windows();
    {
        let mut s = snap.lock().unwrap();
        s.gpu_name = Some(d3d.gpu.name.clone());
        s.encoder_codecs = codecs;
        s.windows = windows;
    }

    let slot: SessionSlot = Arc::new(Mutex::new(None));
    let record_slot: SessionSlot = Arc::new(Mutex::new(None));
    let stop_audio = Arc::new(AtomicBool::new(false));
    let audio_thread = audio::start(audio.clone(), [slot.clone(), record_slot.clone()], stop_audio.clone());

    let mut sources = Sources::new(crate::studio::config_dir().unwrap_or_else(std::env::temp_dir).join("browser"), audio.clone());
    // `draft` is the document being edited, `doc` the same as the stream shows it.
    let mut draft: Studio = studio.lock().unwrap().clone();
    let mut doc = draft.on_air();
    let mut stage = Stage::new(doc.active_scene);
    // The edited scene of studio mode while it loads.
    let mut hold = stage::Hold::default();
    let mut dirty = true;
    let mut record_error: Option<String> = None;
    let mut conversions = output::Conversions::new();
    let mut chat: Option<ChatClient> = None;
    let mut chat_seen = u64::MAX;
    let mut chat_lines = Arc::new(Vec::new());
    let social = crate::social_chat::SocialChat::start(accounts);
    let mut social_seen = u64::MAX;
    let mut tiktok_seen = u64::MAX;
    let mut twitch_lines = Vec::new();
    let mut responder = Responder::default();
    let mut shots = Vec::new();
    let mut alerts_seen = 0u64;
    // Twitch's alerts and TikTok's together, numbered in order of arrival.
    let mut alerts: Vec<(u64, crate::twitch::Alert)> = Vec::new();
    let mut alerts_made = 0u64;
    let mut account: Option<String> = None;
    let mut enc: Option<VideoEncoder> = None;
    let mut record_enc: Option<VideoEncoder> = None;
    let mut camera: Option<Camera> = None;
    let mut camera_error: Option<String> = None;
    // Destinations still connecting, and the ones that could not.
    let mut pending: Vec<(String, Receiver<Result<Publisher, String>>)> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    // What stopped the whole stream.
    let mut stream_error: Option<String> = None;
    let mut dropped_enc = 0u64;
    let mut sampler = ProcSampler::new();
    let mut metrics = Metrics::default();
    // The stream going on, and the last one that ended.
    let mut streaming: Option<Tracker> = None;
    let mut last_stream: Option<StreamReport> = None;
    let mut last_ptrs: Vec<usize> = Vec::new();
    let mut preview_seq = 0u64;
    // The items as last drawn for the preview, whose pixels are read back one picture later.
    let mut drawn = Vec::new();
    let mut edited: Option<Instant> = None;
    // Whether the preview can be seen, and whether the GPU priority is raised.
    let (mut watched, mut boosted) = (true, false);

    // per-second counters
    let mut win_start = Instant::now();
    let (mut win_out, mut win_prev, mut win_cap0, mut win_bytes0) = (0u32, 0u32, 0u64, 0u64);
    let mut enc_ms_acc = (0.0f64, 0u32);
    let mut win_tick0 = 0u64;
    let mut last_snap = Instant::now();
    let mut next = Instant::now();
    let mut tick = 0u64;

    'outer: loop {
        // ---- commands
        while let Ok(c) = rx.try_recv() {
            match c {
                Command::Shutdown => break 'outer,
                Command::RefreshWindows => snap.lock().unwrap().windows = list_windows(),
                Command::Screenshot { max_width, reply } => shots.push((max_width, reply)),
                Command::StartStream { targets } => {
                    let streaming = slot.lock().unwrap().as_ref().is_some_and(|o| o.is_streaming());
                    if pending.is_empty() && !streaming && !targets.is_empty() {
                        failed.clear();
                        stream_error = None;
                        match ensure_encoder(&mut enc, &d3d, &cfg, &snap) {
                            Ok(reorder_delay) => {
                                for Target { name, url } in targets {
                                    let (ptx, prx) = channel();
                                    pending.push((name, prx));
                                    let pc = PublisherConfig {
                                        url,
                                        width: cfg.output_width,
                                        height: cfg.output_height,
                                        fps: cfg.fps,
                                        video_kbps: cfg.bitrate_kbps,
                                        audio_kbps: audio::STREAM_AUDIO_KBPS,
                                        sample_rate: SAMPLE_RATE,
                                        reorder_delay,
                                        audio_specific_config: audio_specific_config(SAMPLE_RATE, 2),
                                    };
                                    std::thread::spawn(move || {
                                        let _ = ptx.send(Publisher::start_delayed(pc, cfg.stream_delay_secs).map_err(|e| e.to_string()));
                                    });
                                }
                            }
                            Err(e) => stream_error = Some(e),
                        }
                    }
                }
                Command::StopStream => {
                    pending.clear();
                    failed.clear();
                    stream_error = None;
                    output::stop_stream(&slot, &mut enc);
                }
                Command::Countdown { source, action } => sources.control_countdown(source, action),
                Command::Media { source, action } => sources.control_media(source, action),
                Command::StartRecording => {
                    let recording = record_enc.is_some() || slot.lock().unwrap().as_ref().is_some_and(|o| o.recording().is_some());
                    if !recording {
                        let separate = cfg.separate_recording();
                        let (target, encoder, video) = match &separate {
                            Some(video) => (&record_slot, &mut record_enc, video),
                            None => (&slot, &mut enc, &cfg),
                        };
                        let size = (video.output_width, video.output_height);
                        record_error = ensure_encoder(encoder, &d3d, video, &snap)
                            .and_then(|_| Output::get_or_create(target, video.fps).start_recording(&doc.record_dir, size, audio_specific_config(SAMPLE_RATE, 2)))
                            .err();
                        if record_error.is_some() {
                            output::stop_recording(target, encoder, &mut conversions);
                        }
                    }
                }
                Command::StopRecording => {
                    if record_enc.is_some() {
                        output::stop_recording(&record_slot, &mut record_enc, &mut conversions);
                    } else {
                        output::stop_recording(&slot, &mut enc, &mut conversions);
                    }
                }
                Command::StartVirtualCamera => {
                    if camera.is_none() {
                        match Camera::start() {
                            Ok(started) => {
                                camera = Some(started);
                                camera_error = None;
                            }
                            Err(e) => {
                                tracing::warn!("virtual camera: {e}");
                                camera_error = Some(e);
                            }
                        }
                        dirty = true;
                    }
                }
                Command::StopVirtualCamera => {
                    camera = None;
                    camera_error = None;
                    comp.clear_caches();
                    dirty = true;
                }
            }
        }
        // ---- connection results
        let mut i = 0;
        while i < pending.len() {
            let result = match pending[i].1.try_recv() {
                Err(TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Err(TryRecvError::Disconnected) => Err("could not connect".to_string()),
                Ok(result) => result,
            };
            let (name, _) = pending.remove(i);
            // The encoder may have been dropped if a recording ended while connecting.
            match result.and_then(|p| ensure_encoder(&mut enc, &d3d, &cfg, &snap).map(|_| p)) {
                Ok(p) => {
                    let output = Output::get_or_create(&slot, cfg.fps);
                    if !output.is_streaming() {
                        dropped_enc = 0;
                    }
                    output.start_stream(name, p);
                }
                Err(e) => failed.push((name, e)),
            }
            if pending.is_empty() {
                output::release_encoder(&slot, &mut enc);
            }
        }
        for (target, encoder) in [(&slot, &mut enc), (&record_slot, &mut record_enc)] {
            let failure = target.lock().unwrap().as_ref().and_then(|o| o.record_failure());
            if let Some(e) = failure {
                record_error = Some(e);
                output::stop_recording(target, encoder, &mut conversions);
            }
        }
        let primary = slot.lock().unwrap().clone();
        let independent = record_slot.lock().unwrap().clone();
        let session = primary.as_ref().or(independent.as_ref());

        // ---- document
        {
            let st = studio.lock().unwrap();
            if st.revision != draft.revision {
                draft = st.clone();
                let previous = std::mem::replace(&mut doc, draft.on_air());
                if let Some(old) = previous.program {
                    let sent = match &doc.program {
                        Some(new) => new.take != old.take,
                        // Studio mode was turned off: what was held back goes out now, with a
                        // transition only if the scene on air changes (it was removed).
                        None => previous.active_scene != doc.active_scene,
                    };
                    if sent {
                        stage.send(previous.collection);
                    }
                }
                dirty = true;
                edited = Some(Instant::now());
            }
        }
        if session.is_none() && pending.is_empty() {
            cfg = doc.video.clone();
        }
        let canvas = (doc.video.canvas_width, doc.video.canvas_height);
        dirty |= stage.follow(&doc.collection, &sources, doc.active_scene, doc.transition,doc.current_custom().map(|c| &c.effect), &audio);
        {
            let mut st = studio.lock().unwrap();
            // Not while there is a change this thread has not read yet.
            if st.revision == draft.revision {
                st.transitioning = stage.busy(doc.active_scene);
            }
        }

        // ---- pacing: output fps while there is something to draw or stream, relaxed otherwise
        let frame_dt = Duration::from_nanos(1_000_000_000 / cfg.fps as u64);
        let active = !doc.active().items.is_empty() || !draft.active().items.is_empty() || session.is_some() || camera.is_some();
        let dt = if active { frame_dt } else { Duration::from_millis(33) };
        next += dt;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else if now - next > frame_dt * 5 {
            next = now;
        }
        tick += 1;

        // ---- sources on stage
        if dirty || tick % 30 == 0 {
            dirty = false;
            let mut wanted = stage.wanted(&doc.collection, doc.overlay_scene);
            sources.on_air = wanted.iter().map(|(id, _)| *id).collect();
            let mut sound = audio::plan(&doc, &sources.on_air);
            sound.call = camera.as_ref().and_then(|c| c.microphone.as_ref().ok()).map(|m| m.id.clone());
            audio.apply(&sound);
            tts.apply(doc.tts);
            // Web pages stay loaded while other scenes are on screen, so widgets keep their
            // connection and an alert is not lost by switching scenes. Avatars and images stay too:
            // loading their pictures during a scene change would be seen as a hitch.
            for item in doc.collection.scenes.iter().flat_map(|s| &s.items) {
                if let Some(source) = doc.collection.sources.get(&item.source) {
                    if matches!(source.kind, live_scene::SourceKind::Browser { .. } | live_scene::SourceKind::Avatar { .. } | live_scene::SourceKind::Image { .. } | live_scene::SourceKind::Alerts { .. } | live_scene::SourceKind::TwitchChat { .. } | live_scene::SourceKind::TwitchViewers { .. } | live_scene::SourceKind::DiscordVoice { .. } | live_scene::SourceKind::ExternalCam { .. }) && (item.visible || !matches!(source.kind, live_scene::SourceKind::Browser { .. })) && !wanted.iter().any(|(id, _)| *id == source.id) {
                        wanted.push((source.id, source.kind.clone()));
                    }
                }
            }
            // Last, so that what only the preview shows is not counted as on air.
            if draft.program.is_some() {
                stage::wanted_still(&draft.collection, draft.active_scene, draft.overlay_scene, &mut wanted);
            }
            // Preload a bounded set of first frames in both modes, one at a time.
            let videos: Vec<&str> = draft.collection.sources.values().filter_map(|s| match &s.kind {
                live_scene::SourceKind::Video { path, .. } => Some(path.as_str()),
                _ => None,
            }).take(if draft.program.is_some() { usize::MAX } else { 8 }).collect();
            sources.read_posters(&d3d, &videos);
            live_capture::set_capture_rate(cfg.fps);
            sources.set_video_limit(crate::video::Limit { width: canvas.0, height: canvas.1, fps: cfg.fps });
            if sources.sync(&d3d, &wanted) {
                comp.clear_caches();
            }
        }
        // ---- chat follows the configured channel
        if chat.as_ref().map(|c| c.channel.as_str()) != (!doc.twitch_channel.is_empty()).then_some(doc.twitch_channel.as_str()) {
            chat = (!doc.twitch_channel.is_empty()).then(|| ChatClient::start(&doc.twitch_channel));
            chat_seen = u64::MAX;
            twitch_lines = Vec::new();
            social_seen = u64::MAX;
        }
        if let Some(c) = &chat {
            if c.revision() != chat_seen {
                chat_seen = c.revision();
                twitch_lines = c.messages();
                social_seen = u64::MAX;
            }
        }
        // ---- every chat together, in order of arrival
        let (social_revision, tiktok_revision) = (social.revision(), tiktok.revision());
        if social_revision != social_seen || tiktok_revision != tiktok_seen {
            (social_seen, tiktok_seen) = (social_revision, tiktok_revision);
            let mut others = social.messages();
            others.extend(tiktok.messages());
            chat_lines = Arc::new(crate::social_chat::merge(&twitch_lines, others));
            sources.set_chat(&chat_lines);
            tts.read(&chat_lines);
            // Answered from any chat, in the connected account's own one: that is where it writes.
            let own = account.as_deref().is_some_and(|a| chat.as_ref().is_some_and(|c| a.eq_ignore_ascii_case(&c.channel)));
            for reply in responder.replies(&doc.chat_commands, &chat_lines, own, Instant::now()) {
                twitch.send_chat(&reply);
            }
        }
        let mic_db = audio.mic_peak().map(|p| 20.0 * p.max(1e-5).log10());
        // ---- Twitch account: new alerts, and its own chat after signing in
        if tick % 6 == 0 {
            let state = twitch.state();
            let fresh: Vec<_> = state.alerts.iter().filter(|(seq, _)| *seq > alerts_seen).collect();
            alerts_seen = fresh.iter().map(|a| a.0).max().unwrap_or(alerts_seen);
            for alert in fresh.into_iter().map(|a| a.1.clone()).chain(tiktok.take_alerts()) {
                sources.push_alert(alert.clone());
                alerts_made += 1;
                alerts.push((alerts_made, alert));
                if alerts.len() > 50 {
                    alerts.remove(0);
                }
            }
            tiktok.set_streaming(streaming.is_some());
            social.set_streaming_through_restream(streaming.is_some() && doc.available_destinations().any(|d| d.enabled && d.service == crate::Service::Restream));
            sources.set_viewers(audience(state.channel.as_ref().and_then(|c| c.viewers), tiktok.state().viewers));
            let login = match state.login {
                Login::SignedIn(user) => Some(user.login),
                _ => None,
            };
            if login != account {
                account = login;
                if let Some(name) = account.as_deref().filter(|_| doc.twitch_channel.is_empty()) {
                    edit_document(&studio, |s| s.set_twitch_channel(name));
                }
            }
        }
        // A finished countdown may ask for another scene.
        let people = discord.state().members.into_iter().map(|member| crate::voice::Person { picture: discord.picture(&member), member }).collect();
        sources.set_voice(people);
        if let Some(scene) = sources.tick(&d3d, mic_db) {
            edit_document(&studio, |s| s.cut_to(scene));
        }
        let picture = match stage.picture(&d3d, &mut comp, &doc.collection, &sources, canvas, doc.overlay_scene) {
            Ok(p) => p,
            Err(e) => {
                snap.lock().unwrap().engine_error = Some(format!("composition: {e}"));
                continue;
            }
        };
        let editing = draft.program.is_some().then(|| stage::still(&draft.collection, draft.active_scene, draft.overlay_scene, &sources, canvas));
        // Not drawn while its sources load, or the preview would flash empty.
        let edit_ready = editing.is_some() && {
            let mut needed = Vec::new();
            stage::wanted_still(&draft.collection, draft.active_scene, draft.overlay_scene, &mut needed);
            hold.ready(draft.active_scene, needed.iter().any(|(id, _)| sources.loading(*id)), Instant::now())
        };
        if editing.is_none() {
            hold = Default::default();
        }
        // Capture textures are reallocated when a window resizes; drop stale views then.
        let mut ptrs = picture.textures();
        ptrs.extend(editing.iter().flat_map(|p| p.textures()));
        if ptrs != last_ptrs {
            comp.clear_caches();
            last_ptrs = ptrs;
        }

        // ---- screenshots (rendered on demand at canvas resolution or smaller)
        for (max_width, reply) in shots.drain(..) {
            let w = max_width.clamp(160, canvas.0) & !1;
            let h = ((w as u64 * canvas.1 as u64 / canvas.0 as u64) as u32) & !1;
            let result = PreviewReader::new(&d3d.device, &d3d.context, w, h).map_err(|e| e.to_string()).and_then(|mut r| {
                let layers = picture.layers(canvas, (w, h));
                for _ in 0..2 {
                    comp.render(&r.target, [0.0, 0.0, 0.0, 1.0], &layers).map_err(|e| e.to_string())?;
                    if let Some(bgra) = r.read_previous(true) {
                        return Ok(crate::Screenshot { width: w, height: h, bgra });
                    }
                }
                Err("could not read back the frame".to_string())
            });
            comp.clear_caches();
            let _ = reply.send(result);
        }

        // Ahead of the game only while there is an output whose frames must not be missed.
        if (session.is_some() || camera.is_some()) != boosted {
            boosted = session.is_some() || camera.is_some();
            if boosted {
                d3d.raise_gpu_priority();
            } else {
                d3d.restore_gpu_priority();
            }
        }

        // Matching outputs share one session and packet fan-out. Only a custom
        // recording with different settings has its own video session.
        let custom = cfg.separate_recording();
        for (target, encoder, current, video, count_frames) in [
            (&slot, &mut enc, &primary, &cfg, true),
            (&record_slot, &mut record_enc, &independent, custom.as_ref().unwrap_or(&cfg), primary.is_none()),
        ] {
            let (Some(s), Some(e)) = (current, encoder.as_mut()) else { continue };
            let mut encoder_failure = None;
            let layers = picture.layers(canvas, (video.output_width, video.output_height));
            // Constant frame rate: after a stall the picture is repeated until the frame count
            // matches the clock again, otherwise video would drift behind audio.
            for _ in 0..4 {
                let slot_i = match e.begin_frame() {
                    Ok(i) => i,
                    Err(EncodeError::NoFreeSlot) => {
                        dropped_enc += 1;
                        // Without B-frames the frame can simply be skipped, which keeps a slow
                        // encoder in step with the audio.
                        if e.reorder_delay() == 0 {
                            s.next_tick();
                        }
                        break;
                    }
                    Err(error) => {
                        encoder_failure = Some(error.to_string());
                        break;
                    }
                };
                if comp.render(e.slot_texture(slot_i), [0.0, 0.0, 0.0, 1.0], &layers).is_err() {
                    e.cancel_frame(slot_i);
                    break;
                }
                let idr = s.take_keyframe_request();
                let t = Instant::now();
                match e.submit(slot_i, s.next_tick(), idr) {
                    Ok(pkts) => {
                        for pk in pkts {
                            s.send_video(pk);
                        }
                    }
                    Err(error @ EncodeError::Dead(_)) => {
                        encoder_failure = Some(error.to_string());
                        break;
                    }
                    Err(error) => tracing::debug!("a frame was not encoded: {error}"),
                }
                enc_ms_acc.0 += t.elapsed().as_secs_f64() * 1000.0;
                enc_ms_acc.1 += 1;
                if count_frames { win_out += 1; }
                if !s.behind() {
                    break;
                }
            }
            if let Some(error) = encoder_failure {
                tracing::error!("{error}");
                if s.is_streaming() {
                    stream_error = Some(error.clone());
                    pending.clear();
                }
                if s.recording().is_some() {
                    record_error = Some(error);
                }
                output::shutdown(target, encoder, &mut conversions);
            }
        }

        if let Some(camera) = &mut camera {
            camera.show(&d3d, &mut comp, &picture, canvas);
        }

        // Limit GPU readback on integrated graphics. Keep edits responsive at full rate.
        let preview_rate = if d3d.gpu.low_power() { 15 } else { 30 };
        if tick % 15 == 0 {
            watched = crate::visibility::preview_visible();
        }
        let wanted_preview = preview_size(doc.preview_height);
        if preview.as_ref().map(|p| (p.width, p.height)) != Some(wanted_preview) {
            preview = PreviewReader::new(&d3d.device, &d3d.context, wanted_preview.0, wanted_preview.1).ok();
            program_preview = None;
            comp.clear_caches();
        }
        if editing.is_some() != program_preview.is_some() {
            program_preview = editing.is_some().then(|| PreviewReader::new(&d3d.device, &d3d.context, wanted_preview.0, wanted_preview.1).ok()).flatten();
            comp.clear_caches();
            if program_preview.is_none() {
                snap.lock().unwrap().program = None;
            }
        }
        let editing_now = edited.is_some_and(|t| t.elapsed() < Duration::from_millis(250));
        if watched && (editing_now || tick % cfg.fps.div_ceil(preview_rate).max(1) as u64 == 0) {
            if let Some(pr) = preview.as_mut().filter(|_| editing.is_none() || edit_ready) {
                let layers = editing.as_ref().unwrap_or(&picture).layers(canvas, wanted_preview);
                if comp.render(&pr.target, [0.0, 0.0, 0.0, 1.0], &layers).is_ok() {
                    let pixels = pr.read_previous(false);
                    let items = std::mem::replace(&mut drawn, draft.active().items.iter().map(|i| (i.id, i.transform)).collect());
                    if let Some(px) = pixels {
                        preview_seq += 1;
                        win_prev += 1;
                        snap.lock().unwrap().preview = Some(Arc::new(PreviewFrame { width: pr.width, height: pr.height, bgra: px, seq: preview_seq, items }));
                    }
                }
            }
            if let Some(pr) = program_preview.as_mut() {
                let layers = picture.layers(canvas, wanted_preview);
                if comp.render(&pr.target, [0.0, 0.0, 0.0, 1.0], &layers).is_ok() {
                    if let Some(px) = pr.read_previous(false) {
                        preview_seq += 1;
                        snap.lock().unwrap().program = Some(Arc::new(PreviewFrame { width: pr.width, height: pr.height, bgra: px, seq: preview_seq, items: Vec::new() }));
                    }
                }
            }
        }

        // ---- pictures for remote viewers, only while somebody asks
        let wanted = feed.wanted();
        // Read every tick, so a change of quality, the viewer's or the PC's, is followed at once.
        let remote_size = wanted.map(|w| remote_size(w.height.max(if w.as_preview { doc.preview_height } else { 0 }), canvas));
        // The edited scene has a picture of its own only in studio mode.
        let edit_size = remote_size.filter(|_| editing.is_some() && wanted.is_some_and(|w| w.edit));
        if editing.is_none() {
            feed.clear_edit();
        }
        for (reader, size) in [(&mut remote, remote_size), (&mut remote_edit, edit_size)] {
            if reader.as_ref().map(|r| (r.width, r.height)) != size {
                *reader = size.and_then(|(w, h)| PreviewReader::new(&d3d.device, &d3d.context, w, h).ok());
                comp.clear_caches();
            }
        }
        let now = Instant::now();
        // A tick that comes a hair early still counts, or every other picture would slip a tick.
        if let Some(wanted) = wanted.filter(|_| now + Duration::from_millis(2) >= remote_due) {
            remote_due = (remote_due + Duration::from_secs(1) / wanted.fps).max(now);
            let shots = [(remote.as_mut(), Some(&picture), false), (remote_edit.as_mut(), editing.as_ref().filter(|_| edit_ready), true)];
            for (reader, shot, edited) in shots {
                let (Some(reader), Some(shot)) = (reader, shot) else { continue };
                let size = (reader.width, reader.height);
                if comp.render(&reader.target, [0.0, 0.0, 0.0, 1.0], &shot.layers(canvas, size)).is_err() {
                    continue;
                }
                let Some(bgra) = reader.read_previous(false) else { continue };
                remote_seq += 1;
                let frame = PreviewFrame { width: size.0, height: size.1, bgra, seq: remote_seq, items: Vec::new() };
                if edited {
                    feed.publish_edit(frame);
                } else {
                    feed.publish(frame);
                }
            }
        }

        // ---- snapshot at 10 Hz
        if last_snap.elapsed() >= Duration::from_millis(100) {
            last_snap = Instant::now();
            if let Some(e) = output::conversion_error(&mut conversions) {
                record_error = Some(e);
            }
            let el = win_start.elapsed().as_secs_f64();
            if el >= 1.0 {
                let cap_frames = sources.captured_frames();
                metrics.capture_fps = match cap_frames {
                    Some(f) if f >= win_cap0 && win_cap0 != u64::MAX => Metric::Value(((f - win_cap0) as f64 / el) as f32),
                    _ => Metric::Unavailable,
                };
                win_cap0 = cap_frames.unwrap_or(u64::MAX);
                let render_fps = (tick - win_tick0) as f64 / el;
                metrics.render_fps = Metric::Value(render_fps as f32);
                win_tick0 = tick;
                metrics.output_fps = if session.is_some() { Metric::Value((win_out as f64 / el) as f32) } else { Metric::Unavailable };
                metrics.preview_fps = Metric::Value((win_prev as f64 / el) as f32);
                metrics.encode_cpu_ms = if enc_ms_acc.1 > 0 { Metric::Value((enc_ms_acc.0 / enc_ms_acc.1 as f64) as f32) } else { Metric::Unavailable };
                let streams = session.map(|s| s.stream_stats()).unwrap_or_default();
                metrics.output_kbps = if streams.is_empty() {
                    win_bytes0 = 0;
                    Metric::Unavailable
                } else {
                    let b: u64 = streams.iter().map(|(stats, _)| stats.bytes_sent.load(Ordering::Relaxed)).sum();
                    let k = (b.saturating_sub(win_bytes0)) as f64 * 8.0 / el / 1000.0;
                    win_bytes0 = b;
                    Metric::Value(k as f32)
                };
                metrics.cpu_pct = sampler.cpu_pct().map(Metric::Value).unwrap_or(Metric::Unavailable);
                // An output that cannot keep its frame rate leaves a trace of where the time went.
                if let Some(s) = session.filter(|_| render_fps < cfg.fps as f64 * 0.9) {
                    tracing::warn!(render_fps, target_fps = cfg.fps, encode_ms = ?metrics.encode_cpu_ms, gpu_ms = ?comp.last_gpu_ms(), cpu_pct = ?metrics.cpu_pct, dropped_enc, recording = s.recording().is_some(), streaming = s.is_streaming(), "the output is running slow");
                }
                metrics.ram_mb = ProcSampler::working_set_mb().map(Metric::Value).unwrap_or(Metric::Unavailable);
                (win_start, win_out, win_prev, enc_ms_acc) = (Instant::now(), 0, 0, (0.0, 0));
            }
            metrics.composition_gpu_ms = comp.last_gpu_ms().map(Metric::Value).unwrap_or(Metric::Unavailable);
            metrics.dropped_encoder = dropped_enc;
            metrics.av_drift_ms = if session.is_some() && audio.has_drift.load(Ordering::Relaxed) { Metric::Value(audio.drift_ms.load(Ordering::Relaxed) as f32) } else { Metric::Unavailable };
            let streams = session.map(|s| s.stream_stats()).unwrap_or_default();
            metrics.output_target_kbps = (!streams.is_empty()).then(|| (cfg.bitrate_kbps + audio::STREAM_AUDIO_KBPS) * streams.len() as u32);
            let total = |of: fn(&PublisherStats) -> &AtomicU64| streams.iter().map(|(stats, _)| of(stats).load(Ordering::Relaxed)).sum::<u64>();
            metrics.dropped_network_video = total(|s| &s.dropped_video);
            metrics.dropped_network_audio = total(|s| &s.dropped_audio);
            metrics.queue_depth = total(|s| &s.queue_depth);
            metrics.reconnects = total(|s| &s.reconnects);
            if streams.is_empty() {
                metrics.output_kbps = Metric::Unavailable;
                win_bytes0 = 0;
            }
            let meters = audio
                .channels()
                .into_iter()
                .filter(|c| c.live)
                .map(|c| {
                    let level = doc.level(&c.name);
                    // The loudest of its captures speaks for the channel.
                    let h = c.handles.iter().max_by(|a, b| a.peak().total_cmp(&b.peak()));
                    AudioMeter {
                        peak_db: h.map_or(Metric::Unavailable, |h| db(h.peak())),
                        rms_db: h.map_or(Metric::Unavailable, |h| db(h.rms())),
                        clipped: h.is_some_and(|h| h.clipped()),
                        muted: level.muted,
                        gain: level.gain,
                        monitor: level.monitor,
                        monitor_error: audio.monitor_error().filter(|_| level.monitor),
                        underruns: h.map_or(0, |h| h.underruns()),
                        error: c.error,
                        name: c.name,
                        source: c.source,
                    }
                })
                .collect();
            if streams.is_empty() {
                if let Some(report) = streaming.take().and_then(Tracker::finish) {
                    crate::stream_log::keep(&report);
                    last_stream = Some(report);
                }
            } else {
                let account = twitch.state();
                let tracker = streaming.get_or_insert_with(|| {
                    let mut names = Vec::new();
                    if !doc.twitch_off && matches!(account.login, Login::SignedIn(_)) {
                        names.push("Twitch".to_string());
                    }
                    names.extend(doc.available_destinations().filter(|d| d.enabled).map(|d| d.name.clone()));
                    Tracker::new(names, &chat_lines, &alerts)
                });
                let sample = Sample {
                    secs: streams.iter().map(|(_, since)| since.elapsed().as_secs()).max().unwrap_or(0),
                    viewers: audience(account.channel.as_ref().and_then(|c| c.viewers), tiktok.state().viewers),
                    dropped_encoder: dropped_enc,
                    dropped_network: metrics.dropped_network_video,
                    reconnects: metrics.reconnects,
                    recording: independent.as_ref().or(session).and_then(|x| x.recording()).map(|r| r.path),
                };
                tracker.sample(sample, &chat_lines, &alerts);
            }
            // Collect potentially blocking source and audio data before locking
            // the snapshot shared by all UI panels.
            let players = sources.players();
            let status = sources.status();
            let countdowns = sources.countdowns();
            let camera_status = camera.as_ref().map(|c| c.status(audio.call_error()));
            let recording = independent.as_ref().or(session).and_then(|x| x.recording());
            let connections = session.map(|x| x.connections()).unwrap_or_default();
            let mut s = snap.lock().unwrap();
            s.updated_at = Instant::now();
            s.loading_scene = stage.loading();
            s.last_stream = last_stream.clone();
            s.stream = if connections.iter().any(|c| c.1) {
                StreamState::Live
            } else if !pending.is_empty() || connections.iter().any(|c| c.2) {
                StreamState::Connecting
            } else if !connections.is_empty() {
                StreamState::Reconnecting
            } else if let Some(e) = &stream_error {
                StreamState::Error(e.clone())
            } else if !failed.is_empty() {
                StreamState::Error(failed.iter().map(|(name, e)| format!("{name}: {e}")).collect::<Vec<_>>().join("; "))
            } else {
                StreamState::Idle
            };
            s.destinations = connections
                .into_iter()
                .map(|(name, on, buffering)| TargetStatus { name, state: if on { StreamState::Live } else if buffering { StreamState::Connecting } else { StreamState::Reconnecting } })
                .chain(pending.iter().map(|(name, _)| TargetStatus { name: name.clone(), state: StreamState::Connecting }))
                .chain(failed.iter().map(|(name, e)| TargetStatus { name: name.clone(), state: StreamState::Error(e.clone()) }))
                .collect();
            s.encoder_name = enc.as_ref().or(record_enc.as_ref()).map(|e| e.name().to_string());
            s.uptime_secs = streams.iter().map(|(_, since)| since.elapsed().as_secs()).max();
            s.recording = recording;
            s.record_error = record_error.clone();
            s.virtual_camera = camera_status;
            s.virtual_camera_error = camera_error.clone();
            s.mic_db = audio.mic_peak().map(|p| 20.0 * p.max(1e-5).log10());
            s.talking_muted = audio.talking_muted.load(Ordering::Relaxed);
            s.countdowns = countdowns;
            s.players = players;
            s.chat_channel = chat.as_ref().map(|c| c.channel.clone());
            s.chat_connected = chat.as_ref().is_some_and(|c| c.connected());
            s.chat_sources = social.sources();
            s.restream_outputs = social.restream_outputs();
            let tiktok = tiktok.state();
            if tiktok.link == crate::tiktok::TikTokLink::Connected {
                s.chat_sources.push(crate::ChatSource { name: "TikTok", connected: tiktok.receiving });
            }
            s.tiktok_viewers = tiktok.viewers;
            s.alerts = alerts.clone();
            s.chat = chat_lines.clone();
            s.sources = status;
            s.audio = meters;
            s.metrics = metrics.clone();
        }
    }

    // Closing the app ends the stream.
    if let Some(report) = streaming.take().and_then(Tracker::finish) {
        crate::stream_log::keep(&report);
    }
    output::shutdown(&slot, &mut enc, &mut conversions);
    output::shutdown(&record_slot, &mut record_enc, &mut conversions);
    // Closing the app waits for the MP4 of the last recording.
    for conversion in conversions {
        let _ = conversion.join();
    }
    stop_audio.store(true, Ordering::Relaxed);
    if let Some(t) = audio_thread {
        let _ = t.join();
    }
}

/// Open the encoder if there is none, and return its reorder delay in frames.
fn ensure_encoder(enc: &mut Option<VideoEncoder>, d3d: &D3dContext, cfg: &VideoOutputConfig, snap: &Mutex<Snapshot>) -> Result<u32, String> {
    if let Some(e) = enc {
        return Ok(e.reorder_delay());
    }
    let e = VideoEncoder::open(&d3d.device, &EncoderSettings::from(cfg)).map_err(|e| format!("encoder: {e}"))?;
    snap.lock().unwrap().encoder_codecs = e.codecs();
    let delay = e.reorder_delay();
    *enc = Some(e);
    Ok(delay)
}

fn list_windows() -> Vec<WindowEntry> {
    enumerate_windows().into_iter().filter(|w| !live_capture::is_noise(w)).map(|w| WindowEntry { hwnd: w.hwnd, title: w.title, exe: w.exe }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_pictures_are_as_tall_as_the_preview() {
        for height in [360, 720, 1080] {
            assert_eq!(remote_size(height, (1920, 1080)), preview_size(height));
        }
        // Not limited by the canvas, as the preview is not.
        assert_eq!(remote_size(1080, (1280, 720)), (1920, 1080));
        assert_eq!(remote_size(720, (1080, 1920)), (404, 720));
    }
}
