//! A phone's camera as a video source, over the local network.
//!
//! The phone opens an `https://` page served from this machine (browsers only give out the
//! camera on a secure origin, hence TLS with a self-signed certificate) and sends its picture
//! back over WebRTC as H.264. Video only. Everything stays on the local network.
//!
//! A link carries a random token. Tokens are secrets: never log them.

mod server;
mod session;
mod tune;

pub use tune::{Control, Look, Tune};

use std::{
    collections::HashMap,
    net::{IpAddr, UdpSocket},
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

pub const PORT: u16 = 47801;
/// Without a new picture for this long the phone counts as gone.
const STALE: Duration = Duration::from_secs(3);

/// The address of this machine on the local network.
pub fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    // Connecting a UDP socket sends nothing; it only picks the interface of the default route.
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// What to open on the phone. `None` without a network.
pub fn link(token: &str) -> Option<String> {
    Some(format!("https://{}:{PORT}/{token}", lan_ip()?))
}

/// Whether `token` can be part of a link.
pub fn valid_token(token: &str) -> bool {
    (16..=64).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[derive(Default)]
struct Frame {
    width: u32,
    height: u32,
    /// BGRA, `width * height * 4` bytes.
    pixels: Vec<u8>,
    at: Option<Instant>,
}

/// What one link receives.
#[derive(Default)]
struct Slot {
    frame: Mutex<Frame>,
    seq: AtomicU64,
    /// Number of the newest connection; older ones stop.
    session: AtomicU64,
    /// The page that made the newest connection.
    client: Mutex<String>,
    tune: Mutex<Tune>,
    /// Counts changes of `tune`, so that the connection knows when to send it.
    tune_version: AtomicU64,
    /// What the connected phone offers.
    controls: Mutex<Option<Arc<Vec<Control>>>>,
}

impl Slot {
    fn live(&self) -> bool {
        self.frame.lock().unwrap().at.is_some_and(|at| at.elapsed() < STALE)
    }
}

type Slots = Arc<Mutex<HashMap<String, Weak<Slot>>>>;

/// One link being listened on, until dropped.
pub struct Camera {
    slot: Arc<Slot>,
}

impl Camera {
    /// Starts the server on first use. `data_dir` keeps the certificate, so that a phone has to
    /// accept it only once.
    pub fn open(data_dir: &Path, token: &str) -> Result<Self, String> {
        if !valid_token(token) {
            return Err("the camera link is not valid".into());
        }
        let slots = server::start(data_dir)?;
        let mut slots = slots.lock().unwrap();
        slots.retain(|_, slot| slot.strong_count() > 0);
        let slot = slots.get(token).and_then(Weak::upgrade).unwrap_or_default();
        slots.insert(token.to_string(), Arc::downgrade(&slot));
        Ok(Self { slot })
    }

    /// Choose the lens, the camera controls and the picture adjustments.
    pub fn set(&self, tune: Tune) {
        let mut current = self.slot.tune.lock().unwrap();
        if *current != tune {
            *current = tune;
            self.slot.tune_version.fetch_add(1, Ordering::Release);
        }
    }

    /// The controls of the connected phone, once it has told.
    pub fn controls(&self) -> Option<Arc<Vec<Control>>> {
        self.slot.controls.lock().unwrap().clone()
    }

    /// Whether pictures are arriving.
    pub fn live(&self) -> bool {
        self.slot.live()
    }

    /// Size of the newest picture.
    pub fn size(&self) -> (u32, u32) {
        let frame = self.slot.frame.lock().unwrap();
        (frame.width, frame.height)
    }

    /// Hand the newest picture (width, height, BGRA) to `use_frame` if it is newer than `seen`.
    pub fn read_new(&self, seen: &mut u64, use_frame: impl FnOnce(u32, u32, &[u8])) -> bool {
        let seq = self.slot.seq.load(Ordering::Acquire);
        if seq == *seen {
            return false;
        }
        *seen = seq;
        let frame = self.slot.frame.lock().unwrap();
        use_frame(frame.width, frame.height, &frame.pixels);
        true
    }
}

/// A reduced copy of a link's newest picture (width, height, BGRA), if it is newer than `seen`.
/// Neither side is longer than `max_side`.
pub fn preview(token: &str, max_side: u32, seen: &mut u64) -> Option<(u32, u32, Vec<u8>)> {
    let slot = server::slot(token)?;
    let seq = slot.seq.load(Ordering::Acquire);
    if seq == *seen {
        return None;
    }
    *seen = seq;
    let frame = slot.frame.lock().unwrap();
    reduce(frame.width, frame.height, &frame.pixels, max_side)
}

/// Every n-th pixel of every n-th row.
fn reduce(width: u32, height: u32, bgra: &[u8], max_side: u32) -> Option<(u32, u32, Vec<u8>)> {
    let every = width.max(height).div_ceil(max_side.max(1)).max(1) as usize;
    let (w, h) = (width as usize / every, height as usize / every);
    if w == 0 || h == 0 || bgra.len() != width as usize * height as usize * 4 {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &bgra[y * every * width as usize * 4..];
        for x in 0..w {
            out.extend_from_slice(&row[x * every * 4..][..4]);
        }
    }
    Some((w as u32, h as u32, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_pictures() {
        let pixels: Vec<u8> = (0..4 * 2).flat_map(|i| [i, i, i, 255]).collect();
        assert_eq!(reduce(4, 2, &pixels, 2), Some((2, 1, vec![0, 0, 0, 255, 2, 2, 2, 255])));
    }

    #[test]
    fn tokens_are_plain_words() {
        assert!(valid_token("0123456789abcdef"));
        assert!(!valid_token("short"));
        assert!(!valid_token("0123456789abcde/"));
    }
}
