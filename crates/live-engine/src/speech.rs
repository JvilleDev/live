//! Local microphone analysis. Capture and Parakeet inference run independently of rendering.

use crate::{
    speech_model,
    text::{self, Bitmap},
};
use live_audio::{AudioCapture, CHANNELS, CaptureKind, SAMPLE_RATE, ring};
use live_scene::TextStyle;
use sherpa_onnx::{
    OfflineModelConfig, OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig,
};
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

const NO_MODEL: &str = "Download the speech model in this source's properties.";
const RATE: usize = 16_000;
const STRIDE: usize = CHANNELS * (SAMPLE_RATE as usize / RATE);
const CAPTION_LIFETIME: Duration = Duration::from_secs(3);
pub(crate) const BUBBLE_BG: [u8; 3] = [40, 34, 31];

#[derive(Default)]
struct Captions {
    partial: String,
    final_text: Option<(String, Instant)>,
    /// Which phrase the newest text belongs to; a partial and its final share it.
    phrase: u64,
    /// The next text starts another phrase.
    ended: bool,
}

impl Captions {
    fn update(&mut self, done: bool, text: String) {
        if self.ended && !text.is_empty() {
            self.phrase += 1;
            self.ended = false;
        }
        if !done {
            self.partial = text;
            return;
        }
        // A final decode that heard nothing keeps what is already on screen.
        let text = if text.is_empty() { std::mem::take(&mut self.partial) } else { text };
        self.partial.clear();
        self.ended = true;
        if !text.is_empty() {
            self.final_text = Some((text, Instant::now()));
        }
    }

    /// The phrase number and its text, empty when there is nothing to show.
    fn current(&self) -> (u64, String) {
        let text = if !self.partial.is_empty() {
            self.partial.clone()
        } else {
            self.final_text
                .as_ref()
                .filter(|(_, at)| at.elapsed() < CAPTION_LIFETIME)
                .map(|(text, _)| text.clone())
                .unwrap_or_default()
        };
        (self.phrase, text)
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    peak: AtomicU32,
    captions: Mutex<Captions>,
    error: Mutex<Option<String>>,
}

pub(crate) struct Listener(Arc<Shared>);

impl Listener {
    pub(crate) fn start(microphone: String, captions: bool) -> Self {
        let state = Arc::new(Shared {
            peak: AtomicU32::new(f32::NAN.to_bits()),
            ..Shared::default()
        });
        let shared = state.clone();
        let spawn = std::thread::Builder::new()
            .name("live-speech".into())
            .spawn(move || {
                if let Err(error) = listen(microphone, captions, &shared) {
                    *shared.error.lock().unwrap() = Some(error);
                    shared.peak.store(f32::NAN.to_bits(), Relaxed);
                    *shared.captions.lock().unwrap() = Captions::default();
                }
            });
        if let Err(error) = spawn {
            *state.error.lock().unwrap() = Some(error.to_string());
        }
        Self(state)
    }

    pub(crate) fn db(&self) -> Option<f32> {
        let peak = f32::from_bits(self.0.peak.load(Relaxed));
        peak.is_finite().then(|| 20.0 * peak.max(1e-5).log10())
    }

    pub(crate) fn caption(&self) -> (u64, String) {
        self.0.captions.lock().unwrap().current()
    }

    pub(crate) fn error(&self) -> Option<String> {
        self.0.error.lock().unwrap().clone()
    }

    /// Stopped for lack of the model, which has been installed since.
    pub(crate) fn can_retry(&self) -> bool {
        self.0.error.lock().unwrap().as_deref() == Some(NO_MODEL) && speech_model::installed().is_some()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.stop.store(true, Relaxed);
    }
}

fn listen(microphone: String, captions: bool, shared: &Shared) -> Result<(), String> {
    let mut recognizer = captions.then(Recognizer::open).transpose()?;
    if shared.stop.load(Relaxed) {
        return Ok(());
    }
    let (producer, consumer) = ring(STRIDE * RATE * 2);
    let capture = AudioCapture::start(CaptureKind::Input(microphone), producer)
        .map_err(|e| format!("Could not open the selected microphone: {e}"))?;
    let window = RATE / 50;
    let mut pcm = vec![0.0f32; STRIDE * window];
    let mut samples = vec![0.0; window];
    let mut front_end = SpeechInput::default();
    let mut last_audio = Instant::now();
    while !shared.stop.load(Relaxed) {
        if !capture.alive() {
            return Err("The selected microphone was disconnected.".into());
        }
        let available = consumer.available();
        if available < pcm.len() {
            if last_audio.elapsed() > Duration::from_millis(200) {
                shared.peak.store(f32::NAN.to_bits(), Relaxed);
            }
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }
        // Skip old audio after a stall rather than building up caption delay.
        if available >= STRIDE * RATE {
            consumer.skip((available - pcm.len()) / STRIDE * STRIDE);
            if let Some(recognizer) = &mut recognizer {
                recognizer.reset();
                shared.captions.lock().unwrap().ended = true;
            }
        }
        let len = consumer.pop(&mut pcm);
        last_audio = Instant::now();
        if let Some(recognizer) = &mut recognizer {
            front_end.convert(&pcm[..len], &mut samples);
            let Some((done, text)) = recognizer.accept(&samples[..len / STRIDE]) else {
                continue;
            };
            shared.captions.lock().unwrap().update(done, recent_words(&text));
        } else {
            let peak = pcm[..len]
                .iter()
                .map(|sample| sample.abs())
                .fold(0.0, f32::max);
            shared.peak.store(peak.to_bits(), Relaxed);
        }
    }
    Ok(())
}

#[derive(Default)]
struct SpeechInput {
    gain: Option<f32>,
}

impl SpeechInput {
    fn convert(&mut self, pcm: &[f32], mono: &mut [f32]) {
        let [left, right, correlation] = pcm.chunks_exact(CHANNELS).fold([0.; 3], |a, frame| {
            [
                a[0] + frame[0] * frame[0],
                a[1] + frame[1] * frame[1],
                a[2] + frame[0] * frame[1],
            ]
        });
        // Some interfaces put the microphone on just one channel. Avoid attenuating it or
        // cancelling the voice if the two channels have opposite polarity.
        let weights = if left > right * 4. || (correlation < 0. && left >= right) {
            [1., 0.]
        } else if right > left * 4. || correlation < 0. {
            [0., 1.]
        } else {
            [0.5, 0.5]
        };
        let mut peak = 0.0f32;
        let mut energy = 0.;
        for (sample, group) in mono.iter_mut().zip(pcm.chunks_exact(STRIDE)) {
            let sum = group
                .chunks_exact(CHANNELS)
                .map(|f| f[0] * weights[0] + f[1] * weights[1])
                .sum::<f32>();
            *sample = sum / (STRIDE / CHANNELS) as f32;
            peak = peak.max(sample.abs());
            energy += *sample * *sample;
        }
        let rms = (energy / mono.len() as f32).sqrt();
        let limit = 0.95 / peak.max(1e-5);
        let gain = if rms >= 0.004 {
            let desired = (0.09 / rms).clamp(1., 4.);
            let old = self.gain.unwrap_or(desired);
            let filtered = (old + 0.10 * (desired - old)).min(limit);
            self.gain = Some(filtered);
            filtered
        } else {
            1.0f32.min(limit)
        };
        for sample in mono {
            *sample *= gain;
        }
    }
}

fn recent_words(text: &str) -> String {
    let mut words = Vec::new();
    let mut length = 0;
    for word in text.split_whitespace().rev() {
        length += word.chars().count() + 1;
        if length > 100 {
            break;
        }
        words.push(word);
    }
    words.reverse();
    words.join(" ")
}

pub(crate) fn bubble(text: &str) -> Result<Bitmap, String> {
    bubble_hiding(text, &[])
}

/// The bubble of `text` with the words set in `hidden` left blank, in the same layout.
pub(crate) fn bubble_hiding(text: &str, hidden: &[bool]) -> Result<Bitmap, String> {
    let style = TextStyle {
        size: 33,
        weight: 700,
        color: [255; 3],
        ..Default::default()
    };
    let (tw, th, glyphs) = text::rasterize_wrapped_hiding(text, &style, 450, hidden)?;
    let (w, body) = (tw + 40, th + 24);
    let h = body + 12;
    let mut pixels = vec![0; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let dx = x.abs_diff(x.clamp(14, w - 15));
            let dy = y.abs_diff(y.clamp(14, body - 15));
            let inside = (y < body && dx * dx + dy * dy <= 14 * 14)
                || (y >= body && x.abs_diff(w / 2) <= h - y);
            if !inside {
                continue;
            }
            let ink = if (20..20 + tw).contains(&x) && (12..12 + th).contains(&y) {
                glyphs[(((y - 12) * tw + x - 20) * 4 + 3) as usize]
            } else {
                0
            };
            let blend = |bg: u8| (bg as u16 + ((255 - bg) as u16 * ink as u16) / 255) as u8;
            let i = ((y * w + x) * 4) as usize;
            let [b, g, r] = BUBBLE_BG;
            pixels[i..i + 4].copy_from_slice(&[blend(b), blend(g), blend(r), 255]);
        }
    }
    Ok((w, h, pixels))
}

struct Recognizer {
    model: Arc<OfflineRecognizer>,
    audio: Vec<f32>,
    pre_roll: Vec<f32>,
    since_decode: usize,
    trailing_quiet: usize,
}

impl Recognizer {
    fn open() -> Result<Self, String> {
        static MODEL_CACHE: Mutex<Weak<OfflineRecognizer>> = Mutex::new(Weak::new());
        let mut cached = MODEL_CACHE.lock().unwrap();
        let model = match cached.upgrade() {
            Some(model) => model,
            None => {
                let model = Arc::new(Self::load_model()?);
                *cached = Arc::downgrade(&model);
                model
            }
        };
        Ok(Self {
            model,
            audio: Vec::with_capacity(6 * RATE),
            pre_roll: Vec::with_capacity(RATE / 8),
            since_decode: 0,
            trailing_quiet: 0,
        })
    }

    fn load_model() -> Result<OfflineRecognizer, String> {
        let path = speech_model::installed().ok_or(NO_MODEL)?;
        let file = |name| {
            path.join(name)
                .into_os_string()
                .into_string()
                .map_err(|_| "Invalid speech model path.".to_owned())
        };
        let config = OfflineRecognizerConfig {
            model_config: OfflineModelConfig {
                transducer: OfflineTransducerModelConfig {
                    encoder: Some(file("encoder.int8.onnx")?),
                    decoder: Some(file("decoder.int8.onnx")?),
                    joiner: Some(file("joiner.int8.onnx")?),
                },
                tokens: Some(file("tokens.txt")?),
                model_type: Some("nemo_transducer".into()),
                num_threads: 2,
                provider: Some("cpu".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        OfflineRecognizer::create(&config)
            .ok_or_else(|| "Could not start Parakeet speech recognition.".to_owned())
    }

    fn accept(&mut self, samples: &[f32]) -> Option<(bool, String)> {
        let quiet = samples.iter().map(|sample| sample * sample).sum::<f32>()
            < samples.len() as f32 * 0.006f32.powi(2);
        if quiet && self.audio.is_empty() {
            let excess = (self.pre_roll.len() + samples.len())
                .saturating_sub(RATE / 8)
                .min(self.pre_roll.len());
            self.pre_roll.drain(..excess);
            self.pre_roll.extend_from_slice(samples);
            return None;
        }
        self.audio.append(&mut self.pre_roll);
        self.trailing_quiet = if quiet {
            self.trailing_quiet + samples.len()
        } else {
            0
        };
        self.since_decode += samples.len();
        self.audio.extend_from_slice(samples);

        let ended = self.trailing_quiet >= RATE * 45 / 100 || self.audio.len() >= RATE * 6;
        // Decode an initial preview, then revisit the short phrase as context arrives.
        let interval = if self.audio.len() < RATE * 2 {
            RATE * 64 / 100
        } else if self.audio.len() < RATE * 4 {
            RATE
        } else {
            RATE * 3 / 2
        };
        if !ended && (quiet || self.since_decode < interval) {
            return None;
        }
        let len = self.audio.len() - self.trailing_quiet.saturating_sub(RATE / 8);
        if len < RATE / 4 {
            self.reset();
            return None;
        }
        let stream = self.model.create_stream();
        stream.accept_waveform(RATE as i32, &self.audio[..len]);
        self.model.decode(&stream);
        let text = stream
            .get_result()
            .map(|result| result.text)
            .unwrap_or_default();
        self.since_decode = 0;
        if ended {
            self.reset();
        }
        Some((ended, text))
    }

    fn reset(&mut self) {
        self.audio.clear();
        self.pre_roll.clear();
        self.since_decode = 0;
        self.trailing_quiet = 0;
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        // Keep the model warm across short scene changes, without holding the microphone.
        if Arc::strong_count(&self.model) == 1 {
            let model = self.model.clone();
            let _ = std::thread::Builder::new()
                .name("live-speech-cache".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_secs(30));
                    drop(model);
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_final_stays_in_the_phrase_of_its_partials() {
        let mut captions = Captions::default();
        captions.update(false, "hola que".into());
        let (phrase, _) = captions.current();
        captions.update(true, "Hola, que tal.".into());
        assert_eq!(captions.current(), (phrase, "Hola, que tal.".into()));
        captions.update(false, "otra".into());
        assert_eq!(captions.current(), (phrase + 1, "otra".into()));
    }

    #[test]
    fn an_empty_final_keeps_the_partial() {
        let mut captions = Captions::default();
        captions.update(true, "Antes.".into());
        captions.update(false, "hola".into());
        let shown = captions.current();
        captions.update(true, String::new());
        assert_eq!(captions.current(), shown);
    }

    #[test]
    fn hidden_words_do_not_move_the_others() {
        let text = "one two three four five six seven eight nine ten eleven twelve thirteen";
        let mut hidden = vec![false; 13];
        hidden[12] = true;
        let (w, h, full) = bubble(text).unwrap();
        let (hidden_w, hidden_h, without) = bubble_hiding(text, &hidden).unwrap();
        assert_eq!((w, h), (hidden_w, hidden_h));
        let changed: Vec<_> = full.chunks_exact(4).zip(without.chunks_exact(4)).filter(|(a, b)| a != b).collect();
        assert!(!changed.is_empty());
        // Ink is only ever taken away, back to the bubble's own color.
        assert!(changed.iter().all(|(_, b)| b[..3] == BUBBLE_BG));
    }
}
