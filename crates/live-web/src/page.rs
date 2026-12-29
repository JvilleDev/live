//! One web page rendered off screen, delivering its latest picture.

use crate::Host;
use serde_json::{Value, json};
use std::{
    net::TcpStream,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

/// OBS's default style for browser sources: no background, no margin, no scrollbars.
const BASE_CSS: &str = "body { background-color: rgba(0, 0, 0, 0); margin: 0px auto; overflow: hidden; }";
/// Discord's official voice overlay talks to the Discord app on this PC, which browsers block
/// unless allowed. Only this site is allowed, and only inside Live's private browser.
const DISCORD_OVERLAY: &str = "https://streamkit.discord.com";
const RETRY: Duration = Duration::from_secs(5);
/// Animated pages are limited to about 30 pictures per second.
const FRAME_INTERVAL: Duration = Duration::from_millis(32);

#[derive(Debug, Clone, PartialEq)]
pub struct PageSpec {
    pub url: String,
    pub width: u32,
    pub height: u32,
    /// Extra style applied on top of the page's own.
    pub css: String,
}

#[derive(Default)]
struct Shared {
    /// Sequence number and straight-alpha BGRA of the latest frame.
    frame: Mutex<(u64, Vec<u8>)>,
    error: Mutex<Option<String>>,
    stop: AtomicBool,
}

pub struct Page {
    pub width: u32,
    pub height: u32,
    shared: Arc<Shared>,
}

impl Page {
    pub fn open(host: Arc<Host>, spec: PageSpec) -> Result<Self, String> {
        let (width, height) = (spec.width.clamp(16, 4096), spec.height.clamp(16, 4096));
        let spec = PageSpec { width, height, ..spec };
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        std::thread::Builder::new()
            .name("web-page".into())
            .spawn(move || run(&host, &spec, &s))
            .map_err(|e| e.to_string())?;
        Ok(Self { width, height, shared })
    }

    /// Hand the latest frame to `f` if it is newer than `seen`.
    pub fn read_new(&self, seen: &mut u64, f: impl FnOnce(&[u8])) {
        let frame = self.shared.frame.lock().unwrap();
        if frame.0 != *seen {
            *seen = frame.0;
            f(&frame.1);
        }
    }

    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

fn run(host: &Host, spec: &PageSpec, shared: &Shared) {
    while !shared.stop.load(Ordering::Relaxed) {
        let result = host.endpoint().and_then(|e| Cdp::connect(&e)).and_then(|mut cdp| {
            let target = cdp.call(None, "Target.createTarget", json!({ "url": "about:blank", "newWindow": true, "width": spec.width, "height": spec.height }))?;
            let target = target["targetId"].as_str().ok_or("no page was created")?.to_string();
            let result = show(&mut cdp, &target, spec, shared);
            let _ = cdp.call(None, "Target.closeTarget", json!({ "targetId": target }));
            result
        });
        if let Err(e) = result {
            // Show nothing rather than a stale picture or a browser error page.
            let mut frame = shared.frame.lock().unwrap();
            frame.0 += 1;
            frame.1 = vec![0; spec.width as usize * spec.height as usize * 4];
            drop(frame);
            *shared.error.lock().unwrap() = Some(e);
        }
        let until = Instant::now() + RETRY;
        while Instant::now() < until && !shared.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn needs_local_access(url: &str) -> bool {
    url.strip_prefix(DISCORD_OVERLAY).is_some_and(|rest| rest.starts_with('/'))
}

/// Load the page in `target` and forward its frames until stopped or broken.
fn show(cdp: &mut Cdp, target: &str, spec: &PageSpec, shared: &Shared) -> Result<(), String> {
    let attached = cdp.call(None, "Target.attachToTarget", json!({ "targetId": target, "flatten": true }))?;
    let session = attached["sessionId"].as_str().ok_or("could not attach to the page")?.to_string();
    let s = Some(session.as_str());
    if needs_local_access(&spec.url) {
        // The permission's name differs between browser versions.
        for name in ["local-network-access", "loopback-network", "local-network"] {
            let _ = cdp.call(None, "Browser.setPermission", json!({ "permission": { "name": name }, "setting": "granted", "origin": DISCORD_OVERLAY }));
        }
    }
    cdp.call(s, "Page.enable", json!({}))?;
    cdp.call(s, "Emulation.setDeviceMetricsOverride", json!({ "width": spec.width, "height": spec.height, "deviceScaleFactor": 1, "mobile": false }))?;
    cdp.call(s, "Emulation.setDefaultBackgroundColorOverride", json!({ "color": { "r": 0, "g": 0, "b": 0, "a": 0 } }))?;
    let css = format!("{BASE_CSS}\n{}", spec.css);
    let script = format!(
        "document.addEventListener('DOMContentLoaded', () => {{ const s = document.createElement('style'); s.textContent = {}; document.head.appendChild(s); }});",
        Value::String(css)
    );
    cdp.call(s, "Page.addScriptToEvaluateOnNewDocument", json!({ "source": script }))?;
    let loaded = cdp.call(s, "Page.navigate", json!({ "url": spec.url }))?;
    if let Some(reason) = loaded["errorText"].as_str().filter(|e| !e.is_empty()) {
        return Err(format!("the page could not be loaded ({reason})"));
    }
    *shared.error.lock().unwrap() = None;
    // A page behind another one is not painted.
    cdp.call(s, "Page.bringToFront", json!({}))?;
    // Right after navigating the new document may not be active yet.
    let started = Instant::now();
    while let Err(e) = cdp.call(s, "Page.startScreencast", json!({ "format": "png", "maxWidth": spec.width, "maxHeight": spec.height })) {
        if started.elapsed() > Duration::from_secs(10) {
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut acked = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) {
        // Events that arrived while waiting for a reply come first.
        let event = match cdp.events.pop_front() {
            Some(e) => e,
            None => match cdp.read()? {
                Some(e) => e,
                None => continue,
            },
        };
        match event["method"].as_str() {
            Some("Page.screencastFrame") => {
                let params = &event["params"];
                // The browser sends the next frame only after this reply, which paces it.
                std::thread::sleep(FRAME_INTERVAL.saturating_sub(acked.elapsed()));
                acked = Instant::now();
                cdp.send(s, "Page.screencastFrameAck", json!({ "sessionId": params["sessionId"] }))?;
                if let Some(bgra) = params["data"].as_str().and_then(|d| decode(d, spec.width, spec.height)) {
                    let mut frame = shared.frame.lock().unwrap();
                    frame.0 += 1;
                    frame.1 = bgra;
                }
            }
            Some("Inspector.targetCrashed") => return Err("the page crashed".into()),
            Some("Target.detachedFromTarget") => return Err("the page was closed".into()),
            _ => {}
        }
    }
    Ok(())
}

/// A base64 PNG as `width` x `height` BGRA (padded or cut if the browser rounded the size).
fn decode(data: &str, width: u32, height: u32) -> Option<Vec<u8>> {
    let png = base64(data)?;
    let rgba = image::load_from_memory_with_format(&png, image::ImageFormat::Png).ok()?.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = vec![0u8; width as usize * height as usize * 4];
    let row = w.min(width) as usize * 4;
    for y in 0..h.min(height) as usize {
        let from = &rgba.as_raw()[y * w as usize * 4..][..row];
        let to = &mut out[y * width as usize * 4..][..row];
        for (t, f) in to.chunks_exact_mut(4).zip(from.chunks_exact(4)) {
            t.copy_from_slice(&[f[2], f[1], f[0], f[3]]);
        }
    }
    Some(out)
}

pub(crate) fn base64(data: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in data.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// A DevTools protocol connection.
pub(crate) struct Cdp {
    socket: WebSocket<TcpStream>,
    next_id: u64,
    pub(crate) events: std::collections::VecDeque<Value>,
}

impl Cdp {
    pub(crate) fn connect(endpoint: &str) -> Result<Self, String> {
        let address = endpoint.strip_prefix("ws://").and_then(|r| r.split('/').next()).ok_or("bad browser address")?;
        let tcp = TcpStream::connect(address).map_err(|e| format!("browser connection: {e}"))?;
        tcp.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
        let (socket, _) = tungstenite::client(endpoint, tcp).map_err(|e| format!("browser connection: {e}"))?;
        socket.get_ref().set_read_timeout(Some(Duration::from_millis(200))).map_err(|e| e.to_string())?;
        Ok(Self { socket, next_id: 0, events: Default::default() })
    }

    pub(crate) fn send(&mut self, session: Option<&str>, method: &str, params: Value) -> Result<u64, String> {
        self.next_id += 1;
        let mut message = json!({ "id": self.next_id, "method": method, "params": params });
        if let Some(s) = session {
            message["sessionId"] = s.into();
        }
        self.socket.send(Message::Text(message.to_string().into())).map_err(|e| format!("browser connection: {e}"))?;
        Ok(self.next_id)
    }

    /// The next message, or `None` if nothing arrived in time.
    pub(crate) fn read(&mut self) -> Result<Option<Value>, String> {
        match self.socket.read() {
            Ok(Message::Text(t)) => Ok(serde_json::from_str(t.as_str()).ok()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
            Err(e) => Err(format!("browser connection: {e}")),
        }
    }

    pub(crate) fn call(&mut self, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
        let id = self.send(session, method, params)?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            let Some(mut message) = self.read()? else { continue };
            if message["id"].as_u64() == Some(id) {
                if message["error"].is_object() {
                    return Err(format!("{method} was refused by the browser: {}", message["error"]["message"].as_str().unwrap_or("")));
                }
                return Ok(message["result"].take());
            }
            if message["method"].is_string() {
                self.events.push_back(message);
            }
        }
        Err("the browser did not answer".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_discord_overlay_reaches_this_pc() {
        assert!(needs_local_access("https://streamkit.discord.com/overlay/voice/1/2"));
        assert!(!needs_local_access("https://streamkit.discord.com.evil.example/overlay"));
        assert!(!needs_local_access("https://streamlabs.com/widgets/chat-box"));
    }

    #[test]
    fn base64_and_frame_decoding() {
        assert_eq!(base64("TWFu").unwrap(), b"Man");
        assert_eq!(base64("TWE=").unwrap(), b"Ma");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 1, image::Rgba([1, 2, 3, 4])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let encoded: String = png
            .into_inner()
            .chunks(3)
            .flat_map(|c| {
                let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
                (0..4).map(move |i| if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' })
            })
            .collect();
        // Padded to the requested size, channels swapped to BGRA.
        assert_eq!(decode(&encoded, 3, 1).unwrap(), [3, 2, 1, 4, 3, 2, 1, 4, 0, 0, 0, 0]);
    }

    /// Needs Microsoft Edge. Renders a local page and checks transparency, CSS and updates.
    #[test]
    #[ignore]
    fn real_browser() {
        let profile = std::env::temp_dir().join(format!("live-web-test-{}", std::process::id()));
        let host = Arc::new(Host::new(profile.clone()));
        let url = "data:text/html,<body><div id=a style='position:fixed;left:0;top:0;width:50px;height:50px;background:%23ff0000'></div><div id=b></div></body>";
        let css = "#b { position: fixed; left: 100px; top: 0; width: 50px; height: 50px; background: rgb(0, 255, 0); }";
        let page = Page::open(host, PageSpec { url: url.into(), width: 200, height: 100, css: css.into() }).unwrap();
        let (mut seen, mut got) = (0, Vec::new());
        let start = Instant::now();
        let pixel = |p: &[u8], x: usize, y: usize| p[(y * 200 + x) * 4..][..4].to_vec();
        while start.elapsed() < Duration::from_secs(20) {
            page.read_new(&mut seen, |p| got = p.to_vec());
            if !got.is_empty() && pixel(&got, 120, 10) == [0, 255, 0, 255] {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("first picture after {:?}, error {:?}", start.elapsed(), page.error());
        assert_eq!(pixel(&got, 10, 10), [0, 0, 255, 255], "red box");
        assert_eq!(pixel(&got, 120, 10), [0, 255, 0, 255], "injected css");
        assert_eq!(pixel(&got, 180, 80)[3], 0, "transparent background");
        drop(page);
        std::thread::sleep(Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(profile);
    }
}
