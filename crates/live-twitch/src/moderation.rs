//! Moderation of the signed-in account's own channel (Helix).

use crate::api::{Error, Session, User};
use serde_json::{Value, json};

/// What the sign-in must have granted for every action here to work.
pub(crate) const SCOPES: [&str; 8] = [
    "moderator:manage:banned_users",
    "moderator:manage:chat_messages",
    "moderator:manage:warnings",
    "moderator:manage:chat_settings",
    "moderator:manage:shield_mode",
    "moderator:manage:shoutouts",
    "channel:manage:moderators",
    "channel:manage:vips",
];

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    DeleteMessage { message_id: String },
    ClearChat,
    /// Without `seconds` it is a ban.
    Ban { user_id: String, seconds: Option<u32> },
    Unban { user_id: String },
    Warn { user_id: String, reason: String },
    Moderator { user_id: String, add: bool },
    Vip { user_id: String, add: bool },
    Shoutout { user_id: String },
    /// Seconds between messages; `None` turns it off.
    SlowMode(Option<u32>),
    /// Minutes someone must have followed; `None` turns it off.
    FollowersOnly(Option<u32>),
    SubscribersOnly(bool),
    EmotesOnly(bool),
    UniqueChat(bool),
    Shield(bool),
}

impl Action {
    /// What to tell the user once Twitch has accepted it.
    pub(crate) fn done(&self) -> &'static str {
        match self {
            Self::DeleteMessage { .. } => "Message deleted",
            Self::ClearChat => "Chat cleared",
            Self::Ban { seconds: Some(_), .. } => "User timed out",
            Self::Ban { .. } => "User banned",
            Self::Unban { .. } => "Ban lifted",
            Self::Warn { .. } => "Warning sent",
            Self::Moderator { add: true, .. } => "Moderator added",
            Self::Moderator { .. } => "Moderator removed",
            Self::Vip { add: true, .. } => "VIP added",
            Self::Vip { .. } => "VIP removed",
            Self::Shoutout { .. } => "Shoutout sent",
            _ => "Chat settings changed",
        }
    }
}

/// A user who cannot write: banned, or timed out.
#[derive(Debug, Clone, PartialEq)]
pub struct Banned {
    pub user_id: String,
    pub name: String,
    pub timed_out: bool,
}

/// How the chat is restricted right now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatModes {
    pub slow: bool,
    pub followers_only: bool,
    pub subscribers_only: bool,
    pub emotes_only: bool,
    pub unique: bool,
}

/// `None` where Twitch has not answered.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Moderation {
    pub modes: Option<ChatModes>,
    pub shield: Option<bool>,
    pub banned: Option<Vec<Banned>>,
}

impl Session {
    pub(crate) fn moderate(&self, user: &User, action: &Action) -> Result<(), Error> {
        let me = user.id.as_str();
        let own = [("broadcaster_id", me), ("moderator_id", me)];
        let settings = |body: Value| self.helix("PATCH", "/chat/settings", &own, Some(&body));
        let role = |path: &str, id: &str, add: bool| self.helix(if add { "POST" } else { "DELETE" }, path, &[("broadcaster_id", me), ("user_id", id)], None);
        match action {
            Action::DeleteMessage { message_id } => self.helix("DELETE", "/moderation/chat", &[own[0], own[1], ("message_id", message_id)], None),
            Action::ClearChat => self.helix("DELETE", "/moderation/chat", &own, None),
            Action::Ban { user_id, seconds } => {
                let mut data = json!({ "user_id": user_id });
                if let Some(s) = seconds {
                    data["duration"] = json!(s);
                }
                self.helix("POST", "/moderation/bans", &own, Some(&json!({ "data": data })))
            }
            Action::Unban { user_id } => self.helix("DELETE", "/moderation/bans", &[own[0], own[1], ("user_id", user_id)], None),
            Action::Warn { user_id, reason } => self.helix("POST", "/moderation/warnings", &own, Some(&json!({ "data": { "user_id": user_id, "reason": reason } }))),
            Action::Moderator { user_id, add } => role("/moderation/moderators", user_id, *add),
            Action::Vip { user_id, add } => role("/channels/vips", user_id, *add),
            Action::Shoutout { user_id } => self.helix("POST", "/chat/shoutouts", &[("from_broadcaster_id", me), ("to_broadcaster_id", user_id), ("moderator_id", me)], None),
            Action::SlowMode(Some(s)) => settings(json!({ "slow_mode": true, "slow_mode_wait_time": s })),
            Action::SlowMode(None) => settings(json!({ "slow_mode": false })),
            Action::FollowersOnly(Some(m)) => settings(json!({ "follower_mode": true, "follower_mode_duration": m })),
            Action::FollowersOnly(None) => settings(json!({ "follower_mode": false })),
            Action::SubscribersOnly(on) => settings(json!({ "subscriber_mode": on })),
            Action::EmotesOnly(on) => settings(json!({ "emote_mode": on })),
            Action::UniqueChat(on) => settings(json!({ "unique_chat_mode": on })),
            Action::Shield(on) => self.helix("PUT", "/moderation/shield_mode", &own, Some(&json!({ "is_active": on }))),
        }
        .map(|_| ())
    }

    pub(crate) fn moderation(&self, user: &User) -> Moderation {
        let me = user.id.as_str();
        let own = [("broadcaster_id", me), ("moderator_id", me)];
        let modes = self.helix("GET", "/chat/settings", &own, None).ok().map(|v| {
            let on = |k: &str| v["data"][0][k].as_bool() == Some(true);
            ChatModes { slow: on("slow_mode"), followers_only: on("follower_mode"), subscribers_only: on("subscriber_mode"), emotes_only: on("emote_mode"), unique: on("unique_chat_mode") }
        });
        let shield = self.helix("GET", "/moderation/shield_mode", &own, None).ok().and_then(|v| v["data"][0]["is_active"].as_bool());
        let banned = self.helix("GET", "/moderation/banned", &[("broadcaster_id", me), ("first", "100")], None).ok().map(|v| banned(&v));
        Moderation { modes, shield, banned }
    }
}

fn banned(v: &Value) -> Vec<Banned> {
    let list = v["data"].as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .filter_map(|u| {
            Some(Banned {
                user_id: u["user_id"].as_str()?.into(),
                name: u["user_name"].as_str()?.into(),
                // A permanent ban has no end.
                timed_out: u["expires_at"].as_str().is_some_and(|e| !e.is_empty()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_bans_from_timeouts() {
        let list = banned(&json!({ "data": [{ "user_id": "1", "user_name": "Ann", "expires_at": "" }, { "user_id": "2", "user_name": "Bob", "expires_at": "2030-01-01T00:00:00Z" }] }));
        assert_eq!(list.iter().map(|b| b.timed_out).collect::<Vec<_>>(), [false, true]);
    }
}
