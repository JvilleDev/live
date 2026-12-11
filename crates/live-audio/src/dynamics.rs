//! Noise gate and compressor for interleaved stereo, with linked channels.

use crate::SAMPLE_RATE;

const COMP_THRESHOLD_DB: f32 = -18.0;
const COMP_RATIO: f32 = 4.0;
const GATE_HOLD_SECS: f32 = 0.15;

fn coef(seconds: f32) -> f32 {
    (-1.0 / (seconds * SAMPLE_RATE as f32)).exp()
}

#[derive(Debug, Default)]
pub struct Dynamics {
    gate_env: f32,
    gate_gain: f32,
    gate_hold: u32,
    comp_env: f32,
}

impl Dynamics {
    /// `gate_db`: samples below this level are silenced. `compress`: tame peaks above -18 dB.
    pub fn process(&mut self, buf: &mut [f32], gate_db: Option<f32>, compress: bool) {
        let threshold = gate_db.map(|db| 10f32.powf(db / 20.0));
        let (open_c, close_c, env_c) = (coef(0.005), coef(0.1), coef(0.02));
        let (attack, release) = (coef(0.006), coef(0.06));
        for frame in buf.chunks_exact_mut(2) {
            let mut level = frame[0].abs().max(frame[1].abs());
            if let Some(t) = threshold {
                self.gate_env = level.max(self.gate_env * env_c);
                if self.gate_env >= t {
                    self.gate_hold = (GATE_HOLD_SECS * SAMPLE_RATE as f32) as u32;
                }
                let open = self.gate_hold > 0;
                self.gate_hold = self.gate_hold.saturating_sub(1);
                let (target, c) = if open { (1.0, open_c) } else { (0.0, close_c) };
                self.gate_gain = target + (self.gate_gain - target) * c;
                frame[0] *= self.gate_gain;
                frame[1] *= self.gate_gain;
                level *= self.gate_gain;
            }
            if compress {
                let c = if level > self.comp_env { attack } else { release };
                self.comp_env = level + (self.comp_env - level) * c;
                let over = 20.0 * self.comp_env.max(1e-6).log10() - COMP_THRESHOLD_DB;
                if over > 0.0 {
                    let g = 10f32.powf(-over * (1.0 - 1.0 / COMP_RATIO) / 20.0);
                    frame[0] *= g;
                    frame[1] *= g;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(level: f32, gate: Option<f32>, compress: bool) -> f32 {
        let mut d = Dynamics::default();
        let mut buf = vec![level; SAMPLE_RATE as usize * 2];
        d.process(&mut buf, gate, compress);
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
