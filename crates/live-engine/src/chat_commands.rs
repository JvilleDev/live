//! Automatic answers in the chat: a viewer writes `!name` and the connected account replies.

use crate::studio::Studio;
use live_stream::ChatMessage;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// The same command is not answered again sooner, so that it cannot be used to flood the chat.
const COOLDOWN: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatCommand {
    /// Lowercase, without the `!`.
    pub name: String,
    pub reply: String,
}

impl Studio {
    /// Add a command, or change the reply of the one with that name.
    pub fn set_chat_command(&mut self, name: &str, reply: &str) -> Result<(), String> {
        let name = name.trim().trim_start_matches('!').to_lowercase();
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return Err("a command is one word of letters and digits, like discord".into());
        }
        let reply = reply.trim();
        if reply.is_empty() || reply.chars().count() > 500 {
            return Err("the reply must have 1 to 500 characters".into());
        }
        // Twitch would take `/` and `.` as its own commands, and `!` could answer itself.
        if reply.starts_with(['!', '/', '.']) {
            return Err("the reply cannot start with !, / or .".into());
        }
        let command = ChatCommand { name, reply: reply.to_string() };
        match self.chat_commands.iter_mut().find(|c| c.name == command.name) {
            Some(old) => *old = command,
            None => self.chat_commands.push(command),
        }
        Ok(())
    }

    pub fn remove_chat_command(&mut self, name: &str) {
        self.chat_commands.retain(|c| c.name != name);
    }
}

#[derive(Default)]
pub(crate) struct Responder {
    /// The last line looked at.
    seen: u64,
    answered: HashMap<String, Instant>,
}

impl Responder {
    /// The replies to the lines not looked at before. With `answer` off they are only marked as
    /// looked at.
    pub fn replies(&mut self, commands: &[ChatCommand], lines: &[ChatMessage], answer: bool, now: Instant) -> Vec<String> {
        let mut out = Vec::new();
        for line in lines {
            if line.id <= self.seen {
                continue;
            }
            self.seen = line.id;
            if !answer || line.origin.is_some() || line.bot || line.deleted {
                continue;
            }
            let Some(word) = line.text.split_whitespace().next().and_then(|w| w.strip_prefix('!')) else { continue };
            let word = word.to_lowercase();
            let Some(command) = commands.iter().find(|c| c.name == word) else { continue };
            if self.answered.get(&word).is_some_and(|at| now.duration_since(*at) < COOLDOWN) {
                continue;
            }
            self.answered.insert(word, now);
            // Whoever asked from another platform reads the answer in this one, so it says whom
            // it is for.
            out.push(match line.source {
                Some(platform) if platform != "Twitch" => format!("({platform}, {}) {}", line.user, command.reply).chars().take(500).collect(),
                _ => command.reply.clone(),
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_platform_is_named_in_the_answer() {
        let mut studio = Studio::default();
        studio.set_chat_command("discord", "discord.gg/live").unwrap();
        let line = ChatMessage { id: 1, user: "Ana".into(), source: Some("TikTok"), text: "!discord".into(), ..Default::default() };
        assert_eq!(Responder::default().replies(&studio.chat_commands, &[line], true, Instant::now()), ["(TikTok, Ana) discord.gg/live"]);
    }

    #[test]
    fn answers_each_command_once_in_a_while() {
        let mut studio = Studio::default();
        assert!(studio.set_chat_command("!Discord", "/ban someone").is_err());
        studio.set_chat_command("!Discord", "discord.gg/live").unwrap();
        let line = |id, text: &str| ChatMessage { id, text: text.into(), ..Default::default() };
        let mut responder = Responder::default();
        let now = Instant::now();
        let remote = ChatMessage { origin: Some("42".into()), ..line(1, "!discord") };
        assert!(Responder::default().replies(&studio.chat_commands, &[remote], true, now).is_empty());
        let lines = [line(1, "!discord"), line(2, "!DISCORD please"), line(3, "where is the !discord")];
        assert_eq!(responder.replies(&studio.chat_commands, &lines, true, now), ["discord.gg/live"]);
        assert!(responder.replies(&studio.chat_commands, &lines, true, now + COOLDOWN).is_empty());
        assert_eq!(responder.replies(&studio.chat_commands, &[line(4, "!discord")], true, now + COOLDOWN).len(), 1);
    }
}
