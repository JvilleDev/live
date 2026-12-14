//! The "we are live" announcement: when to make it and what it says.

use crate::{config, engine::Memory};
use serde_json::{Value, json};

/// Chat messages longer than this are refused.
const CHAT_LIMIT: usize = 500;
const DISCORD_LIMIT: usize = 2000;

/// Should this stream be announced? A repeated event, or coming back shortly after a cut, is not.
pub fn started(memory: &mut Memory, settings: &config::Stream, id: &str, now: u64) -> bool {
    if memory.stream_id == id {
        return false;
    }
    memory.stream_id = id.to_string();
    memory.stream_ended == 0 || now.saturating_sub(memory.stream_ended) >= settings.restart_minutes * 60
}

pub struct Info<'a> {
    pub channel: &'a str,
    pub title: &'a str,
    pub category: &'a str,
    pub started: u64,
}

fn fill(template: &str, info: &Info, time: &str) -> String {
    let or = |value: &str, fallback: &str| if value.is_empty() { fallback.to_string() } else { value.to_string() };
    // The title goes last, so that a brace in it is not taken as a placeholder.
    template
        .replace("{channel}", info.channel)
        .replace("{CHANNEL}", &info.channel.to_uppercase())
        .replace("{url}", &format!("https://twitch.tv/{}", info.channel))
        .replace("{time}", time)
        .replace("{category}", &or(info.category, "sin categoría"))
        .replace("{title}", &or(info.title, "sin título"))
}

/// The phrases for the hour it is at the streamer's `offset` from UTC.
fn phrases(settings: &config::Stream, unix: u64) -> &[String] {
    let minutes = (unix as i64 / 60 + (settings.utc_offset_hours * 60.0) as i64).rem_euclid(24 * 60);
    match minutes / 60 {
        5..12 => &settings.morning,
        12..19 => &settings.afternoon,
        _ => &settings.night,
    }
}

/// The chat messages, in order. `pick` is any number, to choose the greeting.
pub fn chat(settings: &config::Stream, info: &Info, pick: u64) -> Vec<String> {
    let list = phrases(settings, info.started);
    let greeting = list.get((pick % list.len().max(1) as u64) as usize).map_or("", String::as_str);
    settings
        .chat
        .lines()
        // The greeting goes in first; the title, inside `fill`, is never expanded again.
        .map(|line| fill(&line.replace("{greeting}", greeting), info, ""))
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().take(CHAT_LIMIT).collect())
        .collect()
}

/// The body for the webhook. Discord shows `{time}` in each reader's own time zone.
pub fn discord(settings: &config::Stream, info: &Info) -> Option<Value> {
    let mention = settings.mention.trim();
    let text = fill(&settings.discord, info, &format!("<t:{}:t>", info.started));
    if text.trim().is_empty() {
        return None;
    }
    let content = if mention.is_empty() { text } else { format!("{mention} {text}") };
    // Only the configured mention may ping anyone, whatever the title says.
    let role = mention.strip_prefix("<@&").and_then(|m| m.strip_suffix('>'));
    let allowed = match (mention, role) {
        ("@everyone" | "@here", _) => json!({ "parse": ["everyone"] }),
        (_, Some(id)) => json!({ "parse": [], "roles": [id] }),
        _ => json!({ "parse": [] }),
    };
    let content = if matches!(mention, "@everyone" | "@here") {
        // "everyone" covers the whole message: break any other one, such as one in the title.
        let rest = content[mention.len()..].replace('@', "@\u{200b}");
        format!("{mention}{rest}")
    } else {
        content
    };
    Some(json!({ "content": content.chars().take(DISCORD_LIMIT).collect::<String>(), "allowed_mentions": allowed }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info<'a>(title: &'a str) -> Info<'a> {
        // 2026-12-14 14:05 UTC
        Info { channel: "ann", title, category: "Valorant", started: 1_797_257_100 }
    }

    #[test]
    fn a_cut_is_not_announced_twice() {
        let (mut m, s) = (Memory::default(), config::Stream::default());
        assert!(started(&mut m, &s, "1", 1000));
        assert!(!started(&mut m, &s, "1", 1001));
        m.stream_ended = 2000;
        assert!(!started(&mut m, &s, "2", 2000 + 60));
        m.stream_ended = 3000;
        assert!(started(&mut m, &s, "3", 3000 + 3600));
    }

    #[test]
    fn greets_by_time_of_day_with_title_and_category() {
        let s = config::Stream::default();
        // 09:05 for the streamer.
        let lines = chat(&s, &info("Rankeds {greeting}"), 1);
        assert_eq!(lines, [
            "🔴 ANN ESTÁ EN DIRECTO",
            "Jelou, madrugadores. Se prendió esta vuelta. 🫡",
            "🎮 Rankeds {greeting}",
            "📂 Valorant",
            "🔗 https://twitch.tv/ann",
        ]);
        for (hours, greeting) in [(6, "Wenas, wenas"), (12, "Wenas, gente"), (18, "Wenas, gente")] {
            let later = Info { started: info("").started + hours * 3600, ..info("x") };
            let pick = if hours == 6 { 1 } else { 2 };
            assert!(chat(&s, &later, pick)[1].starts_with(greeting), "{hours}");
        }
        assert!(chat(&s, &info(""), u64::MAX)[2].contains("sin título"));
        let body = discord(&s, &info("hola")).unwrap();
        assert!(body["content"].as_str().unwrap().contains("<t:1797257100:t>"));
        assert!(body["content"].as_str().unwrap().contains("https://twitch.tv/ann"));
        let off = config::Stream { chat: String::new(), ..s };
        assert!(chat(&off, &info("x"), 0).is_empty());
    }

    #[test]
    fn only_the_configured_mention_pings() {
        let s = config::Stream { mention: "@everyone".into(), ..Default::default() };
        let content = discord(&s, &info("@here gratis")).unwrap()["content"].as_str().unwrap().to_string();
        assert!(content.starts_with("@everyone "));
        assert!(!content.contains("@here "));
        let none = discord(&config::Stream::default(), &info("@everyone")).unwrap();
        assert_eq!(none["allowed_mentions"], json!({ "parse": [] }));
    }
}
