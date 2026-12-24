//! Stinger transition: a video with transparency played over the program while the scene changes
//! underneath it. The next play is decoded ahead of time, so it starts at once: FFmpeg runs without
//! real-time pacing and simply blocks on the pipe until its frames are asked for.

use crate::{
    audio::AudioShared,
    media::{AudioPlayer, has_audio},
    video::{alpha_decoder, probe, tool},
};
use std::{
    io::Read,
    process::{Child, Stdio},
    sync::mpsc::{Receiver, TryRecvError, sync_channel},
    time::{Duration, Instant},
};

/// Give up on a clip that does not deliver its first frame in this time.
const START_TIMEOUT: Duration = Duration::from_millis(500);
const LONGEST: Duration = Duration::from_secs(30);

struct Clip {
    width: u32,
    height: u32,
    fps: f64,
    sound: bool,
    child: Child,
    frames: Receiver<Vec<u8>>,
}

impl Clip {
    fn open(path: &str) -> Result<Self, String> {
        if !std::path::Path::new(path).is_file() {
            return Err("the stinger file was not found".into());
        }
        let p = probe(&[path])?;
        let mut cmd = tool("ffmpeg");
        cmd.args(["-v", "error", "-nostdin"]);
        alpha_decoder(&mut cmd, &p.codec);
        cmd.arg("-i").arg(path).args(["-an", "-sn", "-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"]).stdout(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("could not start FFmpeg ({e})"))?;
        let mut pipe = child.stdout.take().ok_or("no video pipe")?;
        let (tx, frames) = sync_channel(4);
        let len = p.width as usize * p.height as usize * 4;
        std::thread::Builder::new()
            .name("live-stinger".into())
            .spawn(move || {
                loop {
                    let mut frame = vec![0u8; len];
                    if pipe.read_exact(&mut frame).is_err() || tx.send(frame).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { width: p.width, height: p.height, fps: p.fps, sound: has_audio(path), child, frames })
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        // Not waited for: this runs on the render thread.
        let _ = self.child.kill();
    }
}

type Loading = Receiver<Result<Clip, String>>;

fn load(path: &str) -> Loading {
    let (tx, rx) = sync_channel(1);
    let path = path.to_string();
    std::thread::spawn(move || {
        let _ = tx.send(Clip::open(&path));
    });
    rx
}

struct Play {
    loading: Option<Loading>,
    clip: Option<Clip>,
    asked: Instant,
    /// When the first frame appeared.
    started: Option<Instant>,
    last_frame: Instant,
    taken: u64,
    frame: Option<Vec<u8>>,
    fresh: bool,
    point: Duration,
    path: String,
}

/// Where a running stinger is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Keep showing the outgoing scene.
    Before,
    /// Show the incoming scene.
    After,
    Done,
}

#[derive(Default)]
pub struct Player {
    ready: Option<(String, Loading)>,
    play: Option<Play>,
    /// Kept after the picture ends so the sound is not cut short.
    sound: Option<AudioPlayer>,
}

impl Player {
    /// Decode the next play ahead of time.
    pub fn prepare(&mut self, wanted: Option<&str>) {
        let Some(wanted) = wanted else {
            self.ready = None;
            return;
        };
        if self.play.is_none() && self.ready.as_ref().is_none_or(|(path, _)| path != wanted) {
            self.ready = Some((wanted.to_string(), load(wanted)));
        }
    }

    pub fn start(&mut self, wanted: &str, point_ms: u32) {
        let loading = match self.ready.take() {
            Some((path, loading)) if path == wanted => loading,
            _ => load(wanted),
        };
        self.sound = None;
        self.play = Some(Play {
            loading: Some(loading),
            clip: None,
            asked: Instant::now(),
            started: None,
            last_frame: Instant::now(),
            taken: 0,
            frame: None,
            fresh: false,
            point: Duration::from_millis(point_ms as u64),
            path: wanted.to_string(),
        });
    }

    pub fn playing(&self) -> bool {
        self.play.is_some()
    }

    /// Take the frames that are due now.
    pub fn step(&mut self, audio: &AudioShared) -> Step {
        let Some(play) = &mut self.play else { return Step::Done };
        if let Some(loading) = &play.loading {
            match loading.try_recv() {
                Ok(Ok(clip)) => (play.clip, play.loading) = (Some(clip), None),
                Err(TryRecvError::Empty) if play.asked.elapsed() < START_TIMEOUT => return Step::Before,
                failed => {
                    if let Ok(Err(e)) = failed {
                        tracing::warn!("stinger: {e}");
                    }
                    self.play = None;
                    return Step::Done;
                }
            }
        }
        let Some(clip) = &play.clip else { return Step::Before };
        let due = play.started.map_or(1, |s| (s.elapsed().as_secs_f64() * clip.fps) as u64 + 1);
        let mut ended = false;
        while play.taken < due {
            match clip.frames.try_recv() {
                Ok(frame) => {
                    play.frame = Some(frame);
                    play.fresh = true;
                    play.last_frame = Instant::now();
                    play.taken += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    ended = true;
                    break;
                }
            }
        }
        if play.started.is_none() && play.taken > 0 {
            play.started = Some(Instant::now());
            if clip.sound {
                match AudioPlayer::start(vec![play.path.clone()], false) {
                    Ok((player, feed)) => {
                        audio.play(crate::audio::PlayerKey::Stinger, feed);
                        self.sound = Some(player);
                    }
                    Err(e) => tracing::warn!("stinger sound: {e}"),
                }
            }
        }
        let elapsed = play.started.map(|s| s.elapsed());
        // If FFmpeg stops producing frames mid-clip, release the scene lock too.
        let stuck = if elapsed.is_none() {
            play.asked.elapsed() >= START_TIMEOUT
        } else {
            play.taken < due && play.last_frame.elapsed() > Duration::from_secs_f64(0.75 + 1.0 / clip.fps)
        };
        if ended || stuck || elapsed.is_some_and(|e| e >= LONGEST) {
            self.play = None;
            return Step::Done;
        }
        if elapsed.is_some_and(|e| e >= play.point) { Step::After } else { Step::Before }
    }

    /// Size of the clip and, if there is a new one, its latest frame (straight-alpha BGRA).
    pub fn frame(&mut self) -> Option<(u32, u32, Option<&[u8]>)> {
        let play = self.play.as_mut()?;
        let clip = play.clip.as_ref()?;
        let pixels = play.frame.as_deref()?;
        let fresh = std::mem::take(&mut play.fresh);
        Some((clip.width, clip.height, fresh.then_some(pixels)))
    }
}
