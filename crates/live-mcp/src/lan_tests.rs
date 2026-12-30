//! The whole exchange over TLS on loopback, with a client that pins the certificate as the phone
//! has to.

use super::*;
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{ServerName, UnixTime},
};
use live_engine::{ChatMessage, PreviewFrame};
use tungstenite::{Message, client::IntoClientRequest};

#[derive(Debug)]
struct Pinned {
    cert_sha256: [u8; 32],
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if <[u8; 32]>::from(Sha256::digest(cert)) == self.cert_sha256 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("another certificate".into()))
        }
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn connect(address: SocketAddr, pin: [u8; 32]) -> io::Result<StreamOwned<ClientConnection, TcpStream>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    #[allow(deprecated)]
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { cert_sha256: pin, provider }))
        .with_no_client_auth();
    let connection = ClientConnection::new(Arc::new(config), ServerName::from(address.ip())).map_err(io::Error::other)?;
    Ok(StreamOwned::new(connection, TcpStream::connect(address)?))
}

fn post(address: SocketAddr, pin: [u8; 32], path: &str, host: &str, token: &str, body: &str) -> io::Result<(u16, Value)> {
    let mut tls = connect(address, pin)?;
    write!(tls, "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
    let mut answer = String::new();
    tls.read_to_string(&mut answer)?;
    let status = answer.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or(io::ErrorKind::InvalidData)?;
    let json = answer.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()).unwrap_or(Value::Null);
    Ok((status, json))
}

/// Stands for the engine: one picture, fixed numbers and one chat line.
struct Still;

impl ws::Source for Still {
    fn session(&self) -> Box<dyn ws::Session> {
        Box::new(Still)
    }
}

impl ws::Session for Still {
    fn preview(&mut self, _: u32, _: bool, _: Option<u32>) {}

    fn frame(&mut self) -> Option<Arc<PreviewFrame>> {
        Some(Arc::new(PreviewFrame { width: 4, height: 4, bgra: vec![0; 64], seq: 1, items: Vec::new() }))
    }

    fn edit_frame(&mut self) -> Option<Arc<PreviewFrame>> {
        self.frame()
    }

    fn stats(&mut self) -> Value {
        json!({ "type": "stats" })
    }

    fn audio(&mut self) -> Value {
        json!({ "type": "audio", "channels": [] })
    }

    fn chat(&mut self) -> (bool, Arc<Vec<ChatMessage>>) {
        (true, Arc::new(vec![ChatMessage { id: 1, user: "Ann".into(), text: "hi".into(), ..Default::default() }]))
    }

    fn can_moderate(&mut self) -> bool {
        false
    }

    fn moderate(&mut self, _: live_engine::twitch::Action) {}

    fn can_send(&mut self) -> bool {
        false
    }

    fn send_chat(&mut self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn chat_sent(&mut self) -> Option<Value> {
        None
    }

    fn outcome(&mut self) -> Option<Value> {
        None
    }
}

fn open(dir: &Path) -> Arc<Lan> {
    Lan::open(dir, (0, 0), Box::new(|msg| Some(json!({ "echo": msg["n"] }))), Arc::new(Still)).unwrap()
}

fn watch(address: SocketAddr, pin: [u8; 32], token: &str) -> Result<tungstenite::WebSocket<StreamOwned<ClientConnection, TcpStream>>, String> {
    let mut request = format!("ws://{address}/ws").into_client_request().map_err(|e| e.to_string())?;
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse().map_err(|_| "token")?);
    let stream = connect(address, pin).map_err(|e| e.to_string())?;
    stream.sock.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
    tungstenite::client(request, stream).map(|(socket, _)| socket).map_err(|e| e.to_string())
}

#[test]
fn pair_call_revoke_and_turn_off() {
    let dir = std::env::temp_dir().join(format!("live-lan-{}", uuid::Uuid::new_v4()));
    let lan = open(&dir);
    assert!(!lan.status().enabled, "off unless the user turns it on");
    assert!(lock(&lan.running).is_none());

    lan.set_enabled(true).unwrap();
    let (port, discovery) = lock(&lan.running).as_ref().map(|r| (r.port, r.discovery_port)).unwrap();
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let (host, pin) = (address.to_string(), lan.cert_sha256);
    let send = |path: &str, token: &str, body: Value| post(address, pin, path, &host, token, &body.to_string()).unwrap();

    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    udp.send_to(DISCOVER, ("127.0.0.1", discovery)).unwrap();
    let mut buffer = [0; 256];
    let len = udp.recv(&mut buffer).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&buffer[..len]).unwrap()["port"], port);

    assert_eq!(send("/mcp", "guess", json!({ "n": 1 })).0, 401);
    // DNS rebinding: a name that resolves here is still not the address.
    assert_eq!(post(address, pin, "/mcp", &format!("evil.example:{port}"), "x", "{}").unwrap().0, 403);
    assert!(post(address, [0; 32], "/mcp", &host, "x", "{}").is_err(), "a client that pins must refuse another certificate");

    let client_nonce = [5; 16];
    let (status, started) = send("/pair/start", "", json!({ "device": "Phone", "commit": pairing::hex(&Sha256::digest(client_nonce)) }));
    assert_eq!(status, 200);
    let server_nonce = pairing::unhex::<16>(started["server_nonce"].as_str().unwrap()).unwrap();
    let user = lan.clone();
    let click = std::thread::spawn(move || {
        loop {
            if let Some(pending) = user.pending() {
                user.decide(&pending.id, true);
                return pending;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    let (status, finished) = send("/pair/finish", "", json!({ "pairing_id": started["pairing_id"], "client_nonce": pairing::hex(&client_nonce) }));
    assert_eq!(status, 200);
    let shown = click.join().unwrap();
    assert_eq!(shown.code, pairing::check_code(&pin, &client_nonce, &server_nonce));
    let token = finished["token"].as_str().unwrap();

    assert_eq!(send("/mcp", token, json!({ "n": 2 })), (200, json!({ "echo": 2 })));

    // Same certificate and devices after a restart.
    lan.close();
    let lan = open(&dir);
    assert_eq!(lan.cert_sha256, pin);
    let port = lock(&lan.running).as_ref().map(|r| r.port).unwrap();
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let call = || post(address, pin, "/mcp", &address.to_string(), token, r#"{"n":3}"#);
    assert_eq!(call().unwrap().0, 200);

    assert!(watch(address, pin, "guess").is_err(), "the live view needs a paired token");
    let mut socket = watch(address, pin, token).unwrap();
    socket.send(Message::text(r#"{"type":"preview","max_width":320,"fps":5}"#)).unwrap();
    let (mut picture, mut stats, mut chat) = (false, false, false);
    while !(picture && stats && chat) {
        match socket.read().unwrap() {
            Message::Binary(data) => picture = data.starts_with(&[0xff, 0xd8]),
            Message::Text(text) => {
                stats |= text.as_str().contains("\"stats\"");
                chat |= text.as_str().contains("\"Ann\"");
            }
            _ => {}
        }
    }

    // With `edit`, each picture says which one it is.
    socket.send(Message::text(r#"{"type":"preview","fps":15,"edit":true}"#)).unwrap();
    let mut seen = [false; 2];
    for _ in 0..200 {
        if let Message::Binary(data) = socket.read().unwrap() {
            // A bare JPEG may still be on its way from before.
            if data[0] < 2 {
                assert!(data[1..].starts_with(&[0xff, 0xd8]));
                seen[data[0] as usize] = true;
            }
        }
        if seen == [true; 2] {
            break;
        }
    }
    assert_eq!(seen, [true; 2]);

    lan.revoke(&lan.status().devices[0].0).unwrap();
    assert_eq!(call().unwrap().0, 401);
    // The open view ends too.
    let ended = (0..200).any(|_| !matches!(socket.read(), Ok(Message::Binary(_) | Message::Text(_) | Message::Ping(_) | Message::Pong(_))));
    assert!(ended);
    lan.set_enabled(false).unwrap();
    assert!(call().is_err(), "nothing listens once turned off");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_local_peers() {
    for ip in ["192.168.1.20", "10.0.0.5", "172.16.3.4", "169.254.1.1", "127.0.0.1"] {
        assert!(local_network(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["8.8.8.8", "100.64.0.1", "172.32.0.1", "::1"] {
        assert!(!local_network(ip.parse().unwrap()), "{ip}");
    }
}
