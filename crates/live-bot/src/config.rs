//! Rules, read from `config.toml` and reloaded when the file changes.

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Login of the channel to moderate. The `CHANNEL` variable wins over this.
    pub channel: String,
    pub allowed_domains: Vec<String>,
    pub banned_phrases: Vec<String>,
    pub links: bool,
    /// Remove the built-in list of attacks on people.
    pub block_slurs: bool,
    /// Remove plain swearing too. `!groserias on` does the same from the chat.
    pub block_profanity: bool,
    /// Messages allowed in `flood_seconds`; subscribers get half as many more.
    pub flood_messages: usize,
    pub flood_seconds: u64,
    /// The same for a quick burst.
    pub burst_messages: usize,
    pub burst_seconds: u64,
    /// Longer messages from non-subscribers are removed; 0 allows any length.
    pub max_chars: usize,
    /// One word this many times in a message is still fine.
    pub max_word_repeats: usize,
    /// Tell viewers in the chat why their message was removed.
    pub notices: bool,
    /// The same message this many times within a minute.
    pub repeat_limit: usize,
    /// Share of capital letters (0 to 1) in a long message.
    pub caps_ratio: f32,
    pub symbol_ratio: f32,
    pub max_emotes: usize,
    /// Days until a strike is forgotten.
    pub strike_days: u64,
    /// Seconds of the second and third offence; the fourth is a ban.
    pub timeout_first: u32,
    pub timeout_second: u32,
    pub raid: Raid,
    pub stream: Stream,
}

/// The announcement made when the channel goes live. An empty text turns it off.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Stream {
    /// The chat announcement, one message per line. `{greeting}`, `{title}`, `{category}`,
    /// `{channel}`, `{CHANNEL}` and `{url}` are filled in, here and in `discord`.
    pub chat: String,
    /// One of these, picked at random, is the `{greeting}`.
    pub morning: Vec<String>,
    pub afternoon: Vec<String>,
    pub night: Vec<String>,
    /// Also knows `{time}`.
    pub discord: String,
    /// `@everyone`, `@here` or `<@&role id>` in front of the Discord message.
    pub mention: String,
    /// To tell morning, afternoon and night.
    pub utc_offset_hours: f32,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            chat: "🔴 {greeting} · {category}: {title}".into(),
            morning: [
                "Gud mornin, genteee. Ya prendimos stream. ¿Quién anda despierto a estas horas?",
                "Jelou, madrugadores. Se prendió esta vuelta.",
                "Gud mornin, gud mornin. Vengan que ya estamos on.",
            ]
            .map(String::from)
            .into(),
            afternoon: [
                "Jelou, peopleee. Ya prendimos stream, caigan.",
                "Wenas, wenas. Se prendió esta mkada.",
                "Gud afternoon, gente. Hora de hacer el ridículo en directo.",
            ]
            .map(String::from)
            .into(),
            night: [
                "Gud nait, genteee. ¿Quién se apunta al desvelo?",
                "Jelou, criaturas nocturnas. Ya estamos on.",
                "Wenas, gente. Dormir está sobrevalorado, caigan al stream.",
            ]
            .map(String::from)
            .into(),
            discord: "🔴 **{channel} está en directo** desde las {time}\n**{title}**\nJugando: {category}\n{url}".into(),
            mention: String::new(),
            utc_offset_hours: -5.0,
        }
    }
}

/// What to do when many newcomers post nearly the same thing.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Raid {
    pub enabled: bool,
    pub accounts: usize,
    pub seconds: u64,
    /// Quiet minutes before the protection is lifted.
    pub lift_after_minutes: u64,
    pub shield_mode: bool,
    /// 0 leaves it alone.
    pub slow_mode_seconds: u32,
    /// Minutes of following required; 0 leaves it alone.
    pub followers_only_minutes: u32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            channel: String::new(),
            allowed_domains: ["twitch.tv", "youtube.com", "youtu.be"].map(String::from).into(),
            banned_phrases: Vec::new(),
            links: true,
            block_slurs: true,
            block_profanity: false,
            burst_messages: 4,
            burst_seconds: 6,
            max_chars: 400,
            max_word_repeats: 6,
            notices: true,
            flood_messages: 6,
            flood_seconds: 10,
            repeat_limit: 3,
            caps_ratio: 0.7,
            symbol_ratio: 0.6,
            max_emotes: 12,
            strike_days: 7,
            timeout_first: 60,
            timeout_second: 600,
            raid: Raid::default(),
            stream: Stream::default(),
        }
    }
}

impl Default for Raid {
    fn default() -> Self {
        Self { enabled: true, accounts: 5, seconds: 30, lift_after_minutes: 5, shield_mode: false, slow_mode_seconds: 30, followers_only_minutes: 10 }
    }
}

/// Written on the first start, so that there is something to edit.
pub const EXAMPLE: &str = r#"# Moderation rules. Saved changes apply within a few seconds.
# channel = "your_channel"   # or set the CHANNEL variable

links = true
allowed_domains = ["twitch.tv", "youtube.com", "youtu.be"]
# Words or phrases that are never allowed, in any spelling.
banned_phrases = []
# Built-in lists: attacks on people, and plain swearing.
block_slurs = true
block_profanity = false
# Say in the chat why a message was removed.
notices = true

burst_messages = 4
burst_seconds = 6
max_chars = 400
max_word_repeats = 6
flood_messages = 6
flood_seconds = 10
repeat_limit = 3
caps_ratio = 0.7
symbol_ratio = 0.6
max_emotes = 12

strike_days = 7
timeout_first = 60
timeout_second = 600

[raid]
enabled = true
accounts = 5
seconds = 30
lift_after_minutes = 5
shield_mode = false
slow_mode_seconds = 30
followers_only_minutes = 10

# Announcement when you go live. Each line of `chat` is sent as its own message, so keep it to one.
# {greeting} is one of the phrases below, at random: morning (5-12), afternoon (12-19) or night.
# {title}, {category}, {channel}, {CHANNEL} and {url} are filled in too.
# An empty text turns that announcement off. Discord needs the DISCORD_LIVE_WEBHOOK variable.
[stream]
chat = "🔴 {greeting} · {category}: {title}"
morning = [
    "Gud mornin, genteee. Ya prendimos stream. ¿Quién anda despierto a estas horas?",
    "Jelou, madrugadores. Se prendió esta vuelta.",
    "Gud mornin, gud mornin. Vengan que ya estamos on.",
]
afternoon = [
    "Jelou, peopleee. Ya prendimos stream, caigan.",
    "Wenas, wenas. Se prendió esta mkada.",
    "Gud afternoon, gente. Hora de hacer el ridículo en directo.",
]
night = [
    "Gud nait, genteee. ¿Quién se apunta al desvelo?",
    "Jelou, criaturas nocturnas. Ya estamos on.",
    "Wenas, gente. Dormir está sobrevalorado, caigan al stream.",
]
discord = "🔴 **{channel} está en directo** desde las {time}\n**{title}**\nJugando: {category}\n{url}"
mention = ""   # "@everyone", "@here" or "<@&role id>"
utc_offset_hours = -5
"#;

pub fn parse(text: &str) -> Result<Config, String> {
    toml::from_str(text).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_valid() {
        let c = parse(EXAMPLE).unwrap();
        assert_eq!((c.flood_messages, c.raid.accounts), (6, 5));
        let d = Stream::default();
        assert_eq!((c.stream.chat, c.stream.discord), (d.chat, d.discord));
        assert_eq!((c.stream.morning, c.stream.afternoon, c.stream.night), (d.morning, d.afternoon, d.night));
        // Rules written before the announcement existed still load, with it on.
        assert!(!parse("links = false").unwrap().stream.night.is_empty());
        assert!(parse("flod_messages = 3").is_err());
    }
}
