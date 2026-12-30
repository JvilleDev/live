//! Chat read through connected accounts: Restream's unified chat, and YouTube's own when Restream
//! is not already relaying it. Read-only. Messages are untrusted text written by strangers.
//! Tokens are never logged; Restream's travels in the address, so addresses are not either.

use crate::{Service, platforms::{self, Accounts}};
use live_stream::{ChatMessage, next_message_id};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::{TcpStream, ToSocketAddrs},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const KEEP: usize = 100;
const RESTREAM_HOST: &str = "chat.api.restream.io";
/// Restream sends a heartbeat about every 45 seconds.
const SILENCE: Duration = Duration::from_secs(75);
/// Each read of YouTube's chat uses the application's daily quota, so it is not asked more often.
const YOUTUBE_EVERY: Duration = Duration::from_secs(10);
/// How often to look for a broadcast while there is none.
const YOUTUBE_SEARCH: Duration = Duration::from_secs(60);
/// Google's access tokens last an hour.
const TOKEN_LIFE: Duration = Duration::from_secs(45 * 60);

/// One chat and whether it is being read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSource {
    /// The platform, or "Restream" for its connection itself.
    pub name: &'static str,
    pub connected: bool,
}

const STREAMING_HOST: &str = "streaming.api.restream.io";
/// Restream takes a while to open its outputs after the signal arrives; nothing is said before.
const SETTLE: Duration = Duration::from_secs(60);

/// Where Restream is sending the stream that is on air.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestreamOutputs {
    /// Platforms it reports as receiving the stream.
    pub sending: Vec<String>,
    /// Channels of the account that are not. Empty when the account does not list them.
    pub missing: Vec<String>,
    /// Long enough on air for what is missing to mean something.
    pub settled: bool,
    pub error: Option<String>,
}

#[derive(Default)]
struct Outputs {
    since: Option<Instant>,
    /// Restream's channel id to (platform id, connected).
    status: HashMap<u64, (u64, bool)>,
    /// The account's channels: id, platform id and name.
    channels: Vec<(u64, u64, String)>,
    platforms: HashMap<u64, String>,
    error: Option<String>,
}

impl Outputs {
    fn receive(&mut self, v: &Value) {
        let Some(channel) = v["channelId"].as_u64() else { return };
        match v["action"].as_str() {
            Some("updateOutgoing") => {
                let connected = v["streaming"]["status"].as_str() == Some("CONNECTED");
                self.status.insert(channel, (v["platformId"].as_u64().unwrap_or_default(), connected));
            }
            Some("deleteOutgoing") => {
                self.status.remove(&channel);
            }
            _ => {}
        }
    }

    fn name(&self, channel: u64, platform: u64) -> String {
        let own = self.channels.iter().find(|c| c.0 == channel).map(|c| c.2.clone());
        self.platforms.get(&platform).cloned().or(own).unwrap_or_else(|| format!("channel {channel}"))
    }

    fn report(&self) -> Option<RestreamOutputs> {
        let since = self.since?;
        let connected = |id: &u64| self.status.get(id).is_some_and(|s| s.1);
        let mut sending: Vec<String> = self.status.iter().filter(|(_, s)| s.1).map(|(&id, s)| self.name(id, s.0)).collect();
        let mut missing: Vec<String> = self.channels.iter().filter(|c| !connected(&c.0)).map(|c| self.name(c.0, c.1)).collect();
        sending.sort();
        missing.sort();
        Some(RestreamOutputs { sending, missing, settled: since.elapsed() >= SETTLE, error: self.error.clone() })
    }
}

#[derive(Default)]
struct State {
    outputs: Outputs,
    /// Messages with the platform's own id of each, to drop repeats.
    lines: VecDeque<(String, ChatMessage)>,
    restream_up: bool,
    /// Restream's connections: id to (platform, connection, connected).
    restream: HashMap<String, (&'static str, String, bool)>,
    youtube: Option<bool>,
    restream_on: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    revision: AtomicU64,
    stop: AtomicBool,
    /// The stream is on air and goes through Restream.
    live: AtomicBool,
}

impl Shared {
    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Add a message, or put it in place of the one with the same key if `replaces`.
    fn push(&self, key: String, mut message: ChatMessage, replaces: bool) {
        self.change(|s| {
            if let Some(old) = s.lines.iter_mut().find(|(k, _)| !key.is_empty() && *k == key) {
                if replaces {
                    old.1.text = message.text;
                }
                return;
            }
            message.id = next_message_id();
            message.received = Some(Instant::now());
            s.lines.push_back((key, message));
            while s.lines.len() > KEEP {
                s.lines.pop_front();
            }
        });
    }

    /// Wait, giving up early when the app closes. False then.
    fn sleep(&self, time: Duration) -> bool {
        let until = Instant::now() + time;
        while Instant::now() < until && !self.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
        !self.stop.load(Ordering::Relaxed)
    }
}

/// Reads for as long as it lives; each chat starts when its account is connected.
pub(crate) struct SocialChat {
    shared: Arc<Shared>,
}

impl SocialChat {
    pub(crate) fn start(accounts: Arc<Accounts>) -> Self {
        let shared = Arc::new(Shared::default());
        for (name, run) in [("restream-chat", restream as fn(&Accounts, &Shared)), ("youtube-chat", youtube), ("restream-outputs", outputs)] {
            let (accounts, shared) = (accounts.clone(), shared.clone());
            if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(move || run(&accounts, &shared)) {
                tracing::warn!("could not start {name}: {e}");
            }
        }
        Self { shared }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Relaxed)
    }

    pub(crate) fn messages(&self) -> Vec<ChatMessage> {
        self.shared.state.lock().unwrap().lines.iter().map(|(_, m)| m.clone()).collect()
    }

    /// Told by the engine all along.
    pub(crate) fn set_streaming_through_restream(&self, live: bool) {
        self.shared.live.store(live, Ordering::Relaxed);
    }

    pub(crate) fn restream_outputs(&self) -> Option<RestreamOutputs> {
        self.shared.state.lock().unwrap().outputs.report()
    }

    pub(crate) fn sources(&self) -> Vec<ChatSource> {
        let state = self.shared.state.lock().unwrap();
        let mut sources = Vec::new();
        if state.restream_on {
            sources.push(ChatSource { name: "Restream", connected: state.restream_up });
        }
        for &(name, _, connected) in state.restream.values() {
            match sources.iter_mut().find(|s| s.name == name) {
                Some(s) => s.connected |= connected,
                None => sources.push(ChatSource { name, connected }),
            }
        }
        if let Some(connected) = state.youtube {
            sources.push(ChatSource { name: "YouTube", connected });
        }
        sources.sort_by_key(|s| (s.name != "Restream", s.name));
        sources
    }
}

impl Drop for SocialChat {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Twitch's own lines and the others, oldest first. A message that came both ways is kept once,
/// as Twitch's own, which can be moderated.
pub(crate) fn merge(twitch: &[ChatMessage], others: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let own: HashSet<&str> = twitch.iter().map(|m| m.message_id.as_str()).filter(|id| !id.is_empty()).collect();
    let mut all: Vec<ChatMessage> = others.into_iter().filter(|m| !own.contains(m.message_id.as_str())).collect();
    all.extend_from_slice(twitch);
    all.sort_by_key(|m| m.id);
    all.drain(..all.len().saturating_sub(KEEP));
    all
}

// ---- Restream

fn restream(accounts: &Accounts, shared: &Shared) {
    let mut wait = Duration::from_secs(5);
    while !shared.stop.load(Ordering::Relaxed) {
        let Some(session) = accounts.session(Service::Restream) else {
            if shared.state.lock().unwrap().restream_on {
                // Signed out: its messages leave with it.
                shared.change(|s| {
                    s.restream_on = false;
                    s.lines.retain(|(key, _)| !key.starts_with("rs:"));
                });
            }
            shared.sleep(Duration::from_millis(500));
            continue;
        };
        shared.change(|s| s.restream_on = true);
        let started = Instant::now();
        let outcome = accounts.token(Service::Restream).and_then(|token| listen(accounts, session, &token, shared));
        if let Err(e) = outcome {
            tracing::debug!("Restream chat disconnected: {e}");
        }
        shared.change(|s| {
            s.restream_up = false;
            s.restream.clear();
        });
        // Each try renews the sign-in: back off while it keeps failing.
        wait = if started.elapsed() > SILENCE { Duration::from_secs(5) } else { (wait * 2).min(Duration::from_secs(120)) };
        let until = Instant::now() + wait;
        while Instant::now() < until && accounts.session(Service::Restream) == Some(session) && shared.sleep(Duration::from_millis(200)) {}
    }
}

// ---- where Restream is sending

fn outputs(accounts: &Accounts, shared: &Shared) {
    let on = || shared.live.load(Ordering::Relaxed) && !shared.stop.load(Ordering::Relaxed);
    while !shared.stop.load(Ordering::Relaxed) {
        let session = accounts.session(Service::Restream);
        let Some(session) = session.filter(|_| on()) else {
            shared.state.lock().unwrap().outputs = Outputs::default();
            shared.sleep(Duration::from_millis(500));
            continue;
        };
        shared.state.lock().unwrap().outputs.since.get_or_insert_with(Instant::now);
        let watching = || on() && accounts.session(Service::Restream) == Some(session);
        if let Err(e) = accounts.token(Service::Restream).and_then(|token| watch_outputs(&token, shared, &watching)) {
            tracing::debug!("Restream outputs: {e}");
            shared.state.lock().unwrap().outputs.error = Some(e);
        }
        let until = Instant::now() + Duration::from_secs(15);
        while Instant::now() < until && watching() {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn watch_outputs(token: &str, shared: &Shared, watching: &dyn Fn() -> bool) -> Result<(), String> {
    let get = |path: &str| platforms::call(Service::Restream, token, "GET", &format!("https://api.restream.io/v2/{path}"), &[], None);
    // Only names: without them, or without the permission to list channels, the outputs still show.
    let platforms: HashMap<u64, String> = get("platform/all").ok().and_then(|v| Some(v.as_array()?.iter().filter_map(|p| Some((p["id"].as_u64()?, p["name"].as_str()?.to_string()))).collect())).unwrap_or_default();
    let channels = get("user/channels").ok().and_then(|v| {
        let all = v["channels"].as_array()?;
        Some(all.iter().filter_map(|c| Some((c["id"].as_u64()?, c["platformId"].as_u64()?, c["displayName"].as_str().unwrap_or_default().to_string()))).collect())
    });
    let mut socket = open(STREAMING_HOST, token)?;
    {
        let outputs = &mut shared.state.lock().unwrap().outputs;
        outputs.platforms = platforms;
        outputs.channels = channels.unwrap_or_default();
        outputs.status.clear();
        outputs.error = None;
    }
    while watching() {
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Ok(v) = serde_json::from_str::<Value>(text.as_str()) {
                    shared.state.lock().unwrap().outputs.receive(&v);
                }
            }
            Ok(Message::Close(_)) => return Err("Restream closed the connection".into()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

fn open(host: &str, token: &str) -> Result<WebSocket<native_tls::TlsStream<TcpStream>>, String> {
    let addr = (host, 443).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| e.to_string())?;
    tcp.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    tcp.set_write_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?.connect(host, tcp).map_err(|_| "TLS failed".to_string())?;
    // The error is dropped: it may quote the address, which carries the token.
    let (socket, _) = tungstenite::client(format!("wss://{host}/ws?accessToken={token}"), tls).map_err(|_| "Restream refused the connection".to_string())?;
    socket.get_ref().get_ref().set_read_timeout(Some(Duration::from_millis(500))).map_err(|e| e.to_string())?;
    Ok(socket)
}

fn listen(accounts: &Accounts, session: u64, token: &str, shared: &Shared) -> Result<(), String> {
    let mut socket = open(RESTREAM_HOST, token)?;
    shared.change(|s| s.restream_up = true);
    let mut heard = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) && accounts.session(Service::Restream) == Some(session) {
        match socket.read() {
            Ok(Message::Text(text)) => {
                heard = Instant::now();
                if let Ok(v) = serde_json::from_str::<Value>(text.as_str()) {
                    receive(&v, shared);
                }
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => heard = Instant::now(),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                if heard.elapsed() > SILENCE {
                    return Err("no heartbeat".into());
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

/// The platform behind Restream's `eventSourceId`.
fn platform(source: u64) -> &'static str {
    match source {
        2 => "Twitch",
        13 => "YouTube",
        19 | 20 => "Facebook",
        24 => "DLive",
        25 => "Discord",
        26 => "LinkedIn",
        27 => "Trovo",
        28 => "X",
        29 => "Kick",
        33 => "Rumble",
        _ => "Restream",
    }
}

fn receive(v: &Value, shared: &Shared) {
    let payload = &v["payload"];
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    match v["action"].as_str().unwrap_or_default() {
        "connection_info" => {
            let name = platform(payload["eventSourceId"].as_u64().unwrap_or(0));
            let (id, uuid) = (text(&payload["connectionIdentifier"]), text(&payload["connectionUuid"]));
            let up = payload["status"] == "connected";
            shared.change(|s| {
                s.restream.insert(id, (name, uuid, up));
            });
        }
        "connection_closed" => {
            let (id, uuid) = (text(&payload["connectionIdentifier"]), text(&payload["connectionUuid"]));
            // A newer connection may already have taken this one's place.
            shared.change(|s| {
                if s.restream.get(&id).is_some_and(|c| c.1 == uuid) {
                    s.restream.remove(&id);
                }
            });
        }
        "event" => {
            if let Some((key, message, replaces)) = event(payload) {
                shared.push(key, message, replaces);
            }
        }
        _ => {}
    }
}

/// A chat line of an `event`: its key, the message, and whether it rewrites an earlier one.
fn event(payload: &Value) -> Option<(String, ChatMessage, bool)> {
    // Messages, paid messages and memberships. Other types are not chat lines.
    let kind = payload["eventTypeId"].as_u64()?;
    if !matches!(kind, 1..=5 | 7 | 8 | 11..=14 | 21..=25 | 28 | 29 | 32) {
        return None;
    }
    let source = platform(payload["eventSourceId"].as_u64()?);
    let body = &payload["eventPayload"];
    let author = &body["author"];
    let field = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    let user = ["displayName", "name", "nickname", "username"].iter().find_map(|k| field(&author[*k]))?;
    let said = field(&body["text"]).or_else(|| field(&body["link"])).unwrap_or_default();
    let paid = field(&body["donation"]["currencyString"]);
    let line = match paid {
        Some(paid) => format!("[{paid}] {said}"),
        None => said,
    };
    let line: String = line.trim().chars().filter(|c| !c.is_control()).collect();
    if line.is_empty() {
        return None;
    }
    let color = field(&author["color"])
        .or_else(|| field(&author["nicknameColor"]))
        .and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok())
        .map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    let badge = |name: &str| author["badges"].as_array().is_some_and(|all| all.iter().any(|b| b["title"].as_str().is_some_and(|t| t.eq_ignore_ascii_case(name))));
    let platform_id = field(&body["twitchMessageId"]).or_else(|| field(&body["liveChatMessageId"]));
    let key = field(&payload["eventIdentifier"]).or_else(|| platform_id.clone()).map(|id| format!("rs:{id}")).unwrap_or_default();
    let message = ChatMessage {
        source: Some(source),
        user,
        color,
        text: line,
        message_id: platform_id.unwrap_or_default(),
        moderator: author["isChatModerator"] == true || badge("moderator"),
        broadcaster: author["isChatOwner"] == true || badge("broadcaster"),
        subscriber: author["isChatSponsor"] == true || badge("subscriber"),
        vip: badge("vip"),
        bot: body["bot"] == true,
        ..Default::default()
    };
    Some((key, message, body["replaces"] == true))
}

// ---- YouTube

/// Whether Restream is already reading the YouTube chat.
fn relayed(shared: &Shared) -> bool {
    shared.state.lock().unwrap().restream.values().any(|c| c.0 == "YouTube" && c.2)
}

fn youtube(accounts: &Accounts, shared: &Shared) {
    let mut reader = YouTube::default();
    while !shared.stop.load(Ordering::Relaxed) {
        let session = accounts.session(Service::Youtube);
        if session != reader.session || relayed(shared) {
            let keep = session.is_some() && session == reader.session;
            reader = YouTube { session, ..Default::default() };
            shared.change(|s| {
                s.youtube = None;
                // Restream's copies stay; after signing out, the direct ones leave.
                if !keep {
                    s.lines.retain(|(key, _)| !key.starts_with("yt:"));
                }
            });
        }
        if session.is_none() || relayed(shared) {
            shared.sleep(Duration::from_millis(500));
            continue;
        }
        let wait = reader.round(accounts, shared).unwrap_or_else(|e| {
            tracing::debug!("YouTube chat: {e}");
            reader = YouTube { session, ..Default::default() };
            YOUTUBE_SEARCH
        });
        let connected = reader.chat.is_some();
        if shared.state.lock().unwrap().youtube != Some(connected) {
            shared.change(|s| s.youtube = Some(connected));
        }
        let until = Instant::now() + wait;
        while Instant::now() < until && accounts.session(Service::Youtube) == session && shared.sleep(Duration::from_millis(200)) {}
    }
}

#[derive(Default)]
struct YouTube {
    session: Option<u64>,
    token: Option<(String, Instant)>,
    /// The live chat of the broadcast on air, and where reading it got to.
    chat: Option<String>,
    page: Option<String>,
}

impl YouTube {
    /// Ask once; the answer is how long to wait before asking again.
    fn round(&mut self, accounts: &Accounts, shared: &Shared) -> Result<Duration, String> {
        let token = match &self.token {
            Some((token, got)) if got.elapsed() < TOKEN_LIFE => token.clone(),
            _ => {
                let token = accounts.token(Service::Youtube)?;
                self.token = Some((token.clone(), Instant::now()));
                token
            }
        };
        let get = |path: &str, query: &[(&str, &str)]| platforms::call(Service::Youtube, &token, "GET", &format!("{}/{path}", platforms::GOOGLE_API), query, None);
        let Some(chat) = self.chat.clone() else {
            let found = get("liveBroadcasts", &[("part", "snippet"), ("broadcastStatus", "active"), ("broadcastType", "all")])?;
            self.chat = found["items"].as_array().and_then(|all| all.iter().find_map(|b| b["snippet"]["liveChatId"].as_str())).map(str::to_string);
            return Ok(if self.chat.is_some() { Duration::ZERO } else { YOUTUBE_SEARCH });
        };
        let mut query = vec![("liveChatId", chat.as_str()), ("part", "snippet,authorDetails")];
        if let Some(page) = &self.page {
            query.push(("pageToken", page));
        }
        let v = get("liveChat/messages", &query)?;
        for item in v["items"].as_array().into_iter().flatten() {
            if let Some((key, message)) = youtube_line(item) {
                shared.push(key, message, false);
            }
        }
        self.page = v["nextPageToken"].as_str().map(str::to_string);
        // The broadcast ended.
        if v["offlineAt"].is_string() {
            (self.chat, self.page) = (None, None);
            return Ok(YOUTUBE_SEARCH);
        }
        Ok(YOUTUBE_EVERY.max(Duration::from_millis(v["pollingIntervalMillis"].as_u64().unwrap_or(0))))
    }
}

fn youtube_line(item: &Value) -> Option<(String, ChatMessage)> {
    let author = &item["authorDetails"];
    let id = item["id"].as_str()?;
    let text: String = item["snippet"]["displayMessage"].as_str()?.chars().filter(|c| !c.is_control()).collect();
    if text.is_empty() {
        return None;
    }
    let message = ChatMessage {
        source: Some("YouTube"),
        user: author["displayName"].as_str()?.to_string(),
        text,
        message_id: id.to_string(),
        moderator: author["isChatModerator"] == true,
        broadcaster: author["isChatOwner"] == true,
        subscriber: author["isChatSponsor"] == true,
        ..Default::default()
    };
    Some((format!("yt:{id}"), message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn restream_outputs_say_what_is_missing() {
        let mut o = Outputs { since: Some(Instant::now()), channels: vec![(1, 1, "a".into()), (2, 73, "TikTok".into())], platforms: HashMap::from([(1, "Twitch".into())]), ..Default::default() };
        o.receive(&serde_json::json!({ "action": "updateOutgoing", "channelId": 1, "platformId": 1, "streaming": { "status": "CONNECTED" } }));
        let report = o.report().unwrap();
        assert_eq!((report.sending, report.missing, report.settled), (vec!["Twitch".to_string()], vec!["TikTok".to_string()], false));
        o.receive(&serde_json::json!({ "action": "deleteOutgoing", "channelId": 1 }));
        assert!(o.report().unwrap().sending.is_empty());
    }

    #[test]
    fn restream_events_become_chat_lines() {
        let shared = Shared::default();
        let kick = json!({ "action": "event", "payload": { "eventTypeId": 25, "eventSourceId": 29, "eventIdentifier": "a",
            "eventPayload": { "author": { "id": 7, "username": "ann" }, "text": "hola" } } });
        receive(&kick, &shared);
        receive(&kick, &shared);
        let lines = shared.state.lock().unwrap().lines.clone();
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].1.source, lines[0].1.user.as_str(), lines[0].1.text.as_str()), (Some("Kick"), "ann", "hola"));
        // A follow or subscription notice is not a chat line.
        assert!(event(&json!({ "eventTypeId": 26, "eventSourceId": 29, "eventPayload": { "author": { "username": "ann" } } })).is_none());
    }

    #[test]
    fn a_message_read_both_ways_shows_once() {
        let line = |id, message_id: &str, source| ChatMessage { id, message_id: message_id.into(), source, ..Default::default() };
        let all = merge(&[line(3, "x", None)], vec![line(1, "x", Some("Twitch")), line(2, "y", Some("Kick"))]);
        assert_eq!(all.iter().map(|m| m.id).collect::<Vec<_>>(), [2, 3]);
    }
}
