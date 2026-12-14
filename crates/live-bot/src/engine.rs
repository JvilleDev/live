//! Decides what to do about each message. No network here: it returns [`Effect`]s.

use crate::{
    config::Config,
    filter::{self, Offer},
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

const PERMIT_SECONDS: u64 = 120;
/// Further offences this soon after a sanction only delete the message.
const GRACE_SECONDS: u64 = 10;
const SEEN_LIMIT: usize = 100_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Mode {
    /// Log what would be done, touch nothing.
    #[default]
    Observe,
    On,
    Off,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::On => "moderando",
            Self::Observe => "solo observando",
            Self::Off => "apagado",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Strike {
    pub at: u64,
    pub reason: String,
}

/// What survives a restart.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub mode: Mode,
    /// Login by user id of everyone who has written.
    pub seen: HashMap<String, String>,
    pub strikes: HashMap<String, Vec<Strike>>,
    /// When the raid protection was last needed; `None` while it is off.
    pub protected_since: Option<u64>,
    /// Chat modes the bot turned on itself, and so must turn off.
    pub enabled: Vec<String>,
    /// The last stream seen, and when the channel last went offline.
    pub stream_id: String,
    pub stream_ended: u64,
}

#[derive(Debug, Default, Clone)]
pub struct Message {
    pub id: String,
    pub user_id: String,
    pub login: String,
    pub text: String,
    /// The text without emotes and mentions.
    pub plain: String,
    pub emotes: usize,
    pub broadcaster: bool,
    pub moderator: bool,
    pub vip: bool,
    pub subscriber: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    // Sanctions: only carried out in `Mode::On`.
    Delete { message_id: String },
    Warn { user_id: String, reason: String },
    Timeout { user_id: String, seconds: u32, reason: String },
    Ban { user_id: String, reason: String },
    /// A public notice that goes with a sanction.
    Notice(String),
    Protect,
    // Answers to moderators and clean-up: carried out in any mode.
    Say(String),
    Pardon { login: String },
    Unprotect,
}

impl Effect {
    pub fn is_sanction(&self) -> bool {
        matches!(self, Self::Delete { .. } | Self::Warn { .. } | Self::Timeout { .. } | Self::Ban { .. } | Self::Notice(_) | Self::Protect)
    }
}

#[derive(Default)]
struct Recent {
    times: VecDeque<u64>,
    texts: VecDeque<(u64, String)>,
    sanctioned: u64,
}

struct Newcomer {
    at: u64,
    user_id: String,
    message_id: String,
    text: String,
}

#[derive(Default)]
pub struct Engine {
    pub memory: Memory,
    pub dirty: bool,
    recent: HashMap<String, Recent>,
    permits: HashMap<String, u64>,
    newcomers: VecDeque<Newcomer>,
    raid_until: u64,
}

impl Engine {
    pub fn new(memory: Memory) -> Self {
        Self { memory, ..Default::default() }
    }

    /// Another channel is raiding: many newcomers are expected.
    pub fn incoming_raid(&mut self, now: u64) {
        self.raid_until = now + 180;
    }

    pub fn handle(&mut self, cfg: &Config, m: &Message, now: u64) -> Vec<Effect> {
        if m.text.starts_with('!')
            && (m.broadcaster || m.moderator)
            && let Some(effects) = self.command(cfg, m, now)
        {
            return effects;
        }
        if self.memory.mode == Mode::Off {
            return Vec::new();
        }
        let first = !self.memory.seen.contains_key(&m.user_id);
        if first && self.memory.seen.len() < SEEN_LIMIT {
            self.memory.seen.insert(m.user_id.clone(), m.login.clone());
            self.dirty = true;
        }
        if m.broadcaster || m.moderator || m.vip {
            return Vec::new();
        }
        let normalized = filter::normalize(&m.text);
        let domains = filter::domains(&m.text);
        let foreign = domains.iter().any(|d| !filter::allowed(d, &cfg.allowed_domains));

        // Selling viewers: ban at once, no ladder.
        let offer = filter::offer(&normalized);
        if (offer != Offer::None && foreign) || (offer == Offer::Strong && first) {
            let reason = "spam de viewers/followers".to_string();
            return vec![Effect::Delete { message_id: m.id.clone() }, Effect::Ban { user_id: m.user_id.clone(), reason }];
        }
        let wave = self.wave(cfg, m, &normalized, first, now);
        if !wave.is_empty() {
            return wave;
        }
        match self.offence(cfg, m, &normalized, foreign, now) {
            Some(reason) => self.sanction(cfg, m, reason, now),
            None => Vec::new(),
        }
    }

    fn offence(&mut self, cfg: &Config, m: &Message, normalized: &str, foreign: bool, now: u64) -> Option<&'static str> {
        let recent = self.recent.entry(m.user_id.clone()).or_default();
        recent.times.push_back(now);
        while recent.times.front().is_some_and(|t| now.saturating_sub(*t) >= cfg.flood_seconds) {
            recent.times.pop_front();
        }
        while recent.texts.front().is_some_and(|(t, _)| now.saturating_sub(*t) >= 60) || recent.texts.len() >= 20 {
            recent.texts.pop_front();
        }
        recent.texts.push_back((now, normalized.to_string()));
        let limit = if m.subscriber { cfg.flood_messages * 3 / 2 } else { cfg.flood_messages };
        let flood = recent.times.len() > limit;
        let repeated = normalized.len() >= 4 && recent.texts.iter().filter(|(_, t)| t == normalized).count() >= cfg.repeat_limit;

        if filter::banned(normalized, &cfg.banned_phrases).is_some() {
            return Some("palabra o frase prohibida");
        }
        if cfg.links && foreign {
            match self.permits.remove(&m.login) {
                Some(until) if until >= now => {}
                _ => return Some("enlaces no permitidos"),
            }
        }
        if flood {
            return Some("demasiados mensajes seguidos");
        }
        if repeated {
            return Some("mensaje repetido");
        }
        if m.subscriber {
            return None;
        }
        if m.emotes > cfg.max_emotes {
            return Some("demasiados emotes");
        }
        if filter::shouting(&m.plain, cfg.caps_ratio) {
            return Some("demasiadas mayúsculas");
        }
        filter::symbols(&m.plain, cfg.symbol_ratio).then_some("demasiados símbolos")
    }

    fn sanction(&mut self, cfg: &Config, m: &Message, reason: &str, now: u64) -> Vec<Effect> {
        let delete = Effect::Delete { message_id: m.id.clone() };
        let recent = self.recent.entry(m.user_id.clone()).or_default();
        if recent.sanctioned != 0 && now.saturating_sub(recent.sanctioned) < GRACE_SECONDS {
            return vec![delete];
        }
        recent.sanctioned = now;
        let strikes = self.memory.strikes.entry(m.user_id.clone()).or_default();
        strikes.retain(|s| now.saturating_sub(s.at) < cfg.strike_days * 86_400);
        strikes.push(Strike { at: now, reason: reason.into() });
        self.dirty = true;
        let user_id = m.user_id.clone();
        let reason = reason.to_string();
        match strikes.len() {
            1 => {
                let notice = Effect::Notice(format!("@{}, {reason}. Es un aviso.", m.login));
                vec![delete, Effect::Warn { user_id, reason }, notice]
            }
            2 => vec![delete, Effect::Timeout { user_id, seconds: cfg.timeout_first, reason }],
            3 => vec![delete, Effect::Timeout { user_id, seconds: cfg.timeout_second, reason }],
            _ => vec![delete, Effect::Ban { user_id, reason }],
        }
    }

    /// Several newcomers posting the same long message.
    fn wave(&mut self, cfg: &Config, m: &Message, normalized: &str, first: bool, now: u64) -> Vec<Effect> {
        let r = &cfg.raid;
        while self.newcomers.front().is_some_and(|n| now.saturating_sub(n.at) >= r.seconds) {
            self.newcomers.pop_front();
        }
        if !r.enabled || now < self.raid_until || normalized.len() < 15 {
            return Vec::new();
        }
        // Digits change from bot to bot.
        let text: String = normalized.chars().filter(|c| !c.is_ascii_digit()).collect();
        let known = self.memory.protected_since.is_some() && self.newcomers.iter().any(|n| n.text == text);
        if !first && !known {
            return Vec::new();
        }
        self.newcomers.push_back(Newcomer { at: now, user_id: m.user_id.clone(), message_id: m.id.clone(), text: text.clone() });
        let same: Vec<&Newcomer> = self.newcomers.iter().filter(|n| n.text == text).collect();
        if same.len() < r.accounts.max(2) {
            return Vec::new();
        }
        // When the wave is first noticed, the earlier copies are cleared too.
        let copies = if same.len() == r.accounts.max(2) { &same[..] } else { &same[same.len() - 1..] };
        let mut effects: Vec<Effect> = copies
            .iter()
            .flat_map(|n| {
                [
                    Effect::Delete { message_id: n.message_id.clone() },
                    Effect::Timeout { user_id: n.user_id.clone(), seconds: cfg.timeout_second, reason: "oleada de spam".into() },
                ]
            })
            .collect();
        if self.memory.protected_since.is_none() {
            effects.insert(0, Effect::Protect);
        }
        self.memory.protected_since = Some(now);
        self.dirty = true;
        effects
    }

    /// Called every few seconds.
    pub fn tick(&mut self, cfg: &Config, now: u64) -> Vec<Effect> {
        if self.recent.len() > 5_000 {
            self.recent.retain(|_, r| r.times.back().is_some_and(|t| now.saturating_sub(*t) < 60));
        }
        match self.memory.protected_since {
            Some(at) if now.saturating_sub(at) >= cfg.raid.lift_after_minutes * 60 => {
                self.memory.protected_since = None;
                self.dirty = true;
                vec![Effect::Unprotect]
            }
            _ => Vec::new(),
        }
    }

    fn command(&mut self, cfg: &Config, m: &Message, now: u64) -> Option<Vec<Effect>> {
        let mut words = m.text.split_whitespace();
        let name = words.next()?.to_lowercase();
        let arg = words.next().map(|a| a.trim_start_matches('@').to_lowercase());
        // Logins are letters, digits and underscores; anything else is not echoed back.
        let user = arg.clone().filter(|a| !a.is_empty() && a.len() <= 25 && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        let say = |s: String| Some(vec![Effect::Say(s)]);
        match name.as_str() {
            "!bot" => {
                let mode = match arg.as_deref() {
                    Some("on") => Mode::On,
                    Some("observe") => Mode::Observe,
                    Some("off") => Mode::Off,
                    _ => return say(format!("Modo actual: {}. Usa !bot on, !bot observe o !bot off.", self.memory.mode.label())),
                };
                // Strikes collected while only watching must not count for real.
                if self.memory.mode != Mode::On && mode == Mode::On {
                    self.memory.strikes.clear();
                }
                self.memory.mode = mode;
                self.dirty = true;
                say(format!("Modo: {}.", mode.label()))
            }
            "!permit" => {
                let Some(user) = user else { return say("Uso: !permit usuario".into()) };
                self.permits.insert(user.clone(), now + PERMIT_SECONDS);
                say(format!("@{user} puede pegar un enlace durante {} minutos.", PERMIT_SECONDS / 60))
            }
            "!pardon" => {
                let Some(user) = user else { return say("Uso: !pardon usuario".into()) };
                if let Some(id) = self.id_of(&user) {
                    self.memory.strikes.remove(&id);
                    self.dirty = true;
                }
                Some(vec![Effect::Pardon { login: user.clone() }, Effect::Say(format!("@{user} perdonado."))])
            }
            "!strikes" => {
                let Some(user) = user else { return say("Uso: !strikes usuario".into()) };
                let list: Vec<&Strike> = self
                    .id_of(&user)
                    .and_then(|id| self.memory.strikes.get(&id))
                    .into_iter()
                    .flatten()
                    .filter(|s| now.saturating_sub(s.at) < cfg.strike_days * 86_400)
                    .collect();
                match list.last() {
                    Some(last) => say(format!("{user}: {} falta(s), la última por {}.", list.len(), last.reason)),
                    None => say(format!("{user} no tiene faltas.")),
                }
            }
            _ => None,
        }
    }

    fn id_of(&self, login: &str) -> Option<String> {
        self.memory.seen.iter().find(|(_, l)| l.as_str() == login).map(|(id, _)| id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(user: &str, text: &str) -> Message {
        Message { id: format!("{user}-{}", text.len()), user_id: user.into(), login: user.into(), text: text.into(), plain: text.into(), ..Default::default() }
    }

    fn banned(effects: &[Effect]) -> bool {
        effects.iter().any(|e| matches!(e, Effect::Ban { .. }))
    }

    #[test]
    fn viewer_spam_is_banned_at_once() {
        let (mut e, cfg) = (Engine::default(), Config::default());
        assert!(banned(&e.handle(&cfg, &msg("a", "Cheap viewers on streamboo .com"), 100)));
        assert!(banned(&e.handle(&cfg, &msg("b", "buy followers now"), 100)));
        // A regular talking about selling, without a link, is left alone.
        e.handle(&cfg, &msg("c", "hola"), 100);
        assert!(e.handle(&cfg, &msg("c", "no quiero comprar seguidores"), 101).is_empty());
        assert!(e.handle(&cfg, &msg("d", "hoy tienes muchos viewers"), 100).is_empty());
        let mut vip = msg("v", "cheap viewers streamboo.com");
        vip.vip = true;
        assert!(e.handle(&cfg, &vip, 100).is_empty());
    }

    #[test]
    fn offences_escalate_and_expire() {
        let (mut e, cfg) = (Engine::default(), Config::default());
        let link = |e: &mut Engine, now| e.handle(&cfg, &msg("u", "mira sitio.com"), now);
        assert!(matches!(link(&mut e, 100)[1], Effect::Warn { .. }));
        // Within the grace period only the message goes.
        assert_eq!(link(&mut e, 101).len(), 1);
        assert!(matches!(link(&mut e, 200)[1], Effect::Timeout { seconds: 60, .. }));
        assert!(matches!(link(&mut e, 300)[1], Effect::Timeout { seconds: 600, .. }));
        assert!(banned(&link(&mut e, 400)));
        assert!(matches!(link(&mut e, 400 + 8 * 86_400)[1], Effect::Warn { .. }));
    }

    #[test]
    fn flood_and_repeats() {
        let (mut e, cfg) = (Engine::default(), Config::default());
        let flooded = (0..7).map(|i| e.handle(&cfg, &msg("f", &format!("mensaje {}", "x".repeat(i + 1))), 100)).last().unwrap();
        assert!(!flooded.is_empty());
        assert!(e.handle(&cfg, &msg("r", "lo mismo"), 100).is_empty());
        assert!(e.handle(&cfg, &msg("r", "lo mismo"), 120).is_empty());
        assert!(!e.handle(&cfg, &msg("r", "lo mismo"), 140).is_empty());
    }

    #[test]
    fn mods_can_permit_pardon_and_switch_modes() {
        let (mut e, cfg) = (Engine::default(), Config::default());
        let mut boss = msg("boss", "!permit @ann");
        boss.moderator = true;
        e.handle(&cfg, &boss, 100);
        assert!(e.handle(&cfg, &msg("ann", "mira sitio.com"), 110).is_empty());
        assert!(!e.handle(&cfg, &msg("ann", "mira sitio.com"), 130).is_empty());
        boss.text = "!strikes ann".into();
        assert!(matches!(&e.handle(&cfg, &boss, 131)[0], Effect::Say(s) if s.contains("1 falta")));
        boss.text = "!pardon ann".into();
        assert!(matches!(e.handle(&cfg, &boss, 132)[0], Effect::Pardon { .. }));
        assert!(e.memory.strikes.is_empty());
        boss.text = "!bot off".into();
        e.handle(&cfg, &boss, 133);
        assert!(e.handle(&cfg, &msg("z", "cheap viewers sitio.com"), 134).is_empty());
        // Viewers cannot give orders.
        e.handle(&cfg, &msg("z", "!bot on"), 135);
        assert_eq!(e.memory.mode, Mode::Off);
    }

    #[test]
    fn a_wave_of_newcomers_raises_protection_and_later_lifts_it() {
        let (mut e, cfg) = (Engine::default(), Config::default());
        let text = "este canal es una basura total";
        for i in 0..4 {
            assert!(e.handle(&cfg, &msg(&format!("n{i}"), text), 100 + i).is_empty());
        }
        let out = e.handle(&cfg, &msg("n4", text), 105);
        assert_eq!(out[0], Effect::Protect);
        assert_eq!(out.len(), 11);
        assert_eq!(e.handle(&cfg, &msg("n5", text), 106).len(), 2);
        assert!(e.tick(&cfg, 200).is_empty());
        assert_eq!(e.tick(&cfg, 106 + 300), [Effect::Unprotect]);
        // A friendly raid does not count.
        e.incoming_raid(1000);
        assert!((0..8).all(|i| e.handle(&cfg, &msg(&format!("r{i}"), "hola venimos de raid amigos"), 1001).is_empty()));
    }
}
