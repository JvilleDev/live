//! Mixer driven by its own sample clock: output chunk N covers samples [N*1024, (N+1)*1024).
//! Each source contributes what it has; a starved source contributes silence, an over-full source
//! is trimmed (bounded latency, no unbounded queues).

use crate::dynamics::Dynamics;
use crate::{AAC_FRAME, CHANNELS, ring::Consumer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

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
    gate_db: AtomicU32,
    compress: AtomicBool,
}

impl SourceHandle {
    /// Noise gate threshold (`None` disables it) and compressor.
    pub fn set_filters(&self, gate_db: Option<f32>, compress: bool) {
        self.gate_db.store(gate_db.unwrap_or(f32::NAN).to_bits(), Ordering::Relaxed);
        self.compress.store(compress, Ordering::Relaxed);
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
    dynamics: Dynamics,
}

pub struct MixedChunk {
    /// Interleaved stereo f32, `AAC_FRAME` frames.
    pub samples: Vec<f32>,
    /// Index of the first sample frame of this chunk on the mixer's clock.
    pub first_sample: u64,
    pub peak: f32,
}

pub struct Mixer {
    sources: Vec<Source>,
    next_sample: u64,
    /// Maximum samples a source may hold before the oldest are dropped (latency bound).
    max_backlog: usize,
}

impl Default for Mixer {
    fn default() -> Self {
        Self::new()
    }
}

impl Mixer {
    pub fn new() -> Self {
        Self { sources: vec![], next_sample: 0, max_backlog: AAC_FRAME * CHANNELS * 8 }
    }

    pub fn add_source(&mut self, name: &str, rx: Consumer, gain: f32) -> Arc<SourceHandle> {
        let h = Arc::new(SourceHandle {
            name: name.into(),
            gain: AtomicU32::new(gain.to_bits()),
            muted: AtomicBool::new(false),
            off_air: AtomicBool::new(false),
            peak: AtomicU32::new(0),
            rms: AtomicU32::new(0),
            clipped: AtomicBool::new(false),
            underruns: AtomicU32::new(0),
            gate_db: AtomicU32::new(f32::NAN.to_bits()),
            compress: AtomicBool::new(false),
        });
        self.sources.push(Source { handle: h.clone(), rx, scratch: vec![0.0; AAC_FRAME * CHANNELS], dynamics: Dynamics::default() });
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
        if !force_pad && !ready && !self.sources.iter().any(|s| s.rx.available() >= need * 3) {
            return None;
        }
        let mut out = vec![0.0f32; need];
        for s in &mut self.sources {
            let avail = s.rx.available();
            if avail > self.max_backlog {
                s.rx.skip(avail - need); // keep the newest chunk, drop the stale excess
            }
            let got = s.rx.pop(&mut s.scratch[..need]);
            if got < need {
                s.scratch[got..need].fill(0.0);
                s.handle.underruns.fetch_add(1, Ordering::Relaxed);
            }
            let gate = f32::from_bits(s.handle.gate_db.load(Ordering::Relaxed));
            let compress = s.handle.compress.load(Ordering::Relaxed);
            s.dynamics.process(&mut s.scratch[..need], (!gate.is_nan()).then_some(gate), compress);
            let gain = if s.handle.muted.load(Ordering::Relaxed) { 0.0 } else { f32::from_bits(s.handle.gain.load(Ordering::Relaxed)) };
            let heard = !s.handle.off_air.load(Ordering::Relaxed);
            let (mut peak, mut sq) = (0.0f32, 0.0f32);
            for (o, v) in out.iter_mut().zip(&s.scratch[..need]) {
                let x = v * gain;
                if heard {
                    *o += x;
                }
                peak = peak.max(x.abs());
                sq += x * x;
            }
            s.handle.peak.store(peak.to_bits(), Ordering::Relaxed);
            s.handle.rms.store((sq / need as f32).sqrt().to_bits(), Ordering::Relaxed);
            s.handle.clipped.store(peak > 1.0, Ordering::Relaxed);
        }
        let peak = limit(&mut out);
        let first_sample = self.next_sample;
        self.next_sample += AAC_FRAME as u64;
        Some(MixedChunk { samples: out, first_sample, peak })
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
