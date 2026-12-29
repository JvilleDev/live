//! The audio thread: one capture per audio source and one channel per player (video, playlist,
//! alerts, stinger), mixing the ones on screen, and the
//! AAC feed of whatever output is running. Captures restart when a device is unplugged, the Windows
//! default changes or an application is reopened.
//!
//! Monitored channels are also played on the default output (see `Level::monitor`). So that this
//! does not come back through the desktop's sound, that is then captured program by program,
//! leaving this process out (`Plan::isolates`).
//!
//! While the virtual camera is on, the mix, the same that goes to the stream, also plays on a
//! virtual audio cable (`Plan::call`), whose other end a meeting app picks as its microphone.

use crate::{
    media::Feed,
    output::SessionSlot,
    studio::{ALERTS, Level, STINGER, Studio, TTS, WEB_AUDIO},
    transitions::Effect,
};
use live_scene::{FilterKind, Source, SourceId, SourceKind};
use live_audio::{AAC_FRAME, AudioCapture, AudioFilter, AudioPlayback, CaptureKind, Mixer, Producer, SAMPLE_RATE, SourceHandle, ring};
use live_encoder::aac::AacEncoder;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI64, Ordering},
};
use std::time::{Duration, Instant};

/// An audio source of the collection.
#[derive(Clone, PartialEq)]
pub(crate) struct Input {
    pub source: SourceId,
    pub name: String,
    pub kind: SourceKind,
    /// On screen right now, so it is part of the mix.
    pub live: bool,
    pub level: Level,
    pub filters: Vec<AudioFilter>,
}

fn filters(source: &Source) -> Vec<AudioFilter> {
    source
        .filters
        .iter()
        .filter(|f| f.enabled)
        .filter_map(|f| match f.kind {
            FilterKind::Gain { db } => Some(AudioFilter::Gain { db }),
            FilterKind::NoiseSuppression => Some(AudioFilter::Denoise),
            FilterKind::NoiseGate { threshold_db } => Some(AudioFilter::Gate { threshold_db }),
            FilterKind::Compressor { threshold_db, ratio } => Some(AudioFilter::Compressor { threshold_db, ratio }),
            FilterKind::Limiter { threshold_db } => Some(AudioFilter::Limiter { threshold_db }),
            FilterKind::ColorCorrection { .. } | FilterKind::ChromaKey { .. } => None,
        })
        .collect()
}

/// Which channel a player's sound goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerKey {
    /// A video or a playlist.
    Source(SourceId),
    Alerts,
    Stinger,
    /// The voice that reads the chat.
    Tts,
}

/// The mixer channel of a player.
#[derive(Clone, PartialEq)]
pub(crate) struct PlayerChannel {
    pub key: PlayerKey,
    pub name: String,
    pub level: Level,
    /// Listed even while nothing is playing, so that its volume can be set beforehand.
    pub idle: bool,
}

/// What to capture and what to mix.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Plan {
    pub inputs: Vec<Input>,
    pub players: Vec<PlayerChannel>,
    /// The output a meeting app hears us through, while the virtual camera is on.
    pub call: Option<String>,
}

/// Every audio source placed in some scene; those among `on_air` are heard.
pub(crate) fn plan(doc: &Studio, on_air: &[SourceId]) -> Plan {
    let placed = |id: SourceId| doc.collection.scenes.iter().any(|s| s.items.iter().any(|i| i.source == id));
    // A window captured with its sound is heard as its program, under the window source's name.
    let mut sources: Vec<(&Source, SourceKind)> = doc
        .collection
        .sources
        .values()
        .filter(|s| s.kind.has_sound() && placed(s.id))
        .map(|s| match &s.kind {
            SourceKind::WindowCapture { exe, .. } => (s, SourceKind::AppAudio { exe: exe.clone() }),
            kind => (s, kind.clone()),
        })
        .collect();
    // A program is captured once, however many sources ask for it: the one on screen wins, then an
    // Application Audio source over a window.
    sources.sort_by_key(|(s, _)| (!on_air.contains(&s.id), !s.kind.is_audio(), s.name.clone()));
    let mut programs = Vec::new();
    sources.retain(|(_, kind)| match kind {
        SourceKind::AppAudio { exe } => {
            let exe = exe.to_ascii_lowercase();
            let first = !programs.contains(&exe);
            programs.push(exe);
            first
        }
        _ => true,
    });
    let mut inputs: Vec<Input> = sources
        .into_iter()
        .map(|(s, kind)| Input { source: s.id, name: s.name.clone(), kind, live: on_air.contains(&s.id), level: doc.level(&s.name), filters: filters(s) })
        .collect();
    let rank = |k: &SourceKind| match k {
        SourceKind::AudioInput { .. } => 0,
        SourceKind::AudioOutput { .. } => 1,
        _ => 2,
    };
    inputs.sort_by(|a, b| (rank(&a.kind), &a.name).cmp(&(rank(&b.kind), &b.name)));
    Plan { inputs, players: players(doc, on_air), call: None }
}

fn players(doc: &Studio, on_air: &[SourceId]) -> Vec<PlayerChannel> {
    let placed = |id: SourceId| doc.collection.scenes.iter().any(|s| s.items.iter().any(|i| i.source == id));
    let mut files: Vec<&Source> = doc.collection.sources.values().filter(|s| s.kind.plays_file() && placed(s.id)).collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let channel = |key, name: &str, idle| PlayerChannel { key, name: name.to_string(), level: doc.level(name), idle };
    let mut out: Vec<PlayerChannel> = files.into_iter().map(|s| channel(PlayerKey::Source(s.id), &s.name, false)).collect();
    let alerts: Vec<SourceId> = doc.collection.sources.values().filter(|s| matches!(s.kind, SourceKind::Alerts { .. }) && placed(s.id)).map(|s| s.id).collect();
    if !alerts.is_empty() {
        out.push(channel(PlayerKey::Alerts, ALERTS, alerts.iter().any(|id| on_air.contains(id))));
    }
    if matches!(doc.current_custom().map(|c| &c.effect), Some(Effect::Stinger { .. })) {
        out.push(channel(PlayerKey::Stinger, STINGER, true));
    }
    if doc.tts.enabled {
        out.push(channel(PlayerKey::Tts, TTS, true));
    }
    out
}

impl Plan {
    /// Whether some channel is monitored.
    pub fn monitoring(&self) -> bool {
        self.players.iter().any(|p| p.level.monitor) || self.inputs.iter().any(|i| i.level.monitor)
    }

    /// Whether the captures have to leave this process out, because what it plays, the monitor on
    /// `monitor_device` or the call, would be heard by them.
    pub fn isolates(&self, monitor_device: Option<&str>) -> bool {
        let apart = self.inputs.iter().any(|i| matches!(i.kind, SourceKind::AppAudio { .. }));
        let played = [self.monitoring().then_some(monitor_device), self.call.as_deref().map(Some)];
        played.into_iter().flatten().any(|device| {
            self.inputs.iter().any(|i| match &i.kind {
                SourceKind::AppAudio { exe } => exe == WEB_AUDIO,
                SourceKind::AudioOutput { device: captured } => apart || captures(captured, device),
                _ => false,
            })
        })
    }

    /// Whether this process must not be captured where it plays on `device`.
    fn loops(&self, captured: &str, monitor_device: Option<&str>) -> bool {
        (self.monitoring() && captures(captured, monitor_device)) || self.call.as_deref().is_some_and(|c| captures(captured, Some(c)))
    }

}

/// Whether capturing the output `device` (empty: the default) hears what `other` plays.
fn captures(device: &str, other: Option<&str>) -> bool {
    device.is_empty() || Some(device) == other
}

/// A mixer channel as the rest of the engine sees it. No handles while it is not capturing.
#[derive(Clone)]
pub(crate) struct Channel {
    pub name: String,
    pub live: bool,
    /// The source it belongs to; alerts and the stinger have none.
    pub source: Option<SourceId>,
    /// A microphone.
    pub input: bool,
    /// One per capture feeding the channel.
    pub handles: Vec<Arc<SourceHandle>>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(crate) struct AudioShared {
    settings: Mutex<Plan>,
    changed: AtomicBool,
    channels: Mutex<Vec<Channel>>,
    /// Players waiting to join the mix.
    incoming: Mutex<Vec<(PlayerKey, Feed)>>,
    pub drift_ms: AtomicI64,
    pub has_drift: AtomicBool,
    /// Somebody is talking into a muted microphone.
    pub talking_muted: AtomicBool,
    /// Why monitored channels cannot be heard.
    monitor_error: Mutex<Option<String>>,
    /// Why the virtual microphone gets nothing.
    call_error: Mutex<Option<String>>,
}

impl AudioShared {
    pub fn apply(&self, plan: &Plan) {
        let mut current = self.settings.lock().unwrap();
        if *current != *plan {
            *current = plan.clone();
            self.changed.store(true, Ordering::Release);
        }
    }

    /// Mix a player's sound into its channel until the player is dropped.
    pub fn play(&self, key: PlayerKey, feed: Feed) {
        self.incoming.lock().unwrap().push((key, feed));
        self.changed.store(true, Ordering::Release);
    }

    pub fn channels(&self) -> Vec<Channel> {
        self.channels.lock().unwrap().clone()
    }

    pub fn monitor_error(&self) -> Option<String> {
        self.monitor_error.lock().unwrap().clone()
    }

    pub fn call_error(&self) -> Option<String> {
        self.call_error.lock().unwrap().clone()
    }

    /// Linear peak of the microphone's last chunk, if it is capturing.
    pub fn mic_peak(&self) -> Option<f32> {
        let channels = self.channels.lock().unwrap();
        let mic = channels.iter().filter(|c| c.input && !c.handles.is_empty()).max_by_key(|c| c.live)?;
        mic.handles.first().map(|h| h.peak())
    }
}

/// What each source should capture right now, or why it cannot.
fn wanted(plan: &Plan) -> Vec<(String, Result<CaptureKind, String>)> {
    // Programs with a source of their own are left out of the desktop's sound.
    let apart: Vec<String> = plan
        .inputs
        .iter()
        .filter_map(|i| match &i.kind {
            SourceKind::AppAudio { exe } => Some(exe.clone()),
            _ => None,
        })
        .collect();
    let monitor_device = if plan.monitoring() { live_audio::default_device(false) } else { None };
    let isolated = plan.isolates(monitor_device.as_deref());
    let processes = if apart.is_empty() && !isolated { Vec::new() } else { live_audio::processes() };
    // What this process started that can be heard: the web widgets' browser.
    let browsers = || live_audio::child_processes(&processes, std::process::id(), &["ffmpeg.exe", "ffprobe.exe", "conhost.exe"]);
    let device = |id: &str, input: bool| {
        let id = if id.is_empty() { live_audio::default_device(input) } else { Some(id.to_string()) };
        id.ok_or_else(|| "no device".to_string())
    };
    let mut out = Vec::new();
    for source in &plan.inputs {
        let name = source.name.clone();
        match &source.kind {
            SourceKind::AudioInput { device: id } => out.push((name, device(id, true).map(CaptureKind::Input))),
            SourceKind::AudioOutput { .. } if !apart.is_empty() => {
                out.extend(other_applications(&apart, isolated).into_iter().map(|pid| (name.clone(), Ok(CaptureKind::Process(pid)))));
            }
            // All of the system but this process, whose monitor would be heard twice, and then
            // the browser it started once more.
            SourceKind::AudioOutput { device: id } if isolated && plan.loops(id, monitor_device.as_deref()) => {
                out.push((name.clone(), Ok(CaptureKind::AllBut(std::process::id()))));
                out.extend(browsers().into_iter().map(|pid| (name.clone(), Ok(CaptureKind::Process(pid)))));
            }
            SourceKind::AudioOutput { device: id } => out.push((name, device(id, false).map(CaptureKind::Output))),
            // Without this process: only what the browser it started plays.
            SourceKind::AppAudio { exe } if exe == WEB_AUDIO && isolated => {
                out.extend(browsers().into_iter().map(|pid| (name.clone(), Ok(CaptureKind::Process(pid)))));
            }
            SourceKind::AppAudio { exe } => {
                // Web widgets are played by the hidden browser, which is a child of this process.
                let pid = if exe == WEB_AUDIO { Some(std::process::id()) } else { live_audio::root_process(&processes, exe) };
                out.push((name, pid.map(CaptureKind::Process).ok_or_else(|| "not running".to_string())));
            }
            _ => {}
        }
    }
    out
}

/// What to capture to hear every application that has no channel of its own, this one included
/// (web widgets). While `isolated`, this process itself is not captured, but
/// what it started (the web widgets' browser) still is.
fn other_applications(apart: &[String], isolated: bool) -> Vec<u32> {
    let all = live_audio::processes();
    let own = std::process::id();
    let separate: Vec<u32> = apart.iter().filter_map(|app| if app == WEB_AUDIO { Some(own) } else { live_audio::root_process(&all, app) }).collect();
    // The very processes that are playing: several unrelated ones can share a name.
    let mut playing: Vec<u32> = live_audio::playing_processes();
    playing.retain(|pid| all.iter().find(|p| p.pid == *pid).is_some_and(|p| !apart.iter().any(|app| app.eq_ignore_ascii_case(&p.exe))));
    if isolated {
        playing = live_audio::without_process(&all, &playing, own);
    } else {
        playing.push(own);
    }
    live_audio::rest_of_system(&all, &playing, &separate)
}

struct Running {
    name: String,
    kind: CaptureKind,
    capture: AudioCapture,
    handle: Arc<SourceHandle>,
}

/// A player in the mix.
type Playing = (PlayerKey, Arc<SourceHandle>, std::sync::Weak<()>);

pub(crate) const STREAM_AUDIO_KBPS: u32 = 160;

/// Add new players and drop the ones that ended.
fn follow_players(shared: &AudioShared, mixer: &mut Mixer, media: &mut Vec<Playing>) {
    for (key, feed) in shared.incoming.lock().unwrap().drain(..) {
        media.push((key, mixer.add_buffered("player", feed.rx, 1.0, crate::media::LEAD_SAMPLES), feed.alive));
    }
    media.retain(|(_, handle, alive)| {
        let keep = alive.strong_count() > 0;
        if !keep {
            mixer.remove_source(handle);
        }
        keep
    });
}

/// Start, stop and restart captures so that they match the plan.
fn reconcile(shared: &AudioShared, plan: &Plan, mixer: &mut Mixer, running: &mut Vec<Running>, media: &[Playing]) {
    let wanted = wanted(plan);
    running.retain(|r| {
        let keep = r.capture.alive() && wanted.iter().any(|(n, k)| *n == r.name && k.as_ref() == Ok(&r.kind));
        if !keep {
            mixer.remove_source(&r.handle);
        }
        keep
    });
    // A source stays in the mixer even with nothing to capture.
    let mut channels: Vec<Channel> = plan
        .inputs
        .iter()
        .map(|i| Channel { name: i.name.clone(), source: Some(i.source), live: i.live, input: matches!(i.kind, SourceKind::AudioInput { .. }), handles: vec![], error: None })
        .collect();
    for (name, kind) in wanted {
        let mut error = None;
        if !running.iter().any(|r| r.name == name && kind.as_ref() == Ok(&r.kind)) {
            match kind.clone() {
                Ok(kind) => {
                    let (tx, rx) = ring(SAMPLE_RATE as usize * 2 * 2);
                    match AudioCapture::start(kind.clone(), tx) {
                        Ok(capture) => {
                            let handle = mixer.add_source(&name, rx, 1.0);
                            running.push(Running { name: name.clone(), kind, capture, handle });
                        }
                        Err(e) => error = Some(e.to_string()),
                    }
                }
                Err(e) => error = Some(e),
            }
        }
        let handle = running.iter().find(|r| r.name == name && kind.as_ref() == Ok(&r.kind)).map(|r| r.handle.clone());
        if let Some(channel) = channels.iter_mut().find(|c| c.name == name) {
            channel.handles.extend(handle);
            channel.error = channel.error.take().or(error);
        }
    }
    for channel in &mut channels {
        // One application that cannot be captured does not make the whole channel fail.
        if !channel.handles.is_empty() {
            channel.error = None;
        }
    }
    channels.extend(player_channels(plan, media));
    *shared.channels.lock().unwrap() = channels;
}

/// An output this process plays on: the monitored channels', or the virtual cable of a call.
struct Monitor {
    device: String,
    playback: AudioPlayback,
    tx: Producer,
}

/// Close the monitor output when nothing is monitored, the default output changed or it failed.
fn close_monitor(monitor: &mut Option<Monitor>, device: Option<&str>) {
    if monitor.as_ref().is_some_and(|m| !m.playback.alive() || Some(m.device.as_str()) != device) {
        *monitor = None;
    }
}

/// Open it on `device`, the default output, while something is monitored (`device` is `None`
/// otherwise, or without an output).
fn open_monitor(shared: &AudioShared, plan: &Plan, monitor: &mut Option<Monitor>, device: Option<String>) {
    let mut error = None;
    if plan.monitoring() && monitor.is_none() {
        match device {
            Some(device) => error = open_output(monitor, device),
            None => error = Some("no output device".to_string()),
        }
    }
    *shared.monitor_error.lock().unwrap() = error;
}

/// Start playing on `device`, or say why not.
fn open_output(output: &mut Option<Monitor>, device: String) -> Option<String> {
    let (tx, rx) = ring(SAMPLE_RATE as usize * 2);
    match AudioPlayback::start(&device, rx) {
        Ok(playback) => {
            *output = Some(Monitor { device, playback, tx });
            None
        }
        Err(e) => Some(e.to_string()),
    }
}

/// The channels of the players that are playing, and of those listed beforehand.
fn player_channels(plan: &Plan, players: &[Playing]) -> Vec<Channel> {
    plan.players
        .iter()
        .filter_map(|p| {
            let handles: Vec<_> = players.iter().filter(|(key, ..)| *key == p.key).map(|(_, h, _)| h.clone()).collect();
            let source = match p.key {
                PlayerKey::Source(id) => Some(id),
                _ => None,
            };
            (p.idle || !handles.is_empty()).then(|| Channel { name: p.name.clone(), live: true, source, input: false, handles, error: None })
        })
        .collect()
}

/// Gain, mute, what is on air and each source's filters.
fn set_controls(plan: &Plan, running: &[Running], media: &[Playing]) {
    for (key, handle, _) in media {
        // A player whose source was just removed is on its way out.
        let Some(player) = plan.players.iter().find(|p| p.key == *key) else {
            handle.set_muted(true);
            continue;
        };
        handle.set_gain(player.level.gain);
        handle.set_muted(player.level.muted);
        handle.set_duck(player.level.duck);
        handle.set_monitor(player.level.monitor);
    }
    for r in running {
        let Some(input) = plan.inputs.iter().find(|i| i.name == r.name) else { continue };
        r.handle.set_gain(input.level.gain);
        r.handle.set_muted(input.level.muted);
        r.handle.set_monitor(input.level.monitor);
        r.handle.set_live(input.live);
        let voice = matches!(input.kind, SourceKind::AudioInput { .. });
        r.handle.set_voice(voice);
        // A voice does not duck itself.
        r.handle.set_duck(input.level.duck && !voice);
        r.handle.set_filters(&input.filters);
    }
}

pub(crate) fn start(shared: Arc<AudioShared>, slots: [SessionSlot; 2], stop: Arc<AtomicBool>) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("live-audio".into())
        .spawn(move || run(&shared, slots, &stop))
        .ok()
}

fn run(shared: &AudioShared, slots: [SessionSlot; 2], stop: &AtomicBool) {
    live_audio::prioritize_audio_thread();
    let mut mixer = Mixer::new();
    let mut running: Vec<Running> = Vec::new();
    let mut media: Vec<Playing> = Vec::new();
    let mut monitor: Option<Monitor> = None;
    let mut call: Option<Monitor> = None;
    let mut checked: Option<Instant> = None;
    let mut aac: Option<AacEncoder> = None;
    let mut idx = 0u64;
    // When this output's audio began: sample counts are measured from here.
    let mut epoch: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(5));
        let changed = shared.changed.swap(false, Ordering::Acquire);
        let due = checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if changed || due {
            let plan = shared.settings.lock().unwrap().clone();
            follow_players(shared, &mut mixer, &mut media);
            // Closed before the captures change back, opened after they leave this process out.
            let device = if plan.monitoring() { live_audio::default_device(false) } else { None };
            close_monitor(&mut monitor, device.as_deref());
            close_monitor(&mut call, plan.call.as_deref());
            reconcile(shared, &plan, &mut mixer, &mut running, &media);
            open_monitor(shared, &plan, &mut monitor, device);
            let error = plan.call.clone().filter(|_| call.is_none()).and_then(|device| open_output(&mut call, device));
            *shared.call_error.lock().unwrap() = error;
            set_controls(&plan, &running, &media);
            checked = Some(Instant::now());
        }
        // Keep a single AAC clock while either output is alive. A second video
        // encoder can join or leave without resetting the other output's audio.
        let sessions = slots.each_ref().map(|slot| slot.lock().unwrap().clone());
        let start = sessions.iter().flatten().map(|s| s.t0).min();
        if start.is_none() && epoch.is_some() {
            idx = 0;
            shared.has_drift.store(false, Ordering::Relaxed);
            aac = None;
            epoch = None;
        }
        if let (None, Some(start)) = (epoch, start) {
            let first = running.iter().filter_map(|r| r.capture.stats.first_sample.get().copied()).min();
            if let Some(first) = first.or_else(|| running.is_empty().then_some(start)) {
                epoch = Some(first.max(start).max(Instant::now()));
            }
        }
        // Pad with silence only when no device delivers (e.g. loopback with nothing playing).
        let mut pad = epoch.is_some_and(|e| {
            let due = (e.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
            due > (idx + 6) * AAC_FRAME as u64
        });
        while let Some(chunk) = mixer.next_chunk(pad) {
            pad = false;
            if let (Some(m), Some(samples)) = (&monitor, &chunk.monitor) {
                m.tx.push(samples);
            }
            if let Some(c) = &call {
                c.tx.push(&chunk.samples);
            }
            let Some(origin) = epoch else { continue }; // meters only
            if aac.is_none() {
                aac = AacEncoder::new(SAMPLE_RATE, 2, STREAM_AUDIO_KBPS).ok();
            }
            let Some(enc) = aac.as_mut() else { continue };
            let pcm: Vec<i16> = chunk.samples.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
            if let Ok(frames) = enc.encode(&pcm) {
                for f in frames {
                    let time = origin + Duration::from_millis(idx * AAC_FRAME as u64 * 1000 / SAMPLE_RATE as u64);
                    idx += 1;
                    for session in sessions.iter().flatten() {
                        if let Some(offset) = time.checked_duration_since(session.t0) {
                            session.send_audio(&f, offset.as_millis() as u64);
                        }
                    }
                }
            }
            let wall = epoch.map_or(0.0, |e| e.elapsed().as_secs_f64());
            let produced_s = idx as f64 * AAC_FRAME as f64 / SAMPLE_RATE as f64;
            shared.drift_ms.store(((produced_s - wall) * 1000.0) as i64, Ordering::Relaxed);
            shared.has_drift.store(true, Ordering::Relaxed);
        }
        shared.talking_muted.store(mixer.talking_muted(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(exe: &str, audio: bool) -> SourceKind {
        SourceKind::WindowCapture { title: exe.into(), class: "c".into(), exe: exe.into(), audio }
    }

    fn heard(doc: &Studio, on_air: &[SourceId]) -> Vec<(String, String, bool)> {
        let inputs = plan(doc, on_air).inputs;
        inputs.into_iter().filter_map(|i| match i.kind {
            SourceKind::AppAudio { exe } => Some((i.name, exe, i.live)),
            _ => None,
        }).collect()
    }

    fn id(doc: &Studio, name: &str) -> SourceId {
        doc.collection.sources.values().find(|s| s.name == name).unwrap().id
    }

    #[test]
    fn monitoring_leaves_this_process_out_only_when_it_would_be_captured() {
        let mut doc = Studio::default();
        doc.add_source(None, "Desktop", SourceKind::AudioOutput { device: "speakers".into() }).unwrap();
        let desktop = id(&doc, "Desktop");
        let isolates = |doc: &Studio| plan(doc, &[desktop]).isolates(Some("headphones"));
        assert!(!plan(&doc, &[desktop]).monitoring() && !isolates(&doc));
        // The monitor plays on another device than the captured one.
        doc.set_monitor("Desktop", true).unwrap();
        assert!(plan(&doc, &[desktop]).monitoring() && !isolates(&doc));
        assert!(plan(&doc, &[desktop]).isolates(Some("speakers")));
        // The default output is the one captured.
        doc.update_source(desktop, SourceKind::AudioOutput { device: String::new() }).unwrap();
        assert!(isolates(&doc));
        doc.set_monitor("Desktop", false).unwrap();
        assert!(!isolates(&doc));
    }

    #[test]
    fn the_virtual_microphone_is_not_captured_back() {
        let mut doc = Studio::default();
        doc.add_source(None, "Desktop", SourceKind::AudioOutput { device: "speakers".into() }).unwrap();
        let desktop = id(&doc, "Desktop");
        let mut sound = plan(&doc, &[desktop]);
        sound.call = Some("cable".into());
        assert!(!sound.isolates(None) && !sound.loops("speakers", None));
        sound.call = Some("speakers".into());
        assert!(sound.isolates(None) && sound.loops("speakers", None));
    }

    #[test]
    fn every_player_has_a_channel_of_its_own_that_starts_from_the_old_shared_one() {
        let mut doc = Studio::default();
        // As saved while there was one channel for everything.
        doc.set_level("Media", Some(0.5), None).unwrap();
        doc.add_source(None, "Song", SourceKind::MusicPlaylist { files: vec!["a.mp3".into()] }).unwrap();
        doc.add_source(None, "Clip", SourceKind::Video { path: "a.mp4".into(), looping: true }).unwrap();
        doc.add_source(None, "Clip", SourceKind::Video { path: "b.mp4".into(), looping: true }).unwrap();
        let channels = |doc: &Studio| plan(doc, &[]).players.iter().map(|p| (p.name.clone(), p.level.gain, p.level.monitor)).collect::<Vec<_>>();
        assert_eq!(channels(&doc), [("Clip".to_string(), 0.5, false), ("Clip 2".to_string(), 0.5, false), ("Song".to_string(), 0.5, false)]);
        doc.set_level("Song", Some(2.0), None).unwrap();
        assert!(doc.level("Song").gain == 2.0 && doc.level("Clip").gain == 0.5);
        // The level stays with the source under its new name.
        doc.rename_source(id(&doc, "Clip"), "Intro").unwrap();
        assert!(doc.level("Intro").gain == 0.5);
        // The streamer hears alerts unless they say otherwise; an unrelated source starts anew.
        assert!(doc.level(ALERTS).monitor && doc.level(ALERTS).gain == 0.5);
        doc.set_monitor(ALERTS, false).unwrap();
        assert!(!doc.level(ALERTS).monitor);
        assert_eq!(doc.level("Mic"), Level::default());
    }

    #[test]
    fn monitor_is_saved_only_when_on() {
        let mut doc = Studio::default();
        doc.set_level("Media", Some(0.5), None).unwrap();
        assert!(serde_json::to_value(doc.audio.level("Media")).unwrap().get("monitor").is_none());
        doc.set_monitor("Media", true).unwrap();
        let saved = serde_json::to_value(doc.audio.level("Media")).unwrap();
        let loaded: Level = serde_json::from_value(saved).unwrap();
        assert!(loaded.monitor && loaded.gain == 0.5);
    }

    fn entry(name: &str, exe: &str, live: bool) -> (String, String, bool) {
        (name.into(), exe.into(), live)
    }

    #[test]
    fn a_window_takes_its_sound_with_it() {
        let mut doc = Studio::default();
        doc.add_source(None, "Game", window("one.exe", false)).unwrap();
        let game = id(&doc, "Game");
        assert!(heard(&doc, &[game]).is_empty());
        doc.update_source(game, window("one.exe", true)).unwrap();
        assert_eq!(heard(&doc, &[game]), [entry("Game", "one.exe", true)]);
        // Another window, the same channel.
        doc.update_source(game, window("two.exe", true)).unwrap();
        assert_eq!(heard(&doc, &[game]), [entry("Game", "two.exe", true)]);
        assert_eq!(heard(&doc, &[]), [entry("Game", "two.exe", false)]);
    }

    #[test]
    fn saved_windows_without_the_option_load_as_before() {
        let saved = serde_json::json!({ "kind": "window_capture", "title": "t", "class": "c", "exe": "game.exe" });
        let kind: SourceKind = serde_json::from_value(saved.clone()).unwrap();
        assert!(!kind.has_sound());
        // Nothing new is written for a source that does not use it.
        assert_eq!(serde_json::to_value(&kind).unwrap(), saved);
        let heard = window("game.exe", true);
        assert_eq!(serde_json::from_value::<SourceKind>(serde_json::to_value(&heard).unwrap()).unwrap(), heard);
    }

    #[test]
    fn a_program_is_captured_once() {
        let mut doc = Studio::default();
        doc.add_source(None, "Window", window("Game.exe", true)).unwrap();
        doc.add_source(None, "Sound", SourceKind::AppAudio { exe: "game.exe".into() }).unwrap();
        let (seen, sound) = (id(&doc, "Window"), id(&doc, "Sound"));
        assert_eq!(heard(&doc, &[seen, sound]), [entry("Sound", "game.exe", true)]);
        // The one on screen speaks for the program.
        assert_eq!(heard(&doc, &[seen]), [entry("Window", "Game.exe", true)]);
    }
}
