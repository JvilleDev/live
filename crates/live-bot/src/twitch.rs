//! Sign-in, the Helix calls the bot needs and the reading of chat events.
//! The bot signs in with its own account and moderates another channel with it.

use crate::engine::Message;
use live_twitch::{ApiError, Session, TokenStore, User};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant},
};

const SCOPES: &str = "user:read:chat user:write:chat moderator:manage:banned_users moderator:manage:chat_messages \
moderator:manage:warnings moderator:manage:chat_settings moderator:manage:shield_mode";

/// The session, in a file only the bot's user can read.
pub struct FileStore(pub PathBuf);

impl TokenStore for FileStore {
    fn load(&self) -> Option<String> {
        std::fs::read_to_string(&self.0).ok()
    }
    fn save(&self, value: &str) -> Result<(), String> {
        crate::write(&self.0, value.as_bytes()).map_err(|e| e.to_string())
    }
    fn clear(&self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Resume the stored session, or ask for an approval in the log until someone gives it.
pub fn sign_in(store: Arc<dyn TokenStore>) -> (Arc<Session>, User) {
    loop {
        if let Some(session) = Session::resume(store.clone()) {
            match session.validate().and_then(|scopes| Ok((scopes, session.user()?))) {
                Ok((granted, user)) if SCOPES.split_whitespace().all(|s| granted.iter().any(|g| g == s)) => {
                    return (Arc::new(session), user);
                }
                Ok(_) => store.clear(),
                Err(e) if e.expired() => store.clear(),
                Err(e) => {
                    tracing::warn!("could not resume the session: {e}");
                    sleep(Duration::from_secs(30));
                    continue;
                }
            }
        }
        if let Err(e) = approve(&store) {
            tracing::warn!("sign-in failed: {e}");
            sleep(Duration::from_secs(30));
        }
    }
}

fn approve(store: &Arc<dyn TokenStore>) -> Result<(), ApiError> {
    let code = live_twitch::request_device_code_with(SCOPES)?;
    tracing::warn!("SIGN IN NEEDED: open {} with the bot's account and confirm the code {}", code.verification_url, code.user_code);
    let deadline = Instant::now() + code.expires_in;
    while Instant::now() < deadline {
        sleep(code.interval);
        if let Some(tokens) = live_twitch::poll_device_code_with(SCOPES, &code)? {
            // Creating the session stores it.
            Session::new(tokens, store.clone());
            tracing::info!("signed in");
            break;
        }
    }
    Ok(())
}

/// Helix calls about one channel, made by the bot's account.
pub struct Channel {
    pub session: Arc<Session>,
    pub bot: User,
    pub id: String,
}

impl Channel {
    pub fn user_id(session: &Session, login: &str) -> Result<Option<String>, ApiError> {
        let v = session.helix("GET", "/users", &[("login", login)], None)?;
        Ok(v["data"][0]["id"].as_str().map(str::to_string))
    }

    /// Retries once when Twitch asks to slow down.
    fn call(&self, method: &str, path: &str, query: &[(&str, &str)], body: Option<&Value>) -> Result<Value, ApiError> {
        match self.session.helix(method, path, query, body) {
            Err(e) if e.status == 429 => {
                sleep(Duration::from_secs(2));
                self.session.helix(method, path, query, body)
            }
            other => other,
        }
    }

    fn own(&self) -> [(&str, &str); 2] {
        [("broadcaster_id", &self.id), ("moderator_id", &self.bot.id)]
    }

    pub fn delete(&self, message_id: &str) -> Result<(), ApiError> {
        let own = self.own();
        self.call("DELETE", "/moderation/chat", &[own[0], own[1], ("message_id", message_id)], None).map(drop)
    }

    /// Without `seconds` it is a ban.
    pub fn ban(&self, user_id: &str, seconds: Option<u32>, reason: &str) -> Result<(), ApiError> {
        let mut data = json!({ "user_id": user_id, "reason": reason });
        if let Some(s) = seconds {
            data["duration"] = json!(s);
        }
        self.call("POST", "/moderation/bans", &self.own(), Some(&json!({ "data": data }))).map(drop)
    }

    pub fn unban(&self, user_id: &str) -> Result<(), ApiError> {
        let own = self.own();
        self.call("DELETE", "/moderation/bans", &[own[0], own[1], ("user_id", user_id)], None).map(drop)
    }

    pub fn warn(&self, user_id: &str, reason: &str) -> Result<(), ApiError> {
        let body = json!({ "data": { "user_id": user_id, "reason": reason } });
        self.call("POST", "/moderation/warnings", &self.own(), Some(&body)).map(drop)
    }

    pub fn say(&self, message: &str) -> Result<(), ApiError> {
        let body = json!({ "broadcaster_id": self.id, "sender_id": self.bot.id, "message": message });
        self.call("POST", "/chat/messages", &[], Some(&body)).map(drop)
    }

    pub fn chat_settings(&self) -> Result<Value, ApiError> {
        Ok(self.call("GET", "/chat/settings", &self.own(), None)?["data"][0].clone())
    }

    pub fn set_chat_settings(&self, body: Value) -> Result<(), ApiError> {
        self.call("PATCH", "/chat/settings", &self.own(), Some(&body)).map(drop)
    }

    pub fn shield_active(&self) -> Result<bool, ApiError> {
        Ok(self.call("GET", "/moderation/shield_mode", &self.own(), None)?["data"][0]["is_active"] == true)
    }

    pub fn shield(&self, on: bool) -> Result<(), ApiError> {
        self.call("PUT", "/moderation/shield_mode", &self.own(), Some(&json!({ "is_active": on }))).map(drop)
    }

    /// Title and category of the channel.
    pub fn info(&self) -> Result<(String, String), ApiError> {
        let v = self.call("GET", "/channels", &[("broadcaster_id", &self.id)], None)?;
        let text = |k: &str| v["data"][0][k].as_str().unwrap_or("").to_string();
        Ok((text("title"), text("game_name")))
    }

    /// Ask for the channel's chat (required) and incoming raids on a WebSocket session.
    pub fn subscribe(&self, session_id: &str) -> Result<(), ApiError> {
        self.session.subscribe(session_id, "channel.chat.message", "1", json!({ "broadcaster_user_id": self.id, "user_id": self.bot.id }))?;
        if let Err(e) = self.session.subscribe(session_id, "channel.raid", "1", json!({ "to_broadcaster_user_id": self.id })) {
            tracing::warn!("raids will not be recognised: {e}");
        }
        for kind in ["stream.online", "stream.offline"] {
            if let Err(e) = self.session.subscribe(session_id, kind, "1", json!({ "broadcaster_user_id": self.id })) {
                tracing::warn!("streams will not be announced: {e}");
            }
        }
        Ok(())
    }
}

/// A `channel.chat.message` event; `None` when it was written in another channel of a shared chat.
pub fn message(event: &Value) -> Option<Message> {
    let text = |k: &str| event[k].as_str().map(str::to_string);
    let source = event["source_broadcaster_user_id"].as_str();
    if source.is_some_and(|s| Some(s) != event["broadcaster_user_id"].as_str()) {
        return None;
    }
    let badge = |name: &str| event["badges"].as_array().into_iter().flatten().any(|b| b["set_id"] == name);
    let fragments = event["message"]["fragments"].as_array().map(Vec::as_slice).unwrap_or_default();
    let full = event["message"]["text"].as_str()?.to_string();
    let plain = match fragments {
        [] => full.clone(),
        f => f.iter().filter(|f| f["type"] == "text").filter_map(|f| f["text"].as_str()).collect(),
    };
    let user_id = text("chatter_user_id")?;
    Some(Message {
        id: text("message_id")?,
        login: text("chatter_user_login")?,
        broadcaster: event["broadcaster_user_id"].as_str() == Some(&user_id),
        moderator: badge("moderator") || badge("lead_moderator"),
        vip: badge("vip"),
        subscriber: badge("subscriber") || badge("founder"),
        emotes: fragments.iter().filter(|f| f["type"] == "emote").count(),
        user_id,
        text: full,
        plain,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_chat_event() {
        let event = json!({
            "broadcaster_user_id": "1", "chatter_user_id": "2", "chatter_user_login": "ann", "message_id": "m",
            "message": { "text": "HOLA Kappa", "fragments": [{ "type": "text", "text": "HOLA " }, { "type": "emote", "text": "Kappa" }] },
            "badges": [{ "set_id": "vip", "id": "1" }], "source_broadcaster_user_id": null
        });
        let m = message(&event).unwrap();
        assert_eq!((m.plain.as_str(), m.emotes, m.vip, m.broadcaster), ("HOLA ", 1, true, false));
        let mut shared = event.clone();
        shared["source_broadcaster_user_id"] = json!("9");
        assert!(message(&shared).is_none());
    }
}
