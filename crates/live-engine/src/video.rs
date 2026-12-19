//! Video file playback through the user's FFmpeg install (`ffmpeg` and `ffprobe` on PATH, or
//! `LIVE_FFMPEG_DIR`). Frames arrive as straight-alpha BGRA over a pipe, so VP8/VP9 transparency
//! is kept. FFmpeg paces itself to real time.

use std::{
    io::Read,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

/// Keeps FFmpeg from opening a console window (which would take focus from a game).
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Names of the webcams and capture cards FFmpeg can open (DirectShow).
pub fn cameras() -> Vec<String> {
    let out = tool("ffmpeg").args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]).stderr(Stdio::piped()).output();
    let mut names = out.map(|o| camera_names(&String::from_utf8_lossy(&o.stderr))).unwrap_or_default();
    // Live's own camera as a source would show the program inside itself.
    names.retain(|n| n != live_vcam::NAME);
    names
}

fn camera_names(listing: &str) -> Vec<String> {
    listing.lines().filter(|l| l.trim_end().ends_with("(video)")).filter_map(|l| l.split('"').nth(1)).map(str::to_string).collect()
}

pub(crate) fn tool(name: &str) -> Command {
    let path = std::env::var_os("LIVE_FFMPEG_DIR").map(|d| PathBuf::from(d).join(name)).unwrap_or_else(|| name.into());
    let mut c = Command::new(path);
    c.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stderr(Stdio::null());
    c
}

pub(crate) struct Probe {
    pub width: u32,
    pub height: u32,
    pub codec: String,
    pub fps: f64,
}

/// The native VP8/VP9 decoders ignore the alpha plane; libvpx keeps it.
pub(crate) fn alpha_decoder(cmd: &mut Command, codec: &str) {
    match codec {
        "vp9" => cmd.args(["-c:v", "libvpx-vp9"]),
        "vp8" => cmd.args(["-c:v", "libvpx"]),
        _ => cmd,
    };
}

pub(crate) fn probe(input: &[&str]) -> Result<Probe, String> {
    let out = tool("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=codec_name,width,height,r_frame_rate", "-of", "default=noprint_wrappers=1"])
        .args(input)
        .output()
        .map_err(|e| format!("FFmpeg is needed to play video ({e})"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(str::trim);
    let size = |k: &str| get(k).and_then(|v| v.parse::<u32>().ok()).filter(|v| (1..=4096).contains(v));
    match (size("width"), size("height"), get("codec_name")) {
        (Some(width), Some(height), Some(codec)) => {
            // "60/1", or "30000/1001".
            let rate = get("r_frame_rate").and_then(|r| r.split_once('/')).and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?));
            let fps = rate.filter(|f| (1.0..=240.0).contains(f)).unwrap_or(30.0);
            Ok(Probe { width, height, codec: codec.to_string(), fps })
        }
        _ => Err("not a readable video".into()),
    }
}

/// The first picture of a video file, as `VideoDecoder` would deliver it: width, height, pixels.
pub(crate) fn first_frame(path: &str) -> Result<(u32, u32, Vec<u8>), String> {
    let p = probe(&[path])?;
    let mut cmd = tool("ffmpeg");
    cmd.args(["-v", "error", "-nostdin"]);
    alpha_decoder(&mut cmd, &p.codec);
    cmd.arg("-i").arg(path).args(["-an", "-sn", "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"]);
    let out = cmd.output().map_err(|e| format!("could not start FFmpeg ({e})"))?;
    if out.stdout.len() != p.width as usize * p.height as usize * 4 {
        return Err("not a readable video".into());
    }
    Ok((p.width, p.height, out.stdout))
}

#[derive(Default)]
struct Latest {
    pixels: Mutex<Vec<u8>>,
    seq: AtomicU64,
    ended: AtomicBool,
}

pub struct VideoDecoder {
    pub width: u32,
    pub height: u32,
    child: Child,
    latest: Arc<Latest>,
}

impl VideoDecoder {
    pub fn start(path: &str, looping: bool) -> Result<Self, String> {
        if !std::path::Path::new(path).is_file() {
            return Err("video file not found".into());
        }
        let p = probe(&[path])?;
        let mut cmd = tool("ffmpeg");
        cmd.args(["-v", "error", "-nostdin", "-re"]);
        alpha_decoder(&mut cmd, &p.codec);
        if looping {
            cmd.args(["-stream_loop", "-1"]);
        }
        cmd.arg("-i").arg(path).args(["-an", "-sn", "-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"]).stdout(Stdio::piped());
        Self::read(cmd, p)
    }

    /// A webcam or capture card by its DirectShow name.
    pub fn camera(device: &str) -> Result<Self, String> {
        let input = format!("video={device}");
        let p = probe(&["-f", "dshow", "-i", &input]).map_err(|_| "camera not available (in use or unplugged)".to_string())?;
        let mut cmd = tool("ffmpeg");
        cmd.args(["-v", "error", "-nostdin", "-f", "dshow", "-rtbufsize", "64M", "-i", &input]);
        cmd.args(["-an", "-sn", "-f", "rawvideo", "-pix_fmt", "bgra", "pipe:1"]).stdout(Stdio::piped());
        Self::read(cmd, p)
    }

    /// True once FFmpeg has stopped delivering frames.
    pub fn ended(&self) -> bool {
        self.latest.ended.load(Ordering::Acquire)
    }

    fn read(mut cmd: Command, p: Probe) -> Result<Self, String> {
        let mut child = cmd.spawn().map_err(|e| format!("could not start FFmpeg ({e})"))?;
        let mut pipe = child.stdout.take().ok_or("no video pipe")?;
        let latest = Arc::new(Latest::default());
        let shared = latest.clone();
        let len = p.width as usize * p.height as usize * 4;
        let reader = std::thread::Builder::new().name("live-video".into()).spawn(move || {
            let mut next = vec![0u8; len];
            while pipe.read_exact(&mut next).is_ok() {
                let mut cur = shared.pixels.lock().unwrap();
                cur.resize(len, 0);
                std::mem::swap(&mut *cur, &mut next);
                shared.seq.fetch_add(1, Ordering::Release);
            }
            shared.ended.store(true, Ordering::Release);
        });
        if let Err(e) = reader {
            let _ = child.kill();
            return Err(e.to_string());
        }
        Ok(Self { width: p.width, height: p.height, child, latest })
    }

    /// Hand the newest frame to `use_frame` if it is newer than `seen`.
    pub fn read_new(&self, seen: &mut u64, use_frame: impl FnOnce(&[u8])) -> bool {
        let seq = self.latest.seq.load(Ordering::Acquire);
        if seq == *seen {
            return false;
        }
        *seen = seq;
        use_frame(&self.latest.pixels.lock().unwrap());
        true
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        // Not waited for: this runs on the render thread.
        let _ = self.child.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_camera_names() {
        let listing = "[dshow @ 1] \"HD Webcam\" (video)\n[dshow @ 1]   Alternative name \"@device_pnp\"\n[dshow @ 1] \"Microphone\" (audio)\n";
        assert_eq!(camera_names(listing), ["HD Webcam"]);
    }

    /// Manual check against a real file: set `LIVE_VIDEO_FILE`.
    #[test]
    #[ignore]
    fn real_video() {
        let v = VideoDecoder::start(&std::env::var("LIVE_VIDEO_FILE").unwrap(), true).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(4));
        let (mut seen, mut transparent, mut solid) = (0u64, 0usize, 0usize);
        assert!(v.read_new(&mut seen, |px| {
            transparent = px.chunks_exact(4).filter(|p| p[3] == 0).count();
            solid = px.chunks_exact(4).filter(|p| p[3] == 255).count();
        }));
        println!("{}x{}: {seen} frames in 4 s, {transparent} transparent and {solid} solid pixels", v.width, v.height);
    }
}
