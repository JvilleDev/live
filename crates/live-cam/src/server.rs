//! The HTTPS server: gives out the camera page and answers its WebRTC offers.

use crate::{PORT, Slots, session};
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const PAGE: &str = include_str!("page.html");
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 16;

static SERVER: Mutex<Option<Slots>> = Mutex::new(None);

/// The pictures of a link, if something is listening on it.
pub(crate) fn slot(token: &str) -> Option<Arc<crate::Slot>> {
    let slots = SERVER.lock().unwrap().clone()?;
    let slot = slots.lock().unwrap().get(token).and_then(Weak::upgrade);
    slot
}

/// The running server's links; it is started once and stays until the program ends.
pub(crate) fn start(data_dir: &Path) -> Result<Slots, String> {
    let mut running = SERVER.lock().unwrap();
    if let Some(slots) = &*running {
        return Ok(slots.clone());
    }
    let config = Arc::new(tls(data_dir)?);
    let listener = TcpListener::bind(("0.0.0.0", PORT)).map_err(|e| format!("port {PORT} is not available ({e})"))?;
    let slots = Slots::default();
    let shared = slots.clone();
    std::thread::Builder::new()
        .name("live-cam-http".into())
        .spawn(move || {
            let open = Arc::new(AtomicUsize::new(0));
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                if open.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    open.fetch_sub(1, Ordering::SeqCst);
                    continue;
                }
                let (config, slots, done) = (config.clone(), shared.clone(), open.clone());
                let spawned = std::thread::Builder::new().name("live-cam-request".into()).spawn(move || {
                    // A phone that has not accepted the certificate yet fails here; that is normal.
                    if let Err(e) = serve(stream, config, &slots) {
                        tracing::debug!(error = %e, "camera request failed");
                    }
                    done.fetch_sub(1, Ordering::SeqCst);
                });
                if spawned.is_err() {
                    open.fetch_sub(1, Ordering::SeqCst);
                }
            }
        })
        .map_err(|e| e.to_string())?;
    tracing::info!(port = PORT, "camera server listening");
    *running = Some(slots.clone());
    Ok(slots)
}

/// The certificate of this machine, made once and kept.
fn tls(data_dir: &Path) -> Result<ServerConfig, String> {
    let (cert_path, key_path) = (data_dir.join("cert.der"), data_dir.join("key.der"));
    // Phones refuse certificates that last too long, so it is renewed before it expires.
    let fresh = std::fs::metadata(&cert_path)
        .and_then(|m| m.modified())
        .is_ok_and(|made| made.elapsed().is_ok_and(|age| age < Duration::from_secs(700 * 86_400)));
    let stored = fresh.then(|| Some((std::fs::read(&cert_path).ok()?, std::fs::read(&key_path).ok()?))).flatten();
    if let Some((cert, key)) = stored {
        if let Ok(config) = server_config(cert, key) {
            return Ok(config);
        }
    }
    let names = std::iter::once("localhost".to_string()).chain(crate::lan_ip().map(|ip| ip.to_string())).collect::<Vec<_>>();
    let mut params = rcgen::CertificateParams::new(names).map_err(|e| e.to_string())?;
    params.distinguished_name.push(rcgen::DnType::CommonName, "Live camera");
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(800);
    let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?.der().to_vec();
    let key = key.serialize_der();
    let kept = std::fs::create_dir_all(data_dir).and_then(|_| std::fs::write(&cert_path, &cert)).and_then(|_| std::fs::write(&key_path, &key));
    if let Err(e) = kept {
        tracing::warn!(error = %e, "the camera certificate could not be saved");
    }
    server_config(cert, key)
}

// `ring` builds without extra C tools; what it lacks (post-quantum keys) a local link can do without.
#[allow(deprecated)]
fn server_config(cert: Vec<u8>, key: Vec<u8>) -> Result<ServerConfig, String> {
    ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))
        .map_err(|e| e.to_string())
}

struct Request {
    method: String,
    path: String,
    /// Identifies the page, and whether it is reconnecting on its own.
    client: String,
    retry: bool,
    body: Vec<u8>,
}

fn read_request(stream: &mut impl Read) -> std::io::Result<Request> {
    let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_string());
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
        if data.len() > MAX_HEAD {
            return Err(bad("headers too long"));
        }
        match stream.read(&mut chunk)? {
            0 => return Err(bad("closed early")),
            n => data.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
    let (mut length, mut client, mut retry) = (0usize, String::new(), false);
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().map_err(|_| bad("bad length"))?,
            "x-client" => client = value.chars().take(64).collect(),
            "x-retry" => retry = value == "1",
            _ => {}
        }
    }
    if length > MAX_BODY {
        return Err(bad("body too long"));
    }
    let mut body = data.split_off(head_end);
    while body.len() < length {
        match stream.read(&mut chunk)? {
            0 => return Err(bad("closed early")),
            n => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(length);
    Ok(Request { method, path, client, retry, body })
}

fn serve(stream: TcpStream, config: Arc<ServerConfig>, slots: &Slots) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let connection = ServerConnection::new(config).map_err(std::io::Error::other)?;
    let mut stream = StreamOwned::new(connection, stream);
    let request = read_request(&mut stream)?;
    let slot = slots.lock().unwrap().get(request.path.trim_start_matches('/')).and_then(Weak::upgrade);
    let (status, kind, body) = match (slot, request.method.as_str()) {
        (None, _) => ("404 Not Found", "text/plain; charset=utf-8", "This camera link is not in use. Check that the source is still in Live.".to_string()),
        (Some(_), "GET") => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
        (Some(slot), "POST") => {
            if request.retry && slot.live() && *slot.client.lock().unwrap() != request.client {
                ("409 Conflict", "text/plain; charset=utf-8", "Another device is using this camera link.".to_string())
            } else {
                match session::answer(&slot, &String::from_utf8_lossy(&request.body)) {
                    Ok(answer) => {
                        *slot.client.lock().unwrap() = request.client;
                        ("200 OK", "application/sdp", answer)
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "camera connection refused");
                        ("400 Bad Request", "text/plain; charset=utf-8", e)
                    }
                }
            }
        }
        _ => ("405 Method Not Allowed", "text/plain; charset=utf-8", String::new()),
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.conn.send_close_notify();
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_request() {
        let mut raw: &[u8] = b"POST /abc HTTP/1.1\r\nContent-Length: 3\r\nX-Client: me\r\nX-Retry: 1\r\n\r\nsdp-and-more";
        let r = read_request(&mut raw).unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str(), r.client.as_str(), r.retry), ("POST", "/abc", "me", true));
        assert_eq!(r.body, b"sdp");
    }
}
