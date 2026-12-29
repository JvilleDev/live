//! A site the user is signed in to, in a browser of its own: a window to sign in once, then the
//! same page hidden, handing over what arrives on its live connection.

use crate::{
    Host,
    page::{Cdp, base64},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::Path,
    time::{Duration, Instant},
};

/// A page that has sent nothing for this long is loaded again.
const SILENCE: Duration = Duration::from_secs(60);

/// The site to visit and how to tell that somebody is signed in to it.
#[derive(Debug, Clone, Copy)]
pub struct Site {
    pub url: &'static str,
    /// The cookie the site sets for a signed-in visitor. Only whether it exists is looked at.
    pub cookie: &'static str,
    /// Part of the address of the requests whose answers are reported.
    pub answers: &'static str,
}

/// What the hidden page reports.
#[derive(Debug)]
pub enum Visit<'a> {
    /// A binary message of one of the page's live connections.
    Frame(&'a [u8]),
    /// The text the page got from one of the requests named by `Site::answers`.
    Answer(&'a str),
    /// Nothing has arrived for a while.
    Silent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisitError {
    SignedOut,
    Failed(String),
}

impl From<String> for VisitError {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

/// Show the site in a window until the user has signed in (true), closed it or `stop` says so
/// (false). `profile` keeps the sign-in.
pub fn sign_in(profile: &Path, site: Site, stop: &dyn Fn() -> bool) -> Result<bool, String> {
    let host = Host::windowed(profile.to_path_buf());
    let mut cdp = Cdp::connect(&host.endpoint()?)?;
    let session = open(&mut cdp, site.url)?;
    let mut signed = false;
    while !stop() && !signed {
        // Failing means the window is gone.
        match has_cookie(&mut cdp, &session, site) {
            Ok(found) => signed = found,
            Err(_) => break,
        }
        cdp.events.clear();
        std::thread::sleep(Duration::from_millis(500));
    }
    if signed {
        // Let the site finish writing its sign-in.
        std::thread::sleep(Duration::from_secs(3));
    }
    close(&mut cdp, &host);
    Ok(signed)
}

/// Keep the site open without a window until `stop` says so.
pub fn watch(profile: &Path, site: Site, stop: &dyn Fn() -> bool, on: &mut dyn FnMut(Visit)) -> Result<(), VisitError> {
    let host = Host::new(profile.to_path_buf());
    let mut cdp = Cdp::connect(&host.endpoint()?)?;
    let session = open(&mut cdp, site.url)?;
    let result = listen(&mut cdp, &session, site, stop, on);
    close(&mut cdp, &host);
    result
}

fn listen(cdp: &mut Cdp, session: &str, site: Site, stop: &dyn Fn() -> bool, on: &mut dyn FnMut(Visit)) -> Result<(), VisitError> {
    let mut heard = Instant::now();
    // Requests whose answer is wanted and still arriving.
    let mut wanted = HashSet::new();
    let mut checked = Instant::now();
    // Give the page a moment to restore the sign-in before asking.
    let mut check = Duration::from_secs(5);
    while !stop() {
        if checked.elapsed() >= check {
            (checked, check) = (Instant::now(), Duration::from_secs(30));
            if !has_cookie(cdp, session, site)? {
                return Err(VisitError::SignedOut);
            }
        }
        if heard.elapsed() >= SILENCE {
            heard = Instant::now();
            on(Visit::Silent);
            cdp.call(Some(session), "Page.reload", json!({}))?;
        }
        let event = match cdp.events.pop_front() {
            Some(e) => e,
            None => match cdp.read()? {
                Some(e) => e,
                None => continue,
            },
        };
        let request = event["params"]["requestId"].as_str().unwrap_or_default();
        match event["method"].as_str() {
            Some("Network.responseReceived") if event["params"]["response"]["url"].as_str().is_some_and(|u| u.contains(site.answers)) => {
                wanted.insert(request.to_string());
            }
            Some("Network.loadingFailed") => {
                wanted.remove(request);
            }
            Some("Network.loadingFinished") if wanted.remove(request) => {
                // The browser may have dropped the answer already; the page asks again soon.
                if let Ok(body) = cdp.call(Some(session), "Network.getResponseBody", json!({ "requestId": request })) {
                    if let Some(text) = body["body"].as_str() {
                        on(Visit::Answer(text));
                    }
                }
            }
            Some("Network.webSocketFrameReceived") => {
                if let Some(bytes) = binary(&event["params"]["response"]) {
                    heard = Instant::now();
                    on(Visit::Frame(&bytes));
                }
            }
            Some("Inspector.targetCrashed") => return Err(VisitError::Failed("the page crashed".into())),
            Some("Target.detachedFromTarget") => return Err(VisitError::Failed("the page was closed".into())),
            _ => {}
        }
    }
    Ok(())
}

/// The bytes of a binary WebSocket message.
fn binary(response: &Value) -> Option<Vec<u8>> {
    (response["opcode"].as_f64() == Some(2.0)).then(|| response["payloadData"].as_str().and_then(base64))?
}

/// Load `url` in the browser's own page, listening to its connections from the start.
fn open(cdp: &mut Cdp, url: &str) -> Result<String, String> {
    let started = Instant::now();
    let target = loop {
        let targets = cdp.call(None, "Target.getTargets", json!({}))?;
        let page = targets["targetInfos"].as_array().and_then(|all| all.iter().find(|t| t["type"] == "page"));
        if let Some(id) = page.and_then(|t| t["targetId"].as_str()) {
            break id.to_string();
        }
        if started.elapsed() > Duration::from_secs(10) {
            return Err("the browser opened no page".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let attached = cdp.call(None, "Target.attachToTarget", json!({ "targetId": target, "flatten": true }))?;
    let session = attached["sessionId"].as_str().ok_or("could not attach to the page")?.to_string();
    cdp.call(Some(&session), "Network.enable", json!({}))?;
    cdp.call(Some(&session), "Page.navigate", json!({ "url": url }))?;
    Ok(session)
}

fn has_cookie(cdp: &mut Cdp, session: &str, site: Site) -> Result<bool, String> {
    let found = cdp.call(Some(session), "Network.getCookies", json!({ "urls": [site.url] }))?;
    Ok(found["cookies"].as_array().is_some_and(|all| all.iter().any(|c| c["name"] == site.cookie && c["value"].as_str().is_some_and(|v| !v.is_empty()))))
}

/// Ask the browser to close by itself, so that it writes the sign-in to disk.
fn close(cdp: &mut Cdp, host: &Host) {
    let _ = cdp.send(None, "Browser.close", json!({}));
    host.wait(Duration::from_secs(5));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_binary_messages_are_read() {
        assert_eq!(binary(&json!({ "opcode": 2, "payloadData": "TWFu" })).unwrap(), b"Man");
        assert_eq!(binary(&json!({ "opcode": 1, "payloadData": "TWFu" })), None);
    }
}
