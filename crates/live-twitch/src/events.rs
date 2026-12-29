//! Follows, subscriptions, raids and cheers over EventSub WebSocket.
//! Names in events are written by strangers: treat them as untrusted text.

use crate::{Shared, api::{Session, User}};
use serde_json::{Value, json};
use std::{
    net::{TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};

const URL: &str = "wss://eventsub.wss.twitch.tv/ws";

#[derive(Debug, Clone, PartialEq)]
pub enum AlertKind {
    Follow,
    Subscribe,
    Resubscribe { months: u64 },
    GiftSubs { count: u64 },
    Raid { viewers: u64 },
    Cheer { bits: u64 },
    /// These three come from TikTok LIVE, not from Twitch.
    TikTokFollow,
    TikTokShare,
    TikTokGift { name: String, count: u64 },
    /// Triggered by the user to position the alert on screen.
    Test,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub kind: AlertKind,
    pub user: String,
}

impl Alert {
    /// The two lines viewers see.
    pub fn text(&self) -> String {
        let headline = match &self.kind {
            AlertKind::Follow => "\u{00a1}Nuevo seguidor!".to_string(),
            AlertKind::Subscribe => "\u{00a1}Nueva suscripci\u{00f3}n!".to_string(),
            AlertKind::Resubscribe { months } => format!("\u{00a1}{months} meses suscrito!"),
            AlertKind::GiftSubs { count: 1 } => "\u{00a1}Regal\u{00f3} una suscripci\u{00f3}n!".to_string(),
            AlertKind::GiftSubs { count } => format!("\u{00a1}Regal\u{00f3} {count} suscripciones!"),
            AlertKind::Raid { viewers } => format!("\u{00a1}Raid con {viewers} personas!"),
            AlertKind::Cheer { bits } => format!("\u{00a1}{bits} bits!"),
            AlertKind::TikTokFollow => "\u{00a1}Nuevo seguidor en TikTok!".to_string(),
            AlertKind::TikTokShare => "\u{00a1}Comparti\u{00f3} el live!".to_string(),
            AlertKind::TikTokGift { name, count: 1 } => format!("\u{00a1}Regal\u{00f3} {name}!"),
            AlertKind::TikTokGift { name, count } => format!("\u{00a1}Regal\u{00f3} {count} \u{00d7} {name}!"),
            AlertKind::Test => "Alerta de prueba".to_string(),
        };
        format!("{headline}\n{}", self.user)
    }
}

/// Turn a notification into an alert (`None` for events that are covered by another one).
pub(crate) fn parse(kind: &str, event: &Value) -> Option<Alert> {
    let name = |k: &str| event[k].as_str().filter(|s| !s.is_empty()).unwrap_or("An\u{00f3}nimo").to_string();
    let number = |k: &str| event[k].as_u64().unwrap_or(0);
    let (kind, user) = match kind {
        "channel.follow" => (AlertKind::Follow, name("user_name")),
        // Gifted subscriptions are announced once, by the gift event.
        "channel.subscribe" if event["is_gift"].as_bool() == Some(true) => return None,
        "channel.subscribe" => (AlertKind::Subscribe, name("user_name")),
        "channel.subscription.message" => (AlertKind::Resubscribe { months: number("cumulative_months") }, name("user_name")),
        "channel.subscription.gift" => (AlertKind::GiftSubs { count: number("total") }, name("user_name")),
        "channel.raid" => (AlertKind::Raid { viewers: number("viewers") }, name("from_broadcaster_user_name")),
        "channel.cheer" => (AlertKind::Cheer { bits: number("bits") }, name("user_name")),
        _ => return None,
    };
    Some(Alert { kind, user })
}

type Socket = WebSocket<native_tls::TlsStream<TcpStream>>;

fn connect(url: &str) -> Result<Socket, String> {
    let host = url.strip_prefix("wss://").and_then(|r| r.split(['/', '?', ':']).next()).ok_or("unexpected address")?;
    // Only ever talk to Twitch, even if told to reconnect elsewhere.
    if host != "twitch.tv" && !host.ends_with(".twitch.tv") {
        return Err("unexpected host".into());
    }
    let addr = (host, 443).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("no address")?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10)).map_err(|e| e.to_string())?;
    tcp.set_read_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?.connect(host, tcp).map_err(|e| e.to_string())?;
    let (socket, _) = tungstenite::client(url, tls).map_err(|e| e.to_string())?;
    socket.get_ref().get_ref().set_read_timeout(Some(Duration::from_secs(1))).map_err(|e| e.to_string())?;
    Ok(socket)
}

fn subscribe_all(session: &Session, user: &User, id: &str, shared: &Shared) {
    let own = json!({ "broadcaster_user_id": user.id });
    let wanted = [
        ("channel.follow", "2", json!({ "broadcaster_user_id": user.id, "moderator_user_id": user.id })),
        ("channel.raid", "1", json!({ "to_broadcaster_user_id": user.id })),
        ("channel.subscribe", "1", own.clone()),
        ("channel.subscription.message", "1", own.clone()),
        ("channel.subscription.gift", "1", own.clone()),
        ("channel.cheer", "1", own),
    ];
    let mut refused = Vec::new();
    for (kind, version, condition) in wanted {
        // Subscriptions and bits are refused for channels that are not affiliates.
        if let Err(e) = session.subscribe(id, kind, version, condition) {
            tracing::info!("no {kind} alerts: {e}");
            refused.push(kind.trim_start_matches("channel."));
        }
    }
    shared.update(|s| s.alerts_unavailable = refused.join(", "));
}

/// Run until `stop`, reconnecting as needed.
pub(crate) fn run(session: Arc<Session>, user: User, shared: Arc<Shared>, stop: Arc<AtomicBool>) {
    let mut url = URL.to_string();
    let mut resubscribe = true;
    let mut seen: Vec<String> = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        let mut socket = match connect(&url) {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!("alerts connection failed: {e}");
                (url, resubscribe) = (URL.to_string(), true);
                let until = Instant::now() + Duration::from_secs(10);
                while Instant::now() < until && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                continue;
            }
        };
        let mut heard = Instant::now();
        let mut silence = Duration::from_secs(40);
        loop {
            if stop.load(Ordering::Relaxed) {
                let _ = socket.close(None);
                return;
            }
            let message = match socket.read() {
                Ok(m) => m,
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                    if heard.elapsed() > silence {
                        (url, resubscribe) = (URL.to_string(), true);
                        break;
                    }
                    continue;
                }
                Err(_) => {
                    (url, resubscribe) = (URL.to_string(), true);
                    break;
                }
            };
            heard = Instant::now();
            let Message::Text(body) = message else { continue };
            let Ok(v) = serde_json::from_str::<Value>(body.as_str()) else { continue };
            match v["metadata"]["message_type"].as_str() {
                Some("session_welcome") => {
                    if let Some(secs) = v["payload"]["session"]["keepalive_timeout_seconds"].as_u64() {
                        silence = Duration::from_secs(secs + 10);
                    }
                    if let (true, Some(id)) = (resubscribe, v["payload"]["session"]["id"].as_str()) {
                        subscribe_all(&session, &user, id, &shared);
                    }
                }
                Some("session_reconnect") => {
                    if let Some(next) = v["payload"]["session"]["reconnect_url"].as_str() {
                        // Subscriptions move with the session.
                        (url, resubscribe) = (next.to_string(), false);
                        break;
                    }
                }
                Some("notification") => {
                    let id = v["metadata"]["message_id"].as_str().unwrap_or("").to_string();
                    if seen.contains(&id) {
                        continue;
                    }
                    seen.push(id);
                    if seen.len() > 100 {
                        seen.remove(0);
                    }
                    if let Some(alert) = parse(v["metadata"]["subscription_type"].as_str().unwrap_or(""), &v["payload"]["event"]) {
                        shared.push_alert(alert);
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_become_alerts() {
        let a = parse("channel.raid", &json!({ "from_broadcaster_user_name": "Ann", "viewers": 12 })).unwrap();
        assert_eq!(a.text(), "\u{00a1}Raid con 12 personas!\nAnn");
        assert!(parse("channel.subscribe", &json!({ "user_name": "Bo", "is_gift": true })).is_none());
        let g = parse("channel.subscription.gift", &json!({ "is_anonymous": true, "user_name": null, "total": 5 })).unwrap();
        assert_eq!((g.user.as_str(), g.kind), ("An\u{00f3}nimo", AlertKind::GiftSubs { count: 5 }));
        assert!(parse("something.else", &Value::Null).is_none());
    }

    #[test]
    fn only_twitch_hosts_are_followed() {
        assert!(connect("wss://example.invalid/ws").is_err());
        assert!(connect("wss://eviltwitch.tv/ws").is_err_and(|e| e == "unexpected host"));
    }
}
