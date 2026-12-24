//! OAuth (device code flow, public client: no secret) and the Helix calls Live uses.
//! Tokens and the stream key are never logged or put in error messages.

use crate::TokenStore;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

/// Public identifier of the registered application (not a secret).
const CLIENT_ID: &str = "ildpksi8sy2pl95uyxedzawd2xxjqi";
const AUTH: &str = "https://id.twitch.tv/oauth2";
const HELIX: &str = "https://api.twitch.tv/helix";

const SCOPES: &str = "user:write:chat channel:manage:broadcast channel:read:stream_key moderator:read:followers channel:read:subscriptions bits:read";

/// Everything a new sign-in asks for.
fn scopes() -> String {
    format!("{SCOPES} {}", crate::moderation::SCOPES.join(" "))
}

fn client_id() -> String {
    std::env::var("LIVE_TWITCH_CLIENT_ID").unwrap_or_else(|_| CLIENT_ID.into())
}

#[derive(Debug, Clone)]
pub struct Error {
    /// HTTP status, or 0 when Twitch was not reached.
    pub status: u16,
    pub message: String,
}

/// How the message of a session that can no longer be renewed starts.
const EXPIRED: &str = "the Twitch session expired, sign in again";

impl Error {
    /// Twitch refused to renew the session. Any other failure, a 401 on one request included,
    /// keeps the stored sign-in.
    pub fn expired(&self) -> bool {
        self.status == 401 && self.message.starts_with(EXPIRED)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

fn agent() -> Result<ureq::Agent, Error> {
    let tls = native_tls::TlsConnector::new().map_err(|e| Error { status: 0, message: format!("TLS: {e}") })?;
    Ok(ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout(Duration::from_secs(15)).build())
}

fn parse(result: Result<ureq::Response, ureq::Error>) -> Result<Value, Error> {
    match result {
        // Some calls answer 204 with an empty body.
        Ok(r) => Ok(r.into_json().unwrap_or(Value::Null)),
        Err(ureq::Error::Status(status, r)) => {
            let body: Value = r.into_json().unwrap_or(Value::Null);
            let message = body["message"].as_str().map(str::to_string).unwrap_or_else(|| format!("Twitch answered {status}"));
            Err(Error { status, message })
        }
        Err(ureq::Error::Transport(t)) => Err(Error { status: 0, message: format!("cannot reach Twitch ({})", t.kind()) }),
    }
}

#[derive(Debug, Clone)]
pub struct DeviceCode {
    pub device_code: String,
    /// What the user types or confirms on Twitch.
    pub user_code: String,
    pub verification_url: String,
    pub interval: Duration,
    pub expires_in: Duration,
}

/// Step one of signing in.
pub fn request_device_code() -> Result<DeviceCode, Error> {
    let v = parse(agent()?.post(&format!("{AUTH}/device")).send_form(&[("client_id", &client_id()), ("scopes", &scopes())]))?;
    let text = |k: &str| v[k].as_str().map(str::to_string).ok_or_else(|| Error { status: 0, message: format!("unexpected answer from Twitch (no {k})") });
    // The app opens this address in the browser, so it must really be Twitch's.
    if !text("verification_uri")?.starts_with("https://www.twitch.tv/") {
        return Err(Error { status: 0, message: "Twitch sent an unexpected sign-in address".into() });
    }
    Ok(DeviceCode {
        device_code: text("device_code")?,
        user_code: text("user_code")?,
        verification_url: text("verification_uri")?,
        interval: Duration::from_secs(v["interval"].as_u64().unwrap_or(5).clamp(1, 60)),
        expires_in: Duration::from_secs(v["expires_in"].as_u64().unwrap_or(1800)),
    })
}

#[derive(Clone)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
}

fn tokens(v: &Value) -> Result<Tokens, Error> {
    match (v["access_token"].as_str(), v["refresh_token"].as_str()) {
        (Some(a), Some(r)) => Ok(Tokens { access: a.into(), refresh: r.into() }),
        _ => Err(Error { status: 0, message: "Twitch sent no token".into() }),
    }
}

/// `Ok(None)` while the user has not approved yet.
pub fn poll_device_code(code: &DeviceCode) -> Result<Option<Tokens>, Error> {
    let result = parse(agent()?.post(&format!("{AUTH}/token")).send_form(&[
        ("client_id", &client_id()),
        ("scopes", &scopes()),
        ("device_code", &code.device_code),
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
    ]));
    match result {
        Ok(v) => tokens(&v).map(Some),
        Err(e) if e.message.contains("authorization_pending") || e.message.contains("slow_down") => Ok(None),
        Err(e) => Err(e),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub id: String,
    pub login: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChannelStatus {
    pub title: String,
    pub category: String,
    /// `None` while the channel is offline.
    pub viewers: Option<u32>,
}

/// A signed-in session. Refresh tokens are single use, so refreshing is serialized here and the
/// new pair is stored immediately.
pub struct Session {
    tokens: Mutex<Tokens>,
    store: Arc<dyn TokenStore>,
}

impl Session {
    pub fn new(tokens: Tokens, store: Arc<dyn TokenStore>) -> Self {
        let s = Self { tokens: Mutex::new(tokens), store };
        s.persist();
        s
    }

    /// Resume from stored tokens.
    pub fn resume(store: Arc<dyn TokenStore>) -> Option<Self> {
        let v: Value = serde_json::from_str(&store.load()?).ok()?;
        let t = tokens(&v).ok()?;
        Some(Self { tokens: Mutex::new(t), store })
    }

    fn persist(&self) {
        let t = self.tokens.lock().unwrap();
        if let Err(e) = self.store.save(&json!({ "access_token": t.access, "refresh_token": t.refresh }).to_string()) {
            tracing::warn!("could not store the Twitch session: {e}");
        }
    }

    fn access(&self) -> String {
        self.tokens.lock().unwrap().access.clone()
    }

    fn refresh(&self, stale: &str) -> Result<(), Error> {
        {
            let mut t = self.tokens.lock().unwrap();
            if t.access != stale {
                return Ok(()); // another thread already did it
            }
            let v = parse(agent()?.post(&format!("{AUTH}/token")).send_form(&[("client_id", &client_id()), ("grant_type", "refresh_token"), ("refresh_token", &t.refresh)]));
            match v {
                Ok(v) => *t = tokens(&v)?,
                // A rejected refresh token means the user has to sign in again.
                // Twitch's own reason is kept; it holds no token.
                Err(e) if e.status == 400 || e.status == 401 => return Err(Error { status: 401, message: format!("{EXPIRED} (Twitch: {})", e.message) }),
                Err(e) => return Err(e),
            }
        }
        self.persist();
        Ok(())
    }

    /// Run a request with the current token, refreshing it once if Twitch rejects it.
    fn authorized(&self, send: impl Fn(&ureq::Agent, &str) -> Result<ureq::Response, ureq::Error>) -> Result<Value, Error> {
        let agent = agent()?;
        let token = self.access();
        match parse(send(&agent, &token)) {
            Err(e) if e.status == 401 => {
                self.refresh(&token)?;
                parse(send(&agent, &self.access()))
            }
            other => other,
        }
    }

    pub(crate) fn helix(&self, method: &str, path: &str, query: &[(&str, &str)], body: Option<&Value>) -> Result<Value, Error> {
        self.authorized(|agent, token| {
            let mut r = agent.request(method, &format!("{HELIX}{path}")).set("Client-Id", &client_id()).set("Authorization", &format!("Bearer {token}"));
            for (k, v) in query {
                r = r.query(k, v);
            }
            match body {
                Some(b) => r.send_json(b.clone()),
                // A POST without a body still has to say that its length is zero.
                None if method == "POST" => r.send_bytes(&[]),
                None => r.call(),
            }
        })
    }

    /// Twitch requires checking the token at start and hourly. Returns what the user granted.
    pub fn validate(&self) -> Result<Vec<String>, Error> {
        let v = self.authorized(|agent, token| agent.get(&format!("{AUTH}/validate")).set("Authorization", &format!("OAuth {token}")).call())?;
        Ok(v["scopes"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(str::to_string)).collect())
    }

    pub fn user(&self) -> Result<User, Error> {
        let v = self.helix("GET", "/users", &[], None)?;
        let u = &v["data"][0];
        match (u["id"].as_str(), u["login"].as_str()) {
            (Some(id), Some(login)) => Ok(User { id: id.into(), login: login.into(), name: u["display_name"].as_str().unwrap_or(login).into() }),
            _ => Err(Error { status: 0, message: "Twitch returned no user".into() }),
        }
    }

    pub fn channel_status(&self, user: &User) -> Result<ChannelStatus, Error> {
        let channel = self.helix("GET", "/channels", &[("broadcaster_id", &user.id)], None)?;
        let stream = self.helix("GET", "/streams", &[("user_id", &user.id)], None)?;
        Ok(ChannelStatus {
            title: channel["data"][0]["title"].as_str().unwrap_or("").into(),
            category: channel["data"][0]["game_name"].as_str().unwrap_or("").into(),
            viewers: stream["data"][0]["viewer_count"].as_u64().map(|v| v as u32),
        })
    }

    /// Change the title and/or category (looked up by name).
    pub fn set_channel(&self, user: &User, title: Option<&str>, category: Option<&str>) -> Result<(), Error> {
        let mut body = serde_json::Map::new();
        if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
            body.insert("title".into(), t.into());
        }
        if let Some(name) = category.map(str::trim).filter(|c| !c.is_empty()) {
            let found = self.helix("GET", "/search/categories", &[("query", name), ("first", "20")], None)?;
            let list = found["data"].as_array().cloned().unwrap_or_default();
            let pick = list.iter().find(|c| c["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(name))).or(list.first());
            let id = pick.and_then(|c| c["id"].as_str()).ok_or_else(|| Error { status: 404, message: format!("no Twitch category matches \"{name}\"") })?;
            body.insert("game_id".into(), id.into());
        }
        if body.is_empty() {
            return Ok(());
        }
        self.helix("PATCH", "/channels", &[("broadcaster_id", &user.id)], Some(&Value::Object(body))).map(|_| ())
    }

    /// Names of the categories that match what has been typed, as Twitch ranks them.
    pub fn search_categories(&self, query: &str) -> Result<Vec<String>, Error> {
        let found = self.helix("GET", "/search/categories", &[("query", query), ("first", "8")], None)?;
        Ok(found["data"].as_array().into_iter().flatten().filter_map(|c| c["name"].as_str().map(str::to_string)).collect())
    }

    pub fn shared_chat(&self, user: &User) -> Result<Vec<(String, String, bool)>, Error> {
        let response = self.helix("GET", "/shared_chat/session", &[("broadcaster_id", &user.id)], None)?;
        let session = &response["data"][0];
        let Some(host) = session["host_broadcaster_id"].as_str() else { return Ok(Vec::new()) };
        let ids: Vec<_> = session["participants"].as_array().into_iter().flatten()
            .filter_map(|p| p["broadcaster_id"].as_str().map(|id| ("id", id))).collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let users = self.helix("GET", "/users", &ids, None)?;
        Ok(ids.into_iter().map(|(_, id)| {
            let name = users["data"].as_array().into_iter().flatten().find(|u| u["id"] == id)
                .and_then(|u| u["login"].as_str()).unwrap_or(id);
            (id.to_owned(), name.to_owned(), id == host)
        }).collect())
    }

    pub fn send_chat(&self, user: &User, message: &str) -> Result<(), Error> {
        let body = json!({ "broadcaster_id": user.id, "sender_id": user.id, "message": message });
        let v = self.helix("POST", "/chat/messages", &[], Some(&body))?;
        let result = &v["data"][0];
        if result["is_sent"].as_bool() == Some(false) {
            let reason = result["drop_reason"]["message"].as_str().unwrap_or("Twitch did not accept the message");
            return Err(Error { status: 400, message: reason.into() });
        }
        Ok(())
    }

    pub fn stream_key(&self, user: &User) -> Result<String, Error> {
        let v = self.helix("GET", "/streams/key", &[("broadcaster_id", &user.id)], None)?;
        v["data"][0]["stream_key"].as_str().map(str::to_string).ok_or_else(|| Error { status: 0, message: "Twitch returned no stream key".into() })
    }

    pub fn subscribe(&self, session_id: &str, kind: &str, version: &str, condition: Value) -> Result<(), Error> {
        let body = json!({ "type": kind, "version": version, "condition": condition, "transport": { "method": "websocket", "session_id": session_id } });
        self.helix("POST", "/eventsub/subscriptions", &[], Some(&body)).map(|_| ())
    }
}
