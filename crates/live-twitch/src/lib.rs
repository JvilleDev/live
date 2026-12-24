//! Native Twitch connection: sign-in by device code, channel status, title/category, chat
//! messages, stream key and real-time alerts. Everything runs on its own threads; callers send
//! requests and read `State`.

mod api;
mod events;
mod moderation;

pub use api::{ChannelStatus, User};
pub use events::{Alert, AlertKind};
pub use moderation::{Action, Banned, ChatModes, Moderation};

use api::{Session, Tokens};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel},
    },
    time::{Duration, Instant},
};

const STATUS_EVERY: Duration = Duration::from_secs(30);
const VALIDATE_EVERY: Duration = Duration::from_secs(3600);
const ALERTS_KEPT: usize = 50;

/// Where the session is kept between runs (the app encrypts it).
pub trait TokenStore: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, value: &str) -> Result<(), String>;
    fn clear(&self);
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Login {
    #[default]
    SignedOut,
    Connecting,
    /// Waiting for the user to approve on Twitch.
    Approve { code: String, url: String },
    SignedIn(User),
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub login: Login,
    /// Active shared chat participants, by broadcaster ID, with the host marked.
    pub shared_chat: Vec<(String, String, bool)>,
    pub error: Option<String>,
    /// `None` until the first successful query.
    pub channel: Option<ChannelStatus>,
    /// The last category search and what it found.
    pub categories: Option<(String, Vec<String>)>,
    /// Newest last, each with an increasing sequence number.
    pub alerts: Vec<(u64, Alert)>,
    /// Alert types Twitch refused for this channel.
    pub alerts_unavailable: String,
    /// `None` while signed out, or when the sign-in did not grant moderation.
    pub moderation: Option<Moderation>,
    /// What the last moderation action did.
    pub notice: Option<String>,
    /// How each moderation request ended, numbered so that a repeat is told apart.
    pub moderated: Option<(u64, Result<String, String>)>,
    /// How each chat message sent from here ended, numbered the same way.
    pub chat_sent: Option<(u64, Result<(), String>)>,
    next_alert: u64,
}

#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
}

impl Shared {
    pub(crate) fn update(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
    }

    pub(crate) fn push_alert(&self, alert: Alert) {
        self.update(|s| {
            s.next_alert += 1;
            s.alerts.push((s.next_alert, alert));
            if s.alerts.len() > ALERTS_KEPT {
                s.alerts.remove(0);
            }
        });
    }
}

enum Request {
    SignIn,
    SignOut,
    SetChannel { title: Option<String>, category: Option<String> },
    SendChat(String),
    SearchCategories(String),
    Moderate(Action),
    StreamKey(SyncSender<Result<String, String>>),
}

pub struct Twitch {
    tx: Sender<Request>,
    shared: Arc<Shared>,
}

impl Twitch {
    /// Start the worker; a stored session is resumed.
    pub fn start(store: Arc<dyn TokenStore>) -> Self {
        let shared = Arc::new(Shared::default());
        let (tx, rx) = channel();
        let s = shared.clone();
        if let Err(e) = std::thread::Builder::new().name("twitch".into()).spawn(move || worker(rx, s, store)) {
            tracing::warn!("could not start the Twitch worker: {e}");
        }
        Self { tx, shared }
    }

    pub fn state(&self) -> State {
        self.shared.state.lock().unwrap().clone()
    }

    pub fn sign_in(&self) {
        let _ = self.tx.send(Request::SignIn);
    }

    /// Also cancels a sign-in that is waiting for approval.
    pub fn sign_out(&self) {
        let _ = self.tx.send(Request::SignOut);
    }

    pub fn set_channel(&self, title: Option<String>, category: Option<String>) {
        let _ = self.tx.send(Request::SetChannel { title, category });
    }

    /// The answer is left in [`State::categories`].
    pub fn search_categories(&self, query: &str) {
        let _ = self.tx.send(Request::SearchCategories(query.to_string()));
    }

    pub fn send_chat(&self, message: &str) {
        let message = message.trim();
        if !message.is_empty() {
            let _ = self.tx.send(Request::SendChat(message.chars().take(500).collect()));
        }
    }

    pub fn moderate(&self, action: Action) {
        let _ = self.tx.send(Request::Moderate(action));
    }

    /// Blocks until Twitch answers. The key must never be logged.
    pub fn stream_key(&self) -> Result<String, String> {
        let (reply, rx) = sync_channel(1);
        self.tx.send(Request::StreamKey(reply)).map_err(|_| "Twitch is not available".to_string())?;
        rx.recv_timeout(Duration::from_secs(20)).map_err(|_| "Twitch did not answer".to_string())?
    }

    pub fn test_alert(&self) {
        self.shared.push_alert(Alert { kind: AlertKind::Test, user: "Live".into() });
    }
}

fn next_outcome(state: &State, result: Result<String, String>) -> Option<(u64, Result<String, String>)> {
    Some((state.moderated.as_ref().map_or(0, |m| m.0) + 1, result))
}

/// A signed-in session and its alert listener.
struct Active {
    session: Arc<Session>,
    user: User,
    stop: Arc<AtomicBool>,
    next_status: Instant,
    next_validate: Instant,
    can_moderate: bool,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn activate(session: Session, shared: &Arc<Shared>) -> Result<Active, api::Error> {
    let session = Arc::new(session);
    let granted = session.validate()?;
    let can_moderate = moderation::SCOPES.iter().all(|s| granted.iter().any(|g| g == s));
    let user = session.user()?;
    let stop = Arc::new(AtomicBool::new(false));
    let (s, u, sh, st) = (session.clone(), user.clone(), shared.clone(), stop.clone());
    if let Err(e) = std::thread::Builder::new().name("twitch-alerts".into()).spawn(move || events::run(s, u, sh, st)) {
        tracing::warn!("could not start alerts: {e}");
    }
    shared.update(|s| {
        s.login = Login::SignedIn(user.clone());
        // Filled in with the first status query.
        s.moderation = can_moderate.then(Moderation::default);
        s.error = None;
    });
    Ok(Active { session, user, stop, next_status: Instant::now(), next_validate: Instant::now() + VALIDATE_EVERY, can_moderate })
}

fn signed_out(shared: &Shared, error: Option<String>) {
    shared.update(|s| {
        s.login = Login::SignedOut;
        s.shared_chat.clear();
        s.channel = None;
        s.alerts_unavailable.clear();
        (s.moderation, s.notice) = (None, None);
        s.error = error;
    });
}

/// Wait for the user to approve. Returns `None` if cancelled or expired.
fn device_flow(rx: &Receiver<Request>, shared: &Shared) -> Result<Option<Tokens>, api::Error> {
    shared.update(|s| (s.login, s.error) = (Login::Connecting, None));
    let code = api::request_device_code()?;
    shared.update(|s| s.login = Login::Approve { code: code.user_code.clone(), url: code.verification_url.clone() });
    let deadline = Instant::now() + code.expires_in;
    let mut next = Instant::now() + code.interval;
    while Instant::now() < deadline {
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(Request::SignOut) | Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Ok(Request::StreamKey(reply)) => {
                let _ = reply.send(Err("not signed in to Twitch".into()));
            }
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {
                next = Instant::now() + code.interval;
                if let Some(t) = api::poll_device_code(&code)? {
                    return Ok(Some(t));
                }
            }
        }
    }
    Err(api::Error { status: 0, message: "the code expired, try again".into() })
}

fn worker(rx: Receiver<Request>, shared: Arc<Shared>, store: Arc<dyn TokenStore>) {
    let mut active: Option<Active> = None;
    let mut resume_at = Session::resume(store.clone()).is_some().then(Instant::now);
    loop {
        // Resume the stored session, retrying while Twitch is unreachable.
        if active.is_none() && resume_at.is_some_and(|t| Instant::now() >= t) {
            resume_at = None;
            if let Some(session) = Session::resume(store.clone()) {
                shared.update(|s| s.login = Login::Connecting);
                match activate(session, &shared) {
                    Ok(a) => active = Some(a),
                    Err(e) => {
                        tracing::warn!("could not resume the Twitch session: {e}");
                        if e.expired() {
                            store.clear();
                        } else {
                            resume_at = Some(Instant::now() + Duration::from_secs(30));
                        }
                        signed_out(&shared, Some(e.message));
                    }
                }
            }
        }
        let mut failed: Option<api::Error> = None;
        match rx.recv_timeout(Duration::from_millis(500)) {
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Request::SignIn) => {
                if active.is_none() {
                    resume_at = None;
                    match device_flow(&rx, &shared).and_then(|t| t.map(|t| activate(Session::new(t, store.clone()), &shared)).transpose()) {
                        Ok(Some(a)) => active = Some(a),
                        Ok(None) => signed_out(&shared, None),
                        Err(e) => {
                            tracing::warn!("Twitch sign-in failed: {e}");
                            signed_out(&shared, Some(e.message));
                        }
                    }
                }
            }
            Ok(Request::SignOut) => {
                active = None;
                resume_at = None;
                store.clear();
                signed_out(&shared, None);
            }
            Ok(Request::SetChannel { title, category }) => {
                if let Some(a) = &mut active {
                    match a.session.set_channel(&a.user, title.as_deref(), category.as_deref()) {
                        Ok(()) => {
                            shared.update(|s| s.error = None);
                            a.next_status = Instant::now() + Duration::from_secs(1);
                        }
                        Err(e) => failed = Some(e),
                    }
                }
            }
            Ok(Request::SearchCategories(query)) => {
                if let Some(a) = &active {
                    match a.session.search_categories(&query) {
                        Ok(names) => shared.update(|s| s.categories = Some((query, names))),
                        Err(e) => failed = Some(e),
                    }
                }
            }
            Ok(Request::SendChat(message)) => {
                if let Some(a) = &active {
                    let result = a.session.send_chat(&a.user, &message);
                    let outcome = result.as_ref().map(|_| ()).map_err(|e| e.message.clone());
                    shared.update(|s| s.chat_sent = Some((s.chat_sent.as_ref().map_or(0, |m| m.0) + 1, outcome)));
                    match result {
                        Ok(()) => shared.update(|s| s.error = None),
                        Err(e) => failed = Some(e),
                    }
                }
            }
            Ok(Request::Moderate(action)) => {
                if let Some(a) = &mut active {
                    match a.session.moderate(&a.user, &action) {
                        Ok(()) => {
                            shared.update(|s| (s.error, s.notice) = (None, Some(action.done().into())));
                            shared.update(|s| s.moderated = next_outcome(s, Ok(action.done().into())));
                            let now = a.session.moderation(&a.user);
                            shared.update(|s| s.moderation = Some(now));
                        }
                        Err(e) => {
                            shared.update(|s| s.notice = None);
                            shared.update(|s| s.moderated = next_outcome(s, Err(e.message.clone())));
                            failed = Some(e);
                        }
                    }
                }
            }
            Ok(Request::StreamKey(reply)) => {
                let result = match &active {
                    Some(a) => a.session.stream_key(&a.user).map_err(|e| e.message),
                    None => Err("not signed in to Twitch".into()),
                };
                let _ = reply.send(result);
            }
        }
        if let Some(a) = &mut active {
            if Instant::now() >= a.next_validate {
                a.next_validate = Instant::now() + VALIDATE_EVERY;
                failed = a.session.validate().err().or(failed);
            }
            if Instant::now() >= a.next_status {
                a.next_status = Instant::now() + STATUS_EVERY;
                if a.can_moderate {
                    let now = a.session.moderation(&a.user);
                    shared.update(|s| s.moderation = Some(now));
                }
                let participants = a.session.shared_chat(&a.user).unwrap_or_default();
                shared.update(|s| s.shared_chat = participants);
                match a.session.channel_status(&a.user) {
                    Ok(c) => shared.update(|s| s.channel = Some(c)),
                    Err(e) => {
                        shared.update(|s| s.channel = None);
                        failed = Some(e);
                    }
                }
            }
        }
        if let Some(e) = failed {
            tracing::warn!("Twitch request failed ({}): {e}", e.status);
            if e.expired() {
                active = None;
                store.clear();
                signed_out(&shared, Some(e.message));
            } else {
                shared.update(|s| s.error = Some(e.message));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory(Mutex<Option<String>>);
    impl TokenStore for Memory {
        fn load(&self) -> Option<String> {
            self.0.lock().unwrap().clone()
        }
        fn save(&self, v: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Some(v.into());
            Ok(())
        }
        fn clear(&self) {
            *self.0.lock().unwrap() = None;
        }
    }

    #[test]
    fn signed_out_without_a_stored_session() {
        let t = Twitch::start(Arc::new(Memory(Mutex::new(None))));
        assert_eq!(t.state().login, Login::SignedOut);
        assert!(t.stream_key().is_err());
        t.test_alert();
        t.test_alert();
        assert_eq!(t.state().alerts.iter().map(|a| a.0).collect::<Vec<_>>(), [1, 2]);
    }

    /// Manual check against Twitch: the worker shows the code and can be cancelled.
    #[test]
    #[ignore]
    fn real_sign_in_can_be_cancelled() {
        let t = Twitch::start(Arc::new(Memory(Mutex::new(None))));
        let wait = |want: fn(&Login) -> bool| (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            want(&t.state().login)
        });
        t.sign_in();
        assert!(wait(|l| matches!(l, Login::Approve { .. })), "{:?}", t.state().error);
        t.sign_out();
        assert!(wait(|l| *l == Login::SignedOut));
    }

    /// Manual check against Twitch: asks for a sign-in code for the configured application.
    #[test]
    #[ignore]
    fn real_device_code() {
        let code = api::request_device_code().expect("device code");
        assert!(api::poll_device_code(&code).expect("poll").is_none());
        println!("ok: code of {} characters, approve at {}", code.user_code.len(), code.verification_url.split('?').next().unwrap_or(""));
    }
}
