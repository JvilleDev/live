//! Kick, YouTube and Restream accounts, used to change the stream's title and category and to read
//! chat. Sending video to them needs no account: that is a destination with its stream key.
//!
//! Each platform wants an application registered by whoever signs in, so the user enters its ID and
//! secret, unless the program was built with one (see `build.rs`). What the user enters is stored encrypted with the sign-in. Sign-in is OAuth with PKCE: the browser comes
//! back to a port of this computer. Tokens and secrets are never logged or put in error messages.

use crate::{Service, secrets};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const PORT: u16 = 47801;
/// Must be written exactly like this in the Kick and Restream applications; Google accepts any local port.
pub const REDIRECT_URI: &str = "http://localhost:47801/callback";
const SIGN_IN_TIME: Duration = Duration::from_secs(300);
const KICK_API: &str = "https://api.kick.com/public";
pub(crate) const GOOGLE_API: &str = "https://youtube.googleapis.com/youtube/v3";
const RESTREAM_API: &str = "https://api.restream.io/v2";
/// YouTube refuses longer titles.
const YOUTUBE_TITLE: usize = 100;
/// And longer chat messages.
const YOUTUBE_MESSAGE: usize = 200;

/// The platforms whose title can be changed.
pub const PLATFORMS: [Service; 2] = [Service::Youtube, Service::Restream];
/// The accounts that can be connected.
pub const ACCOUNTS: [Service; 2] = [Service::Youtube, Service::Restream];

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Link {
    #[default]
    Off,
    /// The browser has to be told yes.
    Waiting { url: String },
    Connected { name: String },
}

#[derive(Debug, Clone, Default)]
pub struct Account {
    pub link: Link,
    pub error: Option<String>,
    /// What the platform has now, where it can be read (Kick).
    pub title: Option<String>,
    pub category: Option<String>,
    /// How the last change went.
    pub result: Option<Result<String, String>>,
    /// The application's ID and secret are stored, so connecting again needs no typing.
    pub has_keys: bool,
    /// Why the stream key could not be taken from the account (Restream).
    pub key_error: Option<String>,
    /// How the last chat message ended, numbered so that each is told once (YouTube).
    pub said: Option<(u64, Result<(), String>)>,
}

/// The application the program was built with, as ID and secret.
fn built_in(service: Service) -> Option<(&'static str, &'static str)> {
    match service {
        Service::Restream => option_env!("LIVE_RESTREAM_CLIENT_ID").zip(option_env!("LIVE_RESTREAM_CLIENT_SECRET")),
        _ => None,
    }
}

/// Whether signing in needs no application of the user's own.
pub fn has_built_in(service: Service) -> bool {
    built_in(service).is_some()
}

/// What is kept between runs.
#[derive(Clone, Default)]
struct Keys {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    name: String,
}

impl Keys {
    fn load(service: Service) -> Option<Self> {
        let v: Value = serde_json::from_str(&secrets::load_account(file(service))?).ok()?;
        let field = |name: &str| v[name].as_str().unwrap_or_default().to_string();
        let mut keys = Self { client_id: field("client_id"), client_secret: field("client_secret"), refresh_token: field("refresh_token"), name: field("name") };
        // Left empty on disk for the built-in application, so that an update can replace it.
        if keys.client_id.is_empty() {
            if let Some((id, secret)) = built_in(service) {
                (keys.client_id, keys.client_secret) = (id.into(), secret.into());
            }
        }
        (!keys.client_id.is_empty()).then_some(keys)
    }

    fn save(&self, service: Service) -> Result<(), String> {
        let own = built_in(service) != Some((self.client_id.as_str(), self.client_secret.as_str()));
        let (id, secret) = if own { (self.client_id.as_str(), self.client_secret.as_str()) } else { ("", "") };
        let v = json!({ "client_id": id, "client_secret": secret, "refresh_token": self.refresh_token, "name": self.name });
        secrets::save_account(file(service), &v.to_string())
    }
}

fn file(service: Service) -> &'static str {
    match service {
        Service::Youtube => "youtube.session",
        Service::Restream => "restream.session",
        _ => "kick.session",
    }
}

fn index(service: Service) -> Option<usize> {
    ACCOUNTS.iter().position(|p| *p == service)
}

struct Slot {
    state: Mutex<Account>,
    /// Changes when a sign-in is started or given up, so that the old one stops.
    turn: AtomicU64,
    /// Renewing the sign-in replaces the stored token: one request at a time.
    renewing: Mutex<()>,
}

pub struct Accounts {
    slots: [Arc<Slot>; ACCOUNTS.len()],
}

impl Accounts {
    /// Stored sign-ins count as connected; what each platform has now is asked in the background.
    pub fn start() -> Self {
        let slots = ACCOUNTS.map(|service| {
            let keys = Keys::load(service);
            let mut account = Account { has_keys: keys.is_some(), ..Default::default() };
            if let Some(keys) = keys.filter(|k| !k.refresh_token.is_empty()) {
                account.link = Link::Connected { name: keys.name };
            }
            let connected = account.link != Link::Off;
            let slot = Arc::new(Slot { state: Mutex::new(account), turn: AtomicU64::new(0), renewing: Mutex::new(()) });
            if connected {
                let slot = slot.clone();
                spawn(move || {
                    if let Err(e) = access(service, &slot).and_then(|token| read(service, &slot, &token)) {
                        slot.state.lock().unwrap().error = Some(e);
                    }
                });
            }
            slot
        });
        Self { slots }
    }

    pub fn state(&self, service: Service) -> Account {
        index(service).map(|i| self.slots[i].state.lock().unwrap().clone()).unwrap_or_default()
    }

    /// A number that changes with each sign-in; `None` while not connected.
    pub(crate) fn session(&self, service: Service) -> Option<u64> {
        let slot = &self.slots[index(service)?];
        matches!(slot.state.lock().unwrap().link, Link::Connected { .. }).then(|| slot.turn.load(Ordering::SeqCst))
    }

    /// A fresh access token. May wait on the network.
    pub(crate) fn token(&self, service: Service) -> Result<String, String> {
        access(service, &self.slots[index(service).ok_or("that platform cannot be connected")?])
    }

    /// The stream key of the connected Restream account; `None` while not connected. May wait on
    /// the network. The key is not kept and never logged.
    pub(crate) fn stream_key(&self) -> Option<Result<String, String>> {
        self.session(Service::Restream)?;
        let slot = &self.slots[index(Service::Restream)?];
        let key = access(Service::Restream, slot).and_then(|token| restream_key(&token));
        slot.state.lock().unwrap().key_error = key.as_ref().err().cloned();
        Some(key)
    }

    /// Start signing in and give the address to open in the browser. With both fields empty, the
    /// stored application is used again.
    pub fn connect(&self, service: Service, client_id: &str, client_secret: &str) -> Result<String, String> {
        let slot = self.slots[index(service).ok_or("that platform cannot be connected")?].clone();
        let (client_id, client_secret) = (client_id.trim(), client_secret.trim());
        let keys = match (client_id.is_empty(), client_secret.is_empty()) {
            (false, false) => Keys { client_id: client_id.into(), client_secret: client_secret.into(), ..Default::default() },
            (true, true) => Keys::load(service)
                .or_else(|| built_in(service).map(|(id, secret)| Keys { client_id: id.into(), client_secret: secret.into(), ..Default::default() }))
                .ok_or("Enter the application's ID and secret.")?,
            _ => return Err("Enter both the application's ID and its secret.".into()),
        };
        let turn = slot.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let listener = listen(&slot, turn)?;
        let verifier = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let state = uuid::Uuid::new_v4().simple().to_string();
        let url = authorize_url(service, &keys.client_id, &state, &challenge(&verifier));
        {
            let mut account = slot.state.lock().unwrap();
            account.link = Link::Waiting { url: url.clone() };
            (account.error, account.result) = (None, None);
        }
        spawn(move || {
            let outcome = wait_for_code(listener, &slot, turn, &state).and_then(|code| match code {
                Some(code) => finish(service, &slot, turn, keys, &code, &verifier),
                None => Ok(()),
            });
            if let Err(e) = outcome {
                if slot.turn.load(Ordering::SeqCst) == turn {
                    let mut account = slot.state.lock().unwrap();
                    account.link = Link::Off;
                    account.error = Some(e);
                }
            }
        });
        Ok(url)
    }

    /// Forget the sign-in and the application. Also gives up a sign-in that is waiting.
    pub fn disconnect(&self, service: Service) {
        let Some(i) = index(service) else { return };
        self.slots[i].turn.fetch_add(1, Ordering::SeqCst);
        secrets::delete_account(file(service));
        *self.slots[i].state.lock().unwrap() = Account::default();
    }

    /// Write in the chat of the YouTube broadcast on air; the outcome is left in
    /// [`Account::said`].
    pub(crate) fn youtube_say(&self, text: &str) {
        let Some(i) = index(Service::Youtube) else { return };
        let slot = self.slots[i].clone();
        let text: String = text.chars().take(YOUTUBE_MESSAGE).collect();
        spawn(move || {
            let outcome = access(Service::Youtube, &slot).and_then(|token| youtube_message(&token, &text));
            let mut account = slot.state.lock().unwrap();
            account.said = Some((account.said.as_ref().map_or(0, |s| s.0) + 1, outcome));
        });
    }

    /// Change the title and, where the platform's categories can be searched by name, the category.
    /// The outcome is left in [`Account::result`].
    pub fn set_info(&self, service: Service, title: Option<String>, category: Option<String>) {
        let Some(i) = index(service) else { return };
        let slot = self.slots[i].clone();
        if !matches!(slot.state.lock().unwrap().link, Link::Connected { .. }) {
            return;
        }
        slot.state.lock().unwrap().result = None;
        spawn(move || {
            let outcome = access(service, &slot).and_then(|token| {
                let done = match service {
                    Service::Youtube => update_youtube(&token, title.as_deref())?,
                    Service::Restream => update_restream(&token, title.as_deref())?,
                    _ => update_kick(&token, title.as_deref(), category.as_deref())?,
                };
                // Best effort: the change is already made.
                let _ = read(service, &slot, &token);
                Ok(done)
            });
            slot.state.lock().unwrap().result = Some(outcome);
        });
    }
}

fn spawn(f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name("platforms".into()).spawn(f) {
        tracing::warn!("could not start a platform request: {e}");
    }
}

// ---- sign-in

/// The port may still be held for a moment by a sign-in that was just given up.
fn listen(slot: &Slot, turn: u64) -> Result<TcpListener, String> {
    let until = Instant::now() + Duration::from_secs(1);
    loop {
        match TcpListener::bind(("127.0.0.1", PORT)) {
            Ok(listener) => {
                listener.set_nonblocking(true).map_err(|e| e.to_string())?;
                return Ok(listener);
            }
            Err(_) if Instant::now() < until && slot.turn.load(Ordering::SeqCst) == turn => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("Cannot wait for the browser on port {PORT}: {e}. Finish or cancel the other sign-in first.")),
        }
    }
}

fn authorize_url(service: Service, client_id: &str, state: &str, challenge: &str) -> String {
    let (base, scope, extra) = match service {
        // What the application may do is chosen in Restream's developer page.
        Service::Restream => return format!("https://api.restream.io/login?response_type=code&client_id={}&redirect_uri={}&state={state}", encode(client_id), encode(REDIRECT_URI)),
        Service::Youtube => ("https://accounts.google.com/o/oauth2/v2/auth", "https://www.googleapis.com/auth/youtube", "&access_type=offline&prompt=consent"),
        _ => ("https://id.kick.com/oauth/authorize", "channel:read channel:write", ""),
    };
    format!(
        "{base}?response_type=code&client_id={}&redirect_uri={}&scope={}&state={state}&code_challenge={challenge}&code_challenge_method=S256{extra}",
        encode(client_id),
        encode(REDIRECT_URI),
        encode(scope),
    )
}

/// `None` when the sign-in was given up.
fn wait_for_code(listener: TcpListener, slot: &Slot, turn: u64, state: &str) -> Result<Option<String>, String> {
    let until = Instant::now() + SIGN_IN_TIME;
    while Instant::now() < until {
        if slot.turn.load(Ordering::SeqCst) != turn {
            return Ok(None);
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if let Some(answer) = answer(stream, state) {
                    return answer.map(Some);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Nobody answered in the browser. Connect again.".into())
}

/// Read one request from the browser and reply to it. `None` for requests that are not the answer.
fn answer(mut stream: TcpStream, state: &str) -> Option<Result<String, String>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line).ok()?;
    let outcome = callback(&line, state);
    let page = outcome.as_ref().map_or_else(String::new, |o| page(o.is_ok()));
    let status = if outcome.is_some() { "200 OK" } else { "404 Not Found" };
    let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}", page.len());
    outcome
}

/// What the browser shows on its way back.
fn page(ok: bool) -> String {
    let (state, title, text) = if ok {
        ("ok", "Account connected!", "You can close this tab and go back to Live.")
    } else {
        ("error", "Could not connect", "Go back to Live and try again.")
    };
    include_str!("signed_in.html").replace("{{state}}", state).replace("{{title}}", title).replace("{{text}}", text)
}

/// The code in the request line of the browser's return, if it belongs to this sign-in.
fn callback(request: &str, state: &str) -> Option<Result<String, String>> {
    let query = request.strip_prefix("GET /callback?")?.split_whitespace().next()?;
    let get = |name: &str| query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')).map(decode);
    if get("state").as_deref() != Some(state) {
        return None;
    }
    Some(match get("code") {
        Some(code) => Ok(code),
        None => Err(format!("The sign-in was refused ({}).", get("error").unwrap_or_else(|| "no reason given".into()))),
    })
}

fn finish(service: Service, slot: &Slot, turn: u64, mut keys: Keys, code: &str, verifier: &str) -> Result<(), String> {
    let mut grant = vec![("grant_type", "authorization_code"), ("code", code), ("redirect_uri", REDIRECT_URI)];
    // Restream has no PKCE.
    if service != Service::Restream {
        grant.push(("code_verifier", verifier));
    }
    let tokens = token(service, &keys, &grant).map_err(|e| e.message)?;
    keys.refresh_token = tokens["refresh_token"].as_str().ok_or("The platform gave no lasting sign-in.")?.to_string();
    let access = tokens["access_token"].as_str().ok_or("The platform gave no token.")?.to_string();
    let found = read(service, slot, &access)?;
    keys.name = found;
    if slot.turn.load(Ordering::SeqCst) != turn {
        return Ok(());
    }
    keys.save(service)?;
    let mut account = slot.state.lock().unwrap();
    account.link = Link::Connected { name: keys.name };
    account.has_keys = true;
    Ok(())
}

/// A token for one round of requests, renewed from the stored sign-in.
fn access(service: Service, slot: &Slot) -> Result<String, String> {
    let _one = slot.renewing.lock().unwrap();
    let mut keys = Keys::load(service).filter(|k| !k.refresh_token.is_empty()).ok_or("Sign in again in Settings.")?;
    match token(service, &keys, &[("grant_type", "refresh_token"), ("refresh_token", &keys.refresh_token)]) {
        Ok(v) => {
            if let Some(next) = v["refresh_token"].as_str() {
                keys.refresh_token = next.to_string();
                keys.save(service)?;
            }
            Ok(v["access_token"].as_str().ok_or("The platform gave no token.")?.to_string())
        }
        // The sign-in itself was refused: the application is kept, the token is not.
        Err(e) if e.status == 400 || e.status == 401 => {
            keys.refresh_token.clear();
            keys.save(service)?;
            slot.state.lock().unwrap().link = Link::Off;
            Err(format!("The sign-in expired, connect again. ({})", e.message))
        }
        Err(e) => Err(e.message),
    }
}

// ---- HTTP

struct Failure {
    status: u16,
    message: String,
}

fn agent() -> Result<ureq::Agent, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| format!("TLS: {e}"))?;
    Ok(ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout(Duration::from_secs(15)).build())
}

fn parse(service: Service, result: Result<ureq::Response, ureq::Error>) -> Result<Value, Failure> {
    match result {
        // Changes answer 204 with an empty body.
        Ok(r) => Ok(r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(status, r)) => {
            let body: Value = r.into_json().unwrap_or(Value::Null);
            // Google's API nests the reason; the token endpoints and Kick do not.
            let said = [&body["error"]["message"], &body["error_description"], &body["message"], &body["error"]].into_iter().find_map(Value::as_str);
            let message = match said {
                Some(said) => format!("{}: {said}", service.label()),
                None => format!("{} answered {status}", service.label()),
            };
            Err(Failure { status, message })
        }
        Err(ureq::Error::Transport(t)) => Err(Failure { status: 0, message: format!("cannot reach {} ({})", service.label(), t.kind()) }),
    }
}

fn token(service: Service, keys: &Keys, grant: &[(&str, &str)]) -> Result<Value, Failure> {
    let url = match service {
        Service::Youtube => "https://oauth2.googleapis.com/token",
        Service::Restream => "https://api.restream.io/oauth/token",
        _ => "https://id.kick.com/oauth/token",
    };
    let mut form = vec![("client_id", keys.client_id.as_str()), ("client_secret", keys.client_secret.as_str())];
    form.extend_from_slice(grant);
    let agent = agent().map_err(|message| Failure { status: 0, message })?;
    parse(service, agent.post(url).send_form(&form))
}

pub(crate) fn call(service: Service, token: &str, method: &str, url: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<Value, String> {
    let mut request = agent()?.request(method, url).set("Authorization", &format!("Bearer {token}"));
    for (name, value) in query {
        request = request.query(name, value);
    }
    let result = match body {
        Some(body) => request.send_json(body),
        None => request.call(),
    };
    parse(service, result).map_err(|e| e.message)
}

// ---- what each platform offers

/// Note what the channel has now and give its name.
fn read(service: Service, slot: &Slot, token: &str) -> Result<String, String> {
    match service {
        // Only a name to show: an application without the profile scope still works.
        Service::Restream => {
            // Asked now so that Settings can say it before going live.
            let key_error = restream_key(token).err();
            slot.state.lock().unwrap().key_error = key_error;
            let v = call(service, token, "GET", &format!("{RESTREAM_API}/user/profile"), &[], None);
            Ok(v.ok().and_then(|v| v["username"].as_str().map(str::to_string)).unwrap_or_else(|| "Restream".into()))
        }
        Service::Youtube => {
            let v = call(service, token, "GET", &format!("{GOOGLE_API}/channels"), &[("part", "snippet"), ("mine", "true")], None)?;
            Ok(v["items"][0]["snippet"]["title"].as_str().ok_or("This Google account has no YouTube channel.")?.to_string())
        }
        _ => {
            let v = call(service, token, "GET", &format!("{KICK_API}/v1/channels"), &[], None)?;
            let channel = &v["data"][0];
            let name = channel["slug"].as_str().ok_or("Kick did not say which channel this is.")?.to_string();
            let mut account = slot.state.lock().unwrap();
            account.title = channel["stream_title"].as_str().map(str::to_string);
            account.category = channel["category"]["name"].as_str().filter(|c| !c.is_empty()).map(str::to_string);
            Ok(name)
        }
    }
}

fn youtube_message(token: &str, text: &str) -> Result<(), String> {
    let found = call(Service::Youtube, token, "GET", &format!("{GOOGLE_API}/liveBroadcasts"), &[("part", "snippet"), ("broadcastStatus", "active"), ("broadcastType", "all")], None)?;
    let chat = found["items"].as_array().and_then(|all| all.iter().find_map(|b| b["snippet"]["liveChatId"].as_str())).ok_or("No YouTube broadcast is on air")?;
    let body = serde_json::json!({ "snippet": { "liveChatId": chat, "type": "textMessageEvent", "textMessageDetails": { "messageText": text } } });
    call(Service::Youtube, token, "POST", &format!("{GOOGLE_API}/liveChat/messages"), &[("part", "snippet")], Some(body))?;
    Ok(())
}

/// Restream keeps a title on each channel. Needs the `channels.read` and `channels.write` scopes.
fn update_restream(token: &str, title: Option<&str>) -> Result<String, String> {
    let Some(title) = title else { return Ok("Nothing to change".into()) };
    let explain = |e: String| format!("{e}. If it is about permissions, give your Restream application channels.read and channels.write, then connect it again.");
    let v = call(Service::Restream, token, "GET", &format!("{RESTREAM_API}/user/channels"), &[], None).map_err(explain)?;
    let ids: Vec<u64> = v["channels"].as_array().map(|all| all.iter().filter_map(|c| c["id"].as_u64()).collect()).unwrap_or_default();
    if ids.is_empty() {
        return Err("Restream listed no channels".into());
    }
    // Each channel is tried, so that one that refuses does not stop the others.
    let failed: Vec<String> = ids.iter().filter_map(|id| call(Service::Restream, token, "PATCH", &format!("{RESTREAM_API}/user/channel-meta/{id}"), &[], Some(serde_json::json!({ "title": title }))).err()).collect();
    match failed.first() {
        None => Ok("Title updated".into()),
        Some(e) => Err(explain(format!("{} of {} channels kept their title: {e}", failed.len(), ids.len()))),
    }
}

/// Needs the `stream.read` scope.
fn restream_key(token: &str) -> Result<String, String> {
    let v = call(Service::Restream, token, "GET", &format!("{RESTREAM_API}/user/streamKey"), &[], None)?;
    v["streamKey"].as_str().filter(|k| !k.is_empty()).map(str::to_string).ok_or_else(|| "Restream returned no stream key".into())
}

fn update_kick(token: &str, title: Option<&str>, category: Option<&str>) -> Result<String, String> {
    let mut body = serde_json::Map::new();
    if let Some(title) = title {
        body.insert("stream_title".into(), title.into());
    }
    let mut missing = None;
    if let Some(wanted) = category {
        let found = call(Service::Kick, token, "GET", &format!("{KICK_API}/v2/categories"), &[("name", wanted)], None);
        let id = found.ok().and_then(|v| {
            let list = v["data"].as_array()?;
            let pick = list.iter().find(|c| c["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(wanted))).or(list.first())?;
            pick["id"].as_i64()
        });
        match id {
            Some(id) => {
                body.insert("category_id".into(), id.into());
            }
            None => missing = Some(wanted),
        }
    }
    if body.is_empty() {
        return match missing {
            Some(wanted) => Err(format!("Kick has no category called \"{wanted}\".")),
            None => Ok("Nothing to change".into()),
        };
    }
    call(Service::Kick, token, "PATCH", &format!("{KICK_API}/v1/channels"), &[], Some(Value::Object(body)))?;
    Ok(match missing {
        Some(wanted) => format!("Updated; no category called \"{wanted}\""),
        None => "Updated".into(),
    })
}

/// YouTube keeps the title on each broadcast: the one on air, or else the ones coming up.
fn update_youtube(token: &str, title: Option<&str>) -> Result<String, String> {
    let Some(title) = title else { return Ok("Nothing to change".into()) };
    let short: String = title.chars().take(YOUTUBE_TITLE).collect();
    let url = format!("{GOOGLE_API}/liveBroadcasts");
    let mut broadcasts = Vec::new();
    for status in ["active", "upcoming"] {
        let v = call(Service::Youtube, token, "GET", &url, &[("part", "snippet"), ("broadcastStatus", status), ("broadcastType", "all")], None)?;
        broadcasts = v["items"].as_array().cloned().unwrap_or_default();
        if !broadcasts.is_empty() {
            break;
        }
    }
    if broadcasts.is_empty() {
        return Err("YouTube has no broadcast yet. Start streaming or schedule one, then update again.".into());
    }
    for broadcast in &broadcasts {
        // What is left out of the snippet keeps its value; the start time is required.
        let body = json!({
            "id": broadcast["id"],
            "snippet": { "title": short, "scheduledStartTime": broadcast["snippet"]["scheduledStartTime"] },
        });
        call(Service::Youtube, token, "PUT", &url, &[("part", "snippet")], Some(body))?;
    }
    Ok(if short.len() < title.len() { format!("Title updated, cut to {YOUTUBE_TITLE} characters") } else { "Title updated".into() })
}

// ---- encoding

fn challenge(verifier: &str) -> String {
    base64_url(&Sha256::digest(verifier.as_bytes()))
}

/// Base64 for addresses, without padding, as PKCE wants it.
fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
        }
    }
    out
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        match hex {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_the_browser_return() {
        // The example in RFC 7636.
        assert_eq!(challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert_eq!(callback("GET /callback?code=4%2Fab&state=s1 HTTP/1.1", "s1"), Some(Ok("4/ab".into())));
        assert_eq!(callback("GET /callback?code=x&state=other HTTP/1.1", "s1"), None);
        assert!(callback("GET /callback?error=access_denied&state=s1 HTTP/1.1", "s1").unwrap().is_err());
        assert_eq!(callback("GET /favicon.ico HTTP/1.1", "s1"), None);
    }
}
