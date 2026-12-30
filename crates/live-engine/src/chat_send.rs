//! Where the streamer can write, and writing there.

use crate::{Engine, Service, StreamState, platforms::Link, tiktok::TikTokLink};
use live_twitch::Login;

/// One chat the streamer may pick to write in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTarget {
    /// "Twitch", "YouTube" or "TikTok".
    pub platform: &'static str,
    /// Why nothing can be written there now; `None` when it can.
    pub blocked: Option<&'static str>,
}

impl Engine {
    /// The chats to choose from: Twitch always, the others once their account is connected.
    pub fn chat_targets(&self) -> Vec<ChatTarget> {
        let snapshot = self.snapshot();
        let own = matches!(&self.twitch().state().login, Login::SignedIn(u) if Some(&u.login) == snapshot.chat_channel.as_ref());
        let mut targets = vec![ChatTarget { platform: "Twitch", blocked: (!own).then_some("Connect this channel's Twitch account on the PC to chat") }];
        if matches!(self.accounts().state(Service::Youtube).link, Link::Connected { .. }) {
            targets.push(ChatTarget { platform: "YouTube", blocked: None });
        }
        if self.tiktok().state().link == TikTokLink::Connected {
            let why = if snapshot.stream == StreamState::Live { "Live cannot write on TikTok yet" } else { "TikTok chat only works while you are live" };
            targets.push(ChatTarget { platform: "TikTok", blocked: Some(why) });
        }
        targets
    }

    /// Write `text` in the chat of `platform`. An error here means it was not sent; one that
    /// comes later is left in the platform's account.
    pub fn say(&self, platform: &str, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(());
        }
        let target = self.chat_targets().into_iter().find(|t| t.platform == platform).ok_or_else(|| format!("{platform} is not connected"))?;
        if let Some(why) = target.blocked {
            return Err(why.into());
        }
        match target.platform {
            "YouTube" => self.accounts().youtube_say(text),
            _ => self.twitch().send_chat(text),
        }
        Ok(())
    }
}
