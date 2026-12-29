//! `!tts`: a viewer writes it in any chat and the text is spoken on the stream, with a voice
//! generated on this PC.

use crate::{
    audio::{AudioShared, PlayerKey},
    media::AudioPlayer,
    speech_model,
};
use live_audio::SAMPLE_RATE;
use live_stream::ChatMessage;
use serde::{Deserialize, Serialize};
use sherpa_onnx::{GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsModelConfig, OfflineTtsSupertonicModelConfig};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Lines waiting to be spoken; further ones are dropped.
const QUEUE: usize = 5;
/// The voice is let go after this long without anything to say.
const IDLE: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TtsSettings {
    pub enabled: bool,
    /// Which of the model's voices speaks.
    pub voice: u32,
    /// How long one viewer waits before being read again.
    pub cooldown_secs: u32,
    /// Longer messages are cut.
    pub max_chars: u32,
}

impl Default for TtsSettings {
    fn default() -> Self {
        Self { enabled: false, voice: 0, cooldown_secs: 30, max_chars: 200 }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TtsState {
    /// Who is being read right now.
    pub speaking: Option<String>,
    pub waiting: usize,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct Line {
    /// The chat message it came from, or 0 for a test.
    id: u64,
    user: String,
    text: String,
}

#[derive(Default)]
struct Queue {
    settings: TtsSettings,
    lines: VecDeque<Line>,
    /// The message being spoken.
    current: Option<u64>,
    /// The last chat line looked at.
    seen: u64,
    read: HashMap<(Option<&'static str>, String), Instant>,
    state: TtsState,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    arrived: Condvar,
    skip: AtomicBool,
}

/// The reader of the chat. Speaking runs on its own thread.
pub struct Tts {
    shared: Arc<Shared>,
}

impl Tts {
    pub(crate) fn start(audio: Arc<AudioShared>) -> Arc<Self> {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        if let Err(e) = std::thread::Builder::new().name("live-tts".into()).spawn(move || speak(&worker, &audio)) {
            shared.queue.lock().unwrap().state.error = Some(e.to_string());
        }
        Arc::new(Self { shared })
    }

    pub fn state(&self) -> TtsState {
        let q = self.shared.queue.lock().unwrap();
        TtsState { waiting: q.lines.len(), ..q.state.clone() }
    }

    /// Stop what is being said; what waits is said next.
    pub fn skip(&self) {
        if self.shared.queue.lock().unwrap().current.is_some() {
            self.shared.skip.store(true, Relaxed);
        }
    }

    /// Say something now to hear how the chosen voice sounds, cutting off what is being said.
    pub fn test(&self) {
        let mut q = self.shared.queue.lock().unwrap();
        if q.current.is_some() {
            self.shared.skip.store(true, Relaxed);
        }
        q.lines.retain(|l| l.id != 0);
        q.lines.push_front(Line { id: 0, user: "Live".into(), text: "Hola, así suena mi voz.".into() });
        self.shared.arrived.notify_one();
    }

    pub(crate) fn apply(&self, settings: TtsSettings) {
        let mut q = self.shared.queue.lock().unwrap();
        if q.settings.enabled && !settings.enabled {
            q.lines.retain(|l| l.id == 0);
            if q.current.is_some_and(|id| id != 0) {
                self.shared.skip.store(true, Relaxed);
            }
        }
        let turned_on = settings.enabled && !q.settings.enabled;
        q.settings = settings;
        if turned_on {
            self.shared.arrived.notify_one();
        }
    }

    /// Queue the new `!tts` lines of the chat, and drop those a moderator deleted.
    pub(crate) fn read(&self, chat: &[ChatMessage]) {
        let mut q = self.shared.queue.lock().unwrap();
        q.take(chat, Instant::now());
        let deleted = |id: u64| chat.iter().any(|m| m.id == id && m.deleted);
        q.lines.retain(|l| !deleted(l.id));
        if q.current.is_some_and(deleted) {
            self.shared.skip.store(true, Relaxed);
        }
        if !q.lines.is_empty() {
            self.shared.arrived.notify_one();
        }
    }
}

impl Queue {
    fn take(&mut self, chat: &[ChatMessage], now: Instant) {
        for line in chat {
            if line.id <= self.seen {
                continue;
            }
            self.seen = line.id;
            if !self.settings.enabled || line.origin.is_some() || line.bot || line.deleted || self.lines.len() >= QUEUE {
                continue;
            }
            let Some(text) = command(&line.text, self.settings.max_chars as usize) else { continue };
            let who = (line.source, line.user.clone());
            let wait = Duration::from_secs(self.settings.cooldown_secs.into());
            if self.read.get(&who).is_some_and(|at| now.duration_since(*at) < wait) {
                continue;
            }
            self.read.insert(who, now);
            self.lines.push_back(Line { id: line.id, user: line.user.clone(), text });
        }
    }
}

/// What a line asks to have said: the text after `!tts`, without links and symbols the voice
/// cannot say.
fn command(line: &str, max: usize) -> Option<String> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("!tts") {
        return None;
    }
    let link = |w: &&str| w.contains("://") || w.starts_with("www.") || (w.contains('.') && w.contains('/'));
    let text = words.filter(|w| !link(w)).collect::<Vec<_>>().join(" ");
    let text: String = text.chars().filter(|c| c.is_alphanumeric() || " .,;:!?¿¡'\"-()%".contains(*c)).collect();
    // What was taken out leaves no gaps.
    let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect();
    Some(text.trim().to_string()).filter(|t| t.chars().any(char::is_alphanumeric))
}

fn open() -> Result<OfflineTts, String> {
    let folder = speech_model::voice_installed().ok_or("Download the voice in Settings.")?;
    let file = |name: &str| folder.join(name).into_os_string().into_string().map(Some).map_err(|_| "Invalid voice path.".to_owned());
    let config = OfflineTtsConfig {
        model: OfflineTtsModelConfig {
            supertonic: OfflineTtsSupertonicModelConfig {
                duration_predictor: file("duration_predictor.int8.onnx")?,
                text_encoder: file("text_encoder.int8.onnx")?,
                vector_estimator: file("vector_estimator.int8.onnx")?,
                vocoder: file("vocoder.int8.onnx")?,
                tts_json: file("tts.json")?,
                unicode_indexer: file("unicode_indexer.bin")?,
                voice_style: file("voice.bin")?,
            },
            num_threads: 2,
            provider: Some("cpu".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    OfflineTts::create(&config).ok_or_else(|| "Could not start the voice.".to_owned())
}

/// Generate `text` as the mixer takes it.
fn generate(voice: &OfflineTts, sid: u32, text: &str) -> Result<Vec<f32>, String> {
    let config = GenerationConfig {
        sid: (sid % voice.num_speakers().max(1) as u32) as i32,
        num_steps: 8,
        extra: Some(HashMap::from([("lang".to_string(), "es".into())])),
        ..Default::default()
    };
    let audio = voice.generate_with_config(text, &config, None::<fn(&[f32], f32) -> bool>).ok_or("The voice could not say this.")?;
    if audio.samples().is_empty() {
        return Err("The voice could not say this.".into());
    }
    Ok(stereo(audio.samples(), audio.sample_rate().max(1) as u32))
}

/// Mono at `rate` to stereo at the mixer's rate.
fn stereo(mono: &[f32], rate: u32) -> Vec<f32> {
    let step = f64::from(rate) / f64::from(SAMPLE_RATE);
    let frames = (mono.len() as f64 / step) as usize;
    let at = |i: usize| mono.get(i).copied().unwrap_or(0.0);
    (0..frames)
        .flat_map(|frame| {
            let position = frame as f64 * step;
            let (i, between) = (position as usize, position.fract() as f32);
            let sample = at(i) + (at(i + 1) - at(i)) * between;
            [sample, sample]
        })
        .collect()
}

fn speak(shared: &Shared, audio: &AudioShared) {
    let mut voice = None;
    // The voice could not be loaded: not tried again until there is something to say.
    let mut failed = false;
    loop {
        let (line, sid) = {
            let mut q = shared.queue.lock().unwrap();
            while q.lines.is_empty() {
                // Loaded as soon as reading is on, so that the first message does not wait for it.
                if q.settings.enabled && voice.is_none() && !failed && speech_model::voice_installed().is_some() {
                    drop(q);
                    let opened = open();
                    failed = opened.is_err();
                    voice = opened.ok();
                    q = shared.queue.lock().unwrap();
                    continue;
                }
                let (next, timeout) = shared.arrived.wait_timeout(q, IDLE).unwrap();
                q = next;
                if timeout.timed_out() && !q.settings.enabled {
                    voice = None;
                }
            }
            let Some(line) = q.lines.pop_front() else { continue };
            shared.skip.store(false, Relaxed);
            q.current = Some(line.id);
            q.state.speaking = Some(line.user.clone());
            (line, q.settings.voice)
        };
        let result = say(shared, audio, &mut voice, sid, &line);
        failed = voice.is_none();
        let mut q = shared.queue.lock().unwrap();
        q.current = None;
        q.state.speaking = None;
        q.state.error = result.err();
    }
}

fn say(shared: &Shared, audio: &AudioShared, voice: &mut Option<OfflineTts>, sid: u32, line: &Line) -> Result<(), String> {
    if voice.is_none() {
        *voice = Some(open()?);
    }
    let Some(voice) = voice else { return Ok(()) };
    let text = if line.id == 0 { line.text.clone() } else { format!("{} dice: {}", line.user.replace('_', " "), line.text) };
    let samples = generate(voice, sid, &text)?;
    if shared.skip.load(Relaxed) {
        return Ok(());
    }
    let length = Duration::from_secs_f64(samples.len() as f64 / 2.0 / f64::from(SAMPLE_RATE));
    let (player, feed) = AudioPlayer::from_samples(samples)?;
    audio.play(PlayerKey::Tts, feed);
    // A little longer than the sound, for the mixer to empty.
    let end = Instant::now() + length + Duration::from_millis(300);
    while Instant::now() < end && !shared.skip.load(Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(player);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_command_is_read() {
        assert_eq!(command("!TTS  hola a todos 😀 https://x.com/a ya", 200).as_deref(), Some("hola a todos ya"));
        assert_eq!(command("!tts abcdef", 3).as_deref(), Some("abc"));
        assert_eq!(command("!tts", 200), None);
        assert_eq!(command("!tts 😀 ...", 200), None);
        assert_eq!(command("di !tts hola", 200), None);
    }

    #[test]
    fn samples_are_doubled_and_resampled() {
        assert_eq!(stereo(&[0.0, 1.0], SAMPLE_RATE), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(stereo(&[0.0, 1.0], SAMPLE_RATE / 2), [0.0, 0.0, 0.5, 0.5, 1.0, 1.0, 0.5, 0.5]);
    }

    #[test]
    fn a_viewer_waits_and_the_queue_is_short() {
        let line = |id, user: &str| ChatMessage { id, user: user.into(), text: "!tts hola".into(), ..Default::default() };
        let mut q = Queue::default();
        let now = Instant::now();
        q.take(&[line(1, "ana")], now);
        assert!(q.lines.is_empty(), "off by default");
        q.settings.enabled = true;
        q.take(&[line(1, "ana"), line(2, "ana"), line(3, "ana")], now);
        assert_eq!(q.lines.len(), 1);
        q.take(&[line(4, "ana")], now + Duration::from_secs(30));
        assert_eq!(q.lines.len(), 2);
        let many: Vec<_> = (5..15).map(|i| line(i, &format!("v{i}"))).collect();
        q.take(&many, now);
        assert_eq!(q.lines.len(), QUEUE);
    }

    /// Needs the downloaded voice: `cargo test -p live-engine real_voice -- --ignored`.
    #[test]
    #[ignore]
    fn real_voice() {
        let voice = open().unwrap();
        let began = Instant::now();
        let samples = generate(&voice, 0, "Jville dice: hola, ¿cómo va el directo? Tengo veinte años.").unwrap();
        let length = Duration::from_secs_f64(samples.len() as f64 / 2.0 / f64::from(SAMPLE_RATE));
        println!("{} voices, {length:?} of sound in {:?}", voice.num_speakers(), began.elapsed());
        assert!(length > Duration::from_secs(1));
    }
}
