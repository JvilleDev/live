//! The audio thread: one capture per audio source, mixing the ones on screen, and the
//! AAC feed of whatever output is running. Captures restart when a device is unplugged, the Windows
//! default changes or an application is reopened.

use crate::{
    media::Feed,
    output::SessionSlot,
    studio::{Level, Studio, WEB_AUDIO},
};
use live_scene::{FilterKind, Source, SourceId, SourceKind};
use live_audio::{AAC_FRAME, AudioCapture, AudioFilter, CaptureKind, Mixer, SAMPLE_RATE, SourceHandle, ring};
use live_encoder::aac::AacEncoder;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicI64, Ordering},
};
use std::time::{Duration, Instant};

/// An audio source of the collection.
#[derive(Clone, PartialEq)]
pub(crate) struct Input {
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
            FilterKind::NoiseGate { threshold_db } => Some(AudioFilter::Gate { threshold_db }),
            FilterKind::Compressor { threshold_db, ratio } => Some(AudioFilter::Compressor { threshold_db, ratio }),
            FilterKind::Limiter { threshold_db } => Some(AudioFilter::Limiter { threshold_db }),
            FilterKind::ColorCorrection { .. } | FilterKind::ChromaKey { .. } => None,
        })
        .collect()
}

/// What to capture and what to mix.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Plan {
    pub inputs: Vec<Input>,
    /// Level of the "Media" channel.
    pub media: Level,
}

/// Every audio source placed in some scene; those among `on_air` are heard.
pub(crate) fn plan(doc: &Studio, on_air: &[SourceId]) -> Plan {
    let placed = |id: SourceId| doc.collection.scenes.iter().any(|s| s.items.iter().any(|i| i.source == id));
    let mut inputs: Vec<Input> = doc
        .collection
        .sources
        .values()
        .filter(|s| s.kind.is_audio() && placed(s.id))
        .map(|s| Input { name: s.name.clone(), kind: s.kind.clone(), live: on_air.contains(&s.id), level: doc.audio.level(&s.name), filters: filters(s) })
        .collect();
    let rank = |k: &SourceKind| match k {
        SourceKind::AudioInput { .. } => 0,
        SourceKind::AudioOutput { .. } => 1,
        _ => 2,
    };
    inputs.sort_by(|a, b| (rank(&a.kind), &a.name).cmp(&(rank(&b.kind), &b.name)));
    Plan { inputs, media: doc.audio.level(MEDIA) }
}

impl Plan {
    /// Whether this application's own sounds (alerts, web widgets) reach viewers by capture.
    pub fn hears_this_app(&self) -> bool {
        match self.inputs.iter().find(|i| matches!(&i.kind, SourceKind::AppAudio { exe } if exe == WEB_AUDIO)) {
            Some(web) => web.live,
            None => self.inputs.iter().any(|i| i.live && matches!(i.kind, SourceKind::AudioOutput { .. })),
        }
    }
}

/// A mixer channel as the rest of the engine sees it. No handles while it is not capturing.
#[derive(Clone)]
pub(crate) struct Channel {
    pub name: String,
    pub live: bool,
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
    /// Video and music players waiting to join the mix.
    incoming: Mutex<Vec<Feed>>,
    pub drift_ms: AtomicI64,
    pub has_drift: AtomicBool,
}

impl AudioShared {
    pub fn apply(&self, plan: &Plan) {
        let mut current = self.settings.lock().unwrap();
        if *current != *plan {
            *current = plan.clone();
            self.changed.store(true, Ordering::Release);
        }
    }

    /// Mix a player's sound into the "Media" channel until the player is dropped.
    pub fn play(&self, feed: Feed) {
        self.incoming.lock().unwrap().push(feed);
        self.changed.store(true, Ordering::Release);
    }

    pub fn channels(&self) -> Vec<Channel> {
        self.channels.lock().unwrap().clone()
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
    let processes = if apart.is_empty() { Vec::new() } else { live_audio::processes() };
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
                out.extend(other_applications(&apart).into_iter().map(|pid| (name.clone(), Ok(CaptureKind::Process(pid)))));
            }
            SourceKind::AudioOutput { device: id } => out.push((name, device(id, false).map(CaptureKind::Output))),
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
/// (web widgets and alert sounds).
fn other_applications(apart: &[String]) -> Vec<u32> {
    let all = live_audio::processes();
    let own = std::process::id();
    let separate: Vec<u32> = apart.iter().filter_map(|app| if app == WEB_AUDIO { Some(own) } else { live_audio::root_process(&all, app) }).collect();
    // The very processes that are playing: several unrelated ones can share a name.
    let mut playing: Vec<u32> = live_audio::playing_processes();
    playing.retain(|pid| all.iter().find(|p| p.pid == *pid).is_some_and(|p| !apart.iter().any(|app| app.eq_ignore_ascii_case(&p.exe))));
    playing.push(own);
    live_audio::rest_of_system(&all, &playing, &separate)
}

struct Running {
    name: String,
    kind: CaptureKind,
    capture: AudioCapture,
    handle: Arc<SourceHandle>,
}

/// A player in the mix.
type Playing = (Arc<SourceHandle>, std::sync::Weak<()>);

const MEDIA: &str = "Media";
pub(crate) const STREAM_AUDIO_KBPS: u32 = 160;

/// Add new players and drop the ones that ended.
fn follow_media(shared: &AudioShared, mixer: &mut Mixer, media: &mut Vec<Playing>) {
    for feed in shared.incoming.lock().unwrap().drain(..) {
        media.push((mixer.add_source(MEDIA, feed.rx, 1.0), feed.alive));
    }
    media.retain(|(handle, alive)| {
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
        .map(|i| Channel { name: i.name.clone(), live: i.live, input: matches!(i.kind, SourceKind::AudioInput { .. }), handles: vec![], error: None })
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
    if let Some((handle, _)) = media.last() {
        channels.push(Channel { name: MEDIA.into(), live: true, input: false, handles: vec![handle.clone()], error: None });
    }
    *shared.channels.lock().unwrap() = channels;
}

/// Gain, mute, what is on air and each source's filters.
fn set_controls(plan: &Plan, running: &[Running], media: &[Playing]) {
    for (handle, _) in media {
        handle.set_gain(plan.media.gain);
        handle.set_muted(plan.media.muted);
    }
    for r in running {
        let Some(input) = plan.inputs.iter().find(|i| i.name == r.name) else { continue };
        r.handle.set_gain(input.level.gain);
        r.handle.set_muted(input.level.muted);
        r.handle.set_live(input.live);
        r.handle.set_filters(&input.filters);
    }
}

pub(crate) fn start(shared: Arc<AudioShared>, slot: SessionSlot, stop: Arc<AtomicBool>) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("live-audio".into())
        .spawn(move || run(&shared, slot, &stop))
        .ok()
}

fn run(shared: &AudioShared, slot: SessionSlot, stop: &AtomicBool) {
    let mut mixer = Mixer::new();
    let mut running: Vec<Running> = Vec::new();
    let mut media: Vec<Playing> = Vec::new();
    let mut checked: Option<Instant> = None;
    let mut aac: Option<AacEncoder> = None;
    let mut cur_t0: Option<Instant> = None;
    let (mut idx, mut base_ms) = (0u64, 0u64);
    // When this output's audio began: sample counts are measured from here.
    let mut epoch: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(5));
        let changed = shared.changed.swap(false, Ordering::Acquire);
        let due = checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if changed || due {
            let plan = shared.settings.lock().unwrap().clone();
            follow_media(shared, &mut mixer, &mut media);
            reconcile(shared, &plan, &mut mixer, &mut running, &media);
            set_controls(&plan, &running, &media);
            checked = Some(Instant::now());
        }
        let session = slot.lock().unwrap().clone();
        // Reset the AAC timeline whenever a new session starts.
        if session.as_ref().map(|s| s.t0) != cur_t0 {
            cur_t0 = session.as_ref().map(|s| s.t0);
            idx = 0;
            base_ms = 0;
            shared.has_drift.store(false, Ordering::Relaxed);
            aac = None;
            epoch = None;
        }
        if let (None, Some(s)) = (epoch, session.as_ref()) {
            // Wait for the first device sample; with every channel off there is only silence.
            let first = running.iter().filter_map(|r| r.capture.stats.first_sample.get().copied()).min();
            if let Some(first) = first.or_else(|| running.is_empty().then_some(s.t0)) {
                epoch = Some(first.max(s.t0).max(Instant::now()));
                base_ms = epoch.map_or(0, |e| e.saturating_duration_since(s.t0).as_millis() as u64);
            }
        }
        // Pad with silence only when no device delivers (e.g. loopback with nothing playing).
        let mut pad = epoch.is_some_and(|e| {
            let due = (e.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
            due > (idx + 6) * AAC_FRAME as u64
        });
        while let Some(chunk) = mixer.next_chunk(pad) {
            pad = false;
            let Some(sess) = session.as_ref().filter(|_| epoch.is_some()) else { continue }; // meters only
            if aac.is_none() {
                aac = AacEncoder::new(SAMPLE_RATE, 2, STREAM_AUDIO_KBPS).ok();
            }
            let Some(enc) = aac.as_mut() else { continue };
            let pcm: Vec<i16> = chunk.samples.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
            if let Ok(frames) = enc.encode(&pcm) {
                for f in frames {
                    let ts = base_ms + idx * AAC_FRAME as u64 * 1000 / SAMPLE_RATE as u64;
                    idx += 1;
                    sess.send_audio(f, ts);
                }
            }
            let wall = epoch.map_or(0.0, |e| e.elapsed().as_secs_f64());
            let produced_s = idx as f64 * AAC_FRAME as f64 / SAMPLE_RATE as f64;
            shared.drift_ms.store(((produced_s - wall) * 1000.0) as i64, Ordering::Relaxed);
            shared.has_drift.store(true, Ordering::Relaxed);
        }
    }
}
