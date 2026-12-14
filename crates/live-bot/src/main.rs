//! Chat moderation bot for one Twitch channel. Settings: `CHANNEL`, `DATA_DIR` (default
//! `data`) and optionally `DISCORD_WEBHOOK` (moderation) and `DISCORD_LIVE_WEBHOOK` (stream
//! announcements). Rules live in `DATA_DIR/config.toml`.

mod config;
mod engine;
mod filter;
mod stream;
mod twitch;

use config::Config;
use engine::{Effect, Engine, Memory, Message, Mode};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tungstenite::Message as Frame;
use twitch::Channel;

const URL: &str = "wss://eventsub.wss.twitch.tv/ws";
const TICK: Duration = Duration::from_secs(5);
const VALIDATE_EVERY: Duration = Duration::from_secs(3600);
/// The log of actions is rotated past this size.
const LOG_LIMIT: u64 = 10_000_000;

/// Replace a file in one step, readable by its owner only.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(temp, path)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

struct Rules {
    path: PathBuf,
    modified: Option<SystemTime>,
    current: Config,
}

impl Rules {
    fn open(path: PathBuf) -> Self {
        if !path.exists() {
            if let Err(e) = write(&path, config::EXAMPLE.as_bytes()) {
                tracing::warn!("could not write the example rules: {e}");
            }
        }
        let mut rules = Self { path, modified: None, current: Config::default() };
        rules.reload();
        rules
    }

    /// A file with a mistake leaves the previous rules in force.
    fn reload(&mut self) {
        let modified = std::fs::metadata(&self.path).and_then(|m| m.modified()).ok();
        if modified == self.modified {
            return;
        }
        self.modified = modified;
        match std::fs::read_to_string(&self.path).map_err(|e| e.to_string()).and_then(|t| config::parse(&t)) {
            Ok(c) => {
                self.current = c;
                tracing::info!("rules loaded");
            }
            Err(e) => tracing::error!("rules not loaded: {e}"),
        }
    }
}

struct Bot {
    channel: Channel,
    engine: Engine,
    rules: Rules,
    data: PathBuf,
    /// Login of the moderated channel.
    login: String,
    /// Never logged.
    webhook: Option<String>,
    live_webhook: Option<String>,
}

impl Bot {
    fn apply(&mut self, effects: Vec<Effect>, message: Option<&Message>) {
        for effect in effects {
            let mode = self.engine.memory.mode;
            let dry = effect.is_sanction() && mode != Mode::On;
            let result = if dry { Ok(()) } else { self.run(&effect) };
            if let Err(e) = &result {
                tracing::warn!("Twitch refused {effect:?}: {e}");
            }
            if !matches!(effect, Effect::Say(_) | Effect::Notice(_)) {
                self.record(&effect, message, dry, result.err());
            }
        }
    }

    fn run(&mut self, effect: &Effect) -> Result<(), String> {
        let c = &self.channel;
        match effect {
            Effect::Delete { message_id } => c.delete(message_id),
            Effect::Warn { user_id, reason } => c.warn(user_id, reason),
            Effect::Timeout { user_id, seconds, reason } => c.ban(user_id, Some(*seconds), reason),
            Effect::Ban { user_id, reason } => c.ban(user_id, None, reason),
            Effect::Say(text) | Effect::Notice(text) => c.say(text),
            Effect::Pardon { login } => match Channel::user_id(&c.session, login) {
                Ok(Some(id)) => c.unban(&id),
                Ok(None) => Ok(()),
                Err(e) => Err(e),
            },
            Effect::Protect => return self.protect(),
            Effect::Unprotect => return self.unprotect(),
        }
        .map_err(|e| e.message)
    }

    /// Turn on the configured restrictions, noting which were off so that only those are undone.
    fn protect(&mut self) -> Result<(), String> {
        let c = &self.channel;
        let r = &self.rules.current.raid;
        let now = c.chat_settings().map_err(|e| e.message)?;
        let mut enabled = Vec::new();
        if r.slow_mode_seconds > 0 && now["slow_mode"] != true {
            c.set_chat_settings(json!({ "slow_mode": true, "slow_mode_wait_time": r.slow_mode_seconds.clamp(3, 120) })).map_err(|e| e.message)?;
            enabled.push("slow".to_string());
        }
        if r.followers_only_minutes > 0 && now["follower_mode"] != true {
            c.set_chat_settings(json!({ "follower_mode": true, "follower_mode_duration": r.followers_only_minutes })).map_err(|e| e.message)?;
            enabled.push("followers".to_string());
        }
        if r.shield_mode && !c.shield_active().map_err(|e| e.message)? {
            c.shield(true).map_err(|e| e.message)?;
            enabled.push("shield".to_string());
        }
        self.engine.memory.enabled = enabled;
        self.engine.dirty = true;
        Ok(())
    }

    fn unprotect(&mut self) -> Result<(), String> {
        let mut failed = None;
        for name in std::mem::take(&mut self.engine.memory.enabled) {
            let result = match name.as_str() {
                "slow" => self.channel.set_chat_settings(json!({ "slow_mode": false })),
                "followers" => self.channel.set_chat_settings(json!({ "follower_mode": false })),
                _ => self.channel.shield(false),
            };
            if let Err(e) = result {
                self.engine.memory.enabled.push(name);
                failed = Some(e.message);
            }
        }
        self.engine.dirty = true;
        failed.map_or(Ok(()), Err)
    }

    /// Every action and its reason, with the message that caused it.
    fn record(&self, effect: &Effect, message: Option<&Message>, dry: bool, error: Option<String>) {
        let entry = json!({
            "time": now(),
            "observed_only": dry,
            "action": format!("{effect:?}"),
            "user": message.map(|m| &m.login),
            "message": message.map(|m| &m.text),
            "error": error,
        });
        tracing::info!("{}{entry}", if dry { "would do: " } else { "did: " });
        let path = self.data.join("actions.log");
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT) {
            let _ = std::fs::rename(&path, self.data.join("actions.old.log"));
        }
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path);
        if let Err(e) = file.and_then(|mut f| writeln!(f, "{entry}")) {
            tracing::warn!("could not write the action log: {e}");
        }
        if let Some(url) = self.webhook.clone() {
            let text = match effect {
                Effect::Ban { reason, .. } => message.map(|m| format!("Ban a {} ({reason}): {}", m.login, m.text)),
                Effect::Protect => Some("Oleada detectada: protección activada".into()),
                Effect::Unprotect => Some("Protección desactivada".into()),
                _ => None,
            };
            if let Some(text) = text {
                let text = if dry { format!("[observando] {text}") } else { text };
                // Chat text must not be able to ping anyone.
                let body = json!({ "content": text.chars().take(1900).collect::<String>(), "allowed_mentions": { "parse": [] } });
                std::thread::spawn(move || notify(&url, &body));
            }
        }
    }

    fn went_live(&mut self, id: &str) {
        let started = now();
        let announce = stream::started(&mut self.engine.memory, id);
        // Saved before saying anything: a deployment in the middle of a stream must not repeat it.
        self.engine.dirty = true;
        self.save();
        // `!bot off` silences the announcement too.
        if !announce || self.engine.memory.mode == Mode::Off {
            tracing::info!("stream started, not announced: {}", if announce { "the bot is off" } else { "already announced" });
            return;
        }
        let (title, category) = self.channel.info().unwrap_or_else(|e| {
            tracing::warn!("could not read the title and category: {e}");
            Default::default()
        });
        let info = stream::Info { channel: &self.login, title: &title, category: &category, started };
        let settings = &self.rules.current.stream;
        let pick = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as u64 / 1000);
        for line in stream::chat(settings, &info, pick) {
            if let Err(e) = self.channel.say(&line) {
                tracing::warn!("could not announce in the chat: {e}");
                break;
            }
        }
        if let (Some(url), Some(body)) = (self.live_webhook.clone(), stream::discord(settings, &info)) {
            std::thread::spawn(move || notify(&url, &body));
        }
        tracing::info!("announced the stream");
    }

    fn save(&mut self) {
        if !self.engine.dirty {
            return;
        }
        let saved = serde_json::to_vec(&self.engine.memory).map_err(|e| e.to_string());
        match saved.and_then(|bytes| write(&self.data.join("state.json"), &bytes).map_err(|e| e.to_string())) {
            Ok(()) => self.engine.dirty = false,
            Err(e) => tracing::warn!("could not save the state: {e}"),
        }
    }

    fn event(&mut self, kind: &str, event: &Value) {
        match kind {
            "channel.chat.message" => {
                let Some(m) = twitch::message(event) else { return };
                if m.user_id == self.channel.bot.id && !m.broadcaster {
                    return;
                }
                let effects = self.engine.handle(&self.rules.current, &m, now());
                self.apply(effects, Some(&m));
            }
            "channel.raid" => self.engine.incoming_raid(now()),
            // Reruns and premieres have another type.
            "stream.online" if event["type"] == "live" => self.went_live(event["id"].as_str().unwrap_or("")),
            _ => {}
        }
    }

    /// Read events until the connection is lost.
    fn listen(&mut self) {
        let mut url = URL.to_string();
        let mut subscribe = true;
        let mut seen: Vec<String> = Vec::new();
        let (mut tick, mut validate) = (Instant::now(), Instant::now() + VALIDATE_EVERY);
        loop {
            let mut socket = match live_twitch::connect_eventsub(&url) {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("could not connect: {e}");
                    return;
                }
            };
            let mut heard = Instant::now();
            let mut silence = Duration::from_secs(40);
            loop {
                if tick.elapsed() >= TICK {
                    tick = Instant::now();
                    self.rules.reload();
                    let effects = self.engine.tick(&self.rules.current, now());
                    self.apply(effects, None);
                    self.save();
                }
                if Instant::now() >= validate {
                    validate = Instant::now() + VALIDATE_EVERY;
                    if let Err(e) = self.channel.session.validate() {
                        tracing::warn!("could not validate the session: {e}");
                        if e.expired() {
                            return;
                        }
                    }
                }
                let frame = match socket.read() {
                    Ok(f) => f,
                    Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                        if heard.elapsed() > silence {
                            return;
                        }
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!("connection lost: {e}");
                        return;
                    }
                };
                heard = Instant::now();
                let Frame::Text(body) = frame else { continue };
                let Ok(v) = serde_json::from_str::<Value>(body.as_str()) else { continue };
                match v["metadata"]["message_type"].as_str() {
                    Some("session_welcome") => {
                        if let Some(secs) = v["payload"]["session"]["keepalive_timeout_seconds"].as_u64() {
                            silence = Duration::from_secs(secs + 10);
                        }
                        if let (true, Some(id)) = (subscribe, v["payload"]["session"]["id"].as_str()) {
                            if let Err(e) = self.channel.subscribe(id) {
                                tracing::error!("cannot read the chat: {e}");
                                return;
                            }
                            tracing::info!("reading the chat, {}", self.engine.memory.mode.label());
                        }
                    }
                    Some("session_reconnect") => {
                        if let Some(next) = v["payload"]["session"]["reconnect_url"].as_str() {
                            // Subscriptions move with the session.
                            (url, subscribe) = (next.to_string(), false);
                            break;
                        }
                    }
                    Some("revocation") => {
                        tracing::warn!("Twitch revoked a subscription");
                        return;
                    }
                    Some("notification") => {
                        let id = v["metadata"]["message_id"].as_str().unwrap_or("").to_string();
                        if seen.contains(&id) {
                            continue;
                        }
                        seen.push(id);
                        if seen.len() > 200 {
                            seen.remove(0);
                        }
                        self.event(v["metadata"]["subscription_type"].as_str().unwrap_or(""), &v["payload"]["event"]);
                    }
                    _ => {}
                }
            }
        }
    }
}

fn notify(url: &str, body: &Value) {
    let Ok(tls) = native_tls::TlsConnector::new() else { return };
    let agent = ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout(Duration::from_secs(10)).build();
    // The error would contain the address.
    if agent.post(url).send_json(body.clone()).is_err() {
        tracing::warn!("could not notify Discord");
    }
}

fn main() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).init();
    let data = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "data".into()));
    if let Err(e) = std::fs::create_dir_all(&data) {
        tracing::error!("cannot use {}: {e}", data.display());
        std::process::exit(1);
    }
    let rules = Rules::open(data.join("config.toml"));
    let login = std::env::var("CHANNEL").ok().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| rules.current.channel.clone()).trim().to_lowercase();
    if login.is_empty() {
        tracing::error!("set the CHANNEL variable to the channel to moderate");
        std::process::exit(1);
    }
    let memory: Memory = match std::fs::read(data.join("state.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            tracing::error!("the saved state is unreadable, starting afresh: {e}");
            Memory::default()
        }),
        Err(_) => Memory::default(),
    };
    let store: Arc<dyn live_twitch::TokenStore> = Arc::new(twitch::FileStore(data.join("session.json")));
    let webhook_in = |name: &str| std::env::var(name).ok().filter(|u| u.starts_with("https://discord.com/api/webhooks/"));
    let (webhook, live_webhook) = (webhook_in("DISCORD_WEBHOOK"), webhook_in("DISCORD_LIVE_WEBHOOK"));

    let mut engine = Engine::new(memory);
    let mut rules = Some(rules);
    loop {
        let (session, bot) = twitch::sign_in(store.clone());
        let id = match Channel::user_id(&session, &login) {
            Ok(Some(id)) => id,
            Ok(None) => {
                tracing::error!("there is no channel called {login}");
                std::process::exit(1);
            }
            Err(e) => {
                tracing::warn!("could not look up the channel: {e}");
                sleep(Duration::from_secs(30));
                continue;
            }
        };
        tracing::info!("signed in as {} to moderate {login}", bot.login);
        let Some(current) = rules.take() else { break };
        let mut running = Bot { channel: Channel { session, bot, id }, engine, rules: current, data: data.clone(), login: login.clone(), webhook: webhook.clone(), live_webhook: live_webhook.clone() };
        loop {
            running.listen();
            running.save();
            sleep(Duration::from_secs(10));
            // A session that can no longer be renewed needs a new approval.
            if running.channel.session.validate().is_err_and(|e| e.expired()) {
                break;
            }
        }
        (engine, rules) = (running.engine, Some(running.rules));
    }
}
