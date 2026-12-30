//! TikTok LIVE's chat and viewers, read from TikTok's own monitor page in a hidden browser.
//! TikTok has no API for either, so this follows what that page receives and can stop working
//! when TikTok changes it. The user signs in on TikTok's page; Live never sees the password.
//! Read-only. Messages are untrusted text written by strangers.

use crate::twitch::{Alert, AlertKind};
use live_stream::{ChatMessage, next_message_id};
use live_web::{Site, Visit, VisitError};
use std::{
    collections::{HashSet, VecDeque},
    io::Read,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const SITE: Site = Site { url: "https://livecenter.tiktok.com/live_monitor", cookie: "sessionid", answers: "/webcast/ranklist/online_audience/" };
const KEEP: usize = 100;
/// The most a compressed message may grow to.
const LIMIT: u64 = 8 * 1024 * 1024;
const RETRY: Duration = Duration::from_secs(15);
/// Present in the profile once the user has signed in.
const SIGNED_IN: &str = "live-signed-in";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TikTokLink {
    #[default]
    Off,
    /// The sign-in window is open.
    SigningIn,
    Connected,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TikTokState {
    pub link: TikTokLink,
    /// Something is arriving from the monitor page, which happens while live.
    pub receiving: bool,
    pub viewers: Option<u32>,
    pub error: Option<String>,
}

#[derive(Default)]
struct Data {
    state: TikTokState,
    /// Messages with TikTok's id of each, to drop repeats.
    lines: VecDeque<(u64, ChatMessage)>,
    /// Follows, shares and gifts not yet taken by the engine.
    alerts: VecDeque<Alert>,
    /// TikTok's ids of the alerts already raised.
    raised: VecDeque<u64>,
    /// Who was already announced for following or sharing: each is thanked once.
    thanked: HashSet<(bool, String)>,
    /// Delete the profile once its browser has closed.
    forget: bool,
}

#[derive(Default)]
struct Shared {
    data: Mutex<Data>,
    revision: AtomicU64,
    /// Changes when the user asks for something else, which ends what is running.
    turn: AtomicU64,
    stop: AtomicBool,
    times: Mutex<Times>,
}

#[derive(Default)]
struct Times {
    /// Since when Live has been streaming.
    streaming: Option<Instant>,
    /// When the live's room last sent something.
    heard: Option<Instant>,
    /// The stream just started: open the page again now.
    reopen: bool,
}

/// Whether a page that has been `quiet` for that long is worth opening again from nothing. TikTok
/// takes a moment to show a new live, so right after the stream starts it is tried often.
fn stale(quiet: Duration, streaming: Option<Duration>) -> bool {
    let limit = match streaming {
        Some(for_) if for_ < Duration::from_secs(300) => 30,
        Some(_) => 120,
        None => 180,
    };
    quiet >= Duration::from_secs(limit)
}

impl Shared {
    /// Whether the page opened at `opened` should be closed and opened again.
    fn reopen(&self, opened: Instant) -> bool {
        let mut times = self.times.lock().unwrap();
        let since = times.heard.map_or(opened, |heard| heard.max(opened));
        std::mem::take(&mut times.reopen) || stale(since.elapsed(), times.streaming.map(|at| at.elapsed()))
    }

    fn change(&self, f: impl FnOnce(&mut Data)) {
        f(&mut self.data.lock().unwrap());
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    /// Like `change`, unless the user has asked for something else since `turn`.
    fn change_in(&self, turn: u64, f: impl FnOnce(&mut Data)) {
        self.change(|d| {
            if self.turn.load(Ordering::Relaxed) == turn {
                f(d);
            }
        });
    }

    fn ask(&self, f: impl FnOnce(&mut Data)) {
        self.change(|d| {
            self.turn.fetch_add(1, Ordering::Relaxed);
            f(d);
        });
    }

    fn over(&self, turn: u64) -> bool {
        self.stop.load(Ordering::Relaxed) || self.turn.load(Ordering::Relaxed) != turn
    }
}

/// The TikTok account, and what is being read with it.
pub struct TikTok {
    shared: Arc<Shared>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl TikTok {
    /// `profile` is the browser folder that keeps the sign-in.
    pub(crate) fn start(profile: PathBuf) -> Self {
        let shared = Arc::new(Shared::default());
        if profile.join(SIGNED_IN).is_file() {
            shared.data.lock().unwrap().state.link = TikTokLink::Connected;
        }
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("tiktok".into()).spawn(move || run(&profile, &s)).map_err(|e| tracing::warn!("could not start the TikTok reader: {e}")).ok();
        Self { shared, thread: Mutex::new(thread) }
    }

    pub fn state(&self) -> TikTokState {
        self.shared.data.lock().unwrap().state.clone()
    }

    /// Open TikTok's sign-in page in a window.
    pub fn sign_in(&self) {
        self.shared.ask(|d| d.state = TikTokState { link: TikTokLink::SigningIn, ..Default::default() });
    }

    /// Stop reading and forget the sign-in. Also cancels a sign-in under way.
    pub fn disconnect(&self) {
        self.shared.ask(|d| {
            d.state = TikTokState::default();
            d.lines.clear();
            d.alerts.clear();
            d.thanked.clear();
            d.forget = true;
        });
    }

    /// Told by the engine all along. A stream that starts is when the live can be found, so
    /// the page is opened again unless it is already hearing it.
    pub(crate) fn set_streaming(&self, streaming: bool) {
        let mut times = self.shared.times.lock().unwrap();
        if streaming && times.streaming.is_none() {
            times.streaming = Some(Instant::now());
            times.reopen = times.heard.is_none_or(|at| at.elapsed() > Duration::from_secs(10));
        } else if !streaming {
            times.streaming = None;
        }
    }

    /// The alerts that arrived since the last call.
    pub(crate) fn take_alerts(&self) -> Vec<Alert> {
        self.shared.data.lock().unwrap().alerts.drain(..).collect()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.shared.revision.load(Ordering::Relaxed)
    }

    pub(crate) fn messages(&self) -> Vec<ChatMessage> {
        self.shared.data.lock().unwrap().lines.iter().map(|(_, m)| m.clone()).collect()
    }
}

impl Drop for TikTok {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // The browser closes by itself first, which keeps the sign-in.
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
}

fn run(profile: &std::path::Path, shared: &Shared) {
    let mut retry = Instant::now();
    let mut last = 0;
    while !shared.stop.load(Ordering::Relaxed) {
        let (link, forget, turn) = {
            let mut d = shared.data.lock().unwrap();
            (d.state.link, std::mem::take(&mut d.forget), shared.turn.load(Ordering::Relaxed))
        };
        if turn != last {
            (last, retry) = (turn, Instant::now());
        }
        if forget {
            if let Err(e) = std::fs::remove_dir_all(profile) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    // Without the marker nothing is read, even if files stay behind.
                    let _ = std::fs::remove_file(profile.join(SIGNED_IN));
                    tracing::warn!("could not delete the TikTok browser folder: {e}");
                }
            }
        }
        match link {
            TikTokLink::SigningIn => {
                let result = live_web::sign_in(profile, SITE, &|| shared.over(turn));
                let result = result.and_then(|signed| {
                    if signed {
                        std::fs::write(profile.join(SIGNED_IN), "").map_err(|e| e.to_string())?;
                    }
                    Ok(signed)
                });
                shared.change_in(turn, |d| match result {
                    Ok(true) => d.state.link = TikTokLink::Connected,
                    Ok(false) => d.state.link = TikTokLink::Off,
                    Err(e) => d.state = TikTokState { error: Some(e), ..Default::default() },
                });
            }
            TikTokLink::Connected if Instant::now() >= retry => {
                let opened = Instant::now();
                shared.times.lock().unwrap().reopen = false;
                let again = std::cell::Cell::new(false);
                let stop = || {
                    again.set(again.get() || shared.reopen(opened));
                    again.get() || shared.over(turn)
                };
                let result = live_web::watch(profile, SITE, &stop, &mut |visit| receive(visit, turn, shared));
                // Closed to be opened again: no wait. A failure waits.
                retry = if again.get() && result.is_ok() { Instant::now() } else { Instant::now() + RETRY };
                if result == Err(VisitError::SignedOut) {
                    let _ = std::fs::remove_file(profile.join(SIGNED_IN));
                }
                shared.change_in(turn, |d| {
                    (d.state.receiving, d.state.viewers) = (false, None);
                    match result {
                        Ok(()) => {}
                        Err(VisitError::SignedOut) => d.state = TikTokState { error: Some("TikTok ended the sign-in. Connect again.".into()), ..Default::default() },
                        Err(VisitError::Failed(e)) => d.state.error = Some(e),
                    }
                });
            }
            _ => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn receive(visit: Visit, turn: u64, shared: &Shared) {
    match visit {
        Visit::Silent => shared.change_in(turn, |d| (d.state.receiving, d.state.viewers) = (false, None)),
        Visit::Answer(text) => {
            if let Some(n) = audience_total(text) {
                shared.change_in(turn, |d| d.state.viewers = Some(n));
            }
        }
        Visit::Frame(frame) => {
            // Only the live's room sends these; heartbeats and the rest do not count.
            if bytes(frame, 7) != b"msg" {
                return;
            }
            shared.times.lock().unwrap().heard = Some(Instant::now());
            let events = events(frame);
            let news = !events.is_empty() || !shared.data.lock().unwrap().state.receiving;
            // Heartbeats arrive often and change nothing.
            if !news {
                return;
            }
            shared.change_in(turn, |d| {
                d.state.receiving = true;
                d.state.error = None;
                for event in events {
                    match event {
                        Event::Viewers(n) => d.state.viewers = Some(n),
                        Event::Alert(id, alert) => d.raise(id, alert),
                        Event::Chat(id, mut message) => {
                            if id != 0 && d.lines.iter().any(|(old, _)| *old == id) {
                                continue;
                            }
                            message.id = next_message_id();
                            message.received = Some(Instant::now());
                            d.lines.push_back((id, message));
                            while d.lines.len() > KEEP {
                                d.lines.pop_front();
                            }
                        }
                    }
                }
            });
        }
    }
}

/// How many are watching, from the page's own request for who is there.
fn audience_total(text: &str) -> Option<u32> {
    let answer: serde_json::Value = serde_json::from_str(text).ok()?;
    u32::try_from(answer["data"]["total"].as_u64()?).ok()
}

impl Data {
    /// Queue an alert, unless it is a repeat.
    fn raise(&mut self, id: u64, alert: Alert) {
        if id != 0 {
            if self.raised.contains(&id) {
                return;
            }
            self.raised.push_back(id);
            while self.raised.len() > 500 {
                self.raised.pop_front();
            }
        }
        let once = match alert.kind {
            AlertKind::TikTokFollow => Some(false),
            AlertKind::TikTokShare => Some(true),
            _ => None,
        };
        if once.is_some_and(|kind| !self.thanked.insert((kind, alert.user.clone()))) {
            return;
        }
        self.alerts.push_back(alert);
        while self.alerts.len() > KEEP {
            self.alerts.pop_front();
        }
    }
}

// ---- the page's messages, in Protocol Buffers

#[derive(Debug, PartialEq)]
enum Event {
    Chat(u64, ChatMessage),
    Viewers(u32),
    Alert(u64, Alert),
}

#[derive(Clone, Copy)]
enum Value<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

fn varint(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// The numbered fields of a message, up to the first one that makes no sense.
fn fields(mut data: &[u8]) -> impl Iterator<Item = (u64, Value<'_>)> {
    std::iter::from_fn(move || {
        let key = varint(&mut data)?;
        let value = match key & 7 {
            0 => Value::Number(varint(&mut data)?),
            2 => {
                let length = usize::try_from(varint(&mut data)?).ok()?;
                let (bytes, rest) = data.split_at_checked(length)?;
                data = rest;
                Value::Bytes(bytes)
            }
            wire @ (1 | 5) => {
                data = data.get(if wire == 1 { 8 } else { 4 }..)?;
                Value::Number(0)
            }
            _ => return None,
        };
        Some((key >> 3, value))
    })
}

fn bytes(data: &[u8], field: u64) -> &[u8] {
    fields(data).find_map(|(n, v)| match v {
        Value::Bytes(b) if n == field => Some(b),
        _ => None,
    }).unwrap_or_default()
}

fn number(data: &[u8], field: u64) -> u64 {
    fields(data).find_map(|(n, v)| match v {
        Value::Number(x) if n == field => Some(x),
        _ => None,
    }).unwrap_or(0)
}

fn words(data: &[u8], field: u64) -> String {
    String::from_utf8_lossy(bytes(data, field)).chars().filter(|c| !c.is_control()).take(500).collect::<String>().trim().to_string()
}

/// What one message of the page's live connection says.
fn events(frame: &[u8]) -> Vec<Event> {
    if bytes(frame, 7) != b"msg" {
        return Vec::new();
    }
    let mut payload = bytes(frame, 8);
    let mut unpacked = Vec::new();
    if payload.starts_with(&[0x1f, 0x8b]) {
        if flate2::read::GzDecoder::new(payload).take(LIMIT).read_to_end(&mut unpacked).is_err() {
            return Vec::new();
        }
        payload = &unpacked;
    }
    fields(payload)
        .filter_map(|(n, v)| match v {
            Value::Bytes(message) if n == 1 => event(bytes(message, 1), bytes(message, 2)),
            _ => None,
        })
        .collect()
}

/// What TikTok shows for who did something.
fn name(author: &[u8]) -> String {
    Some(words(author, 3)).filter(|n| !n.is_empty()).unwrap_or_else(|| words(author, 38))
}

fn event(method: &[u8], body: &[u8]) -> Option<Event> {
    let header = bytes(body, 1);
    let alert = |user: String, kind| (!user.is_empty()).then(|| Event::Alert(number(header, 2), Alert { kind, user }));
    match method {
        b"WebcastSocialMessage" => {
            // The name of the sentence TikTok would show says what happened; the action number
            // is the fallback.
            let sentence = words(bytes(header, 8), 1);
            let action = number(body, 4);
            let kind = if sentence.contains("follow") {
                AlertKind::TikTokFollow
            } else if sentence.contains("share") {
                AlertKind::TikTokShare
            } else {
                match action {
                    1 => AlertKind::TikTokFollow,
                    3 => AlertKind::TikTokShare,
                    _ => return None,
                }
            };
            alert(name(bytes(body, 2)), kind)
        }
        b"WebcastGiftMessage" => {
            let gift = bytes(body, 15);
            // A gift that can be sent in a row is announced once, when the row ends.
            if number(gift, 11) == 1 && number(body, 9) == 0 {
                return None;
            }
            let called = Some(words(gift, 16)).filter(|n| !n.is_empty()).unwrap_or_else(|| "un regalo".into());
            alert(name(bytes(body, 7)), AlertKind::TikTokGift { name: called, count: number(body, 5).clamp(1, 100_000) })
        }
        b"WebcastChatMessage" => {
            let author = bytes(body, 2);
            let user = name(author);
            let text = words(body, 3);
            if user.is_empty() || text.is_empty() {
                return None;
            }
            let message = ChatMessage { source: Some("TikTok"), user, text, ..Default::default() };
            Some(Event::Chat(number(bytes(body, 1), 2), message))
        }
        // A count of zero is left out of the message.
        b"WebcastRoomUserSeqMessage" => Some(Event::Viewers(u32::try_from(number(body, 3)).unwrap_or(u32::MAX))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(n: u8, value: &[u8]) -> Vec<u8> {
        assert!(n < 16 && value.len() < 128);
        [&[n << 3 | 2, value.len() as u8][..], value].concat()
    }

    fn frame(method: &[u8], body: &[u8]) -> Vec<u8> {
        let message = [field(1, method), field(2, body)].concat();
        [field(7, b"msg"), field(8, &field(1, &message))].concat()
    }

    #[test]
    fn chat_and_viewers_are_read() {
        let body = [field(1, &[2 << 3, 9]), field(2, &field(3, b"Ana")), field(3, b" hola\n ")].concat();
        let said = ChatMessage { source: Some("TikTok"), user: "Ana".into(), text: "hola".into(), ..Default::default() };
        assert_eq!(events(&frame(b"WebcastChatMessage", &body)), [Event::Chat(9, said)]);
        assert_eq!(events(&frame(b"WebcastRoomUserSeqMessage", &[3 << 3, 7])), [Event::Viewers(7)]);
        assert_eq!(events(&frame(b"WebcastRoomUserSeqMessage", &[])), [Event::Viewers(0)]);
    }

    /// Needs Microsoft Edge and a person: sign in to TikTok in the window while a LIVE is on.
    /// Then it reads for two minutes without a window, and forgets the sign-in.
    #[test]
    #[ignore]
    fn real_account() {
        let profile = std::env::temp_dir().join(format!("live-tiktok-test-{}", std::process::id()));
        let tiktok = TikTok::start(profile.clone());
        tiktok.sign_in();
        let start = Instant::now();
        while tiktok.state().link == TikTokLink::SigningIn && start.elapsed() < Duration::from_secs(300) {
            std::thread::sleep(Duration::from_millis(500));
        }
        println!("signed in: {:?}", tiktok.state());
        let connected = tiktok.state().link == TikTokLink::Connected;
        let (start, mut last) = (Instant::now(), 0);
        while connected && start.elapsed() < Duration::from_secs(120) {
            std::thread::sleep(Duration::from_secs(1));
            if tiktok.revision() != last {
                last = tiktok.revision();
                let lines: Vec<String> = tiktok.messages().iter().map(|m| format!("{}: {}", m.user, m.text)).collect();
                println!("{}s {:?} {lines:?}", start.elapsed().as_secs(), tiktok.state());
            }
        }
        let end = tiktok.state();
        drop(tiktok);
        let _ = std::fs::remove_dir_all(profile);
        assert!(connected && end.viewers.is_some(), "nothing was read: {end:?}");
    }

    #[test]
    fn viewers_come_from_the_audience_request() {
        assert_eq!(audience_total(r#"{"data":{"total":2,"ranks":[]}}"#), Some(2));
        assert_eq!(audience_total(r#"{"data":{}}"#), None);
        assert_eq!(audience_total("<html>"), None);
    }

    #[test]
    fn follows_shares_and_gifts_raise_alerts() {
        let header = |sentence: &[u8]| field(1, &[&[2 << 3, 5][..], &field(8, &field(1, sentence))].concat());
        let ana = field(3, b"Ana");
        let social = |sentence: &[u8]| [header(sentence), field(2, &ana)].concat();
        let raised = |kind| [Event::Alert(5, Alert { kind, user: "Ana".into() })];
        assert_eq!(events(&frame(b"WebcastSocialMessage", &social(b"x_follow"))), raised(AlertKind::TikTokFollow));
        assert_eq!(events(&frame(b"WebcastSocialMessage", &social(b"x_share"))), raised(AlertKind::TikTokShare));
        assert!(events(&frame(b"WebcastSocialMessage", &social(b"x_other"))).is_empty());
        // Three roses in a row: nothing until the row ends.
        let rose = [vec![11 << 3, 1], vec![0x82, 1, 4], b"Rose".to_vec()].concat();
        let gift = |end: u8| [header(b""), field(7, &ana), vec![5 << 3, 3, 9 << 3, end], field(15, &rose)].concat();
        assert!(events(&frame(b"WebcastGiftMessage", &gift(0))).is_empty());
        assert_eq!(events(&frame(b"WebcastGiftMessage", &gift(1))), raised(AlertKind::TikTokGift { name: "Rose".into(), count: 3 }));
    }

    #[test]
    fn each_follower_is_thanked_once() {
        let mut data = Data::default();
        let follow = Alert { kind: AlertKind::TikTokFollow, user: "Ana".into() };
        data.raise(1, follow.clone());
        data.raise(2, follow.clone());
        data.raise(3, Alert { kind: AlertKind::TikTokShare, ..follow });
        assert_eq!(data.alerts.len(), 2);
    }

    #[test]
    fn a_quiet_page_is_opened_again_sooner_while_streaming() {
        let secs = Duration::from_secs;
        assert!(stale(secs(30), Some(secs(60))) && !stale(secs(29), Some(secs(60))));
        assert!(!stale(secs(60), Some(secs(600))) && stale(secs(120), Some(secs(600))));
        assert!(!stale(secs(120), None) && stale(secs(180), None));
    }

    #[test]
    fn broken_messages_are_ignored() {
        assert!(events(b"").is_empty());
        assert!(events(&[0x42, 0xff, 0xff, 0xff, 0xff, 0x0f]).is_empty());
        assert!(events(&[field(7, b"msg"), field(8, &[0x1f, 0x8b, 1])].concat()).is_empty());
        assert!(events(&[0xff; 32]).is_empty());
    }
}
