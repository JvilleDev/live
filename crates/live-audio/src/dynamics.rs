//! The audio filters: gain, noise gate, compressor and limiter for interleaved stereo, with linked
//! channels. A chain runs them in order, each with its own memory.

use crate::SAMPLE_RATE;

const GATE_HOLD_SECS: f32 = 0.15;

/// One step of a sound's chain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AudioFilter {
    Gain { db: f32 },
    /// Silences what is below the threshold.
    Gate { threshold_db: f32 },
    Compressor { threshold_db: f32, ratio: f32 },
    /// Holds peaks at the threshold.
    Limiter { threshold_db: f32 },
}

fn coef(seconds: f32) -> f32 {
    (-1.0 / (seconds * SAMPLE_RATE as f32)).exp()
}

/// What one gate or compressor remembers from the samples before.
#[derive(Debug, Default, Clone, Copy)]
struct Dynamics {
    gate_env: f32,
    gate_gain: f32,
    gate_hold: u32,
    comp_env: f32,
}

impl Dynamics {
    fn gate(&mut self, buf: &mut [f32], threshold_db: f32) {
        let threshold = 10f32.powf(threshold_db / 20.0);
        let (open_c, close_c, env_c) = (coef(0.005), coef(0.1), coef(0.02));
        for frame in buf.chunks_exact_mut(2) {
            let level = frame[0].abs().max(frame[1].abs());
            self.gate_env = level.max(self.gate_env * env_c);
            if self.gate_env >= threshold {
                self.gate_hold = (GATE_HOLD_SECS * SAMPLE_RATE as f32) as u32;
            }
            let open = self.gate_hold > 0;
            self.gate_hold = self.gate_hold.saturating_sub(1);
            let (target, c) = if open { (1.0, open_c) } else { (0.0, close_c) };
            self.gate_gain = target + (self.gate_gain - target) * c;
            frame[0] *= self.gate_gain;
            frame[1] *= self.gate_gain;
        }
    }

    /// An infinite ratio makes it a limiter.
    fn compress(&mut self, buf: &mut [f32], threshold_db: f32, ratio: f32, attack: f32) {
        let (attack, release) = (coef(attack), coef(0.06));
        for frame in buf.chunks_exact_mut(2) {
            let level = frame[0].abs().max(frame[1].abs());
            let c = if level > self.comp_env { attack } else { release };
            self.comp_env = level + (self.comp_env - level) * c;
            let over = 20.0 * self.comp_env.max(1e-6).log10() - threshold_db;
            if over > 0.0 {
                let g = 10f32.powf(-over * (1.0 - 1.0 / ratio.max(1.0)) / 20.0);
                frame[0] *= g;
                frame[1] *= g;
            }
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Chain {
    steps: Vec<(AudioFilter, Dynamics)>,
}

impl Chain {
    /// Take these filters, keeping the memory of the steps that are still the same kind.
    pub(crate) fn follow(&mut self, filters: &[AudioFilter]) {
        if self.steps.len() == filters.len() && self.steps.iter().zip(filters).all(|(s, f)| s.0 == *f) {
            return;
        }
        self.steps = filters
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let kept = self.steps.get(i).filter(|s| std::mem::discriminant(&s.0) == std::mem::discriminant(f));
                (*f, kept.map_or_else(Dynamics::default, |s| s.1))
            })
            .collect();
    }

    pub(crate) fn process(&mut self, buf: &mut [f32]) {
        for (filter, state) in &mut self.steps {
            match *filter {
                AudioFilter::Gain { db } => {
                    let gain = 10f32.powf(db / 20.0);
                    buf.iter_mut().for_each(|v| *v *= gain);
                }
                AudioFilter::Gate { threshold_db } => state.gate(buf, threshold_db),
                AudioFilter::Compressor { threshold_db, ratio } => state.compress(buf, threshold_db, ratio, 0.006),
                AudioFilter::Limiter { threshold_db } => state.compress(buf, threshold_db, f32::INFINITY, 0.001),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(level: f32, gate: Option<f32>, compress: bool) -> f32 {
        let mut chain = Chain::default();
        let mut filters = Vec::new();
        filters.extend(gate.map(|threshold_db| AudioFilter::Gate { threshold_db }));
        filters.extend(compress.then_some(AudioFilter::Compressor { threshold_db: -18.0, ratio: 4.0 }));
        chain.follow(&filters);
        let mut buf = vec![level; SAMPLE_RATE as usize * 2];
        chain.process(&mut buf);
        buf[buf.len() - 1]
    }

    #[test]
    fn gate_silences_noise_and_passes_voice() {
        assert!(settle(0.003, Some(-40.0), false) < 1e-4);
        assert!((settle(0.1, Some(-40.0), false) - 0.1).abs() < 1e-3);
    }

    #[test]
    fn compressor_reduces_loud_only() {
        assert!((settle(0.05, None, true) - 0.05).abs() < 1e-4);
        // 0 dBFS is 18 dB over; at 4:1 it comes out 13.5 dB lower.
        let out = settle(1.0, None, true);
        assert!((20.0 * out.log10() + 13.5).abs() < 0.3, "{out}");
    }
}
