//! What happened in each stream, kept in `streams.json` next to the studio so that streams can be
//! compared. Only counts and names the platforms showed to everyone; no message text.

use crate::{studio::config_dir, twitch::{Alert, AlertKind}};
use live_stream::ChatMessage;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{SystemTime, UNIX_EPOCH},
};

/// Streams kept; the oldest leave first.
const KEPT: usize = 500;
/// Anything shorter was a try that did not go through.
const SHORTEST: u64 = 5;
const TOP: usize = 5;

/// How a stream went, from the first connection to the stop.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamReport {
    /// Seconds since 1970.
    pub started: u64,
    /// The same on this PC's clock, as it is shown.
    pub date: String,
    pub secs: u64,
    pub destinations: Vec<String>,
    /// Viewers on Twitch and TikTok together; `None` if neither told.
    pub peak_viewers: Option<u32>,
    pub average_viewers: Option<u32>,
    /// Chat messages by platform, bots left out.
    pub messages: BTreeMap<String, u64>,
    /// Who wrote the most, most first.
    pub top_chatters: Vec<(String, u64)>,
    pub follows: u64,
    /// New and renewed subscriptions.
    pub subscriptions: u64,
    pub gifted: u64,
    pub raids: u64,
    pub raid_viewers: u64,
    pub bits: u64,
    /// TikTok LIVE's gifts, and times it was shared.
    pub tiktok_gifts: u64,
    pub shares: u64,
    pub dropped_encoder: u64,
    pub dropped_network: u64,
    pub reconnects: u64,
    pub recording: Option<String>,
}

impl StreamReport {
    pub fn total_messages(&self) -> u64 {
        self.messages.values().sum()
    }
}

/// One reading of the running stream.
pub(crate) struct Sample {
    pub secs: u64,
    pub viewers: Option<u32>,
    pub dropped_encoder: u64,
    pub dropped_network: u64,
    pub reconnects: u64,
    pub recording: Option<String>,
}

/// Follows the stream that is going on.
#[derive(Default)]
pub(crate) struct Tracker {
    report: StreamReport,
    viewer_sum: u64,
    viewer_samples: u64,
    chatters: HashMap<(String, String), u64>,
    /// Messages and alerts that were already there, or already counted.
    first_message: u64,
    counted: HashSet<u64>,
    last_alert: u64,
}

impl Tracker {
    /// `chat` and `alerts` are what had arrived before the stream, which is not part of it.
    pub(crate) fn new(destinations: Vec<String>, chat: &[ChatMessage], alerts: &[(u64, Alert)]) -> Self {
        Self {
            report: StreamReport { destinations, date: local_date(), started: SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()), ..Default::default() },
            first_message: chat.iter().map(|m| m.id).max().unwrap_or(0),
            last_alert: alerts.iter().map(|a| a.0).max().unwrap_or(0),
            ..Default::default()
        }
    }

    /// The counts only grow while the stream lasts; a destination that is removed takes its own
    /// with it.
    pub(crate) fn sample(&mut self, now: Sample, chat: &[ChatMessage], alerts: &[(u64, Alert)]) {
        let r = &mut self.report;
        r.secs = r.secs.max(now.secs);
        r.peak_viewers = r.peak_viewers.max(now.viewers);
        if let Some(viewers) = now.viewers {
            self.viewer_sum += u64::from(viewers);
            self.viewer_samples += 1;
        }
        r.dropped_encoder = r.dropped_encoder.max(now.dropped_encoder);
        r.dropped_network = r.dropped_network.max(now.dropped_network);
        r.reconnects = r.reconnects.max(now.reconnects);
        if now.recording.is_some() {
            r.recording = now.recording;
        }
        for m in chat {
            if m.id <= self.first_message || m.bot || !self.counted.insert(m.id) {
                continue;
            }
            let platform = m.source.unwrap_or("Twitch").to_string();
            *r.messages.entry(platform.clone()).or_default() += 1;
            *self.chatters.entry((platform, m.user.clone())).or_default() += 1;
        }
        for (seq, alert) in alerts {
            if *seq <= self.last_alert {
                continue;
            }
            self.last_alert = *seq;
            match alert.kind {
                AlertKind::Follow | AlertKind::TikTokFollow => r.follows += 1,
                AlertKind::TikTokShare => r.shares += 1,
                AlertKind::TikTokGift { count, .. } => r.tiktok_gifts += count,
                AlertKind::Subscribe | AlertKind::Resubscribe { .. } => r.subscriptions += 1,
                AlertKind::GiftSubs { count } => r.gifted += count,
                AlertKind::Raid { viewers } => {
                    r.raids += 1;
                    r.raid_viewers += viewers;
                }
                AlertKind::Cheer { bits } => r.bits += bits,
                AlertKind::Test => {}
            }
        }
    }

    /// `None` for a stream too short to count.
    pub(crate) fn finish(self) -> Option<StreamReport> {
        let mut report = self.report;
        if report.secs < SHORTEST {
            return None;
        }
        report.average_viewers = (self.viewer_samples > 0).then(|| ((self.viewer_sum + self.viewer_samples / 2) / self.viewer_samples) as u32);
        let mut chatters: Vec<_> = self.chatters.into_iter().map(|((_, user), n)| (user, n)).collect();
        chatters.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        chatters.truncate(TOP);
        report.top_chatters = chatters;
        Some(report)
    }
}

fn local_date() -> String {
    // SAFETY: GetLocalTime has no preconditions.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}/{:02}/{:04} {:02}:{:02}", t.wDay, t.wMonth, t.wYear, t.wHour, t.wMinute)
}

/// The streams kept, oldest first.
pub fn stream_history() -> Vec<StreamReport> {
    let bytes = config_dir().and_then(|d| std::fs::read(d.join("streams.json")).ok());
    bytes.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub(crate) fn keep(report: &StreamReport) {
    if let Err(e) = write(report) {
        tracing::warn!("could not keep the stream's summary: {e}");
    }
}

fn write(report: &StreamReport) -> Result<(), String> {
    let dir = config_dir().ok_or("no configuration directory")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("streams.json");
    let mut all: Vec<StreamReport> = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(all) => all,
            // Never write over a history that cannot be read.
            Err(_) => {
                std::fs::rename(&path, dir.join(format!("streams-unreadable-{}.json", report.started))).map_err(|e| e.to_string())?;
                Vec::new()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.to_string()),
    };
    all.push(report.clone());
    all.drain(..all.len().saturating_sub(KEPT));
    let tmp = dir.join("streams.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_what_happened_during_the_stream() {
        let line = |id, user: &str, source, bot| ChatMessage { id, user: user.into(), source, bot, ..Default::default() };
        let alert = |seq, kind| (seq, Alert { kind, user: "Ann".into() });
        let before = [line(1, "old", None, false)];
        let mut tracker = Tracker::new(vec!["Twitch".into()], &before, &[alert(1, AlertKind::Follow)]);
        let chat = [line(1, "old", None, false), line(2, "ann", None, false), line(3, "bo", Some("Kick"), false), line(4, "Nightbot", None, true)];
        let alerts = [alert(1, AlertKind::Follow), alert(2, AlertKind::Raid { viewers: 7 }), alert(3, AlertKind::Test)];
        let sample = |secs, viewers| Sample { secs, viewers, dropped_encoder: 0, dropped_network: 2, reconnects: 0, recording: None };
        tracker.sample(sample(3, Some(10)), &chat, &alerts);
        // Reading the same again adds nothing.
        tracker.sample(sample(60, Some(21)), &chat, &alerts);
        let report = tracker.finish().unwrap();
        assert_eq!((report.secs, report.peak_viewers, report.average_viewers), (60, Some(21), Some(16)));
        assert_eq!((report.total_messages(), report.messages.get("Kick"), report.follows, report.raid_viewers), (2, Some(&1), 0, 7));
        assert!(Tracker::new(vec![], &[], &[]).finish().is_none());
    }
}
