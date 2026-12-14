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
    /// Messages allowed in `flood_seconds`; subscribers get half as many more.
    pub flood_messages: usize,
    pub flood_seconds: u64,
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
        assert!(parse("flod_messages = 3").is_err());
    }
}
