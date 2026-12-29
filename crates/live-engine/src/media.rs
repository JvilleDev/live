//! Sound of video files and music playlists, decoded by FFmpeg into a mixer channel.

use crate::video::{CREATE_NO_WINDOW, tool};
use live_audio::{Consumer, Producer, SAMPLE_RATE, ring};
use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How far ahead of the clock a file is decoded, so that a busy CPU does not cut its sound.
const LEAD_SECS: f64 = 0.1;
/// The same as interleaved samples, which the mixer expects to find queued.
pub(crate) const LEAD_SAMPLES: usize = (LEAD_SECS * SAMPLE_RATE as f64) as usize * 2;
/// Windows' priority class for an FFmpeg that only decodes sound: little work that cannot wait.
const ABOVE_NORMAL_PRIORITY: u32 = 0x0000_8000;

/// What can be asked of a player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MediaAction {
    /// The one button: pause, or go on.
    PlayPause,
    Play,
    Pause,
    /// Stop and go back to the start of the track.
    Stop,
    Next,
    Previous,
    /// Go to this many seconds into the track.
    Seek(f64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    Playing,
    Paused,
    /// At the start of the track, waiting.
    Stopped,
}

/// Where a player is.
#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub state: PlayState,
    /// Which file of the list, from 0, and how many there are.
    pub track: usize,
    pub tracks: usize,
    pub title: String,
    pub position_secs: f64,
    /// `None` while unknown (FFprobe could not tell).
    pub duration_secs: Option<f64>,
}

/// What the decoding thread is asked to do, and where it is.
struct Transport {
    state: PlayState,
    track: usize,
    position: f64,
    duration: Option<f64>,
    /// The track or position was changed: decoding starts over from them.
    moved: bool,
}

impl Transport {
    fn new() -> Self {
        Self { state: PlayState::Playing, track: 0, position: 0.0, duration: None, moved: false }
    }

    fn apply(&mut self, action: MediaAction, tracks: usize) {
        use MediaAction as A;
        use PlayState as P;
        let tracks = tracks.max(1);
        match action {
            A::PlayPause if self.state == P::Playing => self.state = P::Paused,
            A::PlayPause | A::Play => self.state = P::Playing,
            A::Pause if self.state == P::Playing => self.state = P::Paused,
            A::Pause => {}
            A::Stop => {
                self.state = P::Stopped;
                (self.position, self.moved) = (0.0, true);
            }
            A::Next | A::Previous => {
                let step = if action == A::Next { 1 } else { tracks - 1 };
                self.track = (self.track + step) % tracks;
                (self.position, self.duration, self.moved) = (0.0, None, true);
            }
            A::Seek(to) if to.is_finite() => {
                let end = self.duration.unwrap_or(f64::MAX);
                (self.position, self.moved) = (to.clamp(0.0, end), true);
                if self.state == P::Stopped && self.position > 0.0 {
                    self.state = P::Paused;
                }
            }
            A::Seek(_) => {}
        }
    }
}

struct Control {
    stop: AtomicBool,
    child: Mutex<Option<Child>>,
    transport: Mutex<Transport>,
}

/// Plays until dropped. The matching `Feed` goes to the mixer.
pub struct AudioPlayer {
    control: Arc<Control>,
    files: Vec<String>,
    /// Alive as long as the player; the mixer drops the channel afterwards.
    _token: Arc<()>,
}

pub struct Feed {
    pub rx: Consumer,
    pub alive: std::sync::Weak<()>,
}

/// Whether the file has a sound track.
pub fn has_audio(path: &str) -> bool {
    tool("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .is_ok_and(|o| o.stdout.starts_with(b"audio"))
}

/// How long a file lasts, in seconds.
fn duration(path: &str) -> Option<f64> {
    let out = tool("ffprobe").args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(path).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok().filter(|d: &f64| d.is_finite() && *d > 0.0)
}

enum Played {
    /// The file ran out; true if any sound came out of it.
    Ended(bool),
    /// Paused, moved or dropped.
    Interrupted,
}

/// Decode one file from `from` seconds into `tx` at real-time speed.
fn play(path: &str, from: f64, tx: &Producer, control: &Control) -> Played {
    let mut command = tool("ffmpeg");
    // Replaces the flags `tool` set, so the no-window one is given again.
    command.creation_flags(CREATE_NO_WINDOW | ABOVE_NORMAL_PRIORITY);
    command.args(["-v", "error", "-nostdin", "-ss"]).arg(format!("{from:.3}")).arg("-i").arg(path);
    command.args(["-vn", "-sn", "-f", "f32le", "-ar"]).arg(SAMPLE_RATE.to_string()).args(["-ac", "2", "pipe:1"]).stdout(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            tracing::warn!("could not start FFmpeg for a sound: {e}");
            return Played::Ended(false);
        }
    };
    let pipe = child.stdout.take();
    *control.child.lock().unwrap() = Some(child);
    let mut played = Played::Ended(false);
    if let Some(mut pipe) = pipe {
        // 10 ms of stereo f32.
        let mut bytes = [0u8; 480 * 8];
        let mut samples = [0.0f32; 480 * 2];
        // Paced here: FFmpeg would rush to catch up after being held back.
        let (mut began, mut sent) = (Instant::now(), 0.0f64);
        while pipe.read_exact(&mut bytes).is_ok() {
            for (s, b) in samples.iter_mut().zip(bytes.chunks_exact(4)) {
                *s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            // Ahead of the clock, so that the mixer is not kept waiting.
            let due = began + Duration::from_secs_f64((sent - LEAD_SECS).max(0.0));
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            } else if now - due > Duration::from_millis(500) {
                began = now - Duration::from_secs_f64(sent);
            }
            let mut transport = control.transport.lock().unwrap();
            if control.stop.load(Ordering::Relaxed) || transport.moved || transport.state != PlayState::Playing {
                played = Played::Interrupted;
                break;
            }
            tx.push(&samples);
            sent += 0.01;
            transport.position = from + sent;
            played = Played::Ended(true);
        }
    }
    // Never hold the player lock across a process wait: the render thread drops players.
    let child = control.child.lock().unwrap().take();
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    played
}

/// The decoding thread: the files one after another, obeying the transport.
fn run(files: &[String], looping: bool, tx: &Producer, control: &Control) {
    live_audio::prioritize_audio_thread();
    // Files in a row that gave nothing: a list with nothing playable must not spin.
    let mut silent = 0;
    let mut probed = None;
    while !control.stop.load(Ordering::Relaxed) {
        let (state, track, from) = {
            let mut t = control.transport.lock().unwrap();
            t.moved = false;
            (t.state, t.track, t.position)
        };
        let Some(file) = files.get(track) else { return };
        if probed != Some(track) {
            let found = duration(file);
            let mut t = control.transport.lock().unwrap();
            if t.track == track {
                t.duration = found;
                probed = Some(track);
            }
        }
        if state != PlayState::Playing {
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let heard = match play(file, from, tx, control) {
            Played::Interrupted => continue,
            Played::Ended(heard) => heard,
        };
        silent = if heard || from > 0.0 { 0 } else { silent + 1 };
        let mut t = control.transport.lock().unwrap();
        // Asked for something else just as it ended.
        if t.moved {
            continue;
        }
        let last = track + 1 >= files.len();
        if silent >= files.len() || (last && !looping) {
            return;
        }
        (t.track, t.position, t.duration) = (if last { 0 } else { track + 1 }, 0.0, None);
    }
}

impl AudioPlayer {
    /// Play `files` one after another, over again if `looping`.
    pub fn start(files: Vec<String>, looping: bool) -> Result<(Self, Feed), String> {
        let (tx, rx) = ring(SAMPLE_RATE as usize * 2 * 2);
        let control = Arc::new(Control { stop: AtomicBool::new(false), child: Mutex::default(), transport: Mutex::new(Transport::new()) });
        let token = Arc::new(());
        let (shared, list) = (control.clone(), files.clone());
        std::thread::Builder::new()
            .name("live-media".into())
            .spawn(move || run(&list, looping, &tx, &shared))
            .map_err(|e| e.to_string())?;
        let feed = Feed { rx, alive: Arc::downgrade(&token) };
        Ok((Self { control, files, _token: token }, feed))
    }

    /// Play stereo samples already in memory, at once: no file and no FFmpeg.
    pub fn from_samples(samples: Vec<f32>) -> Result<(Self, Feed), String> {
        let (tx, rx) = ring(SAMPLE_RATE as usize * 2 * 2);
        let control = Arc::new(Control { stop: AtomicBool::new(false), child: Mutex::default(), transport: Mutex::new(Transport::new()) });
        let token = Arc::new(());
        let shared = control.clone();
        std::thread::Builder::new()
            .name("live-media".into())
            .spawn(move || {
                live_audio::prioritize_audio_thread();
                let began = Instant::now();
                // 10 ms at a time, ahead of the clock as a file is.
                for (i, block) in samples.chunks(480 * 2).enumerate() {
                    let due = began + Duration::from_secs_f64((i as f64 * 0.01 - LEAD_SECS).max(0.0));
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    if shared.stop.load(Ordering::Relaxed) {
                        return;
                    }
                    tx.push(block);
                }
            })
            .map_err(|e| e.to_string())?;
        let feed = Feed { rx, alive: Arc::downgrade(&token) };
        Ok((Self { control, files: Vec::new(), _token: token }, feed))
    }

    pub fn control(&self, action: MediaAction) {
        self.control.transport.lock().unwrap().apply(action, self.files.len());
    }

    pub fn progress(&self) -> Progress {
        let t = self.control.transport.lock().unwrap();
        let title = self.files.get(t.track).map(|f| {
            std::path::Path::new(f).file_stem().map_or_else(|| f.clone(), |n| n.to_string_lossy().into_owned())
        });
        Progress {
            state: t.state,
            track: t.track,
            tracks: self.files.len(),
            title: title.unwrap_or_default(),
            position_secs: t.duration.map_or(t.position, |d| t.position.min(d)),
            duration_secs: t.duration,
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.control.stop.store(true, Ordering::Relaxed);
        // Unblocks the reader.
        if let Some(child) = self.control.child.lock().unwrap().as_mut() {
            let _ = child.kill();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_button_pauses_and_the_other_stops_and_rewinds() {
        use MediaAction as A;
        let mut t = Transport::new();
        t.duration = Some(100.0);
        t.position = 40.0;
        t.apply(A::PlayPause, 3);
        assert!(t.state == PlayState::Paused && t.position == 40.0 && !t.moved);
        t.apply(A::PlayPause, 3);
        assert!(t.state == PlayState::Playing);
        t.apply(A::Stop, 3);
        assert!(t.state == PlayState::Stopped && t.position == 0.0 && t.moved);
        t.apply(A::Pause, 3);
        assert!(t.state == PlayState::Stopped);
        t.apply(A::Previous, 3);
        assert!(t.track == 2 && t.duration.is_none());
        t.apply(A::Next, 3);
        assert!(t.track == 0 && t.state == PlayState::Stopped);
        t.duration = Some(100.0);
        t.apply(A::Seek(500.0), 3);
        assert!(t.position == 100.0 && t.state == PlayState::Paused);
        t.apply(A::Seek(f64::NAN), 3);
        assert!(t.position == 100.0);
    }
}
