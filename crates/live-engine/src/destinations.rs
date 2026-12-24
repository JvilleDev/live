//! Where the stream goes besides Twitch: any RTMP(S) server, with presets for the usual services.
//! Stream keys are not part of the document (see the `secrets` module).

use crate::studio::Studio;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    Kick,
    Youtube,
    Tiktok,
    Facebook,
    Restream,
    Custom,
}

impl Service {
    pub const AVAILABLE: [Service; 3] = [Self::Youtube, Self::Restream, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::Kick => "Kick",
            Self::Youtube => "YouTube",
            Self::Tiktok => "TikTok",
            Self::Facebook => "Facebook",
            Self::Restream => "Restream",
            Self::Custom => "Custom RTMP",
        }
    }

    /// The server, for the services where it is the same for everyone.
    fn server(self) -> &'static str {
        match self {
            Self::Youtube => "rtmps://a.rtmps.youtube.com:443/live2",
            Self::Facebook => "rtmps://live-api-s.facebook.com:443/rtmp",
            Self::Restream => "rtmp://live.restream.io/live",
            Self::Kick | Self::Tiktok | Self::Custom => "",
        }
    }

    /// Where its server and key are found.
    pub fn help(self) -> &'static str {
        match self {
            Self::Kick => "Copy the Stream URL and Stream Key from your Kick creator dashboard.",
            Self::Youtube => "Copy the stream key from YouTube Studio > Go live.",
            Self::Tiktok => "Needs an account TikTok gives a stream key to. Copy the server and key from TikTok LIVE; they can change each time. The picture is sent as it is, not turned vertical.",
            Self::Facebook => "Copy the stream key from Facebook Live Producer.",
            Self::Restream => "Connect your Restream account above and Live takes the key by itself, or paste it here.",
            Self::Custom => "Any RTMP or RTMPS server.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Destination {
    pub id: Uuid,
    pub service: Service,
    pub name: String,
    pub server: String,
    pub enabled: bool,
}

impl Destination {
    /// The address to publish to.
    pub(crate) fn publish_url(&self, key: &str) -> Result<String, String> {
        if self.server.is_empty() {
            return Err("enter its server URL".into());
        }
        Ok(format!("{}/{key}", self.server))
    }
}

/// An `rtmp://host/app` address, without the final slash; empty while not typed yet.
fn server_url(typed: &str) -> Result<String, String> {
    let url = typed.trim().trim_end_matches('/');
    let rest = url.strip_prefix("rtmp://").or_else(|| url.strip_prefix("rtmps://"));
    let complete = rest.and_then(|r| r.split_once('/')).is_some_and(|(host, app)| !host.is_empty() && !app.is_empty());
    if url.is_empty() || (complete && url.len() <= 500 && !url.contains(char::is_whitespace)) {
        Ok(url.to_string())
    } else {
        Err("the server URL looks like rtmps://server/app".into())
    }
}

impl Studio {
    /// Keep unavailable presets in saved profiles, but never offer or publish to them.
    pub fn available_destinations(&self) -> impl Iterator<Item = &Destination> {
        self.destinations.iter().filter(|d| Service::AVAILABLE.contains(&d.service))
    }


    /// The destination that takes its key from the connected account: the first Restream one. Any
    /// other is for another account, with a typed key.
    pub fn account_destination(&self) -> Option<Uuid> {
        self.available_destinations().find(|d| d.service == Service::Restream).map(|d| d.id)
    }

    pub fn add_destination(&mut self, service: Service) -> Uuid {
        let label = service.label();
        // Names tell the destinations apart while streaming.
        let name = std::iter::once(label.to_string())
            .chain((2..).map(|i| format!("{label} {i}")))
            .find(|n| !self.destinations.iter().any(|d| d.name == *n))
            .unwrap_or_else(|| label.to_string());
        let id = Uuid::new_v4();
        self.destinations.push(Destination { id, service, name, server: service.server().to_string(), enabled: true });
        id
    }

    fn destination(&mut self, id: Uuid) -> Result<&mut Destination, String> {
        self.destinations.iter_mut().find(|d| d.id == id).ok_or_else(|| "unknown destination".into())
    }

    pub fn set_destination_server(&mut self, id: Uuid, server: &str) -> Result<(), String> {
        let server = server_url(server)?;
        self.destination(id)?.server = server;
        Ok(())
    }

    pub fn set_destination_enabled(&mut self, id: Uuid, enabled: bool) -> Result<(), String> {
        self.destination(id)?.enabled = enabled;
        Ok(())
    }

    pub fn remove_destination(&mut self, id: Uuid) -> Result<(), String> {
        self.destination(id)?;
        self.destinations.retain(|d| d.id != id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_presets_are_preserved_but_excluded_from_streaming() {
        let mut studio = Studio::default();
        for service in [Service::Kick, Service::Tiktok, Service::Facebook] {
            studio.add_destination(service);
        }
        assert!(!studio.available_destinations().any(|d| d.enabled));
        studio.add_destination(Service::Restream);
        assert_eq!(studio.available_destinations().map(|d| d.service).collect::<Vec<_>>(), vec![Service::Restream]);
        assert_eq!(studio.destinations.len(), 4);
    }

    #[test]
    fn restream_uses_the_supplied_key_without_changing_the_server() {
        let mut studio = Studio::default();
        studio.add_destination(Service::Restream);
        let d = &studio.destinations[0];
        for key in ["first", "second"] {
            assert_eq!(d.publish_url(key).unwrap(), format!("rtmp://live.restream.io/live/{key}"));
        }
        assert_eq!(d.server, "rtmp://live.restream.io/live");
    }

    #[test]
    fn destinations_get_names_and_complete_addresses() {
        let mut s = Studio::default();
        let first = s.add_destination(Service::Kick);
        s.add_destination(Service::Kick);
        assert_eq!(s.destinations[1].name, "Kick 2");
        assert!(s.destinations[0].publish_url("k").is_err());
        assert!(s.set_destination_server(first, "https://host/app").is_err());
        assert!(s.set_destination_server(first, "rtmps://host").is_err());
        s.set_destination_server(first, " rtmps://host:443/app/ ").unwrap();
        assert_eq!(s.destinations[0].publish_url("k").unwrap(), "rtmps://host:443/app/k");
        s.remove_destination(first).unwrap();
        assert!(s.destinations.len() == 1 && s.remove_destination(first).is_err());
    }
}
