//! Native connection to the Discord app on this PC: who is in the user's voice channel and who is
//! speaking. It talks to Discord's local pipe with an application the user created, so Discord asks
//! them once for permission. Everything runs on one thread; callers send requests and read `State`.

use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::windows::io::AsRawHandle,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    },
    time::{Duration, Instant},
};
use windows::Win32::{Foundation::HANDLE, System::Pipes::PeekNamedPipe};

const TOKEN_URL: &str = "https://discord.com/api/oauth2/token";
/// Must be listed among the application's redirects; nothing is ever opened there.
pub const REDIRECT_URI: &str = "http://localhost";
const RETRY_EVERY: Duration = Duration::from_secs(5);
/// How long the permission window in Discord may stay unanswered.
const APPROVAL_TIME: Duration = Duration::from_secs(120);
const CHANNEL_EVENTS: [&str; 5] = ["VOICE_STATE_CREATE", "VOICE_STATE_UPDATE", "VOICE_STATE_DELETE", "SPEAKING_START", "SPEAKING_STOP"];

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// Where the application's keys are kept between runs (the app encrypts them).
pub trait Store: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, value: &str) -> Result<(), String>;
    fn clear(&self);
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Link {
    #[default]
    Off,
    Connecting,
    /// Waiting for the user to accept the window Discord shows.
    Approve,
    /// Signed in as this user.
    Connected(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Member {
    pub id: String,
    pub name: String,
    /// Avatar hash; empty for the default picture.
    pub avatar: String,
    pub muted: bool,
    pub deafened: bool,
    /// Muted or deafened by the server rather than by themselves.
    pub server_muted: bool,
    pub server_deafened: bool,
    pub speaking: bool,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub link: Link,
    pub error: Option<String>,
    /// The connection failed for now (Discord closed or out of reach) and is being tried again, so
    /// there is nothing for the user to set up.
    pub waiting: bool,
    /// Name of the voice channel the user is in.
    pub channel: Option<String>,
    pub members: Vec<Member>,
}

/// What is stored. Never logged.
#[derive(Clone, Default)]
struct Keys {
    client_id: String,
    client_secret: String,
    refresh_token: String,
}

impl Keys {
    fn parse(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let field = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let keys = Self { client_id: field("client_id"), client_secret: field("client_secret"), refresh_token: field("refresh_token") };
        (!keys.client_id.is_empty()).then_some(keys)
    }

    fn text(&self) -> String {
        json!({ "client_id": self.client_id, "client_secret": self.client_secret, "refresh_token": self.refresh_token }).to_string()
    }
}

enum Request {
    Connect { client_id: String, client_secret: String },
    Disconnect,
}

/// Downloaded pictures by address; `None` while on the way or if it failed.
type Pictures = Arc<Mutex<HashMap<String, Option<Arc<Vec<u8>>>>>>;

pub struct Discord {
    tx: Sender<Request>,
    state: Arc<Mutex<State>>,
    pictures: Pictures,
}

impl Discord {
    /// Start the worker; a stored sign-in is resumed.
    pub fn start(store: Arc<dyn Store>) -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        let (tx, rx) = channel();
        let shared = state.clone();
        if let Err(e) = std::thread::Builder::new().name("discord".into()).spawn(move || worker(rx, shared, store)) {
            tracing::warn!("could not start the Discord worker: {e}");
        }
        Self { tx, state, pictures: Pictures::default() }
    }

    /// A participant's picture (PNG). The first call starts the download.
    pub fn picture(&self, member: &Member) -> Option<Arc<Vec<u8>>> {
        let url = picture_url(member)?;
        let mut all = self.pictures.lock().unwrap();
        if let Some(known) = all.get(&url) {
            return known.clone();
        }
        all.insert(url.clone(), None);
        let pictures = self.pictures.clone();
        let started = std::thread::Builder::new().name("discord-picture".into()).spawn(move || {
            if let Some(bytes) = download(&url) {
                pictures.lock().unwrap().insert(url, Some(Arc::new(bytes)));
            }
        });
        if let Err(e) = started {
            tracing::warn!("could not download a picture: {e}");
        }
        None
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    /// Ask Discord for permission with the user's own application.
    pub fn connect(&self, client_id: &str, client_secret: &str) -> Result<(), String> {
        let (client_id, client_secret) = (client_id.trim(), client_secret.trim());
        if !(15..=22).contains(&client_id.len()) || !client_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err("The application ID is a long number.".into());
        }
        if client_secret.is_empty() {
            return Err("Paste the client secret.".into());
        }
        let request = Request::Connect { client_id: client_id.into(), client_secret: client_secret.into() };
        self.tx.send(request).map_err(|_| "Discord is not available".to_string())
    }

    /// Forget the application and its sign-in.
    pub fn disconnect(&self) {
        let _ = self.tx.send(Request::Disconnect);
    }
}

/// Where Discord serves a participant's picture. The parts come from outside, so they are checked.
fn picture_url(member: &Member) -> Option<String> {
    let id: u64 = member.id.parse().ok()?;
    if member.avatar.is_empty() {
        return Some(format!("https://cdn.discordapp.com/embed/avatars/{}.png", (id >> 22) % 6));
    }
    member.avatar.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_').then(|| format!("https://cdn.discordapp.com/avatars/{id}/{}.png?size=128", member.avatar))
}

fn agent() -> Option<ureq::Agent> {
    let tls = Arc::new(native_tls::TlsConnector::new().ok()?);
    Some(ureq::AgentBuilder::new().tls_connector(tls).timeout(Duration::from_secs(15)).build())
}

fn download(url: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    agent()?.get(url).call().ok()?.into_reader().take(2 << 20).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

struct Failure {
    message: String,
    /// Worth trying again on its own (Discord closed or restarted).
    retry: bool,
}

fn again(message: impl Into<String>) -> Failure {
    Failure { message: message.into(), retry: true }
}

fn stop(message: impl Into<String>) -> Failure {
    Failure { message: message.into(), retry: false }
}

fn worker(rx: Receiver<Request>, state: Arc<Mutex<State>>, store: Arc<dyn Store>) {
    let mut keys = store.load().and_then(|t| Keys::parse(&t));
    // Set when the user pressed Connect: Discord must be asked.
    let mut ask = false;
    let mut next_try = Instant::now();
    let mut pending = None;
    loop {
        let request = pending.take().map(Ok).unwrap_or_else(|| rx.recv_timeout(Duration::from_millis(500)));
        match request {
            Ok(Request::Connect { client_id, client_secret }) => {
                keys = Some(Keys { client_id, client_secret, refresh_token: String::new() });
                ask = true;
                next_try = Instant::now();
            }
            Ok(Request::Disconnect) => {
                keys = None;
                ask = false;
                store.clear();
                *state.lock().unwrap() = State::default();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let Some(keys) = keys.as_mut() else { continue };
        if !(ask || !keys.refresh_token.is_empty()) || Instant::now() < next_try {
            continue;
        }
        match session(keys, ask, &rx, &state, store.as_ref()) {
            Ok(request) => pending = Some(request),
            Err(failure) => {
                if !failure.retry {
                    ask = false;
                    keys.refresh_token.clear();
                }
                next_try = Instant::now() + RETRY_EVERY;
                *state.lock().unwrap() = State { error: Some(failure.message), waiting: failure.retry, ..State::default() };
            }
        }
        // Once approved, later attempts use the stored sign-in.
        ask = ask && keys.refresh_token.is_empty();
    }
}

/// Discord's local pipe: a header of two little-endian words (operation, length) and JSON.
struct Pipe {
    file: File,
    nonce: u64,
}

impl Pipe {
    fn open() -> Result<Self, Failure> {
        (0..10)
            .find_map(|n| std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")).ok())
            .map(|file| Self { file, nonce: 0 })
            .ok_or_else(|| again("Discord is not running."))
    }

    fn write(&mut self, op: u32, body: &Value) -> Result<(), Failure> {
        let body = body.to_string();
        let mut message = Vec::with_capacity(body.len() + 8);
        message.extend_from_slice(&op.to_le_bytes());
        message.extend_from_slice(&(body.len() as u32).to_le_bytes());
        message.extend_from_slice(body.as_bytes());
        self.file.write_all(&message).map_err(|_| again("Discord closed the connection."))
    }

    /// Send a command and return the number its answer will carry.
    fn command(&mut self, cmd: &str, args: Value, event: Option<&str>) -> Result<String, Failure> {
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        let mut body = json!({ "cmd": cmd, "args": args, "nonce": nonce });
        if let Some(event) = event {
            body["evt"] = json!(event);
        }
        self.write(FRAME, &body)?;
        Ok(nonce)
    }

    /// The next message, if one has arrived.
    fn poll(&mut self) -> Result<Option<Value>, Failure> {
        let closed = || again("Discord closed the connection.");
        let mut waiting = 0u32;
        // SAFETY: the handle belongs to `file`, which outlives the call; only the count is written.
        unsafe { PeekNamedPipe(HANDLE(self.file.as_raw_handle()), None, 0, None, Some(&mut waiting), None) }.map_err(|_| closed())?;
        if waiting < 8 {
            return Ok(None);
        }
        let mut header = [0u8; 8];
        self.file.read_exact(&mut header).map_err(|_| closed())?;
        let op = u32::from_le_bytes(header[..4].try_into().unwrap_or_default());
        let length = u32::from_le_bytes(header[4..].try_into().unwrap_or_default()) as usize;
        if length > 4 << 20 {
            return Err(closed());
        }
        let mut body = vec![0u8; length];
        self.file.read_exact(&mut body).map_err(|_| closed())?;
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        match op {
            CLOSE => Err(stop(format!("Discord refused: {}", body["message"].as_str().unwrap_or("connection closed")))),
            PING => self.write(PONG, &body).map(|()| None),
            _ => Ok(Some(body)),
        }
    }

    /// Wait for the message `wanted` accepts. A request from the app interrupts the wait.
    fn wait(&mut self, rx: &Receiver<Request>, time: Duration, wanted: impl Fn(&Value) -> bool) -> Result<Result<Value, Request>, Failure> {
        let until = Instant::now() + time;
        while Instant::now() < until {
            match rx.try_recv() {
                Ok(request) => return Ok(Err(request)),
                Err(TryRecvError::Disconnected) => return Ok(Err(Request::Disconnect)),
                Err(TryRecvError::Empty) => {}
            }
            match self.poll()? {
                Some(message) if wanted(&message) => return Ok(Ok(message)),
                Some(_) => {}
                None => std::thread::sleep(Duration::from_millis(30)),
            }
        }
        Err(stop("Discord did not answer."))
    }
}

/// The `data` of an answer, or what Discord objected to.
fn data(mut answer: Value) -> Result<Value, Failure> {
    if answer["evt"] == "ERROR" {
        return Err(stop(format!("Discord refused: {}", answer["data"]["message"].as_str().unwrap_or("unknown error"))));
    }
    Ok(answer["data"].take())
}

/// Exchange a code or a refresh token for (access token, refresh token).
fn tokens(keys: &Keys, grant: &[(&str, &str)]) -> Result<(String, String), Failure> {
    let agent = agent().ok_or_else(|| stop("Secure connections are not available."))?;
    let mut form = vec![("client_id", keys.client_id.as_str()), ("client_secret", keys.client_secret.as_str())];
    form.extend_from_slice(grant);
    let answer: Value = match agent.post(TOKEN_URL).send_form(&form) {
        Ok(response) => response.into_json().map_err(|_| again("Discord sent an unreadable answer."))?,
        Err(ureq::Error::Status(code, response)) => {
            let body: Value = response.into_json().unwrap_or(Value::Null);
            let why = body["error_description"].as_str().or_else(|| body["error"].as_str()).unwrap_or("no reason given");
            let message = format!("Discord refused the sign-in ({code}): {why}");
            return Err(if code >= 500 || code == 429 { again(message) } else { stop(message) });
        }
        Err(_) => return Err(again("Could not reach Discord.")),
    };
    match (answer["access_token"].as_str(), answer["refresh_token"].as_str()) {
        (Some(access), Some(refresh)) => Ok((access.into(), refresh.into())),
        _ => Err(stop("Discord sent no sign-in token.")),
    }
}

/// One connection, until the app asks for something else (returned) or it fails.
fn session(keys: &mut Keys, ask: bool, rx: &Receiver<Request>, state: &Mutex<State>, store: &dyn Store) -> Result<Request, Failure> {
    macro_rules! wait {
        ($pipe:ident, $time:expr, $wanted:expr) => {
            match $pipe.wait(rx, $time, $wanted)? {
                Ok(message) => message,
                Err(request) => return Ok(request),
            }
        };
    }
    let reply = |nonce: String| move |m: &Value| m["nonce"] == nonce.as_str();
    let mut pipe = Pipe::open()?;
    *state.lock().unwrap() = State { link: Link::Connecting, ..State::default() };
    pipe.write(HANDSHAKE, &json!({ "v": 1, "client_id": keys.client_id }))?;
    wait!(pipe, Duration::from_secs(10), |m| m["evt"] == "READY");
    let (access, refresh) = if ask || keys.refresh_token.is_empty() {
        state.lock().unwrap().link = Link::Approve;
        let nonce = pipe.command("AUTHORIZE", json!({ "client_id": keys.client_id, "scopes": ["rpc", "rpc.voice.read"] }), None)?;
        let answer = data(wait!(pipe, APPROVAL_TIME, reply(nonce)))?;
        let code = answer["code"].as_str().ok_or_else(|| stop("Discord gave no permission code."))?;
        tokens(keys, &[("grant_type", "authorization_code"), ("code", code), ("redirect_uri", REDIRECT_URI)])?
    } else {
        tokens(keys, &[("grant_type", "refresh_token"), ("refresh_token", &keys.refresh_token)])?
    };
    keys.refresh_token = refresh;
    if let Err(e) = store.save(&keys.text()) {
        tracing::warn!("could not save the Discord sign-in: {e}");
    }
    let nonce = pipe.command("AUTHENTICATE", json!({ "access_token": access }), None)?;
    let me = data(wait!(pipe, Duration::from_secs(10), reply(nonce)))?;
    let name = me["user"]["global_name"].as_str().or_else(|| me["user"]["username"].as_str()).unwrap_or("Discord");
    *state.lock().unwrap() = State { link: Link::Connected(name.to_string()), ..State::default() };

    pipe.command("SUBSCRIBE", json!({}), Some("VOICE_CHANNEL_SELECT"))?;
    pipe.command("GET_SELECTED_VOICE_CHANNEL", json!({}), None)?;
    let mut watched: Option<String> = None;
    loop {
        match rx.try_recv() {
            Ok(request) => return Ok(request),
            Err(TryRecvError::Disconnected) => return Ok(Request::Disconnect),
            Err(TryRecvError::Empty) => {}
        }
        let Some(message) = pipe.poll()? else {
            std::thread::sleep(Duration::from_millis(30));
            continue;
        };
        let event = message["evt"].as_str().unwrap_or_default();
        if event == "ERROR" {
            state.lock().unwrap().error = data(message.clone()).err().map(|f| f.message);
        } else if event == "VOICE_CHANNEL_SELECT" {
            pipe.command("GET_SELECTED_VOICE_CHANNEL", json!({}), None)?;
        } else if message["cmd"] == "GET_SELECTED_VOICE_CHANNEL" {
            let now = message["data"]["id"].as_str().map(str::to_string);
            if now != watched {
                for event in CHANNEL_EVENTS {
                    if let Some(old) = &watched {
                        pipe.command("UNSUBSCRIBE", json!({ "channel_id": old }), Some(event))?;
                    }
                    if let Some(new) = &now {
                        pipe.command("SUBSCRIBE", json!({ "channel_id": new }), Some(event))?;
                    }
                }
                watched = now;
            }
            let mut s = state.lock().unwrap();
            s.channel = watched.as_ref().map(|_| message["data"]["name"].as_str().unwrap_or("Voice").to_string());
            s.members = message["data"]["voice_states"].as_array().map(|all| all.iter().filter_map(member).collect()).unwrap_or_default();
        } else {
            apply(&mut state.lock().unwrap().members, event, &message["data"]);
        }
    }
}

/// A participant as Discord describes one.
fn member(v: &Value) -> Option<Member> {
    let user = &v["user"];
    let flag = |k: &str| v["voice_state"][k].as_bool().unwrap_or(false);
    let name = v["nick"].as_str().or_else(|| user["global_name"].as_str()).or_else(|| user["username"].as_str()).unwrap_or("?");
    Some(Member {
        id: user["id"].as_str()?.to_string(),
        name: name.to_string(),
        avatar: user["avatar"].as_str().unwrap_or_default().to_string(),
        muted: flag("mute") || flag("self_mute") || flag("suppress"),
        deafened: flag("deaf") || flag("self_deaf"),
        server_muted: flag("mute") || flag("suppress"),
        server_deafened: flag("deaf"),
        speaking: false,
    })
}

/// Keep the list of participants up to date with one event.
fn apply(members: &mut Vec<Member>, event: &str, data: &Value) {
    match event {
        "VOICE_STATE_CREATE" | "VOICE_STATE_UPDATE" => {
            let Some(mut new) = member(data) else { return };
            match members.iter_mut().find(|m| m.id == new.id) {
                Some(old) => {
                    new.speaking = old.speaking;
                    *old = new;
                }
                None => members.push(new),
            }
        }
        "VOICE_STATE_DELETE" => members.retain(|m| data["user"]["id"] != m.id.as_str()),
        "SPEAKING_START" | "SPEAKING_STOP" => {
            if let Some(m) = members.iter_mut().find(|m| data["user_id"] == m.id.as_str()) {
                m.speaking = event == "SPEAKING_START";
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_who_is_there_and_who_speaks() {
        let who = json!({ "nick": "Ana", "user": { "id": "1", "username": "ana", "avatar": "abc" }, "voice_state": { "self_mute": true } });
        let mut members = Vec::new();
        apply(&mut members, "VOICE_STATE_CREATE", &who);
        assert!(members[0].muted && !members[0].speaking);
        apply(&mut members, "SPEAKING_START", &json!({ "user_id": "1" }));
        apply(&mut members, "VOICE_STATE_UPDATE", &who);
        assert!(members[0].speaking && members.len() == 1);
        apply(&mut members, "VOICE_STATE_DELETE", &who);
        assert!(members.is_empty());
    }
}
