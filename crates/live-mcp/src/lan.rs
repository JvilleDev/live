//! Optional access from the local network, off unless the user turns it on: HTTPS with a
//! self-signed certificate the phone pins when pairing, a token per device that the user can take
//! back, and UDP discovery. The loopback server and its token are not involved.

use crate::{
    http,
    pairing::{self, ANSWER_IN, Pairing, Pending},
    ws,
};
use rustls::{
    ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub const PORT: u16 = 47802;
pub const DISCOVERY_PORT: u16 = 47803;
const DISCOVER: &[u8] = b"LIVE_DISCOVER 1";
const MAX_CONNECTIONS: usize = 16;
/// Live views stay open, so they may not take every connection.
const MAX_VIEWERS: usize = 4;
/// For the handshake and the whole request, so that a slow peer cannot hold a connection.
const READ_WITHIN: Duration = Duration::from_secs(10);

type Handler = Box<dyn Fn(&Value) -> Option<Value> + Send + Sync>;

struct Running {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    port: u16,
    #[cfg_attr(not(test), allow(dead_code))]
    discovery_port: u16,
}

/// What the settings show.
pub struct Status {
    pub enabled: bool,
    /// Where phones connect, while listening and on a network.
    pub address: Option<String>,
    /// Why it is enabled but not listening.
    pub error: Option<String>,
    /// `(id, name)` of every paired device.
    pub devices: Vec<(String, String)>,
}

pub struct Lan {
    pairing: Pairing,
    tls: Arc<ServerConfig>,
    cert_sha256: [u8; 32],
    handler: Handler,
    source: Arc<dyn ws::Source>,
    viewers: AtomicUsize,
    ports: (u16, u16),
    running: Mutex<Option<Running>>,
    error: Mutex<Option<String>>,
}

impl std::fmt::Debug for Lan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lan").finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Lan {
    /// Keeps its files in `dir`, and starts listening if it was left on.
    pub(crate) fn open(dir: &Path, ports: (u16, u16), handler: Handler, source: Arc<dyn ws::Source>) -> Result<Arc<Self>, String> {
        let (cert, key) = certificate(dir)?;
        let lan = Arc::new(Self {
            pairing: Pairing::load(dir.join("lan.json")),
            cert_sha256: Sha256::digest(&cert).into(),
            tls: Arc::new(server_config(cert, key)?),
            handler,
            source,
            viewers: AtomicUsize::new(0),
            ports,
            running: Mutex::new(None),
            error: Mutex::new(None),
        });
        if lan.pairing.enabled() {
            if let Err(e) = lan.listen() {
                tracing::warn!("network access not started: {e}");
                *lock(&lan.error) = Some(e);
            }
        }
        Ok(lan)
    }

    pub fn status(&self) -> Status {
        let port = lock(&self.running).as_ref().map(|r| r.port);
        Status {
            enabled: self.pairing.enabled(),
            address: port.and_then(|port| Some(format!("{}:{port}", live_cam::lan_ip()?))),
            error: lock(&self.error).clone(),
            devices: self.pairing.devices(),
        }
    }

    pub fn set_enabled(self: &Arc<Self>, enabled: bool) -> Result<(), String> {
        *lock(&self.error) = None;
        if enabled {
            self.listen()?;
            self.pairing.set_enabled(true).inspect_err(|_| self.close())
        } else {
            let saved = self.pairing.set_enabled(false);
            self.close();
            saved
        }
    }

    pub fn revoke(&self, device_id: &str) -> Result<(), String> {
        self.pairing.revoke(device_id)
    }

    /// The request to put in front of the user, if any.
    pub fn pending(&self) -> Option<Pending> {
        self.pairing.pending()
    }

    pub fn decide(&self, request_id: &str, accept: bool) {
        self.pairing.decide(request_id, accept);
    }

    fn listen(self: &Arc<Self>) -> Result<(), String> {
        let mut running = lock(&self.running);
        if running.is_some() {
            return Ok(());
        }
        let (port, discovery) = self.ports;
        let listener = TcpListener::bind(("0.0.0.0", port)).map_err(|e| format!("port {port} is not available ({e})"))?;
        let udp = UdpSocket::bind(("0.0.0.0", discovery)).map_err(|e| format!("port {discovery} is not available ({e})"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let discovery_port = udp.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        udp.set_read_timeout(Some(Duration::from_millis(100))).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let (lan, stopped) = (self.clone(), stop.clone());
        let server = std::thread::Builder::new().name("live-mcp-lan".into()).spawn(move || lan.accept(listener, &stopped)).map_err(|e| e.to_string())?;
        let stopped = stop.clone();
        let discovery = std::thread::Builder::new().name("live-mcp-discovery".into()).spawn(move || announce(udp, port, &stopped)).map_err(|e| e.to_string())?;
        *running = Some(Running { stop, threads: vec![server, discovery], port, discovery_port });
        tracing::info!(port, "network access listening");
        Ok(())
    }

    /// Stop listening, and wait until the ports are free again.
    fn close(&self) {
        let Some(running) = lock(&self.running).take() else { return };
        running.stop.store(true, Ordering::SeqCst);
        for thread in running.threads {
            let _ = thread.join();
        }
    }

    fn accept(self: Arc<Self>, listener: TcpListener, stop: &AtomicBool) {
        let open = Arc::new(AtomicUsize::new(0));
        while !stop.load(Ordering::SeqCst) {
            let Ok((stream, peer)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            };
            if !local_network(peer.ip()) || open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                continue;
            }
            open.fetch_add(1, Ordering::SeqCst);
            let (lan, done) = (self.clone(), open.clone());
            let spawned = std::thread::Builder::new().name("live-mcp-lan-request".into()).spawn(move || {
                // Port scans and phones that reject the certificate end here.
                if let Err(e) = lan.serve(stream) {
                    tracing::debug!(error = %e, "network request failed");
                }
                done.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                open.fetch_sub(1, Ordering::SeqCst);
            }
        }
    }

    fn serve(&self, stream: TcpStream) -> io::Result<()> {
        // Windows hands down the listener's non-blocking mode.
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(READ_WITHIN))?;
        let local = stream.local_addr()?;
        let connection = ServerConnection::new(self.tls.clone()).map_err(io::Error::other)?;
        let mut tls = StreamOwned::new(connection, Deadline { stream, until: Instant::now() + READ_WITHIN, poll: None });
        let request = http::read(&mut tls);
        if let Ok(request) = &request {
            if request.path == "/ws" {
                return self.watch(tls, request, local);
            }
        }
        let mut approved = None;
        let (status, body) = match request {
            Ok(request) => self.answer(&request, local, &mut approved),
            Err(status) => (status, None),
        };
        // Waiting for the user does not count against the peer.
        tls.sock.until = Instant::now() + READ_WITHIN;
        let sent = http::respond(&mut tls, status, body.as_ref()).and_then(|_| {
            tls.conn.send_close_notify();
            tls.flush()
        });
        // A token that never reached its phone must not stay valid.
        if let (Err(_), Some(device_id)) = (&sent, approved) {
            let _ = self.pairing.revoke(&device_id);
        }
        sent
    }

    /// `/ws`, for as long as the device stays paired and access stays on.
    fn watch(&self, mut tls: StreamOwned<ServerConnection, Deadline>, request: &http::Request, local: SocketAddr) -> io::Result<()> {
        let token = http::bearer(request).unwrap_or("");
        let checked = if !self.pairing.enabled() || !http::addressed_to(request, local) {
            Err(403)
        } else if !self.pairing.allows(token) {
            Err(401)
        } else {
            ws::upgrade_key(request).ok_or(400)
        };
        let refuse = |tls: &mut StreamOwned<ServerConnection, Deadline>, status: u16| -> io::Result<()> {
            tls.sock.until = Instant::now() + READ_WITHIN;
            http::respond(tls, status, None)?;
            tls.conn.send_close_notify();
            tls.flush()
        };
        let key = match checked {
            Ok(key) => key,
            Err(status) => return refuse(&mut tls, status),
        };
        if self.viewers.fetch_add(1, Ordering::SeqCst) >= MAX_VIEWERS {
            self.viewers.fetch_sub(1, Ordering::SeqCst);
            return refuse(&mut tls, 409);
        }
        tls.sock.poll = Some(ws::POLL);
        // The end of a picture must not wait for the next one.
        let _ = tls.sock.stream.set_nodelay(true);
        let ended = ws::run(tls, key, self.source.session(), || self.pairing.allows(token));
        self.viewers.fetch_sub(1, Ordering::SeqCst);
        ended
    }

    fn answer(&self, request: &http::Request, local: SocketAddr, approved: &mut Option<String>) -> (u16, Option<Value>) {
        if !self.pairing.enabled() || !http::addressed_to(request, local) {
            return (403, None);
        }
        if !matches!(request.path.as_str(), "/mcp" | "/pair/start" | "/pair/finish") {
            return (404, None);
        }
        if request.method != "POST" {
            return (405, None);
        }
        if request.path == "/mcp" && !http::bearer(request).is_some_and(|token| self.pairing.allows(token)) {
            return (401, None);
        }
        let Ok(body) = serde_json::from_slice::<Value>(&request.body) else {
            return (400, Some(crate::rpc_error(Value::Null, -32700, "parse error")));
        };
        match request.path.as_str() {
            "/pair/start" => {
                let Some(commit) = body["commit"].as_str().and_then(pairing::unhex::<32>) else { return (400, None) };
                match self.pairing.start(body["device"].as_str().unwrap_or(""), commit) {
                    Ok((id, nonce)) => (200, Some(json!({ "pairing_id": id, "server_nonce": pairing::hex(&nonce) }))),
                    Err(status) => (status, None),
                }
            }
            "/pair/finish" => {
                let (Some(id), Some(nonce)) = (body["pairing_id"].as_str(), body["client_nonce"].as_str().and_then(pairing::unhex::<16>)) else {
                    return (400, None);
                };
                match self.pairing.finish(id, nonce, &self.cert_sha256, ANSWER_IN) {
                    Ok(device) => {
                        tracing::info!("network device paired");
                        *approved = Some(device.device_id);
                        (200, Some(json!({ "token": device.token })))
                    }
                    Err(status) => (status, None),
                }
            }
            _ => match (self.handler)(&body) {
                Some(reply) => (200, Some(reply)),
                None => (202, None),
            },
        }
    }
}

/// A socket whose reads all end by `until`; or, once watching, each wait `poll` at most.
struct Deadline {
    stream: TcpStream,
    until: Instant,
    poll: Option<Duration>,
}

impl Read for Deadline {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let left = self.poll.unwrap_or_else(|| self.until.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buffer)
    }
}

impl Write for Deadline {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// Private, link-local and loopback IPv4: a computer with a public address stays unreachable
/// from the internet.
fn local_network(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() || ip.is_loopback())
}

/// Answer phones looking for Live. Says nothing secret.
fn announce(udp: UdpSocket, port: u16, stop: &AtomicBool) {
    let name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Live".into());
    let reply = json!({ "live": 1, "name": name, "port": port }).to_string();
    let mut buffer = [0; 64];
    while !stop.load(Ordering::SeqCst) {
        match udp.recv_from(&mut buffer) {
            Ok((len, from)) if &buffer[..len] == DISCOVER && local_network(from.ip()) => {
                let _ = udp.send_to(reply.as_bytes(), from);
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// The certificate of this computer, made once and kept: phones pin it, so a new one means pairing
/// again. The key is encrypted for the current Windows user.
fn certificate(dir: &Path) -> Result<(Vec<u8>, Vec<u8>), String> {
    let (cert_path, key_path) = (dir.join("lan-cert.der"), dir.join("lan.key"));
    let stored_key = live_engine::secrets::load_protected(&key_path).and_then(|hex| (0..hex.len() / 2).map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect::<Option<Vec<u8>>>());
    if let (Ok(cert), Some(key)) = (std::fs::read(&cert_path), stored_key) {
        return Ok((cert, key));
    }
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).map_err(|e| e.to_string())?;
    params.distinguished_name.push(rcgen::DnType::CommonName, "Live remote control");
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
    let cert = params.self_signed(&key).map_err(|e| e.to_string())?.der().to_vec();
    let key = key.serialize_der();
    live_engine::secrets::save_protected(&key_path, &pairing::hex(&key))?;
    std::fs::write(&cert_path, &cert).map_err(|e| e.to_string())?;
    Ok((cert, key))
}

// `ring` builds without extra C tools, as for the camera server.
#[allow(deprecated)]
fn server_config(cert: Vec<u8>, key: Vec<u8>) -> Result<ServerConfig, String> {
    ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)))
        .map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "lan_tests.rs"]
mod tests;
