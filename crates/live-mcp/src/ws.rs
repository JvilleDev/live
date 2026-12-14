//! `/ws`: what a paired phone watches, over a WebSocket. The program (and in studio mode the
//! edited scene) as JPEG pictures while it asks for them, the audio meters ten times a second, the computer's and the stream's
//! numbers every second, and the chat (read only).
//! Kept apart from the MCP tools on purpose: agents do not get any of this.

use crate::http;
use live_engine::{AudioMeter, ChatMessage, Metric, Metrics, PcStats, PreviewFrame, REMOTE_MAX_FPS};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    sync::Arc,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, handshake::derive_accept_key, protocol::{Role, WebSocketConfig}};

/// The socket's read timeout while watching: how long a due message can be late. Windows may round
/// it up to its timer, about 16 ms.
pub const POLL: Duration = Duration::from_millis(5);
/// A picture this close to being due goes now, or its pace would slip a whole turn of the loop.
const SLACK: Duration = Duration::from_millis(10);
/// A client only sends short requests.
const MAX_MESSAGE: usize = 4 * 1024;
/// Chat lines a newly connected client gets.
const CHAT_HISTORY: usize = 50;
/// JPEG quality, lowered when the network or the encoder cannot keep the pace.
const QUALITY_MIN: u8 = 40;
const QUALITY_MAX: u8 = 75;
const QUALITY_STEP: u8 = 5;
/// Pictures of each stream that may be on their way at once; more would only arrive late.
const IN_FLIGHT: u64 = 3;
/// A client that answers no ping for this long is not held back by them.
const GIVE_UP: Duration = Duration::from_secs(2);

/// Where a connection gets what it shows.
pub trait Source: Send + Sync {
    fn session(&self) -> Box<dyn Session>;
}

/// One connection's view; dropping it stops whatever it asked for.
pub trait Session {
    /// Ask for pictures; `fps` 0 stops them, `edit` adds the edited scene in studio mode.
    fn preview(&mut self, fps: u32, edit: bool);
    /// A picture of the program not handed out yet.
    fn frame(&mut self) -> Option<Arc<PreviewFrame>>;
    /// The same of the edited scene.
    fn edit_frame(&mut self) -> Option<Arc<PreviewFrame>>;
    /// The `stats` message.
    fn stats(&mut self) -> Value;
    /// The `audio` message.
    fn audio(&mut self) -> Value;
    /// Whether the chat is connected, and its latest lines, oldest first.
    fn chat(&mut self) -> (bool, Arc<Vec<ChatMessage>>);
}

/// The key of a well-formed WebSocket upgrade request.
pub fn upgrade_key(request: &http::Request) -> Option<&str> {
    let has = |name: &str, token: &str| request.header(name).is_some_and(|v| v.split(',').any(|t| t.trim().eq_ignore_ascii_case(token)));
    (request.method == "GET" && has("upgrade", "websocket") && has("connection", "upgrade") && has("sec-websocket-version", "13"))
        .then(|| request.header("sec-websocket-key"))
        .flatten()
}

/// The first byte of each picture for who asked with `"edit":true`.
const PROGRAM: u8 = 0;
const EDITED: u8 = 1;

/// `{"type":"preview","fps":8,"edit":true}`, within the limits. The size is not the client's to ask
/// (older apps send `max_width`): pictures are as large as the PC's preview.
fn preview_request(text: &str) -> Option<(u32, bool)> {
    let message: Value = serde_json::from_str(text).ok()?;
    if message["type"] != "preview" {
        return None;
    }
    let fps = message["fps"].as_f64()?.clamp(0.0, REMOTE_MAX_FPS as f64) as u32;
    Some((fps, message["edit"].as_bool().unwrap_or(false)))
}

/// How fast one connection takes pictures. Each is followed by a ping; the answer says the client
/// has it.
struct Flow {
    quality: u8,
    sent: u64,
    answered: u64,
    progress: Instant,
    /// A picture had to wait since the last one went out.
    held: bool,
    /// Pictures in a row with time to spare.
    spare: u32,
}

impl Flow {
    fn new(now: Instant) -> Self {
        Self { quality: QUALITY_MAX - QUALITY_STEP, sent: 0, answered: 0, progress: now, held: false, spare: 0 }
    }

    /// Whether another picture may go, with `streams` of them being watched.
    fn open(&mut self, streams: u64, now: Instant) -> bool {
        if self.sent - self.answered < IN_FLIGHT * streams {
            return true;
        }
        if now.duration_since(self.progress) >= GIVE_UP {
            self.answered = self.sent;
            return true;
        }
        self.held = true;
        false
    }

    /// A picture that took `took` to encode and send, out of the `interval` there was for it.
    /// Returns the number for its ping.
    fn sent(&mut self, took: Duration, interval: Duration, now: Instant) -> u64 {
        if self.sent == self.answered {
            self.progress = now;
        }
        if self.held || took > interval * 3 / 4 {
            self.quality = self.quality.saturating_sub(QUALITY_STEP).max(QUALITY_MIN);
            self.spare = 0;
        } else if took < interval / 2 {
            self.spare += 1;
            if self.spare >= 15 {
                self.quality = (self.quality + QUALITY_STEP).min(QUALITY_MAX);
                self.spare = 0;
            }
        }
        self.held = false;
        self.sent += 1;
        self.sent
    }

    /// The client has everything up to picture `number`; it may answer only the latest ping.
    fn answered(&mut self, number: u64, now: Instant) {
        if number > self.answered && number <= self.sent {
            self.answered = number;
            self.progress = now;
        }
    }
}

fn jpeg(frame: &PreviewFrame, quality: u8) -> Option<Vec<u8>> {
    let rgb = frame.bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let picture = image::RgbImage::from_raw(frame.width, frame.height, rgb)?;
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(&picture).ok()?;
    Some(out)
}

/// The `stats` message. What is not measured is `null`, never zero.
pub fn stats_message(pc: &PcStats, live: &Metrics, viewers: Option<u32>) -> Value {
    let tenth = |v: Option<f32>| v.map(|v| (v as f64 * 10.0).round() / 10.0);
    let value = |m: &Metric<f32>| tenth(m.value().copied());
    // There is an encoder only while streaming or recording, and a network only while streaming.
    let encoding = live.output_fps.value().is_some();
    let streaming = live.output_kbps.value().is_some();
    json!({
        "type": "stats",
        "pc": { "cpu_pct": tenth(pc.cpu_pct), "ram_used_mb": pc.ram_used_mb, "ram_total_mb": pc.ram_total_mb, "gpu_pct": tenth(pc.gpu_pct) },
        "live": {
            "cpu_pct": value(&live.cpu_pct),
            "ram_mb": value(&live.ram_mb),
            "render_fps": value(&live.render_fps),
            "dropped_encoder": encoding.then_some(live.dropped_encoder),
        },
        "stream": {
            "kbps": value(&live.output_kbps),
            "fps": streaming.then(|| value(&live.output_fps)).flatten(),
            "dropped_network": streaming.then_some(live.dropped_network_video),
            "viewers": viewers,
        },
    })
}

/// The `audio` message. A muted channel shows no level, as on the desktop.
pub fn audio_message(meters: &[AudioMeter]) -> Value {
    let channels: Vec<Value> = meters
        .iter()
        .map(|m| {
            let peak = m.peak_db.value().filter(|_| !m.muted).map(|db| (*db as f64 * 10.0).round() / 10.0);
            json!({ "channel": m.name, "peak_db": peak })
        })
        .collect();
    json!({ "type": "audio", "channels": channels })
}

/// The chat lines after `after`, at most the history's length.
fn chat_message(connected: bool, lines: &[ChatMessage], after: u64) -> Value {
    let new = &lines[lines.partition_point(|m| m.id <= after)..];
    let messages: Vec<Value> = new[new.len().saturating_sub(CHAT_HISTORY)..]
        .iter()
        .map(|m| json!({ "id": m.id.to_string(), "author": m.user, "color": m.color.map(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}")), "text": m.text }))
        .collect();
    json!({ "type": "chat", "connected": connected, "messages": messages })
}

/// Accept the upgrade on `stream`, whose reads must time out after [`POLL`], and serve it until the
/// client leaves or `allowed` says no.
pub fn run<S: Read + Write>(mut stream: S, key: &str, mut session: Box<dyn Session>, allowed: impl Fn() -> bool) -> io::Result<()> {
    write!(stream, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", derive_accept_key(key.as_bytes()))?;
    stream.flush()?;
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
    let mut socket = WebSocket::from_raw_socket(stream, Role::Server, Some(config));
    let send = |socket: &mut WebSocket<S>, message: Message| socket.send(message).map_err(io::Error::other);

    let (mut fps, mut edit) = (0, false);
    let now = Instant::now();
    let (mut check_due, mut stats_due, mut chat_due, mut audio_due) = (now, now, now, now);
    // The program's picture and the edited scene's.
    let mut picture_due = [now, now];
    let mut flow = Flow::new(now);
    let (mut connected, mut last_line) = (None, 0);
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Some(asked) = preview_request(text.as_str()) {
                    (fps, edit) = asked;
                    session.preview(fps, edit);
                }
            }
            Ok(Message::Pong(data)) => {
                if let Ok(number) = <[u8; 8]>::try_from(&data[..]) {
                    flow.answered(u64::from_be_bytes(number), Instant::now());
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(tungstenite::Error::ConnectionClosed) => return Ok(()),
            Err(e) => return Err(io::Error::other(e)),
        }
        let now = Instant::now();
        if now >= check_due {
            check_due = now + Duration::from_millis(500);
            if !allowed() {
                let _ = socket.close(None);
                let _ = socket.flush();
                return Ok(());
            }
        }
        for (which, due) in [PROGRAM, EDITED].into_iter().zip(&mut picture_due) {
            let now = Instant::now();
            if fps == 0 || now + SLACK < *due || (which == EDITED && !edit) || !flow.open(1 + u64::from(edit), now) {
                continue;
            }
            // Only ever the newest picture: a slow client gets fewer, not later ones.
            let frame = if which == EDITED { session.edit_frame() } else { session.frame() };
            if let Some(mut picture) = frame.and_then(|frame| jpeg(&frame, flow.quality)) {
                if edit {
                    picture.insert(0, which);
                }
                let interval = Duration::from_secs(1) / fps;
                *due = (*due + interval).max(now);
                socket.write(Message::binary(picture)).map_err(io::Error::other)?;
                socket.flush().map_err(io::Error::other)?;
                let done = Instant::now();
                let number = flow.sent(done - now, interval, done);
                send(&mut socket, Message::Ping(number.to_be_bytes().to_vec().into()))?;
            }
        }
        // As often as the engine measures them.
        if now >= audio_due {
            audio_due = now + Duration::from_millis(100);
            let audio = session.audio().to_string();
            send(&mut socket, Message::text(audio))?;
        }
        if now >= stats_due {
            stats_due = now + Duration::from_secs(1);
            let stats = session.stats().to_string();
            send(&mut socket, Message::text(stats))?;
        }
        if now >= chat_due {
            chat_due = now + Duration::from_millis(250);
            let (up, lines) = session.chat();
            let newest = lines.last().map_or(0, |m| m.id);
            if connected != Some(up) || newest > last_line {
                let message = chat_message(up, &lines, last_line).to_string();
                send(&mut socket, Message::text(message))?;
                (connected, last_line) = (Some(up), newest.max(last_line));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_is_limited() {
        assert_eq!(preview_request(r#"{"type":"preview","max_width":640,"fps":8}"#), Some((8, false)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":240}"#), Some((30, false)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":0}"#), Some((0, false)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":5,"edit":true}"#), Some((5, true)));
        assert_eq!(preview_request(r#"{"type":"other","fps":5}"#), None);
        assert_eq!(preview_request("not json"), None);
    }

    #[test]
    fn pictures_are_jpeg_of_the_frame_size() {
        let frame = PreviewFrame { width: 1280, height: 720, bgra: vec![128; 1280 * 720 * 4], seq: 1, items: Vec::new() };
        let decoded = image::load_from_memory(&jpeg(&frame, 70).unwrap()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1280, 720));
    }

    #[test]
    fn quality_follows_the_client_and_pictures_do_not_pile_up() {
        let (start, interval) = (Instant::now(), Duration::from_millis(33));
        let quick = Duration::from_millis(5);
        let mut flow = Flow::new(start);
        for _ in 0..IN_FLIGHT {
            assert!(flow.open(1, start));
            flow.sent(quick, interval, start);
        }
        assert!(!flow.open(1, start), "nothing more until the client answers");
        assert!(flow.open(2, start), "two streams have room for both");
        flow.answered(IN_FLIGHT, start);
        assert!(flow.open(1, start));
        let before = flow.quality;
        flow.sent(quick, interval, start);
        assert_eq!(flow.quality, before - QUALITY_STEP, "a held picture lowers the quality");
        for _ in 0..20 {
            flow.sent(interval, interval, start);
        }
        assert_eq!(flow.quality, QUALITY_MIN);
        for _ in 0..200 {
            flow.sent(quick, interval, start);
        }
        assert_eq!(flow.quality, QUALITY_MAX);
        // A client that never answers is not starved for ever.
        assert!(!flow.open(1, start));
        assert!(flow.open(1, start + GIVE_UP));
    }

    #[test]
    fn unmeasured_numbers_are_null() {
        let message = stats_message(&PcStats::default(), &Metrics::default(), None);
        for group in ["pc", "live", "stream"] {
            assert!(message[group].as_object().unwrap().values().all(Value::is_null), "{group}: {message}");
        }
        let live = Metrics { output_fps: Metric::Value(60.0), output_kbps: Metric::Value(6500.0), ..Metrics::default() };
        let message = stats_message(&PcStats::default(), &live, Some(0));
        assert_eq!(message["stream"], json!({ "kbps": 6500.0, "fps": 60.0, "dropped_network": 0, "viewers": 0 }));
        assert_eq!(message["live"]["dropped_encoder"], 0);
    }

    #[test]
    fn muted_and_unmeasured_channels_have_no_level() {
        let meter = |name: &str, peak_db, muted| AudioMeter { name: name.into(), peak_db, rms_db: Metric::Unavailable, clipped: false, muted, gain: 1.0, underruns: 0, error: None };
        let meters = [meter("Mic", Metric::Value(-12.34), false), meter("Game", Metric::Value(-3.0), true), meter("Media", Metric::Unavailable, false)];
        assert_eq!(
            audio_message(&meters),
            json!({ "type": "audio", "channels": [{ "channel": "Mic", "peak_db": -12.3 }, { "channel": "Game", "peak_db": null }, { "channel": "Media", "peak_db": null }] })
        );
    }

    #[test]
    fn chat_sends_history_once_then_only_new_lines() {
        let lines: Vec<ChatMessage> = (1..=70).map(|id| ChatMessage { id, user: "Ann".into(), color: (id == 70).then_some([255, 128, 0]), text: "hi".into(), ..Default::default() }).collect();
        let first = chat_message(true, &lines, 0);
        assert_eq!(first["messages"].as_array().unwrap().len(), 50);
        assert_eq!(first["messages"][0]["id"], "21");
        assert_eq!(first["messages"][49]["color"], "#FF8000");
        assert!(first["messages"][0]["color"].is_null());
        assert_eq!(chat_message(true, &lines, 68)["messages"].as_array().unwrap().len(), 2);
        assert_eq!(chat_message(false, &lines, 70), json!({ "type": "chat", "connected": false, "messages": [] }));
    }
}
