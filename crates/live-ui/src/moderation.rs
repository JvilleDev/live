//! Menus of the chat panel for moderating the user's own channel.

use crate::menu::{self, Entry, item};
use gpui_kit::{App, Window};
use live_engine::{ChatMessage, Engine, twitch::{Action, Moderation}};
use std::sync::Arc;

/// Sent to the viewer who is warned, so in the language of the channel.
const WARNINGS: [&str; 3] = ["Sin spam, por favor", "Respeta a los dem\u{e1}s", "Sigue las reglas del chat"];

fn act(label: impl Into<gpui_kit::SharedString>, engine: &Arc<Engine>, action: Action) -> Entry {
    let engine = engine.clone();
    item(label, move |_, _| engine.twitch().moderate(action.clone()))
}

/// Another menu in place of the one just used.
fn next(entries: Vec<Entry>, window: &mut Window, cx: &mut App) {
    menu::open(window.mouse_position(), entries, cx);
}

/// An entry that asks once more before doing it.
fn confirm(label: String, question: String, engine: &Arc<Engine>, action: Action) -> Entry {
    let engine = engine.clone();
    item(label, move |window, cx| next(vec![act(question.clone(), &engine, action.clone()), Entry::Separator, item("Cancel", |_, _| {})], window, cx))
}

/// What can be done about one message and its author.
pub fn message_entries(engine: &Arc<Engine>, m: &ChatMessage) -> Vec<Entry> {
    let (name, id) = (&m.user, &m.user_id);
    let mut entries = Vec::new();
    if !m.message_id.is_empty() {
        entries.push(act("Delete message", engine, Action::DeleteMessage { message_id: m.message_id.clone() }));
        entries.push(Entry::Separator);
    }
    for (label, seconds) in [("1 minute", 60), ("10 minutes", 600), ("1 hour", 3600), ("24 hours", 86_400)] {
        entries.push(act(format!("Time out for {label}"), engine, Action::Ban { user_id: id.clone(), seconds: Some(seconds) }));
    }
    entries.push(confirm(format!("Ban {name}\u{2026}"), format!("Yes, ban {name}"), engine, Action::Ban { user_id: id.clone(), seconds: None }));
    let warned = (engine.clone(), id.clone());
    entries.push(item("Warn\u{2026}", move |window, cx| {
        let list = WARNINGS.iter().map(|reason| act(*reason, &warned.0, Action::Warn { user_id: warned.1.clone(), reason: reason.to_string() })).collect();
        next(list, window, cx);
    }));
    entries.push(Entry::Separator);
    entries.push(if m.moderator {
        confirm("Remove moderator\u{2026}".into(), format!("Yes, remove {name} as moderator"), engine, Action::Moderator { user_id: id.clone(), add: false })
    } else {
        confirm("Make moderator\u{2026}".into(), format!("Yes, make {name} a moderator"), engine, Action::Moderator { user_id: id.clone(), add: true })
    });
    entries.push(act(if m.vip { "Remove VIP" } else { "Add VIP" }, engine, Action::Vip { user_id: id.clone(), add: !m.vip }));
    entries.push(act("Shoutout", engine, Action::Shoutout { user_id: id.clone() }));
    entries
}

/// What can be done about the whole chat.
pub fn channel_entries(engine: &Arc<Engine>, state: &Moderation) -> Vec<Entry> {
    let mut entries = Vec::new();
    if let Some(m) = &state.modes {
        let toggle = |on: bool, what: &str, action: Action| act(format!("Turn {} {what}", if on { "off" } else { "on" }), engine, action);
        entries.push(toggle(m.slow, "slow mode (30 s)", Action::SlowMode((!m.slow).then_some(30))));
        entries.push(toggle(m.followers_only, "followers only (10 min)", Action::FollowersOnly((!m.followers_only).then_some(10))));
        entries.push(toggle(m.subscribers_only, "subscribers only", Action::SubscribersOnly(!m.subscribers_only)));
        entries.push(toggle(m.emotes_only, "emotes only", Action::EmotesOnly(!m.emotes_only)));
        entries.push(toggle(m.unique, "unique messages only", Action::UniqueChat(!m.unique)));
        entries.push(Entry::Separator);
    }
    if let Some(on) = state.shield {
        entries.push(act(if on { "Turn off Shield Mode" } else { "Turn on Shield Mode" }, engine, Action::Shield(!on)));
    }
    entries.push(confirm("Clear chat\u{2026}".into(), "Yes, clear the chat".into(), engine, Action::ClearChat));
    if let Some(banned) = state.banned.clone() {
        let engine = engine.clone();
        entries.push(Entry::Separator);
        entries.push(item(format!("Banned and timed out ({})\u{2026}", banned.len()), move |window, cx| {
            let mut list: Vec<Entry> = banned
                .iter()
                .map(|b| {
                    let label = if b.timed_out { format!("End {}'s timeout", b.name) } else { format!("Unban {}", b.name) };
                    act(label, &engine, Action::Unban { user_id: b.user_id.clone() })
                })
                .collect();
            if list.is_empty() {
                list.push(item("Nobody is banned", |_, _| {}));
            }
            next(list, window, cx);
        }));
    }
    entries
}
