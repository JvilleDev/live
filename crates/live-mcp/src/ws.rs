//! `/ws`: what a paired phone watches, over a WebSocket. The program (and in studio mode the
//! edited scene) as JPEG pictures while it asks for them, the computer's and the stream's numbers every second, and the chat (read only).
//! Kept apart from the MCP tools on purpose: agents do not get any of this.

use crate::http;
use live_engine::{ChatMessage, Metric, Metrics, PcStats, PreviewFrame, REMOTE_MAX_FPS, REMOTE_MAX_WIDTH};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    sync::Arc,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket, handshake::derive_accept_key, protocol::{Role, WebSocketConfig}};

/// The socket's read timeout while watching: how long a due message can be late.
pub const POLL: Duration = Duration::from_millis(20);
/// A client only sends short requests.
const MAX_MESSAGE: usize = 4 * 1024;
/// Chat lines a newly connected client gets.
const CHAT_HISTORY: usize = 50;
const JPEG_QUALITY: u8 = 70;

/// Where a connection gets what it shows.
pub trait Source: Send + Sync {
    fn session(&self) -> Box<dyn Session>;
}

/// One connection's view; dropping it stops whatever it asked for.
pub trait Session {
    /// Ask for pictures; `fps` 0 stops them, `edit` adds the edited scene in studio mode.
    fn preview(&mut self, max_width: u32, fps: u32, edit: bool);
    /// A picture of the program not handed out yet.
    fn frame(&mut self) -> Option<Arc<PreviewFrame>>;
    /// The same of the edited scene.
    fn edit_frame(&mut self) -> Option<Arc<PreviewFrame>>;
    /// The `stats` message.
    fn stats(&mut self) -> Value;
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

/// `{"type":"preview","max_width":640,"fps":8,"edit":true}`, within the limits.
fn preview_request(text: &str) -> Option<(u32, u32, bool)> {
    let message: Value = serde_json::from_str(text).ok()?;
    if message["type"] != "preview" {
        return None;
    }
    let fps = message["fps"].as_f64()?.clamp(0.0, REMOTE_MAX_FPS as f64) as u32;
    let width = message["max_width"].as_f64().unwrap_or(640.0).clamp(160.0, REMOTE_MAX_WIDTH as f64) as u32;
    Some((width, fps, message["edit"].as_bool().unwrap_or(false)))
}

fn jpeg(frame: &PreviewFrame, max_width: u32) -> Option<Vec<u8>> {
    let rgb = frame.bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let mut picture = image::RgbImage::from_raw(frame.width, frame.height, rgb)?;
    // Another viewer asked for wider pictures than this one.
    if frame.width > max_width {
        let height = (frame.height as u64 * max_width as u64 / frame.width as u64).max(1) as u32;
        picture = image::imageops::resize(&picture, max_width, height, image::imageops::FilterType::Triangle);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY).encode_image(&picture).ok()?;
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

    let (mut max_width, mut fps, mut edit) = (0, 0, false);
    let now = Instant::now();
    let (mut check_due, mut stats_due, mut chat_due) = (now, now, now);
    // The program's picture and the edited scene's.
    let mut picture_due = [now, now];
    let (mut connected, mut last_line) = (None, 0);
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Some(asked) = preview_request(text.as_str()) {
                    (max_width, fps, edit) = asked;
                    session.preview(max_width, fps, edit);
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
        // Only ever the newest picture: a slow client gets fewer, not later ones.
        for (which, due) in [PROGRAM, EDITED].into_iter().zip(&mut picture_due) {
            if fps == 0 || now < *due || (which == EDITED && !edit) {
                continue;
            }
            let frame = if which == EDITED { session.edit_frame() } else { session.frame() };
            if let Some(mut picture) = frame.and_then(|frame| jpeg(&frame, max_width)) {
                if edit {
                    picture.insert(0, which);
                }
                // A little early, so that the source's own pace is not halved.
                *due = now + (Duration::from_secs(1) / fps).saturating_sub(POLL);
                send(&mut socket, Message::binary(picture))?;
            }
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
        assert_eq!(preview_request(r#"{"type":"preview","max_width":640,"fps":8}"#), Some((640, 8, false)));
        assert_eq!(preview_request(r#"{"type":"preview","max_width":99999,"fps":240}"#), Some((960, 15, false)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":0}"#), Some((640, 0, false)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":5,"edit":true}"#), Some((640, 5, true)));
        assert_eq!(preview_request(r#"{"type":"other","fps":5}"#), None);
        assert_eq!(preview_request("not json"), None);
    }

    #[test]
    fn pictures_are_jpeg_no_wider_than_asked() {
        let frame = PreviewFrame { width: 320, height: 180, bgra: vec![128; 320 * 180 * 4], seq: 1, items: Vec::new() };
        let decoded = |max| image::load_from_memory(&jpeg(&frame, max).unwrap()).unwrap();
        assert_eq!((decoded(960).width(), decoded(960).height()), (320, 180));
        assert_eq!((decoded(160).width(), decoded(160).height()), (160, 90));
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
