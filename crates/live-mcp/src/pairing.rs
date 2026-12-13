//! Who may connect over the network: one pairing request at a time, approved on this computer, and
//! the devices approved so far. Only the SHA-256 of each device token is kept.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

/// How long a phone has between `pair/start` and `pair/finish`.
const FINISH_IN: Duration = Duration::from_secs(30);
/// How long the request waits on screen for an answer.
pub const ANSWER_IN: Duration = Duration::from_secs(60);
/// After a refused or ignored request, so that a network peer cannot keep prompting.
const QUIET: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Device {
    id: String,
    name: String,
    token_sha256: String,
}

/// What `lan.json` holds.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    devices: Vec<Device>,
}

/// A request waiting for the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub id: String,
    pub device: String,
    /// The six digits the phone shows too.
    pub code: String,
}

enum Stage {
    Started { commit: [u8; 32], server_nonce: [u8; 16], at: Instant },
    Asking { code: String },
    Decided(bool),
}

struct Request {
    id: String,
    device: String,
    stage: Stage,
}

#[derive(Default)]
struct State {
    saved: Saved,
    request: Option<Request>,
    quiet_until: Option<Instant>,
}

/// A freshly approved device.
pub struct Approved {
    pub device_id: String,
    pub token: String,
}

pub struct Pairing {
    path: PathBuf,
    state: Mutex<State>,
    decided: Condvar,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// The code both sides show. It covers the certificate, so a machine in the middle shows another.
pub fn check_code(cert_sha256: &[u8; 32], client_nonce: &[u8; 16], server_nonce: &[u8; 16]) -> String {
    let digest = Sha256::new().chain_update(cert_sha256).chain_update(client_nonce).chain_update(server_nonce).finalize();
    let number = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    format!("{:06}", number % 1_000_000)
}

/// The name a phone gives itself is shown to the user: keep it short, on one line and unable to
/// reorder the text around it.
fn clean_name(name: &str) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}');
    let name: String = name.chars().filter(|c| !hidden(*c)).take(40).collect();
    match name.trim() {
        "" => "Unnamed device".into(),
        name => name.into(),
    }
}

impl Pairing {
    pub fn load(path: PathBuf) -> Self {
        // An unreadable file means off and nobody paired.
        let saved = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { path, state: Mutex::new(State { saved, ..State::default() }), decided: Condvar::new() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, saved: &Saved) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(saved).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("tmp");
        self.path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&tmp, bytes))
            .and_then(|_| std::fs::rename(&tmp, &self.path))
            .map_err(|e| format!("network access could not be saved: {e}"))
    }

    pub fn enabled(&self) -> bool {
        self.state().saved.enabled
    }

    /// Turning it off also refuses whatever is waiting.
    pub fn set_enabled(&self, enabled: bool) -> Result<(), String> {
        let mut state = self.state();
        state.saved.enabled = enabled;
        if !enabled {
            state.request = None;
            self.decided.notify_all();
        }
        self.save(&state.saved)
    }

    /// `(id, name)` of every paired device.
    pub fn devices(&self) -> Vec<(String, String)> {
        self.state().saved.devices.iter().map(|d| (d.id.clone(), d.name.clone())).collect()
    }

    pub fn revoke(&self, id: &str) -> Result<(), String> {
        let mut state = self.state();
        state.saved.devices.retain(|d| d.id != id);
        self.save(&state.saved)
    }

    /// Whether `token` belongs to a paired device.
    pub fn allows(&self, token: &str) -> bool {
        let hash = hex(&Sha256::digest(token.as_bytes()));
        let state = self.state();
        state.saved.enabled && state.saved.devices.iter().any(|d| d.token_sha256 == hash)
    }

    /// First step: the phone commits to its nonce before it learns ours. Errors are HTTP statuses.
    pub fn start(&self, device: &str, commit: [u8; 32]) -> Result<(String, [u8; 16]), u16> {
        let mut state = self.state();
        if !state.saved.enabled {
            return Err(403);
        }
        if state.quiet_until.is_some_and(|until| Instant::now() < until) {
            return Err(429);
        }
        let busy = state.request.as_ref().is_some_and(|r| match r.stage {
            Stage::Started { at, .. } => at.elapsed() < FINISH_IN,
            _ => true,
        });
        if busy {
            return Err(409);
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        let server_nonce = uuid::Uuid::new_v4().into_bytes();
        state.request = Some(Request { id: id.clone(), device: clean_name(device), stage: Stage::Started { commit, server_nonce, at: Instant::now() } });
        Ok((id, server_nonce))
    }

    /// Second step: the phone reveals its nonce. Blocks until the user answers, at most `wait`.
    pub fn finish(&self, id: &str, client_nonce: [u8; 16], cert_sha256: &[u8; 32], wait: Duration) -> Result<Approved, u16> {
        let mut state = self.state();
        let request = state.request.as_mut().filter(|r| r.id == id).ok_or(404u16)?;
        let Stage::Started { commit, server_nonce, at } = request.stage else { return Err(404) };
        if at.elapsed() >= FINISH_IN {
            state.request = None;
            return Err(408);
        }
        if <[u8; 32]>::from(Sha256::digest(client_nonce)) != commit {
            state.request = None;
            return Err(400);
        }
        request.stage = Stage::Asking { code: check_code(cert_sha256, &client_nonce, &server_nonce) };
        let asking = |s: &mut State| s.request.as_ref().is_some_and(|r| r.id == id && matches!(r.stage, Stage::Asking { .. }));
        let (mut state, _) = self.decided.wait_timeout_while(state, wait, asking).unwrap_or_else(PoisonError::into_inner);
        // Gone only when network access was turned off meanwhile.
        let request = state.request.take().filter(|r| r.id == id).ok_or(403u16)?;
        let answer = match request.stage {
            Stage::Decided(accept) => Some(accept),
            _ => None,
        };
        if answer != Some(true) {
            state.quiet_until = Some(Instant::now() + QUIET);
            return Err(if answer.is_none() { 408 } else { 403 });
        }
        // Two v4 UUIDs: 244 random bits from the OS generator.
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        let device_id = uuid::Uuid::new_v4().simple().to_string();
        state.saved.devices.push(Device { id: device_id.clone(), name: request.device, token_sha256: hex(&Sha256::digest(token.as_bytes())) });
        if let Err(e) = self.save(&state.saved) {
            tracing::warn!("{e}");
            state.saved.devices.pop();
            return Err(500);
        }
        Ok(Approved { device_id, token })
    }

    pub fn pending(&self) -> Option<Pending> {
        let state = self.state();
        let request = state.request.as_ref()?;
        let Stage::Asking { code } = &request.stage else { return None };
        Some(Pending { id: request.id.clone(), device: request.device.clone(), code: code.clone() })
    }

    /// The user's answer. Ignored unless that request is still waiting for one.
    pub fn decide(&self, id: &str, accept: bool) {
        let mut state = self.state();
        if let Some(r) = state.request.as_mut().filter(|r| r.id == id && matches!(r.stage, Stage::Asking { .. })) {
            r.stage = Stage::Decided(accept);
            self.decided.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const CERT: [u8; 32] = [7; 32];
    const NONCE: [u8; 16] = [3; 16];

    fn commit() -> [u8; 32] {
        Sha256::digest(NONCE).into()
    }

    fn pairing() -> Arc<Pairing> {
        let pairing = Arc::new(Pairing::load(std::env::temp_dir().join(format!("live-lan-{}", uuid::Uuid::new_v4())).join("lan.json")));
        pairing.set_enabled(true).unwrap();
        pairing
    }

    /// Run `finish` while answering the prompt as the user would.
    fn answered(pairing: &Arc<Pairing>, id: String, accept: bool) -> Result<Approved, u16> {
        let user = pairing.clone();
        let click = std::thread::spawn(move || {
            loop {
                if let Some(p) = user.pending() {
                    return user.decide(&p.id, accept);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let result = pairing.finish(&id, NONCE, &CERT, Duration::from_secs(5));
        click.join().unwrap();
        result
    }

    #[test]
    fn code_is_stable_and_covers_the_certificate() {
        // The same vector the Android client has to reproduce.
        let cert: [u8; 32] = Sha256::digest(b"cert").into();
        let client: [u8; 16] = std::array::from_fn(|i| i as u8);
        let server: [u8; 16] = std::array::from_fn(|i| 16 + i as u8);
        let code = check_code(&cert, &client, &server);
        assert_eq!(code, "235962");
        assert_ne!(code, check_code(&CERT, &client, &server));
    }

    #[test]
    fn accepted_device_gets_a_token_until_revoked() {
        let pairing = pairing();
        let (id, _) = pairing.start("Phone", commit()).unwrap();
        let approved = answered(&pairing, id, true).unwrap();
        assert!(pairing.allows(&approved.token));
        assert!(!pairing.allows("something else"));
        let file = std::fs::read_to_string(&pairing.path).unwrap();
        assert!(!file.contains(&approved.token), "the token must not be stored");
        // It survives a restart.
        assert!(Pairing::load(pairing.path.clone()).allows(&approved.token));
        pairing.set_enabled(false).unwrap();
        assert!(!pairing.allows(&approved.token));
        pairing.set_enabled(true).unwrap();
        pairing.revoke(&approved.device_id).unwrap();
        assert!(!pairing.allows(&approved.token));
    }

    #[test]
    fn refusals() {
        let pairing = pairing();
        let (id, _) = pairing.start("Phone", commit()).unwrap();
        assert_eq!(pairing.start("Other", commit()).err(), Some(409));
        assert_eq!(pairing.finish("nope", NONCE, &CERT, Duration::ZERO).err(), Some(404));
        assert_eq!(pairing.finish(&id, [9; 16], &CERT, Duration::ZERO).err(), Some(400));
        let (id, _) = pairing.start("Phone", commit()).unwrap();
        assert_eq!(answered(&pairing, id, false).err(), Some(403));
        assert_eq!(pairing.start("Phone", commit()).err(), Some(429));
        assert!(pairing.devices().is_empty());
    }

    #[test]
    fn unanswered_and_disabled() {
        let pairing = pairing();
        let (id, _) = pairing.start("Phone", commit()).unwrap();
        assert_eq!(pairing.finish(&id, NONCE, &CERT, Duration::from_millis(10)).err(), Some(408));
        assert!(pairing.pending().is_none());
        pairing.set_enabled(false).unwrap();
        assert_eq!(pairing.start("Phone", commit()).err(), Some(403));
    }

    #[test]
    fn names_and_hex() {
        assert_eq!(clean_name("  Pixel\n\u{202e}8  "), "Pixel8");
        assert_eq!(clean_name("\u{200b}"), "Unnamed device");
        assert_eq!(unhex::<2>("0aFf"), Some([10, 255]));
        assert_eq!(unhex::<2>("+aff"), None);
        assert_eq!(unhex::<2>("0af"), None);
    }
}
