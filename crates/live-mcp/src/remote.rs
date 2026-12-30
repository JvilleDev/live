//! What `/ws` shows, taken from the running engine.

use crate::ws::{self, Session, Source};
use live_engine::{ChatMessage, Engine, PcSampler, PreviewFrame, ProgramWatch, twitch::{Action, Login}};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct EngineSource(pub Arc<Engine>);

impl Source for EngineSource {
    fn session(&self) -> Box<dyn Session> {
        let seen_moderation = self.0.twitch().state().moderated.map_or(0, |m| m.0);
        let seen_sent = self.0.twitch().state().chat_sent.map_or(0, |m| m.0);
        let seen_youtube = self.0.accounts().state(live_engine::Service::Youtube).said.map_or(0, |s| s.0);
        Box::new(EngineSession { engine: self.0.clone(), watch: self.0.watch_program(), seen: 0, seen_edit: 0, pc: PcSampler::default(), seen_moderation, seen_sent, seen_youtube, sent_channel: None })
    }
}

struct EngineSession {
    engine: Arc<Engine>,
    watch: ProgramWatch,
    seen: u64,
    seen_edit: u64,
    pc: PcSampler,
    seen_moderation: u64,
    seen_sent: u64,
    seen_youtube: u64,
    sent_channel: Option<Value>,
}

impl Session for EngineSession {
    fn preview(&mut self, fps: u32, edit: bool, height: Option<u32>) {
        self.watch.set(fps, edit, height);
    }

    fn frame(&mut self) -> Option<Arc<PreviewFrame>> {
        let frame = self.watch.newer(self.seen)?;
        self.seen = frame.seq;
        Some(frame)
    }

    fn edit_frame(&mut self) -> Option<Arc<PreviewFrame>> {
        let frame = self.watch.newer_edit(self.seen_edit)?;
        self.seen_edit = frame.seq;
        Some(frame)
    }

    fn stats(&mut self) -> Value {
        let snapshot = self.engine.snapshot();
        let twitch = self.engine.twitch().state().channel.as_ref().and_then(|c| c.viewers);
        let viewers = live_engine::audience(twitch, snapshot.tiktok_viewers);
        let mut message = ws::stats_message(&self.pc.sample(), &snapshot.metrics, viewers);
        // Apart too, to say where the audience is.
        message["stream"]["twitch_viewers"] = twitch.into();
        message["stream"]["tiktok_viewers"] = snapshot.tiktok_viewers.into();
        message
    }

    fn audio(&mut self) -> Value {
        let snapshot = self.engine.snapshot();
        let mut message = ws::audio_message(&snapshot.audio);
        if snapshot.talking_muted {
            message["talking_muted"] = true.into();
        }
        message
    }

    fn chat(&mut self) -> (bool, Arc<Vec<ChatMessage>>) {
        let snapshot = self.engine.snapshot();
        (snapshot.chat_connected || snapshot.chat_sources.iter().any(|s| s.connected), snapshot.chat)
    }

    fn can_moderate(&mut self) -> bool {
        self.engine.twitch().state().moderation.is_some() && self.can_send()
    }

    fn channel(&mut self) -> Option<Value> {
        if !self.can_moderate() {
            self.sent_channel = None;
            return None;
        }
        let message = ws::channel_message(&self.engine.twitch().state().moderation?);
        if self.sent_channel.as_ref() == Some(&message) {
            return None;
        }
        self.sent_channel = Some(message.clone());
        Some(message)
    }

    fn moderate(&mut self, action: Action) {
        self.engine.twitch().moderate(action);
    }

    fn can_send(&mut self) -> bool {
        let channel = self.engine.snapshot().chat_channel;
        matches!(&self.engine.twitch().state().login, Login::SignedIn(u) if Some(&u.login) == channel.as_ref())
    }

    fn targets(&mut self) -> Vec<(&'static str, Option<&'static str>)> {
        self.engine.chat_targets().into_iter().map(|t| (t.platform, t.blocked)).collect()
    }

    fn send_chat(&mut self, platform: &str, text: &str) -> Result<(), String> {
        self.engine.say(platform, text)
    }

    fn chat_sent(&mut self) -> Option<Value> {
        let twitch = self.engine.twitch().state().chat_sent.filter(|s| s.0 > self.seen_sent);
        let result = match twitch {
            Some((number, result)) => {
                self.seen_sent = number;
                result
            }
            None => {
                let (number, result) = self.engine.accounts().state(live_engine::Service::Youtube).said.filter(|s| s.0 > self.seen_youtube)?;
                self.seen_youtube = number;
                result
            }
        };
        Some(match result {
            Ok(()) => json!({ "type": "chat_sent", "ok": true }),
            Err(text) => json!({ "type": "chat_sent", "ok": false, "text": text }),
        })
    }

    fn outcome(&mut self) -> Option<Value> {
        let (number, result) = self.engine.twitch().state().moderated?;
        if number <= self.seen_moderation {
            return None;
        }
        self.seen_moderation = number;
        let (ok, text) = match result {
            Ok(text) => (true, text),
            Err(text) => (false, text),
        };
        Some(json!({ "type": "moderation", "ok": ok, "text": text }))
    }
}
