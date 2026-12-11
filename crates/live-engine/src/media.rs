//! Sound of video files and music playlists, decoded by FFmpeg into a mixer channel.

use crate::video::tool;
use live_audio::{Consumer, Producer, SAMPLE_RATE, ring};
use std::{
    io::Read,
    process::{Child, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    child: Mutex<Option<Child>>,
}

/// Plays until dropped. The matching `Feed` goes to the mixer.
pub struct AudioPlayer {
    control: Arc<Control>,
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

/// Decode one file into `tx` at real-time speed; true if any sound came out.
fn play(path: &str, tx: &Producer, control: &Control) -> bool {
    let mut command = tool("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-re", "-i"]).arg(path).args(["-vn", "-sn", "-f", "f32le", "-ar"]);
    command.arg(SAMPLE_RATE.to_string()).args(["-ac", "2", "pipe:1"]).stdout(Stdio::piped());
    let Ok(mut child) = command.spawn() else { return false };
    let pipe = child.stdout.take();
    *control.child.lock().unwrap() = Some(child);
    let mut heard = false;
    if let Some(mut pipe) = pipe {
        // 10 ms of stereo f32.
        let mut bytes = [0u8; 480 * 8];
        let mut samples = [0.0f32; 480 * 2];
        while !control.stop.load(Ordering::Relaxed) && pipe.read_exact(&mut bytes).is_ok() {
            for (s, b) in samples.iter_mut().zip(bytes.chunks_exact(4)) {
                *s = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            tx.push(&samples);
            heard = true;
        }
    }
    if let Some(mut child) = control.child.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    heard
}

/// Play a sound file once on the default output device, where the streamer hears it (and viewers
/// do through the Desktop channel).
pub fn play_here(path: &str) {
    use std::sync::atomic::AtomicU32;
    use windows::{Win32::Media::Multimedia::mciSendStringW, core::PCWSTR};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // A quote would end the file name inside the command.
    if path.contains('"') {
        return;
    }
    let (path, alias) = (path.to_string(), format!("live-sound-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let played = std::thread::Builder::new().name("live-sound".into()).spawn(move || {
        let send = |command: String| {
            let wide: Vec<u16> = command.encode_utf16().chain([0]).collect();
            // SAFETY: the command is NUL-terminated and outlives the call; no reply or window.
            unsafe { mciSendStringW(PCWSTR(wide.as_ptr()), None, None) }
        };
        let error = send(format!("open \"{path}\" type mpegvideo alias {alias}"));
        if error != 0 {
            tracing::warn!("could not play the sound (MCI error {error})");
            return;
        }
        // The device belongs to this thread, so it stays until the sound is over.
        send(format!("play {alias} wait"));
        send(format!("close {alias}"));
    });
    if let Err(e) = played {
        tracing::warn!("could not play the sound: {e}");
    }
}

impl AudioPlayer {
    /// Play `files` one after another, over again if `looping`.
    pub fn start(files: Vec<String>, looping: bool) -> Result<(Self, Feed), String> {
        let (tx, rx) = ring(SAMPLE_RATE as usize * 2 * 2);
        let control = Arc::new(Control::default());
        let token = Arc::new(());
        let shared = control.clone();
        std::thread::Builder::new()
            .name("live-media".into())
            .spawn(move || {
                loop {
                    let mut heard = false;
                    for file in &files {
                        if shared.stop.load(Ordering::Relaxed) {
                            return;
                        }
                        heard |= play(file, &tx, &shared);
                    }
                    // A list with nothing playable must not spin.
                    if !looping || !heard {
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let feed = Feed { rx, alive: Arc::downgrade(&token) };
        Ok((Self { control, _token: token }, feed))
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
