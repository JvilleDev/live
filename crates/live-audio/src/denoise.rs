//! Noise suppression for a voice (RNNoise): what is not speech is turned down. It works on 10 ms
//! frames of mono, so the sound comes out mono and that much later.

use nnnoiseless::DenoiseState;

const FRAME: usize = DenoiseState::FRAME_SIZE;
/// RNNoise takes samples in the range of 16-bit PCM.
const SCALE: f32 = 32768.0;

/// One frame being filled while the previous one, already cleaned, goes out.
pub(crate) struct Denoise {
    state: Box<DenoiseState<'static>>,
    input: [f32; FRAME],
    output: [f32; FRAME],
    at: usize,
}

impl Default for Denoise {
    fn default() -> Self {
        Self { state: DenoiseState::new(), input: [0.0; FRAME], output: [0.0; FRAME], at: 0 }
    }
}

impl Denoise {
    /// Interleaved stereo at 48 kHz, in place.
    pub(crate) fn process(&mut self, buf: &mut [f32]) {
        for frame in buf.chunks_exact_mut(2) {
            self.input[self.at] = (frame[0] + frame[1]) * 0.5 * SCALE;
            frame.fill(self.output[self.at] / SCALE);
            self.at += 1;
            if self.at == FRAME {
                self.state.process_frame(&mut self.output, &self.input);
                self.at = 0;
            }
        }
    }
}
