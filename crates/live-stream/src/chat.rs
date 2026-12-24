//! Read-only Twitch chat over IRC/TLS, signed in anonymously (no account or token involved).
//! Messages are untrusted text written by strangers.

use std::{
    collections::VecDeque,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const HOST: &str = "irc.chat.twitch.tv";
const PORT: u16 = 6697;
const KEEP: usize = 100;
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// An id for a message of another chat, in the same sequence as Twitch's.
pub fn next_message_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatMessage {
    /// Platform of a message that did not come from Twitch's own chat ("YouTube", "Kick"…).
    pub source: Option<&'static str>,
    /// Original broadcaster for a message relayed from another shared chat room.
    pub origin: Option<String>,
    /// Unique while the app runs, in order of arrival.
    pub id: u64,
    pub user: String,
    pub color: Option<[u8; 3]>,
    pub text: String,
    /// Twitch's ids of the message and its author, for moderation; empty if not sent.
    pub message_id: String,
    pub user_id: String,
    pub moderator: bool,
    pub vip: bool,
    pub broadcaster: bool,
    pub subscriber: bool,
    pub bot: bool,
    /// A moderator took it out: not for viewers, marked in the streamer's own views.
    pub deleted: bool,
    /// When it arrived.
    pub received: Option<Instant>,
}

/// Twitch does not mark bots, so the usual ones are known by login.
const BOTS: [&str; 9] = ["nightbot", "streamelements", "streamlabs", "moobot", "fossabot", "wizebot", "soundalerts", "sery_bot", "kofistreambot"];

impl ChatMessage {
    /// The label shown beside the author's name, and its color (RGB). Only one: bots are often
    /// moderators too, and moderators subscribers.
    pub fn role(&self) -> Option<(&'static str, [u8; 3])> {
        [
            (self.bot, "BOT", [100, 104, 116]),
            (self.broadcaster, "STREAMER", [224, 20, 43]),
            (self.moderator, "MOD", [0, 135, 62]),
            (self.vip, "VIP", [196, 20, 150]),
            (self.subscriber, "SUB", [126, 62, 222]),
        ]
        .into_iter()
        .find_map(|(is, label, color)| is.then_some((label, color)))
    }
}

/// What a moderator took out of the chat.
#[derive(Debug, PartialEq)]
enum Removal {
    Message(String),
    User(String),
    All,
}

#[derive(Default)]
struct Shared {
    messages: Mutex<VecDeque<ChatMessage>>,
    connected: AtomicBool,
    revision: AtomicU64,
    stop: AtomicBool,
}

fn mark_deleted(messages: &mut VecDeque<ChatMessage>, removal: &Removal) {
    for m in messages {
        m.deleted |= match removal {
            Removal::Message(id) => m.message_id == *id,
            Removal::User(id) => m.user_id == *id,
            Removal::All => true,
        };
    }
}

/// A running chat connection; dropping it disconnects (without blocking).
pub struct ChatClient {
    pub channel: String,
    shared: Arc<Shared>,
}

impl ChatClient {
    /// `channel` must already be a validated login name (letters, digits, underscore).
    pub fn start(channel: &str) -> Self {
        let shared = Arc::new(Shared::default());
        let (s, c) = (shared.clone(), channel.to_string());
        let spawned = std::thread::Builder::new().name("twitch-chat".into()).spawn(move || {
            while !s.stop.load(Ordering::Relaxed) {
                if let Err(e) = session(&c, &s) {
                    tracing::debug!("chat disconnected: {e}");
                }
                s.connected.store(false, Ordering::Relaxed);
                s.revision.fetch_add(1, Ordering::Relaxed);
                let until = Instant::now() + Duration::from_secs(5);
                while Instant::now() < until && !s.stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("could not start chat: {e}");
        }
        Self { channel: channel.into(), shared }
    }

    pub fn connected(&self) -> bool {
        self.shared.connected.load(Ordering::Relaxed)
    }

    /// Changes whenever a message arrives or the connection state flips.
    pub fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Relaxed)
    }

    pub fn messages(&self) -> Vec<ChatMessage> {
        self.shared.messages.lock().unwrap().iter().cloned().collect()
    }
}

impl Drop for ChatClient {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn session(channel: &str, s: &Shared) -> std::io::Result<()> {
    let addr = (HOST, PORT).to_socket_addrs()?.next().ok_or_else(|| std::io::Error::other("no address"))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    tcp.set_write_timeout(Some(Duration::from_secs(10)))?;
    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
    let connector = native_tls::TlsConnector::new().map_err(std::io::Error::other)?;
    let mut io = connector.connect(HOST, tcp).map_err(|e| std::io::Error::other(e.to_string()))?;
    // `justinfan<digits>` is Twitch's anonymous read-only login.
    let nick = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() % 90_000 + 10_000).unwrap_or(12_345);
    write!(io, "CAP REQ :twitch.tv/tags twitch.tv/commands\r\nNICK justinfan{nick}\r\nJOIN #{channel}\r\n")?;
    io.flush()?;
    io.get_ref().set_read_timeout(Some(Duration::from_millis(500)))?;
    let mut pending = Vec::new();
    let mut buf = [0u8; 4096];
    let mut heard = Instant::now();
    while !s.stop.load(Ordering::Relaxed) {
        match io.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                heard = Instant::now();
                pending.extend_from_slice(&buf[..n]);
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                // Twitch pings about every 5 minutes.
                if heard.elapsed() > Duration::from_secs(360) {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
        while let Some(end) = pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end();
            if let Some(token) = line.strip_prefix("PING ") {
                write!(io, "PONG {token}\r\n")?;
                io.flush()?;
            } else if line.contains(" 366 ") {
                // End of the member list: the join succeeded.
                s.connected.store(true, Ordering::Relaxed);
                s.revision.fetch_add(1, Ordering::Relaxed);
            } else if let Some(removal) = parse_removal(line) {
                mark_deleted(&mut s.messages.lock().unwrap(), &removal);
                s.revision.fetch_add(1, Ordering::Relaxed);
            } else if let Some(mut m) = parse(line) {
                m.id = next_message_id();
                m.received = Some(Instant::now());
                let mut q = s.messages.lock().unwrap();
                q.push_back(m);
                while q.len() > KEEP {
                    q.pop_front();
                }
                drop(q);
                s.revision.fetch_add(1, Ordering::Relaxed);
            }
        }
        if pending.len() > 64 * 1024 {
            return Err(std::io::Error::other("line too long"));
        }
    }
    Ok(())
}

/// The IRCv3 tags of a line, and the rest of it.
fn split_tags(line: &str) -> Option<(&str, &str)> {
    match line.strip_prefix('@') {
        Some(t) => t.split_once(' '),
        None => Some(("", line)),
    }
}

fn tag_of<'a>(tags: &'a str, name: &str) -> Option<&'a str> {
    tags.split(';').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v)).filter(|v| !v.is_empty())
}

/// A deleted message (`CLEARMSG`), or a ban, timeout or cleared chat (`CLEARCHAT`).
fn parse_removal(line: &str) -> Option<Removal> {
    let (tags, rest) = split_tags(line)?;
    let (_, rest) = rest.strip_prefix(':')?.split_once(' ')?;
    match rest.split(' ').next()? {
        "CLEARMSG" => tag_of(tags, "target-msg-id").map(|id| Removal::Message(id.into())),
        "CLEARCHAT" => Some(tag_of(tags, "target-user-id").map_or(Removal::All, |id| Removal::User(id.into()))),
        _ => None,
    }
}

/// Parse a `PRIVMSG` line (with IRCv3 tags); anything else yields `None`.
fn parse(line: &str) -> Option<ChatMessage> {
    let (tags, rest) = split_tags(line)?;
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let (_, text) = rest.strip_prefix("PRIVMSG ")?.split_once(" :")?;
    let tag = |name: &str| tag_of(tags, name);
    let login = prefix.split('!').next().unwrap_or(prefix);
    let user = tag("display-name").unwrap_or(login).to_string();
    // "broadcaster/1,subscriber/12"
    let badge = |name: &str| tag("badges").is_some_and(|all| all.split(',').any(|b| b.split('/').next() == Some(name)));
    let color = tag("color").and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok()).map(|v| [(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    // "/me" arrives wrapped in a CTCP ACTION.
    let text = text.strip_prefix("\u{1}ACTION ").unwrap_or(text);
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let owned = |name: &str| tag(name).unwrap_or_default().to_string();
    Some(ChatMessage {
        id: 0,
        user,
        color,
        text,
        source: None,
        origin: tag("source-room-id").filter(|id| !id.is_empty() && Some(*id) != tag("room-id")).map(str::to_owned),
        message_id: owned("id"),
        user_id: owned("user-id"),
        moderator: tag("mod") == Some("1"),
        vip: tag("vip").is_some() || badge("vip"),
        broadcaster: badge("broadcaster"),
        // Founders are the first subscribers, with their own badge.
        subscriber: tag("subscriber") == Some("1") || badge("founder"),
        bot: BOTS.contains(&login),
        deleted: false,
        received: None,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn shared_chat_distinguishes_relayed_and_local_messages() {
        let line = |id| super::parse(&format!("@room-id=10;source-room-id={id};id=local;source-id=original :ann!ann@ann.tmi.twitch.tv PRIVMSG #chan :hello")).unwrap();
        assert_eq!(line(10).origin, None);
        assert_eq!(line(20).origin.as_deref(), Some("20"));
        assert_eq!(line(20).message_id, "local");
    }

    use super::*;

    #[test]
    fn removals_mark_messages_and_keep_them() {
        let line = |id: &str, user: &str| ChatMessage { message_id: id.into(), user_id: user.into(), ..Default::default() };
        let mut messages = VecDeque::from([line("a", "1"), line("b", "2"), line("c", "1")]);
        let deleted = |m: &VecDeque<ChatMessage>| m.iter().map(|m| m.deleted).collect::<Vec<_>>();
        mark_deleted(&mut messages, &Removal::Message("b".into()));
        assert_eq!(deleted(&messages), [false, true, false]);
        mark_deleted(&mut messages, &Removal::User("1".into()));
        assert_eq!(deleted(&messages), [true, true, true]);
    }

    #[test]
    fn parses_tagged_and_plain_messages() {
        let m = parse("@color=#FF8000;display-name=Ann;mod=0 :ann!ann@ann.tmi.twitch.tv PRIVMSG #chan :hello : world").unwrap();
        assert_eq!(m, ChatMessage { user: "Ann".into(), color: Some([255, 128, 0]), text: "hello : world".into(), ..Default::default() });
        assert_eq!(parse_removal("@target-msg-id=abc :tmi.twitch.tv CLEARMSG #chan :bye"), Some(Removal::Message("abc".into())));
        assert_eq!(parse_removal("@ban-duration=60;target-user-id=7 :tmi.twitch.tv CLEARCHAT #chan :ann"), Some(Removal::User("7".into())));
        assert_eq!(parse_removal(":tmi.twitch.tv CLEARCHAT #chan"), Some(Removal::All));
        // Words in a message are not a command.
        assert_eq!(parse_removal(":bob!bob@bob.tmi.twitch.tv PRIVMSG #chan :CLEARCHAT"), None);
        let m = parse(":bob!bob@bob.tmi.twitch.tv PRIVMSG #chan :\u{1}ACTION waves\u{1}").unwrap();
        assert_eq!((m.user.as_str(), m.color, m.text.as_str()), ("bob", None, "waves"));
        assert!(parse(":tmi.twitch.tv 001 justinfan1 :Welcome").is_none());
        let role = |line: &str| parse(line).unwrap().role().map(|r| r.0);
        assert_eq!(role("@badges=broadcaster/1,subscriber/0;subscriber=1 :ann!ann@x PRIVMSG #ann :hi"), Some("STREAMER"));
        assert_eq!(role("@mod=1 :nightbot!nightbot@x PRIVMSG #ann :hi"), Some("BOT"));
        assert_eq!(role("@badges=founder/0 :bob!bob@x PRIVMSG #ann :hi"), Some("SUB"));
        assert_eq!(role(":bob!bob@x PRIVMSG #ann :hi"), None);
    }
}
