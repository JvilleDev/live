//! `/ws`: what a paired phone watches, over a WebSocket. The program (and in studio mode the
//! edited scene) as JPEG pictures while it asks for them, the audio meters ten times a second, the computer's and the stream's
//! numbers every second, and the chat, which the client may also write in and moderate.
//! Kept apart from the MCP tools on purpose: agents do not get any of this.

use crate::http;
use live_engine::{AudioMeter, ChatMessage, Metric, Metrics, PcStats, PreviewFrame, REMOTE_MAX_FPS, twitch::{Action, Moderation}};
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
    /// Ask for pictures; `fps` 0 stops them, `edit` adds the edited scene in studio mode, and
    /// `height` is how tall the client wants them (`None`: as tall as the PC's preview).
    fn preview(&mut self, fps: u32, edit: bool, height: Option<u32>);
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
    /// Whether this chat is the signed-in account's own, with leave to moderate it.
    fn can_moderate(&mut self) -> bool;
    /// The `channel` message, when how the chat is restricted or who is banned has changed.
    fn channel(&mut self) -> Option<Value> {
        None
    }
    /// Ask Twitch for it, with the PC's account.
    fn moderate(&mut self, action: Action);
    /// Whether this chat is the signed-in account's own, so a client may write in it.
    fn can_send(&mut self) -> bool;
    /// The chats a client may choose to write in: the platform, and why it cannot now.
    fn targets(&mut self) -> Vec<(&'static str, Option<&'static str>)> {
        Vec::new()
    }
    /// Say it in that platform's chat, as the PC's account.
    fn send_chat(&mut self, platform: &str, text: &str) -> Result<(), String>;
    /// The `chat_sent` message for a chat message that ended since the last call.
    fn chat_sent(&mut self) -> Option<Value>;
    /// The `moderation` message for a request that ended since the last call.
    fn outcome(&mut self) -> Option<Value>;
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

/// `{"type":"preview","fps":8,"edit":true,"height":720}`, within the limits. Without `height`
/// pictures are as tall as the PC's preview (`max_width`, which older apps send, is ignored).
fn preview_request(text: &str) -> Option<(u32, bool, Option<u32>)> {
    let message: Value = serde_json::from_str(text).ok()?;
    if message["type"] != "preview" {
        return None;
    }
    let fps = message["fps"].as_f64()?.clamp(0.0, REMOTE_MAX_FPS as f64) as u32;
    let height = message["height"].as_u64().map(|h| h.clamp(360, 1080) as u32);
    Some((fps, message["edit"].as_bool().unwrap_or(false), height))
}

/// `{"type":"moderate","action":"timeout","user_id":"1","seconds":600}`. The ids are the ones
/// each chat line carries. What restricts the whole chat takes `"on":true` or `false`.
fn moderate_request(text: &str) -> Option<Action> {
    let message: Value = serde_json::from_str(text).ok()?;
    if message["type"] != "moderate" {
        return None;
    }
    // Twitch's ids: digits for users, a UUID for messages. They end up in an address.
    let id = |key: &str| message[key].as_str().filter(|v| !v.is_empty() && v.len() <= 64 && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')).map(str::to_string);
    let user = || id("user_id");
    let on = || message["on"].as_bool();
    Some(match message["action"].as_str()? {
        "delete" => Action::DeleteMessage { message_id: id("message_id")? },
        // Twitch allows up to two weeks.
        "timeout" => Action::Ban { user_id: user()?, seconds: Some(message["seconds"].as_u64().filter(|s| (1..=1_209_600).contains(s))? as u32) },
        "ban" => Action::Ban { user_id: user()?, seconds: None },
        "unban" => Action::Unban { user_id: user()? },
        "warn" => Action::Warn { user_id: user()?, reason: message["reason"].as_str().filter(|r| !r.trim().is_empty())?.chars().take(500).collect() },
        "mod" => Action::Moderator { user_id: user()?, add: true },
        "unmod" => Action::Moderator { user_id: user()?, add: false },
        "vip" => Action::Vip { user_id: user()?, add: true },
        "unvip" => Action::Vip { user_id: user()?, add: false },
        "shoutout" => Action::Shoutout { user_id: user()? },
        "clear" => Action::ClearChat,
        // The same wait and age as the PC's menu.
        "slow" => Action::SlowMode(on()?.then_some(30)),
        "followers" => Action::FollowersOnly(on()?.then_some(10)),
        "subscribers" => Action::SubscribersOnly(on()?),
        "emotes" => Action::EmotesOnly(on()?),
        "unique" => Action::UniqueChat(on()?),
        "shield" => Action::Shield(on()?),
        _ => return None,
    })
}

/// The `channel` message. What Twitch has not answered is `null`.
pub fn channel_message(state: &Moderation) -> Value {
    let modes = state.modes.as_ref().map(|m| {
        json!({ "slow": m.slow, "followers": m.followers_only, "subscribers": m.subscribers_only, "emotes": m.emotes_only, "unique": m.unique })
    });
    let banned = state.banned.as_ref().map(|list| {
        list.iter().map(|b| json!({ "user_id": b.user_id, "name": b.name, "timed_out": b.timed_out })).collect::<Vec<_>>()
    });
    json!({ "type": "channel", "modes": modes, "shield": state.shield, "banned": banned })
}

/// `{"type":"chat_send","text":"hello"}`.
fn chat_request(text: &str) -> Option<(String, String)> {
    let message: Value = serde_json::from_str(text).ok()?;
    if message["type"] != "chat_send" {
        return None;
    }
    // An app from before there was a choice writes in Twitch.
    let platform = message["platform"].as_str().unwrap_or("Twitch").to_string();
    message["text"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(|t| (platform, t.to_string()))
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

fn deleted_lines(lines: &[ChatMessage]) -> Vec<u64> {
    lines.iter().filter(|m| m.deleted).map(|m| m.id).collect()
}

/// The chat lines after `after`, at most the history's length.
fn chat_message(connected: bool, can_moderate: bool, can_send: bool, lines: &[ChatMessage], after: u64) -> Value {
    let new = &lines[lines.partition_point(|m| m.id <= after)..];
    let messages: Vec<Value> = new[new.len().saturating_sub(CHAT_HISTORY)..]
        .iter()
        .map(|m| {
            json!({
                "id": m.id.to_string(), "author": m.user, "color": m.color.map(|[r, g, b]| format!("#{r:02X}{g:02X}{b:02X}")), "text": m.text,
                "user_id": m.user_id, "message_id": m.message_id, "moderator": m.moderator, "vip": m.vip, "broadcaster": m.broadcaster, "platform": m.source,
            })
        })
        .collect();
    // All of them, not only the new: a line already sent may have been deleted since.
    let deleted: Vec<String> = deleted_lines(lines).iter().map(u64::to_string).collect();
    json!({ "type": "chat", "connected": connected, "can_moderate": can_moderate, "can_send": can_send, "messages": messages, "deleted": deleted })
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
    let mut deleted = Vec::new();
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Some(asked) = preview_request(text.as_str()) {
                    let height;
                    (fps, edit, height) = asked;
                    session.preview(fps, edit, height);
                } else if let Some(action) = moderate_request(text.as_str()) {
                    if session.can_moderate() {
                        session.moderate(action);
                    } else {
                        let refused = json!({ "type": "moderation", "ok": false, "text": "Connect this channel's Twitch account on the PC to moderate" });
                        send(&mut socket, Message::text(refused.to_string()))?;
                    }
                } else if let Some((platform, said)) = chat_request(text.as_str()) {
                    let sent = if platform == "Twitch" && !session.can_send() {
                        Err("Connect this channel's Twitch account on the PC to chat".into())
                    } else {
                        session.send_chat(&platform, &said)
                    };
                    if let Err(why) = sent {
                        let refused = json!({ "type": "chat_sent", "ok": false, "text": why });
                        send(&mut socket, Message::text(refused.to_string()))?;
                    }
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
            let targets = session.targets();
            let can = (session.can_moderate(), session.can_send(), targets.clone());
            let gone = deleted_lines(&lines);
            if connected.as_ref() != Some(&(up, can.clone())) || newest > last_line || gone != deleted {
                deleted = gone;
                let mut message = chat_message(up, can.0, can.1, &lines, last_line);
                message["targets"] = targets.iter().map(|(platform, blocked)| json!({ "platform": platform, "blocked": blocked })).collect();
                send(&mut socket, Message::text(message.to_string()))?;
                (connected, last_line) = (Some((up, can)), newest.max(last_line));
            }
            for outcome in [session.channel(), session.outcome(), session.chat_sent()].into_iter().flatten() {
                send(&mut socket, Message::text(outcome.to_string()))?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_is_limited() {
        assert_eq!(preview_request(r#"{"type":"preview","max_width":640,"fps":8}"#), Some((8, false, None)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":240}"#), Some((30, false, None)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":0}"#), Some((0, false, None)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":5,"edit":true}"#), Some((5, true, None)));
        assert_eq!(preview_request(r#"{"type":"preview","fps":5,"height":4000}"#), Some((5, false, Some(1080))));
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
        let meter = |name: &str, peak_db, muted| AudioMeter { name: name.into(), source: None, peak_db, rms_db: Metric::Unavailable, clipped: false, muted, gain: 1.0, monitor: false, monitor_error: None, underruns: 0, error: None };
        let meters = [meter("Mic", Metric::Value(-12.34), false), meter("Game", Metric::Value(-3.0), true), meter("Media", Metric::Unavailable, false)];
        assert_eq!(
            audio_message(&meters),
            json!({ "type": "audio", "channels": [{ "channel": "Mic", "peak_db": -12.3 }, { "channel": "Game", "peak_db": null }, { "channel": "Media", "peak_db": null }] })
        );
    }

    #[test]
    fn chat_sends_history_once_then_only_new_lines() {
        let lines: Vec<ChatMessage> = (1..=70).map(|id| ChatMessage { id, user: "Ann".into(), color: (id == 70).then_some([255, 128, 0]), text: "hi".into(), ..Default::default() }).collect();
        let first = chat_message(true, true, true, &lines, 0);
        assert_eq!(first["messages"].as_array().unwrap().len(), 50);
        assert_eq!(first["messages"][0]["id"], "21");
        assert_eq!(first["messages"][49]["color"], "#FF8000");
        assert!(first["messages"][0]["color"].is_null());
        assert_eq!(chat_message(true, true, true, &lines, 68)["messages"].as_array().unwrap().len(), 2);
        assert_eq!(chat_message(false, false, false, &lines, 70), json!({ "type": "chat", "connected": false, "can_moderate": false, "can_send": false, "messages": [], "deleted": [] }));
    }

    #[test]
    fn chat_requests_need_something_to_say() {
        assert_eq!(chat_request(r#"{"type":"chat_send","text":" hi "}"#), Some(("Twitch".into(), "hi".into())));
        assert_eq!(chat_request(r#"{"type":"chat_send","platform":"YouTube","text":"hi"}"#), Some(("YouTube".into(), "hi".into())));
        for bad in [r#"{"type":"chat_send","text":"  "}"#, r#"{"type":"chat_send"}"#, r#"{"type":"preview","text":"hi"}"#] {
            assert_eq!(chat_request(bad), None, "{bad}");
        }
    }

    #[test]
    fn moderation_requests_are_checked() {
        let ask = |body: &str| moderate_request(&format!(r#"{{"type":"moderate",{body}}}"#));
        assert_eq!(ask(r#""action":"timeout","user_id":"42","seconds":600"#), Some(Action::Ban { user_id: "42".into(), seconds: Some(600) }));
        assert_eq!(ask(r#""action":"ban","user_id":"42""#), Some(Action::Ban { user_id: "42".into(), seconds: None }));
        for bad in [r#""action":"ban""#, r#""action":"ban","user_id":"1&x=2""#, r#""action":"timeout","user_id":"42""#, r#""action":"slow""#] {
            assert_eq!(ask(bad), None, "{bad}");
        }
        assert_eq!(ask(r#""action":"clear""#), Some(Action::ClearChat));
        assert_eq!(ask(r#""action":"slow","on":true"#), Some(Action::SlowMode(Some(30))));
        assert_eq!(ask(r#""action":"followers","on":false"#), Some(Action::FollowersOnly(None)));
        assert_eq!(moderate_request(r#"{"type":"preview","fps":5}"#), None);
    }
}
