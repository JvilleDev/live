//! Mixer driven by its own sample clock: output chunk N covers samples [N*1024, (N+1)*1024).
//! Each source contributes what it has; a starved source contributes silence, an over-full source
//! is trimmed (bounded latency, no unbounded queues).

use crate::dynamics::{AudioFilter, Chain};
use crate::{AAC_FRAME, CHANNELS, ring::Consumer};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

/// A microphone peak from here up is taken for a voice (-35 dBFS).
const VOICE: f32 = 0.0178;
/// How far a ducked sound goes down (-12 dB).
const DUCKED: f32 = 0.25;
/// Chunks a voice is still considered there after its last loud one (about half a second).
const VOICE_HOLD: u32 = 24;
/// Loud chunks of a muted microphone before it counts as talking (about a quarter of a second),
/// and the quiet ones in a row that start the count again (about a second).
const TALK_CHUNKS: u32 = 12;
const TALK_GAP: u32 = 47;

/// Shared, lock-free controls and meters for one source.
pub struct SourceHandle {
    pub name: String,
    gain: AtomicU32,
    muted: AtomicBool,
    /// Metered but left out of the mix.
    off_air: AtomicBool,
    peak: AtomicU32,
    rms: AtomicU32,
    clipped: AtomicBool,
    underruns: AtomicU32,
    filters: Mutex<Vec<AudioFilter>>,
    /// A microphone: its voice ducks the others.
    voice: AtomicBool,
    /// Goes down while somebody talks.
    duck: AtomicBool,
    /// Copied into `MixedChunk::monitor`, for the streamer's own ears.
    monitor: AtomicBool,
}

impl SourceHandle {
    /// What the sound goes through before the volume, in this order.
    pub fn set_filters(&self, filters: &[AudioFilter]) {
        let mut current = self.filters.lock().unwrap();
        if *current != filters {
            current.clear();
            current.extend_from_slice(filters);
        }
    }

    pub fn set_gain(&self, g: f32) {
        self.gain.store(g.to_bits(), Ordering::Relaxed);
    }
    pub fn is_muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }
    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }
    pub fn set_muted(&self, m: bool) {
        self.muted.store(m, Ordering::Relaxed);
    }
    pub fn set_voice(&self, voice: bool) {
        self.voice.store(voice, Ordering::Relaxed);
    }
    pub fn set_duck(&self, duck: bool) {
        self.duck.store(duck, Ordering::Relaxed);
    }
    /// Also send what this source adds to the mix to the monitor output.
    pub fn set_monitor(&self, monitor: bool) {
        self.monitor.store(monitor, Ordering::Relaxed);
    }
    pub fn set_live(&self, live: bool) {
        self.off_air.store(!live, Ordering::Relaxed);
    }
    /// Peak of the last mixed chunk, linear (1.0 = 0 dBFS).
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }
    pub fn rms(&self) -> f32 {
        f32::from_bits(self.rms.load(Ordering::Relaxed))
    }
    pub fn clipped(&self) -> bool {
        self.clipped.load(Ordering::Relaxed)
    }
    pub fn underruns(&self) -> u32 {
        self.underruns.load(Ordering::Relaxed)
    }
}

struct Source {
    handle: Arc<SourceHandle>,
    rx: Consumer,
    scratch: Vec<f32>,
    chain: Chain,
    /// Gain of the ducking, moving between 1 and `DUCKED`.
    ducking: f32,
    /// Samples this source keeps queued on purpose (a player decoding ahead). They do not count
    /// as others falling behind, nor as backlog.
    cushion: usize,
}

pub struct MixedChunk {
    /// Interleaved stereo f32, `AAC_FRAME` frames.
    pub samples: Vec<f32>,
    /// Index of the first sample frame of this chunk on the mixer's clock.
    pub first_sample: u64,
    pub peak: f32,
    /// The monitored sources alone, as they sound in the mix (filters, ducking, volume and mute
    /// applied; limited on its own). `None` while no source is monitored. It never changes
    /// `samples`.
    pub monitor: Option<Vec<f32>>,
}

pub struct Mixer {
    sources: Vec<Source>,
    next_sample: u64,
    /// Maximum samples a source may hold before the oldest are dropped (latency bound).
    max_backlog: usize,
    /// Chunks left of the voice heard last.
    voice_left: u32,
    /// Loud chunks of a muted microphone, and the quiet ones since the last of them.
    muted_loud: u32,
    muted_quiet: u32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self::new()
    }
}

impl Mixer {
    pub fn new() -> Self {
        Self { sources: vec![], next_sample: 0, max_backlog: AAC_FRAME * CHANNELS * 8, voice_left: 0, muted_loud: 0, muted_quiet: 0 }
    }

    /// Whether somebody is talking into a muted microphone that is on screen.
    pub fn talking_muted(&self) -> bool {
        self.muted_loud >= TALK_CHUNKS
    }

    pub fn add_source(&mut self, name: &str, rx: Consumer, gain: f32) -> Arc<SourceHandle> {
        self.add_buffered(name, rx, gain, 0)
    }

    /// A source that delivers up to `cushion` samples ahead of time, such as a file player.
    pub fn add_buffered(&mut self, name: &str, rx: Consumer, gain: f32, cushion: usize) -> Arc<SourceHandle> {
        let h = Arc::new(SourceHandle {
            name: name.into(),
            gain: AtomicU32::new(gain.to_bits()),
            muted: AtomicBool::new(false),
            off_air: AtomicBool::new(false),
            peak: AtomicU32::new(0),
            rms: AtomicU32::new(0),
            clipped: AtomicBool::new(false),
            underruns: AtomicU32::new(0),
            filters: Mutex::default(),
            voice: AtomicBool::new(false),
            duck: AtomicBool::new(false),
            monitor: AtomicBool::new(false),
        });
        self.sources.push(Source { handle: h.clone(), rx, scratch: vec![0.0; AAC_FRAME * CHANNELS], chain: Chain::default(), ducking: 1.0, cushion });
        h
    }

    pub fn remove_source(&mut self, handle: &Arc<SourceHandle>) {
        self.sources.retain(|s| !Arc::ptr_eq(&s.handle, handle));
    }

    /// Produce the next chunk if every source can supply it or `force_pad` allows silence-padding.
    /// Call from a thread paced by wall-clock time; returns None when nothing was produced.
    pub fn next_chunk(&mut self, force_pad: bool) -> Option<MixedChunk> {
        let need = AAC_FRAME * CHANNELS;
        // Wait for every device, so a source that is merely a few milliseconds behind is not cut
        // with silence; one that stops delivering is skipped once another has queued 3 chunks.
        let ready = !self.sources.is_empty() && self.sources.iter().all(|s| s.rx.available() >= need);
        if !force_pad && !ready && !self.sources.iter().any(|s| s.rx.available() >= s.cushion + need * 3) {
            return None;
        }
        let mut out = vec![0.0f32; need];
        let mut monitor: Option<Vec<f32>> = None;
        // Heard in the chunk before this one; a fiftieth of a second late is not noticed.
        let talking = self.voice_left > 0;
        let (mut heard_voice, mut heard_muted) = (false, false);
        // Per frame: down in about 50 ms, back up in about 400 ms.
        let step = |seconds: f32| (-1.0 / (seconds * crate::SAMPLE_RATE as f32)).exp();
        let (down, up) = (step(0.05), step(0.4));
        for s in &mut self.sources {
            let avail = s.rx.available();
            if avail > s.cushion + self.max_backlog {
                s.rx.skip(avail - s.cushion - need); // keep the newest, drop the stale excess
            }
            let got = s.rx.pop(&mut s.scratch[..need]);
            if got < need {
                s.scratch[got..need].fill(0.0);
                s.handle.underruns.fetch_add(1, Ordering::Relaxed);
            }
            // While they are being changed, the chunk goes through the previous ones.
            if let Ok(filters) = s.handle.filters.try_lock() {
                s.chain.follow(&filters);
            }
            s.chain.process(&mut s.scratch[..need]);
            let muted = s.handle.muted.load(Ordering::Relaxed);
            let heard = !s.handle.off_air.load(Ordering::Relaxed);
            if s.handle.voice.load(Ordering::Relaxed) && heard && s.scratch[..need].iter().any(|v| v.abs() >= VOICE) {
                if muted {
                    heard_muted = true;
                } else {
                    heard_voice = true;
                }
            }
            let target = if talking && s.handle.duck.load(Ordering::Relaxed) { DUCKED } else { 1.0 };
            let c = if target < s.ducking { down } else { up };
            for frame in s.scratch[..need].chunks_exact_mut(CHANNELS) {
                s.ducking = target + (s.ducking - target) * c;
                for v in frame {
                    *v *= s.ducking;
                }
            }
            let gain = if muted { 0.0 } else { f32::from_bits(s.handle.gain.load(Ordering::Relaxed)) };
            let (mut peak, mut sq) = (0.0f32, 0.0f32);
            for (o, v) in out.iter_mut().zip(&s.scratch[..need]) {
                let x = v * gain;
                if heard {
                    *o += x;
                }
                peak = peak.max(x.abs());
                sq += x * x;
            }
            if s.handle.monitor.load(Ordering::Relaxed) {
                let bus = monitor.get_or_insert_with(|| vec![0.0; need]);
                if heard {
                    for (o, v) in bus.iter_mut().zip(&s.scratch[..need]) {
                        *o += v * gain;
                    }
                }
            }
            s.handle.peak.store(peak.to_bits(), Ordering::Relaxed);
            s.handle.rms.store((sq / need as f32).sqrt().to_bits(), Ordering::Relaxed);
            s.handle.clipped.store(peak > 1.0, Ordering::Relaxed);
        }
        self.voice_left = if heard_voice { VOICE_HOLD } else { self.voice_left.saturating_sub(1) };
        if heard_muted {
            (self.muted_loud, self.muted_quiet) = (self.muted_loud.saturating_add(1), 0);
        } else {
            self.muted_quiet = self.muted_quiet.saturating_add(1);
            if self.muted_quiet > TALK_GAP {
                self.muted_loud = 0;
            }
        }
        let peak = limit(&mut out);
        if let Some(bus) = &mut monitor {
            limit(bus);
        }
        let first_sample = self.next_sample;
        self.next_sample += AAC_FRAME as u64;
        Some(MixedChunk { samples: out, first_sample, peak, monitor })
    }
}

/// Transparent below the knee, smooth saturation above it, hard-bounded to +-1.0.
/// Returns the post-limiter peak.
pub fn limit(buf: &mut [f32]) -> f32 {
    const KNEE: f32 = 0.8;
    let mut peak = 0.0f32;
    for v in buf.iter_mut() {
        let a = v.abs();
        if a > KNEE {
            let over = a - KNEE;
            let room = 1.0 - KNEE;
            let shaped = KNEE + room * (over / room).tanh();
            *v = shaped.copysign(*v);
        }
        peak = peak.max(v.abs());
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::ring;

    #[test]
    fn limiter_bounds_and_is_transparent_below_knee() {
        let mut b = [0.5, -0.5, 3.0, -10.0];
        let p = limit(&mut b);
        assert_eq!(b[0], 0.5);
        assert!(b.iter().all(|v| v.abs() <= 1.0) && p <= 1.0);
        assert!(b[2] > 0.8 && b[3] < -0.8);
    }

    #[test]
    fn a_voice_ducks_the_others_and_is_noticed_while_muted() {
        let (mic_tx, mic_rx) = ring(1 << 16);
        let (music_tx, music_rx) = ring(1 << 16);
        let mut m = Mixer::new();
        let mic = m.add_source("mic", mic_rx, 1.0);
        let music = m.add_source("music", music_rx, 1.0);
        mic.set_voice(true);
        music.set_duck(true);
        let run = |m: &mut Mixer, voice: f32, chunks: usize| {
            for _ in 0..chunks {
                mic_tx.push(&vec![voice; AAC_FRAME * CHANNELS]);
                music_tx.push(&vec![0.4; AAC_FRAME * CHANNELS]);
                m.next_chunk(false).unwrap();
            }
        };
        run(&mut m, 0.2, 20);
        assert!((music.peak() - 0.1).abs() < 0.01, "{}", music.peak());
        assert!(!m.talking_muted());
        run(&mut m, 0.0, 200);
        assert!((music.peak() - 0.4).abs() < 0.01, "{}", music.peak());
        mic.set_muted(true);
        run(&mut m, 0.2, TALK_CHUNKS as usize);
        assert!(m.talking_muted() && (music.peak() - 0.4).abs() < 0.01);
        run(&mut m, 0.0, TALK_GAP as usize + 1);
        assert!(!m.talking_muted());
    }

    #[test]
    fn monitoring_copies_a_source_without_touching_the_mix() {
        let (p1, c1) = ring(1 << 16);
        let (p2, c2) = ring(1 << 16);
        let mut m = Mixer::new();
        let music = m.add_source("music", c1, 0.5);
        let _other = m.add_source("other", c2, 1.0);
        let run = |m: &mut Mixer| {
            p1.push(&vec![0.4; AAC_FRAME * CHANNELS]);
            p2.push(&vec![0.2; AAC_FRAME * CHANNELS]);
            m.next_chunk(false).unwrap()
        };
        let before = run(&mut m);
        assert!(before.monitor.is_none());
        music.set_monitor(true);
        let on = run(&mut m);
        assert_eq!(on.samples, before.samples);
        // Only the monitored source, at the channel's volume.
        assert!(on.monitor.unwrap().iter().all(|v| (v - 0.2).abs() < 1e-6));
        music.set_muted(true);
        assert!(run(&mut m).monitor.unwrap().iter().all(|v| *v == 0.0));
        music.set_muted(false);
        // Off screen: not in the program, so not in the monitor either.
        music.set_live(false);
        assert!(run(&mut m).monitor.unwrap().iter().all(|v| *v == 0.0));
        music.set_monitor(false);
        assert!(run(&mut m).monitor.is_none());
    }

    #[test]
    fn a_players_cushion_does_not_cut_off_a_late_device() {
        let (mic_tx, mic_rx) = ring(1 << 16);
        let (player_tx, player_rx) = ring(1 << 16);
        let mut m = Mixer::new();
        let mic = m.add_source("mic", mic_rx, 1.0);
        let cushion = AAC_FRAME * CHANNELS * 5;
        let _player = m.add_buffered("player", player_rx, 1.0, cushion);
        player_tx.push(&vec![0.1; cushion + AAC_FRAME * CHANNELS]);
        assert!(m.next_chunk(false).is_none());
        mic_tx.push(&vec![0.2; AAC_FRAME * CHANNELS]);
        assert!(m.next_chunk(false).is_some());
        assert_eq!(mic.underruns(), 0);
    }

    #[test]
    fn mixes_gain_mute_and_pads_silence() {
        let (p1, c1) = ring(1 << 16);
        let (p2, c2) = ring(1 << 16);
        let mut m = Mixer::new();
        let a = m.add_source("a", c1, 0.5);
        let b = m.add_source("b", c2, 1.0);
        p1.push(&vec![0.4; AAC_FRAME * 2]);
        p2.push(&vec![0.2; AAC_FRAME * 2]);
        let c = m.next_chunk(false).unwrap();
        assert!((c.samples[0] - 0.4).abs() < 1e-6); // 0.4*0.5 + 0.2
        b.set_muted(true);
        // One source alone: wait for the other, until three chunks are queued.
        p1.push(&vec![0.4; AAC_FRAME * 2]);
        assert!(m.next_chunk(false).is_none());
        p1.push(&vec![0.4; AAC_FRAME * 4]);
        let c = m.next_chunk(false).unwrap();
        assert!((c.samples[0] - 0.2).abs() < 1e-6);
        assert_eq!(c.first_sample, AAC_FRAME as u64);
        // Drain the backlog; then nothing and no forced padding -> no chunk; forced -> silence.
        while m.next_chunk(true).is_some_and(|c| c.samples[0] != 0.0) {}
        // nothing available and no forced padding -> no chunk; forced -> silence + underrun counted
        assert!(m.next_chunk(false).is_none());
        let c = m.next_chunk(true).unwrap();
        assert!(c.samples.iter().all(|v| *v == 0.0));
        assert!(a.underruns() >= 1);
    }
}
