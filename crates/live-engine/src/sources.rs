//! Runtime GPU resources of the sources currently on screen.

use crate::{
    audio::{AudioShared, PlayerKey},
    avatar::{Animator, Face, Motion, close_eyes, half_blink},
    countdown::{Timer, format_time, local_seconds, seconds_until},
    layered::{self, Layered},
    media::{AudioPlayer, Feed, MediaAction, has_audio},
    snapshot::{CountdownAction, CountdownStatus, PlayerStatus, SourceStatus},
    speech,
    text,
    video::{Limit, VideoDecoder, first_frame},
    voice,
    chatbox,
    widgets,
};
use live_web::{Host, Page, PageSpec};
use live_capture::{D3dContext, WindowCapture, WindowInfo, enumerate_monitors, enumerate_windows};
use live_scene::{AlertLook, CameraTune, Countdown, SceneId, SourceId, SourceKind, TextStyle};
use live_twitch::Alert;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};
use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC}};

/// Messages considered for the on-screen chat; older ones are off the box anyway.
const CHAT_KEPT: usize = 40;
/// Alerts waiting their turn; a flood drops the oldest.
const ALERTS_QUEUED: usize = 20;
/// Seconds the viewer count takes to appear or disappear.
const VIEWERS_FADE: f32 = 0.6;

#[derive(Clone)]
struct Still {
    tex: ID3D11Texture2D,
    w: u32,
    h: u32,
    opaque: bool,
}

/// A started decoder and its sound.
type Opened = (VideoDecoder, Option<(AudioPlayer, Feed)>);

enum Kind {
    /// Heard, not drawn; the audio thread captures it.
    Sound,
    Capture(WindowCapture),
    Still(Still),
    Countdown { spec: Countdown, timer: Timer, shown: String, image: Still, ended: bool },
    Avatar(Box<Avatar>),
    Captions(Box<CaptionBubble>),
    /// Shows `Sources::chat`, or the `empty` picture while there are no messages.
    Chat { list: Box<chatbox::ChatBox>, canvas: Still, image: Option<Still>, empty: Option<Still> },
    /// Shows `Sources::alert`; the version tells which one it was drawn for.
    Alerts { version: u64, image: Option<Still>, width: u32, height: u32, style: TextStyle, look: AlertLook, cards: Box<widgets::Cards>, shot: Option<widgets::Shot> },
    /// Shows `Sources::voice`.
    Voice { board: Box<voice::Board>, image: Still },
    /// Shows `Sources::viewers`.
    Viewers(Box<Viewers>),
    /// A video file or camera whose FFmpeg is still starting.
    Opening { ready: Receiver<Result<Opened, String>>, opaque: bool },
    /// A video file or a camera; `_sound` plays for as long as the source is live.
    Video { decoder: VideoDecoder, seen: u64, tex: ID3D11Texture2D, opaque: bool, _sound: Option<AudioPlayer> },
    Slideshow { images: Vec<Still>, seconds: u32 },
    /// A playlist has no picture.
    Music { player: AudioPlayer },
    Web { page: Page, seen: u64, tex: ID3D11Texture2D },
    /// A phone's camera; `image` is sized to the pictures it sends.
    Phone { camera: live_cam::Camera, seen: u64, image: Option<Still> },
    Failed(String),
}

struct CaptionBubble {
    listener: speech::Listener,
    /// The size of an ordinary two-line bubble, which stands in for it while nobody is speaking.
    idle_size: Option<(u32, u32)>,
    shown: String,
    /// The phrase `shown` belongs to.
    phrase: u64,
    /// The last redraw brought words that were not on screen.
    entering: bool,
    image: Option<Still>,
    pixels: Vec<u8>,
    settled: Option<text::Bitmap>,
    scratch: Vec<u8>,
    updated: Instant,
    last_tick: Instant,
    visibility: f32,
    leaving: bool,
    needs_upload: bool,
}

impl CaptionBubble {
    const WORD_TIME: Duration = Duration::from_millis(95);

    fn new(listener: speech::Listener) -> Self {
        let now = Instant::now();
        let idle_size = speech::bubble("Live captions appear here while you are speaking.").ok().map(|(w, h, _)| (w, h));
        Self { listener, idle_size, shown: String::new(), phrase: 0, entering: false, image: None, pixels: Vec::new(), settled: None, scratch: Vec::new(),
            updated: now, last_tick: now, visibility: 0., leaving: false, needs_upload: false }
    }

    fn tick(&mut self, d3d: &D3dContext) {
        let now = Instant::now();
        let dt = (now - self.last_tick).as_secs_f32().min(0.05);
        self.last_tick = now;
        let (phrase, caption) = self.listener.caption();
        self.leaving = caption.is_empty();
        if self.leaving {
            self.visibility = (self.visibility - dt / 0.22).max(0.);
            if self.visibility == 0. {
                self.image = None;
                self.shown.clear();
                self.settled = None;
                self.needs_upload = false;
                return;
            }
        } else {
            self.visibility = (self.visibility + dt / 0.28).min(1.);
            if self.shown == caption {
                self.phrase = phrase;
            } else if self.shown.is_empty() || now - self.updated >= Self::WORD_TIME {
                // Another phrase starts over, word by word; its own final does not.
                let shown = if phrase == self.phrase { self.shown.as_str() } else { "" };
                let (next, new) = next_caption(shown, &caption);
                if let Ok((w, h, pixels)) = speech::bubble(&next) {
                    let image = match self.image.as_ref() {
                        Some(image) if (image.w, image.h) == (w, h) => image.clone(),
                        _ => {
                            let Ok(tex) = frame_texture(&d3d.device, w, h) else { return };
                            Still { tex, w, h, opaque: false }
                        }
                    };
                    self.entering = new.contains(&true);
                    self.settled = if self.entering { speech::bubble_hiding(&next, &new).ok() } else { None };
                    self.image = Some(image);
                    self.pixels = pixels;
                    self.shown = next;
                    self.phrase = phrase;
                    self.updated = now;
                    self.needs_upload = true;
                }
            }
        }
        let Some(image) = self.image.as_ref().filter(|_| self.needs_upload) else { return };
        // Changes of case or punctuation, and dropped words, appear at once.
        let progress = if self.entering { ((now - self.updated).as_secs_f32() / Self::WORD_TIME.as_secs_f32()).min(1.) } else { 1. };
        let pixels = if progress >= 1. {
            self.settled = None;
            &self.pixels
        } else {
            let alpha = 1. - (1. - progress).powi(2);
            let tail = progress - 1.;
            let offset = (-9. * (3.6 * tail.powi(3) + 2.6 * tail.powi(2))).round() as i32;
            let w = image.w as usize;
            let h = image.h as usize;
            let settled = |x, y| self.settled.as_ref().map_or(0., |(w, h, pixels)| caption_ink(pixels, *w as usize, *h as usize, x, y));
            self.scratch.resize(self.pixels.len(), 0);
            for (i, (out, next)) in self.scratch.chunks_exact_mut(4).zip(self.pixels.chunks_exact(4)).enumerate() {
                if next[3] == 0 {
                    out.copy_from_slice(next);
                    continue;
                }
                let (x, y) = (i % w, (i / w) as i32);
                let stay = settled(x, y).min(caption_ink(&self.pixels, w, h, x, y));
                let moving_y = y - offset;
                let enter = (caption_ink(&self.pixels, w, h, x, moving_y) - settled(x, moving_y)).max(0.);
                let ink = (stay + alpha * enter).min(1.);
                for (channel, bg) in out[..3].iter_mut().zip(speech::BUBBLE_BG) {
                    *channel = (f32::from(bg) + f32::from(255 - bg) * ink).round() as u8;
                }
                out[3] = next[3];
            }
            &self.scratch
        };
        // SAFETY: pixels contains exactly width × height BGRA pixels for this texture.
        unsafe { d3d.context.UpdateSubresource(&image.tex, 0, None, pixels.as_ptr().cast(), image.w * 4, 0) };
        self.needs_upload = progress < 1.;
    }
}

/// The text to draw next on the way from `shown` to `caption`, and which of its words are new to
/// the screen. Words match regardless of case and punctuation, so those change in place; corrected
/// words are replaced together and further words arrive one at a time.
fn next_caption(shown: &str, caption: &str) -> (String, Vec<bool>) {
    let key = |word: &str| word.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let old: Vec<_> = shown.split_whitespace().map(key).collect();
    let words: Vec<_> = caption.split_whitespace().collect();
    let keys: Vec<_> = words.iter().map(|word| key(word)).collect();
    // Longest common subsequence, so old words dropped or corrected do not restart the rest.
    let mut common = vec![vec![0u16; keys.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..keys.len()).rev() {
            common[i][j] = if old[i] == keys[j] { common[i + 1][j + 1] + 1 } else { common[i + 1][j].max(common[i][j + 1]) };
        }
    }
    let mut new: Vec<bool> = keys.iter().map(|key| !key.is_empty()).collect();
    let (mut i, mut j, mut old_end, mut end) = (0, 0, 0, 0);
    while i < old.len() && j < keys.len() {
        if old[i] == keys[j] {
            new[j] = false;
            (i, j) = (i + 1, j + 1);
            (old_end, end) = (i, j);
        } else if common[i + 1][j] >= common[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let shown_words = (end + (old.len() - old_end).max(1)).min(words.len());
    new.truncate(shown_words);
    (words[..shown_words].join(" "), new)
}

fn caption_ink(pixels: &[u8], width: usize, height: usize, x: usize, y: i32) -> f32 {
    if y < 0 || y as usize >= height || x >= width {
        return 0.;
    }
    let i = (y as usize * width + x) * 4;
    let background = speech::BUBBLE_BG[0];
    f32::from(pixels[i].saturating_sub(background)) / f32::from(255 - background)
}

/// A PNG-Tuber's pictures and where its animation is. Missing pictures are `None`.
struct Avatar {
    idle: Still,
    blink: Option<Still>,
    half: Option<Still>,
    happy: Option<Still>,
    mouths: Vec<Still>,
    /// Per mouth: eyes closed, and half closed.
    mouth_blinks: Vec<Option<(Still, Option<Still>)>>,
    threshold_db: f32,
    strength: f32,
    animator: Animator,
    last: Instant,
    face: Face,
    motion: Motion,
    /// An avatar of separate layers draws itself into `idle`, which then is its only picture.
    layered: Option<Box<Layered>>,
}

impl Avatar {
    fn picture(&self) -> &Still {
        let mouth = |m: usize| self.mouths.get(m).unwrap_or(&self.idle);
        let closed = |m: usize| self.mouth_blinks.get(m).and_then(Option::as_ref);
        match self.face {
            Face::Idle => &self.idle,
            Face::Happy => self.happy.as_ref().unwrap_or(&self.idle),
            Face::Blink => self.blink.as_ref().unwrap_or(&self.idle),
            Face::HalfBlink => self.half.as_ref().unwrap_or(&self.idle),
            Face::Mouth(m) => mouth(m),
            // Without a closed-eyes picture for this mouth, keep talking with open eyes.
            Face::MouthBlink(m) => closed(m).map_or_else(|| mouth(m), |c| &c.0),
            Face::MouthHalfBlink(m) => closed(m).and_then(|c| c.1.as_ref()).unwrap_or_else(|| mouth(m)),
        }
    }
}

/// The viewer count and how visible it is.
struct Viewers {
    style: TextStyle,
    hide_empty: bool,
    /// The count `pixels` was drawn for.
    version: u64,
    /// The widget at full strength.
    pixels: Vec<u8>,
    image: Still,
    /// 0 hidden, 1 fully shown; `None` before the first frame.
    shown: Option<f32>,
    last: Instant,
}

impl Viewers {
    /// Redraw if the count changed, and move the fade along.
    fn tick(&mut self, context: &ID3D11DeviceContext, count: Option<u32>, version: u64) {
        let dt = self.last.elapsed().as_secs_f32();
        self.last = Instant::now();
        let redraw = self.version != version;
        if redraw {
            self.version = version;
            if let Ok((_, _, pixels)) = widgets::viewers(count, &self.style, self.image.w, self.image.h) {
                self.pixels = pixels;
            }
        }
        let wanted = if self.hide_empty && count.unwrap_or(0) == 0 { 0.0 } else { 1.0 };
        // Loading the scene is not a change, so it does not fade.
        let shown = self.shown.map_or(wanted, |now| {
            let step = dt / VIEWERS_FADE;
            if now < wanted { (now + step).min(wanted) } else { (now - step).max(wanted) }
        });
        if !redraw && self.shown == Some(shown) {
            return;
        }
        self.shown = Some(shown);
        let mut faded = self.pixels.clone();
        for p in faded.chunks_exact_mut(4) {
            p[3] = (p[3] as f32 * shown) as u8;
        }
        if faded.len() == self.image.w as usize * self.image.h as usize * 4 {
            // SAFETY: the buffer holds width*height*4 bytes (checked above), matching the texture.
            unsafe { context.UpdateSubresource(&self.image.tex, 0, None, faded.as_ptr() as *const _, self.image.w * 4, 0) };
        }
    }
}

fn rgba_file(path: &str) -> Result<image::RgbaImage, String> {
    let rgba = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err("image size out of range".into());
    }
    Ok(rgba)
}

fn upload(device: &ID3D11Device, mut rgba: image::RgbaImage) -> Result<Still, String> {
    let (w, h) = rgba.dimensions();
    for p in rgba.pixels_mut() {
        p.0.swap(0, 2);
    }
    still(device, w, h, rgba.as_raw(), false)
}

/// The closed-eyes picture and the in-between made from it.
fn blink_pair(device: &ID3D11Device, open: &image::RgbaImage, closed: image::RgbaImage) -> Option<(Still, Option<Still>)> {
    let (w, h) = open.dimensions();
    let half = (closed.dimensions() == (w, h))
        .then(|| image::RgbaImage::from_raw(w, h, half_blink(open, &closed, w, h)))
        .flatten()
        .and_then(|i| upload(device, i).ok());
    Some((upload(device, closed).ok()?, half))
}

fn load_avatar(device: &ID3D11Device, spec: &SourceKind) -> Result<Kind, String> {
    let SourceKind::Avatar { idle, talking, threshold_db, blink, mouths, talking_blinks, happy, motion, .. } = spec else {
        return Err("not an avatar".into());
    };
    if let Some(dir) = layered::set_dir(idle) {
        return load_layered(device, &dir, *threshold_db, *motion);
    }
    let open = rgba_file(idle)?;
    let eyes_shut = rgba_file(blink).ok().filter(|i| i.dimensions() == open.dimensions());
    let (blink, half) = match eyes_shut.clone().and_then(|c| blink_pair(device, &open, c)) {
        Some((b, h)) => (Some(b), h),
        None => (None, None),
    };
    let (mut shapes, mut closed) = (Vec::new(), Vec::new());
    for (i, path) in std::iter::once(talking).chain(mouths).enumerate() {
        let mouth = rgba_file(path)?;
        // A mouth without its own closed-eyes picture borrows the eyes of the blink.
        let own = talking_blinks.get(i).and_then(|p| rgba_file(p).ok());
        let shut = own.or_else(|| {
            let shut = eyes_shut.as_ref().filter(|_| mouth.dimensions() == open.dimensions())?;
            let (w, h) = open.dimensions();
            image::RgbaImage::from_raw(w, h, close_eyes(&mouth, &open, shut, w, h))
        });
        closed.push(shut.and_then(|c| blink_pair(device, &mouth, c)));
        shapes.push(upload(device, mouth)?);
    }
    Ok(Kind::Avatar(Box::new(Avatar {
        idle: upload(device, open)?,
        blink,
        half,
        happy: load_image(device, happy).ok(),
        mouths: shapes,
        mouth_blinks: closed,
        threshold_db: *threshold_db,
        strength: *motion as f32 / 100.0,
        animator: Animator::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos())),
        last: Instant::now(),
        face: Face::Idle,
        motion: Motion::STILL,
        layered: None,
    })))
}

/// An avatar drawn from the separate pictures in `dir`; see `layered.rs`.
fn load_layered(device: &ID3D11Device, dir: &std::path::Path, threshold_db: f32, motion: u16) -> Result<Kind, String> {
    let mut layers = Layered::load(dir)?;
    let (w, h) = layers.size();
    let first = layers.render(0.0, Motion::STILL, 0.0, Face::Idle).ok_or("no first picture")?.to_vec();
    Ok(Kind::Avatar(Box::new(Avatar {
        idle: drawn_texture(device, w, h, &first)?,
        blink: None,
        half: None,
        happy: None,
        mouths: Vec::new(),
        mouth_blinks: Vec::new(),
        threshold_db,
        strength: motion as f32 / 100.0,
        animator: Animator::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos())),
        last: Instant::now(),
        face: Face::Idle,
        motion: Motion::STILL,
        layered: Some(Box::new(layers)),
    })))
}

/// The first picture of a video file, kept for the preview of studio mode.
enum Poster {
    Reading(Receiver<Result<(u32, u32, Vec<u8>), String>>),
    Ready(Still),
    Failed,
}

struct Runtime {
    kind: Kind,
    spec: SourceKind,
    since: Instant,
    /// Whether it was started for the stream, not only for the preview of studio mode.
    aired: bool,
}

/// What begins when it reaches the stream: in the preview it is silent and does not act, and it
/// starts over when it is sent.
fn starts_on_air(spec: &SourceKind) -> bool {
    matches!(spec, SourceKind::Video { .. } | SourceKind::MusicPlaylist { .. } | SourceKind::Countdown(_) | SourceKind::Slideshow { .. })
}

/// A source's current picture.
pub struct Image {
    pub tex: ID3D11Texture2D,
    pub w: u32,
    pub h: u32,
    pub opaque: bool,
}

impl From<&Still> for Image {
    fn from(s: &Still) -> Self {
        Image { tex: s.tex.clone(), w: s.w, h: s.h, opaque: s.opaque }
    }
}

pub struct Sources {
    audio: Arc<AudioShared>,
    /// The hidden browser behind web page sources (started on first use).
    web: Arc<Host>,
    live: HashMap<SourceId, Runtime>,
    microphones: HashMap<String, speech::Listener>,
    chat: Vec<live_stream::ChatMessage>,
    waiting: std::collections::VecDeque<Alert>,
    alert: Option<(Alert, Instant)>,
    alert_version: u64,
    /// How long the current alert stays.
    alert_time: Duration,
    /// The current alert's sound, in the "Alerts" channel.
    alert_sound: Option<AudioPlayer>,
    /// Sources viewers can see right now: the program scene and the overlay.
    pub on_air: Vec<SourceId>,
    viewers: Option<u32>,
    viewers_version: u64,
    voice: Vec<voice::Person>,
    /// By video file.
    posters: HashMap<String, Poster>,
    video_limit: Limit,
}

fn still(device: &ID3D11Device, w: u32, h: u32, bgra: &[u8], opaque: bool) -> Result<Still, String> {
    if bgra.len() != (w as usize) * (h as usize) * 4 {
        return Err("bad pixel buffer".into());
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as *const _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
    let mut tex = None;
    // SAFETY: `bgra` holds exactly w*h*4 bytes (checked above) and outlives the call.
    unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut tex)) }.map_err(|e| e.to_string())?;
    Ok(Still { tex: tex.ok_or("no texture")?, w, h, opaque })
}

fn frame_texture(device: &ID3D11Device, w: u32, h: u32) -> Result<ID3D11Texture2D, String> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let mut tex = None;
    // SAFETY: valid descriptor and out pointer.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut tex)) }.map_err(|e| e.to_string())?;
    tex.ok_or_else(|| "no texture".into())
}

/// A texture that starts with `bgra` and is redrawn later with `UpdateSubresource`.
fn drawn_texture(device: &ID3D11Device, w: u32, h: u32, bgra: &[u8]) -> Result<Still, String> {
    if bgra.len() != (w as usize) * (h as usize) * 4 {
        return Err("bad pixel buffer".into());
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA { pSysMem: bgra.as_ptr() as *const _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
    let mut tex = None;
    // SAFETY: `bgra` holds exactly w*h*4 bytes (checked above) and outlives the call.
    unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut tex)) }.map_err(|e| e.to_string())?;
    Ok(Still { tex: tex.ok_or("no texture")?, w, h, opaque: false })
}

fn load_image(device: &ID3D11Device, path: &str) -> Result<Still, String> {
    let mut rgba = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return Err("image size out of range".into());
    }
    for p in rgba.pixels_mut() {
        p.0.swap(0, 2);
    }
    still(device, w, h, rgba.as_raw(), false)
}

fn text_image(device: &ID3D11Device, s: &str, style: &TextStyle) -> Result<Still, String> {
    let (w, h, px) = text::rasterize(s, style)?;
    still(device, w, h, &px, false)
}

fn camera_tune(tune: &CameraTune) -> live_cam::Tune {
    live_cam::Tune {
        front: tune.front,
        settings: tune.settings.clone(),
        look: live_cam::Look { brightness: tune.brightness, contrast: tune.contrast, saturation: tune.saturation },
    }
}

fn start_timer(spec: &Countdown) -> Timer {
    Timer::new(match spec.until {
        Some((h, m)) => seconds_until(local_seconds(), h, m),
        None => spec.seconds,
    })
}

fn countdown_text(spec: &Countdown, timer: &Timer) -> String {
    let left = timer.seconds_left();
    if left == 0 && !spec.end_text.is_empty() { spec.end_text.clone() } else { format_time(left, &spec.format) }
}

fn find_window<'a>(list: &'a [WindowInfo], title: &str, class: &str, exe: &str) -> Option<&'a WindowInfo> {
    list.iter()
        .find(|w| w.exe == exe && w.title == title)
        .or_else(|| list.iter().find(|w| w.exe == exe && w.class == class))
}

fn player(audio: &AudioShared, key: PlayerKey, files: Vec<String>, looping: bool) -> Result<AudioPlayer, String> {
    let (player, feed) = AudioPlayer::start(files, looping)?;
    audio.play(key, feed);
    Ok(player)
}

fn video(dev: &ID3D11Device, audio: &AudioShared, key: PlayerKey, (decoder, sound): Opened, opaque: bool) -> Result<Kind, String> {
    let tex = frame_texture(dev, decoder.frame.0, decoder.frame.1)?;
    let sound = sound.map(|(player, feed)| {
        audio.play(key, feed);
        player
    });
    Ok(Kind::Video { decoder, seen: 0, tex, opaque, _sound: sound })
}

/// Starting FFmpeg and asking it about a file takes long enough to be seen as dropped frames, so it
/// happens away from the render thread.
fn open_video(opaque: bool, open: impl FnOnce() -> Result<Opened, String> + Send + 'static) -> Result<Kind, String> {
    let (tx, ready) = sync_channel(1);
    std::thread::Builder::new()
        .name("live-open".into())
        .spawn(move || {
            // The source may be gone by now; then this stops what was started.
            let _ = tx.send(open());
        })
        .map_err(|e| e.to_string())?;
    Ok(Kind::Opening { ready, opaque })
}

fn create(d3d: &Arc<D3dContext>, web: &Arc<Host>, audio: &AudioShared, id: SourceId, spec: &SourceKind, aired: bool, limit: Limit) -> Kind {
    let dev = &d3d.device;
    let made = match spec {
        SourceKind::WindowCapture { title, class, exe, .. } => match find_window(&enumerate_windows(), title, class, exe) {
            Some(w) => WindowCapture::start(d3d.clone(), w.hwnd).map(Kind::Capture).map_err(|e| e.to_string()),
            None => Err("window not open".into()),
        },
        SourceKind::MonitorCapture { index } => match enumerate_monitors().get(*index as usize) {
            Some(m) => WindowCapture::start_monitor(d3d.clone(), m.handle).map(Kind::Capture).map_err(|e| e.to_string()),
            None => Err("display not connected".into()),
        },
        SourceKind::Image { path } => load_image(dev, path).map(Kind::Still),
        SourceKind::Color { rgba } if rgba.len() == 4 => still(dev, 1, 1, &[rgba[2], rgba[1], rgba[0], rgba[3]], rgba[3] == 255).map(Kind::Still),
        SourceKind::Text { text, style } => text_image(dev, text, style).map(Kind::Still),
        SourceKind::Countdown(spec) => {
            let timer = start_timer(spec);
            let shown = countdown_text(spec, &timer);
            text_image(dev, &shown, &spec.style).map(|image| Kind::Countdown { spec: spec.clone(), timer, shown, image, ended: false })
        }
        SourceKind::Avatar { .. } => load_avatar(dev, spec),
        SourceKind::LiveCaptions { microphone, .. } => Ok(Kind::Captions(Box::new(CaptionBubble::new(speech::Listener::start(microphone.clone(), true))))),
        SourceKind::Video { path, looping } => {
            let (path, looping) = (path.clone(), *looping);
            open_video(false, move || {
                let decoder = VideoDecoder::start(&path, looping, limit)?;
                let sound = (aired && has_audio(&path)).then(|| AudioPlayer::start(vec![path.clone()], looping)).transpose()?;
                Ok((decoder, sound))
            })
        }
        SourceKind::Camera { device } => {
            let device = device.clone();
            open_video(true, move || VideoDecoder::camera(&device).map(|decoder| (decoder, None)))
        }
        SourceKind::ExternalCam { token, tune } => {
            let data = crate::studio::config_dir().unwrap_or_else(std::env::temp_dir).join("external-cam");
            live_cam::Camera::open(&data, token).map(|camera| {
                camera.set(camera_tune(tune));
                Kind::Phone { camera, seen: 0, image: None }
            })
        }
        SourceKind::Slideshow { files, seconds } => {
            let images: Vec<Still> = files.iter().filter_map(|f| load_image(dev, f).ok()).collect();
            if images.is_empty() { Err("none of the pictures could be read".into()) } else { Ok(Kind::Slideshow { images, seconds: (*seconds).max(1) }) }
        }
        SourceKind::AudioInput { .. } | SourceKind::AudioOutput { .. } | SourceKind::AppAudio { .. } => Ok(Kind::Sound),
        SourceKind::MusicPlaylist { files } if aired => player(audio, PlayerKey::Source(id), files.clone(), true).map(|player| Kind::Music { player }),
        SourceKind::MusicPlaylist { .. } => Ok(Kind::Sound),
        SourceKind::Browser { url, width, height, css } => {
            Page::open(web.clone(), PageSpec { url: url.clone(), width: *width, height: *height, css: css.clone() }).and_then(|page| {
                let tex = frame_texture(dev, page.width, page.height)?;
                Ok(Kind::Web { page, seen: 0, tex })
            })
        }
        SourceKind::TwitchChat { width, height, style, empty_image, hide_after, mascot } => (!empty_image.is_empty())
            .then(|| widgets::fitted(empty_image, *width, *height))
            .transpose()
            .and_then(|picture| {
                let mut list = chatbox::ChatBox::new(*width, *height, style.clone(), *hide_after);
                let mut empty = None;
                match mascot {
                    // With a character the box draws the picture itself, under it.
                    Some(mascot) => list = list.with_mascot(mascot, picture)?,
                    None => empty = picture.map(|(w, h, px)| still(dev, w, h, &px, false)).transpose()?,
                }
                let canvas = Still { tex: frame_texture(dev, *width, *height)?, w: *width, h: *height, opaque: false };
                Ok(Kind::Chat { list: Box::new(list), canvas, image: None, empty })
            }),
        SourceKind::Alerts { width, height, style, look } => widgets::Cards::load(look, *width, *height)
            .map(|cards| Kind::Alerts { version: u64::MAX, image: None, width: *width, height: *height, style: style.clone(), look: look.clone(), cards: Box::new(cards), shot: None }),
        SourceKind::DiscordVoice { width, height, style } => frame_texture(dev, *width, *height)
            .map(|tex| Kind::Voice { board: Box::new(voice::Board::new(*width, *height, style.clone())), image: Still { tex, w: *width, h: *height, opaque: false } }),
        SourceKind::TwitchViewers { width, height, style, hide_empty } => frame_texture(dev, *width, *height).map(|tex| {
            Kind::Viewers(Box::new(Viewers {
                style: style.clone(),
                hide_empty: *hide_empty,
                version: u64::MAX,
                pixels: Vec::new(),
                image: Still { tex, w: *width, h: *height, opaque: false },
                shown: None,
                last: Instant::now(),
            }))
        }),
        _ => Err("source type not supported yet".into()),
    };
    made.unwrap_or_else(Kind::Failed)
}

impl Sources {
    /// `browser_profile` is where the hidden browser keeps its data.
    pub fn new(browser_profile: std::path::PathBuf, audio: Arc<AudioShared>) -> Self {
        Self { audio, web: Arc::new(Host::new(browser_profile)), live: HashMap::new(), microphones: HashMap::new(), chat: Vec::new(), waiting: Default::default(), alert: None, alert_version: 0, alert_time: Duration::from_secs(6), alert_sound: None, on_air: Vec::new(), viewers: None, viewers_version: 0, voice: Vec::new(), posters: HashMap::new(), video_limit: Limit { width: 1920, height: 1080, fps: 60 } }
    }

    /// What video files are decoded for. Those already playing start over when it changes.
    pub fn set_video_limit(&mut self, limit: Limit) {
        if limit != self.video_limit {
            self.video_limit = limit;
            self.live.retain(|_, r| !matches!(r.spec, SourceKind::Video { .. }));
        }
    }

    /// Start sources that are needed, stop the rest, and retry failed ones every 2 s.
    /// Returns true if any GPU resource was created or destroyed.
    pub fn sync(&mut self, d3d: &Arc<D3dContext>, wanted: &[(SourceId, SourceKind)]) -> bool {
        let microphones: Vec<_> = wanted.iter().filter_map(|(id, kind)| match kind {
            SourceKind::Avatar { microphone: Some(device), .. } if self.on_air.contains(id) => Some(device),
            _ => None,
        }).collect();
        self.microphones.retain(|id, _| microphones.contains(&id));
        for device in microphones {
            self.microphones.entry(device.clone()).or_insert_with(|| speech::Listener::start(device.clone(), false));
        }
        let before = self.live.len();
        // Microphone, sensitivity and movement changes do not require reloading pictures.
        for (id, spec) in wanted {
            let Some(Runtime { kind: Kind::Avatar(a), spec: old, .. }) = self.live.get_mut(id) else { continue };
            let SourceKind::Avatar { threshold_db, motion, microphone, .. } = spec else { continue };
            let mut same_pictures = old.clone();
            if let SourceKind::Avatar { threshold_db: t, motion: m, microphone: input, .. } = &mut same_pictures {
                (*t, *m) = (*threshold_db, *motion);
                *input = microphone.clone();
            }
            if same_pictures == *spec {
                (a.threshold_db, a.strength) = (*threshold_db, *motion as f32 / 100.0);
                *old = spec.clone();
            }
        }
        // Neither does adjusting a phone camera: reopening would drop its connection.
        for (id, spec) in wanted {
            let Some(Runtime { kind: Kind::Phone { camera, .. }, spec: old, .. }) = self.live.get_mut(id) else { continue };
            let SourceKind::ExternalCam { token, tune } = spec else { continue };
            if matches!(old, SourceKind::ExternalCam { token: before, .. } if *before == *token) {
                camera.set(camera_tune(tune));
                *old = spec.clone();
            }
        }
        // Nor does hearing the window too: the picture is the same.
        for (id, spec) in wanted {
            let Some(Runtime { spec: SourceKind::WindowCapture { audio: heard, title: t, class: c, exe: e }, .. }) = self.live.get_mut(id) else { continue };
            if matches!(spec, SourceKind::WindowCapture { title, class, exe, .. } if title == t && class == c && exe == e) {
                *heard = spec.has_sound();
            }
        }
        self.live.retain(|id, r| {
            // A camera that stopped delivering is reopened like a failed source.
            let closed = matches!(&r.kind, Kind::Capture(c) if c.is_closed())
                || matches!((&r.kind, &r.spec), (Kind::Video { decoder, .. }, SourceKind::Camera { .. }) if decoder.ended() && r.since.elapsed() > Duration::from_secs(2));
            let retry = matches!(r.kind, Kind::Failed(_)) && r.since.elapsed() > Duration::from_secs(2);
            let moved = starts_on_air(&r.spec) && r.aired != self.on_air.contains(id);
            let arrived = matches!(&r.kind, Kind::Captions(b) if b.listener.can_retry());
            !closed && !retry && !moved && !arrived && wanted.iter().any(|(w, spec)| w == id && *spec == r.spec)
        });
        let mut changed = self.live.len() != before;
        for (id, spec) in wanted {
            if !self.live.contains_key(id) {
                let aired = self.on_air.contains(id);
                self.live.insert(*id, Runtime { kind: create(d3d, &self.web, &self.audio, *id, spec, aired, self.video_limit), spec: spec.clone(), since: Instant::now(), aired });
                changed = true;
            }
        }
        changed
    }

    /// Keep the first picture of these video files, shown until their decoders deliver one, so
    /// that choosing a scene in studio mode changes the preview at once. One file is read at a time.
    pub fn read_posters(&mut self, d3d: &D3dContext, paths: &[&str]) {
        self.posters.retain(|path, _| paths.contains(&path.as_str()));
        for poster in self.posters.values_mut() {
            let Poster::Reading(read) = poster else { continue };
            let result = match read.try_recv() {
                Err(TryRecvError::Empty) => continue,
                other => other.map_err(|_| "could not read the video".to_string()).and_then(|r| r),
            };
            *poster = result.and_then(|(w, h, px)| still(&d3d.device, w, h, &px, false)).map(Poster::Ready).unwrap_or(Poster::Failed);
        }
        if self.posters.values().any(|p| matches!(p, Poster::Reading(_))) {
            return;
        }
        let Some(path) = paths.iter().find(|p| !self.posters.contains_key(**p)) else { return };
        let (tx, read) = sync_channel(1);
        let file = path.to_string();
        let spawned = std::thread::Builder::new().name("live-poster".into()).spawn(move || {
            let _ = tx.send(first_frame(&file));
        });
        self.posters.insert(path.to_string(), if spawned.is_ok() { Poster::Reading(read) } else { Poster::Failed });
    }

    /// What stands in for a video that has not delivered a picture yet.
    fn poster(&self, r: &Runtime) -> Option<&Still> {
        let SourceKind::Video { path, .. } = &r.spec else { return None };
        if !matches!(r.kind, Kind::Opening { .. } | Kind::Video { seen: 0, .. }) {
            return None;
        }
        match self.posters.get(path)? {
            Poster::Ready(still) => Some(still),
            _ => None,
        }
    }

    /// Newest chat messages, for the on-screen chat source.
    pub fn set_chat(&mut self, messages: &[live_stream::ChatMessage]) {
        // What a moderator deleted is not for the viewers.
        let shown: Vec<_> = messages.iter().filter(|m| !m.deleted).cloned().collect();
        self.chat = shown[shown.len().saturating_sub(CHAT_KEPT)..].to_vec();
    }

    pub fn set_voice(&mut self, people: Vec<voice::Person>) {
        self.voice = people;
    }

    pub fn set_viewers(&mut self, viewers: Option<u32>) {
        if viewers != self.viewers {
            self.viewers = viewers;
            self.viewers_version += 1;
        }
    }

    pub fn push_alert(&mut self, alert: Alert) {
        self.waiting.push_back(alert);
        if self.waiting.len() > ALERTS_QUEUED {
            self.waiting.pop_front();
        }
    }

    pub fn control_countdown(&mut self, source: SourceId, action: CountdownAction) {
        if let Some(Runtime { kind: Kind::Countdown { spec, timer, ended, .. }, .. }) = self.live.get_mut(&source) {
            match action {
                CountdownAction::Toggle => timer.toggle(),
                CountdownAction::Reset => *timer = start_timer(spec),
                CountdownAction::Add(s) => timer.add(s),
            }
            *ended = false;
        }
    }

    pub fn control_media(&mut self, source: SourceId, action: MediaAction) {
        if let Some(Runtime { kind: Kind::Music { player }, .. }) = self.live.get(&source) {
            player.control(action);
        }
    }

    pub fn players(&self) -> Vec<PlayerStatus> {
        self.live
            .iter()
            .filter_map(|(id, r)| match &r.kind {
                Kind::Music { player } => Some(PlayerStatus { source: *id, progress: player.progress() }),
                _ => None,
            })
            .collect()
    }

    pub fn countdowns(&self) -> Vec<CountdownStatus> {
        self.live
            .iter()
            .filter_map(|(id, r)| match &r.kind {
                Kind::Countdown { timer, .. } => Some(CountdownStatus { source: *id, seconds_left: timer.seconds_left(), running: timer.running() }),
                _ => None,
            })
            .collect()
    }

    /// Put an alert on screen, with the length and sound of the alerts source. It is silent when
    /// no alerts source is on air.
    fn start_alert(&mut self, alert: Alert) {
        let look_of = |r: &Runtime| match &r.kind {
            Kind::Alerts { look, .. } => Some(look.clone()),
            _ => None,
        };
        let heard = self.on_air.iter().filter_map(|id| self.live.get(id)).find_map(look_of);
        let audible = heard.is_some();
        let look = heard.or_else(|| self.live.values().find_map(look_of)).unwrap_or_default();
        self.alert_time = Duration::from_secs(look.seconds.clamp(1, 60) as u64);
        self.alert_sound = None;
        if audible && !look.sound.is_empty() {
            self.alert_sound = player(&self.audio, PlayerKey::Alerts, vec![look.sound], false).ok();
        }
        self.alert = Some((alert, Instant::now()));
        self.alert_version += 1;
    }

    /// Advance time- and audio-driven sources. Returns the scene a countdown that just ended asks for.
    pub fn tick(&mut self, d3d: &Arc<D3dContext>, mic_db: Option<f32>) -> Option<SceneId> {
        let mut next_scene = None;
        if self.alert.as_ref().is_some_and(|(_, since)| since.elapsed() >= self.alert_time) {
            self.alert = None;
            self.alert_version += 1;
        }
        if self.alert.is_none() {
            if let Some(next) = self.waiting.pop_front() {
                self.start_alert(next);
            }
        }
        for (id, r) in self.live.iter_mut() {
            if let Kind::Opening { ready, opaque } = &r.kind {
                let opened = match ready.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => continue,
                    Err(TryRecvError::Disconnected) => Err("could not open the video".into()),
                };
                let opaque = *opaque;
                r.kind = opened.and_then(|o| video(&d3d.device, &self.audio, PlayerKey::Source(*id), o, opaque)).unwrap_or_else(Kind::Failed);
                r.since = Instant::now();
            }
            match &mut r.kind {
                Kind::Countdown { spec, timer, shown, image, ended } => {
                    let now = countdown_text(spec, timer);
                    if now != *shown {
                        if let Ok(next) = text_image(&d3d.device, &now, &spec.style) {
                            (*image, *shown) = (next, now);
                        }
                    }
                    if !*ended && timer.seconds_left() == 0 {
                        *ended = true;
                        if r.aired {
                            next_scene = spec.next_scene.or(next_scene);
                        }
                    }
                }
                Kind::Chat { list, canvas, image, empty } => {
                    if empty.is_some() && list.nothing_to_show(&self.chat) {
                        list.forget();
                        *image = empty.clone();
                    } else if let Some(px) = list.draw(&self.chat) {
                        // SAFETY: the box draws width*height*4 bytes, matching the texture.
                        unsafe { d3d.context.UpdateSubresource(&canvas.tex, 0, None, px.as_ptr() as *const _, canvas.w * 4, 0) };
                        *image = Some(canvas.clone());
                    }
                }
                Kind::Alerts { version, image, width, height, style, look, cards, shot } => {
                    if *version != self.alert_version {
                        *version = self.alert_version;
                        *shot = self.alert.as_ref().and_then(|(a, _)| widgets::alert(a, cards, look, style, *width, *height).ok());
                        *image = shot.as_ref().and_then(|_| frame_texture(&d3d.device, *width, *height).ok()).map(|tex| Still { tex, w: *width, h: *height, opaque: false });
                    }
                    // Redrawn every frame while an alert is on screen.
                    if let (Some(shot), Some(image), Some((_, since))) = (shot, image, &self.alert) {
                        let px = widgets::frame(shot, since.elapsed().as_secs_f32(), self.alert_time.as_secs_f32());
                        // SAFETY: the frame holds width*height*4 bytes, matching the texture.
                        unsafe { d3d.context.UpdateSubresource(&image.tex, 0, None, px.as_ptr() as *const _, *width * 4, 0) };
                    }
                }
                Kind::Voice { board, image } => {
                    if let Some(px) = board.draw(&self.voice) {
                        // SAFETY: the board draws width*height*4 bytes, matching the texture.
                        unsafe { d3d.context.UpdateSubresource(&image.tex, 0, None, px.as_ptr() as *const _, image.w * 4, 0) };
                    }
                }
                Kind::Viewers(v) => v.tick(&d3d.context, self.viewers, self.viewers_version),
                Kind::Video { decoder, seen, tex, .. } => {
                    let width = decoder.frame.0;
                    // SAFETY: the frame holds width*height*4 bytes, matching the texture.
                    decoder.read_new(seen, |px| unsafe { d3d.context.UpdateSubresource(&*tex, 0, None, px.as_ptr() as *const _, width * 4, 0) });
                }
                Kind::Web { page, seen, tex } => {
                    let width = page.width;
                    // SAFETY: the page delivers width*height*4 bytes, matching the texture.
                    page.read_new(seen, |px| unsafe { d3d.context.UpdateSubresource(&*tex, 0, None, px.as_ptr() as *const _, width * 4, 0) });
                }
                Kind::Phone { camera, seen, image } => {
                    camera.read_new(seen, |w, h, px| {
                        // The size changes when the phone is turned.
                        if image.as_ref().is_none_or(|i| (i.w, i.h) != (w, h)) {
                            *image = frame_texture(&d3d.device, w, h).ok().map(|tex| Still { tex, w, h, opaque: true });
                        }
                        if let Some(image) = image {
                            // SAFETY: the camera delivers w*h*4 bytes, matching the texture.
                            unsafe { d3d.context.UpdateSubresource(&image.tex, 0, None, px.as_ptr() as *const _, w * 4, 0) };
                        }
                    });
                }
                Kind::Avatar(a) => {
                    let input = match &r.spec {
                        SourceKind::Avatar { microphone: Some(device), .. } => self.microphones.get(device).and_then(speech::Listener::db),
                        _ => mic_db,
                    };
                    let dt = a.last.elapsed().as_secs_f32();
                    a.last = Instant::now();
                    let mouths = if a.layered.is_some() { layered::MOUTHS } else { a.mouths.len() };
                    (a.face, a.motion) = a.animator.step(dt, input, a.threshold_db, mouths, a.strength);
                    if let Some(layers) = a.layered.as_mut() {
                        if let Some(picture) = layers.render(dt, a.motion, a.strength, a.face) {
                            // SAFETY: the picture is as large as the texture, which `size()` sized (w*h*4 bytes).
                            unsafe { d3d.context.UpdateSubresource(&a.idle.tex, 0, None, picture.as_ptr() as *const _, a.idle.w * 4, 0) };
                        }
                        // The layers move themselves, so the whole picture is not stretched as well.
                        a.motion = Motion::STILL;
                    }
                }
                Kind::Captions(bubble) => bubble.tick(d3d),
                _ => {}
            }
        }
        next_scene
    }

    pub fn image(&self, id: SourceId) -> Option<Image> {
        let r = self.live.get(&id)?;
        if let Some(poster) = self.poster(r) {
            return Some(poster.into());
        }
        match &r.kind {
            Kind::Capture(c) => c.latest().map(|(tex, i)| Image { tex, w: i.width, h: i.height, opaque: true }),
            Kind::Still(s) => Some(s.into()),
            Kind::Countdown { image, .. } => Some(image.into()),
            // Nothing to show until the first frame has arrived.
            Kind::Video { decoder, seen, tex, opaque, .. } => (*seen > 0).then(|| Image { tex: tex.clone(), w: decoder.width, h: decoder.height, opaque: *opaque }),
            Kind::Slideshow { images, seconds } => {
                let shown = (self.live[&id].since.elapsed().as_secs() / *seconds as u64) as usize % images.len();
                Some((&images[shown]).into())
            }
            Kind::Sound | Kind::Music { .. } | Kind::Opening { .. } => None,
            Kind::Web { page, seen, tex } => (*seen > 0).then(|| Image { tex: tex.clone(), w: page.width, h: page.height, opaque: false }),
            Kind::Chat { image, .. } | Kind::Alerts { image, .. } => image.as_ref().map(Into::into),
            // A fresh texture holds nothing until the first tick has drawn on it.
            Kind::Viewers(v) => v.shown.map(|_| (&v.image).into()),
            Kind::Avatar(a) => Some(a.picture().into()),
            Kind::Captions(bubble) => bubble.image.as_ref().map(Into::into),
            // Nothing is shown while no phone is sending.
            Kind::Phone { camera, image, .. } => image.as_ref().filter(|_| camera.live()).map(Into::into),
            Kind::Voice { image, .. } => Some(image.into()),
            Kind::Failed(_) => None,
        }
    }

    /// Whether the source is loaded enough to be cut to. A failed one counts: it will not get
    /// better by waiting.
    pub fn ready(&self, id: SourceId) -> bool {
        self.live.get(&id).is_some_and(|r| match &r.kind {
            // The preview's silent copy is about to be replaced by the one that goes out.
            _ if !r.aired && starts_on_air(&r.spec) => false,
            Kind::Opening { .. } => false,
            Kind::Capture(c) => c.latest().is_some(),
            Kind::Video { seen, .. } | Kind::Web { seen, .. } => *seen > 0,
            Kind::Chat { image, .. } => image.is_some(),
            Kind::Viewers(v) => v.shown.is_some(),
            _ => true,
        })
    }

    /// Whether the source is still going to get its first picture. Unlike `ready`, this is about
    /// what can be drawn now: the silent copy of the preview counts, and a source that has nothing
    /// to show (an empty chat, no alert) is not waited for.
    pub fn loading(&self, id: SourceId) -> bool {
        self.live.get(&id).is_some_and(|r| match &r.kind {
            Kind::Opening { .. } => self.poster(r).is_none(),
            Kind::Capture(c) => c.latest().is_none(),
            Kind::Video { decoder, seen, .. } => *seen == 0 && !decoder.ended() && self.poster(r).is_none(),
            Kind::Web { seen, .. } => *seen == 0,
            Kind::Viewers(v) => v.shown.is_none(),
            _ => false,
        })
    }

    /// How an animated source is moved this frame.
    pub fn motion(&self, id: SourceId) -> Option<Motion> {
        match &self.live.get(&id)?.kind {
            Kind::Avatar(a) => Some(a.motion),
            Kind::Alerts { .. } => self.alert.as_ref().map(|(_, since)| widgets::motion(since.elapsed().as_secs_f32(), self.alert_time.as_secs_f32())),
            _ => None,
        }
    }

    /// Opacity and scale of a bubble, with the scale applied around its bottom center.
    pub fn caption_motion(&self, id: SourceId) -> Option<(f32, f32)> {
        match &self.live.get(&id)?.kind {
            Kind::Captions(bubble) => {
                let t = bubble.visibility;
                let alpha = if bubble.leaving { t } else { (t * 1.35).min(1.) };
                let opacity = alpha * alpha * (3. - 2. * alpha);
                let scale = if bubble.leaving {
                    let exit = 1. - t;
                    1. + 0.28 * exit - 0.50 * exit * exit
                } else {
                    let tail = t - 1.;
                    let spring = 1. + 3.4 * tail.powi(3) + 2.4 * tail.powi(2);
                    0.66 + 0.34 * spring
                };
                Some((opacity, scale))
            }
            _ => None,
        }
    }

    pub fn captured_frames(&self) -> Option<u64> {
        self.live
            .values()
            .filter_map(|r| match &r.kind {
                Kind::Capture(c) => Some(c.stats.frames.load(std::sync::atomic::Ordering::Relaxed)),
                _ => None,
            })
            .max()
    }

    pub fn status(&self) -> Vec<SourceStatus> {
        self.live
            .keys()
            .map(|id| {
                let runtime = &self.live[id];
                let error = match (&runtime.kind, &runtime.spec) {
                    (Kind::Failed(e), _) => Some(e.clone()),
                    (Kind::Web { page, .. }, _) => page.error(),
                    (Kind::Captions(bubble), _) => bubble.listener.error(),
                    (Kind::Avatar(_), SourceKind::Avatar { microphone: Some(device), .. }) => self.microphones.get(device).and_then(speech::Listener::error),
                    _ => None,
                };
                let microphone_db = match &runtime.spec {
                    SourceKind::Avatar { microphone: Some(device), .. } => self.microphones.get(device).and_then(speech::Listener::db),
                    _ => None,
                };
                let camera = match &runtime.kind {
                    Kind::Phone { camera, .. } => camera.controls(),
                    _ => None,
                };
                let mut size = self.image(*id).map(|i| (i.w, i.h));
                let mut idle = false;
                if let (Kind::Captions(bubble), None) = (&runtime.kind, size) {
                    (size, idle) = (bubble.idle_size, true);
                }
                SourceStatus { source: *id, size, idle, error, microphone_db, camera }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_final_differing_in_case_and_punctuation_animates_nothing() {
        let (next, new) = next_caption("hola como estas", "Hola, como estas.");
        assert_eq!(next, "Hola, como estas.");
        assert_eq!(new, [false; 3]);
    }

    #[test]
    fn only_corrected_words_are_new() {
        let (next, new) = next_caption("vamos a ber el juego", "Vamos a ver el juego.");
        assert_eq!(next, "Vamos a ver el juego.");
        assert_eq!(new, [false, false, true, false, false]);
        let (next, new) = next_caption("como estas", "¿Cómo estás?");
        // Words already on screen are replaced together, not typed again one by one.
        assert_eq!((next.as_str(), new), ("¿Cómo estás?", vec![true, true]));
    }

    #[test]
    fn further_words_arrive_one_at_a_time() {
        let (next, new) = next_caption("hola", "Hola, que tal");
        assert_eq!((next.as_str(), new), ("Hola, que", vec![false, true]));
        let (next, new) = next_caption("", "hola que");
        assert_eq!((next.as_str(), new), ("hola", vec![true]));
    }

    #[test]
    fn dropped_old_words_do_not_bring_the_rest_in_again() {
        let (next, new) = next_caption("one two three four", "three four five");
        assert_eq!((next.as_str(), new), ("three four five", vec![false, false, true]));
    }

    #[test]
    fn every_step_gets_closer_to_the_final() {
        let caption = "Bueno, hoy vamos a jugar otra partida más.";
        let mut shown = "bueno oye vamos a jugar".to_owned();
        for _ in 0..10 {
            shown = next_caption(&shown, caption).0;
        }
        assert_eq!(shown, caption);
    }
}
