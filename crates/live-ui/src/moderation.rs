//! Menus of the chat panel for moderating the user's own channel.

use crate::menu::{self, Entry, item};
use gpui_kit::{App, SharedString, Window};
use live_engine::{ChatMessage, Engine, twitch::{Action, Moderation}};
use std::{rc::Rc, sync::Arc};

/// Sent to the viewer who is warned, so in the language of the channel.
const WARNINGS: [&str; 3] = ["Sin spam, por favor", "Respeta a los dem\u{e1}s", "Sigue las reglas del chat"];

fn run(engine: &Arc<Engine>, action: Action) -> menu::Action {
    let engine = engine.clone();
    Rc::new(move |_: &mut Window, _: &mut App| engine.twitch().moderate(action.clone()))
}

fn act(label: impl Into<SharedString>, engine: &Arc<Engine>, action: Action) -> Entry {
    Entry::Item(label.into(), run(engine, action))
}

/// An entry that asks once more, on the same row, before doing it.
fn confirm(label: impl Into<SharedString>, sure: impl Into<SharedString>, engine: &Arc<Engine>, action: Action) -> Entry {
    Entry::Confirm { label: label.into(), sure: sure.into(), action: run(engine, action) }
}

/// What can be done about one message and its author.
pub fn message_entries(engine: &Arc<Engine>, m: &ChatMessage) -> Vec<Entry> {
    let (name, id) = (&m.user, &m.user_id);
    let mut entries = vec![Entry::Header(name.clone().into()), Entry::Separator];
    if m.origin.is_some() {
        entries.push(Entry::Header("Moderating in your channel".into()));
    }
    if !m.message_id.is_empty() && !m.deleted {
        entries.push(act("Delete message", engine, Action::DeleteMessage { message_id: m.message_id.clone() }));
    }
    let timeouts = [("1m", 60), ("10m", 600), ("1h", 3600), ("24h", 86_400)];
    entries.push(Entry::Row(
        "Time out".into(),
        timeouts.into_iter().map(|(label, seconds)| (label.into(), run(engine, Action::Ban { user_id: id.clone(), seconds: Some(seconds) }))).collect(),
    ));
    entries.push(confirm("Ban", format!("Click again to ban {name}"), engine, Action::Ban { user_id: id.clone(), seconds: None }));
    let warned = (engine.clone(), name.clone(), id.clone());
    entries.push(item("Warn\u{2026}", move |_, cx| {
        let (engine, name, id) = &warned;
        let mut list = vec![Entry::Header(format!("Warn {name}").into()), Entry::Separator];
        list.extend(WARNINGS.iter().map(|reason| act(*reason, engine, Action::Warn { user_id: id.clone(), reason: reason.to_string() })));
        menu::follow(list, cx);
    }));
    entries.push(Entry::Separator);
    entries.push(if m.moderator {
        confirm("Remove moderator", "Click again to remove", engine, Action::Moderator { user_id: id.clone(), add: false })
    } else {
        confirm("Make moderator", "Click again to confirm", engine, Action::Moderator { user_id: id.clone(), add: true })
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
    entries.push(confirm("Clear chat", "Click again to clear", engine, Action::ClearChat));
    if let Some(banned) = state.banned.clone() {
        let engine = engine.clone();
        entries.push(Entry::Separator);
        entries.push(item(format!("Banned and timed out ({})\u{2026}", banned.len()), move |_, cx| {
            let mut list: Vec<Entry> = banned
                .iter()
                .map(|b| {
                    let label = if b.timed_out { format!("End {}'s timeout", b.name) } else { format!("Unban {}", b.name) };
                    act(label, &engine, Action::Unban { user_id: b.user_id.clone() })
                })
                .collect();
            if list.is_empty() {
                list.push(Entry::Header("Nobody is banned".into()));
            }
            menu::follow(list, cx);
        }));
    }
    entries
}
