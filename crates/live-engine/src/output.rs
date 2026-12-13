//! Where encoded packets go: the RTMP publisher and/or a local recording, sharing one encoder.
//! Each destination rebases timestamps to the first keyframe it receives, so either can start or
//! stop while the other keeps running.

use crate::snapshot::Recording;
use live_encoder::{EncodedPacket, VideoEncoder};
use live_stream::{Publisher, PublisherStats, Recorder};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Instant,
};

pub type SessionSlot = Arc<Mutex<Option<Arc<Output>>>>;

struct Stream {
    name: String,
    publisher: Publisher,
    base: Option<u64>,
    since: Instant,
}

struct Record {
    recorder: Recorder,
    base: Option<u64>,
    since: Instant,
    path: PathBuf,
}

#[derive(Default)]
struct Sinks {
    /// One per destination, each with its own connection and queue.
    streams: Vec<Stream>,
    record: Option<Record>,
}

pub struct Output {
    /// Origin of the encoder and audio timelines.
    pub t0: Instant,
    fps: u32,
    ticks: AtomicU64,
    want_key: AtomicBool,
    sinks: Mutex<Sinks>,
}

/// The profile's folder, else `%USERPROFILE%\Videos\Live`. `LIVE_RECORD_DIR` overrides both.
fn recording_dir(chosen: &str) -> Result<PathBuf, String> {
    if let Some(d) = std::env::var_os("LIVE_RECORD_DIR") {
        return Ok(d.into());
    }
    if !chosen.is_empty() {
        return Ok(chosen.into());
    }
    let home = std::env::var_os("USERPROFILE").ok_or("no user folder")?;
    Ok(PathBuf::from(home).join("Videos").join("Live"))
}

fn timestamp() -> String {
    // SAFETY: GetLocalTime has no preconditions.
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Rebased tick for this destination, or `None` while it still waits for a keyframe.
fn rebase(base: &mut Option<u64>, pts: u64, keyframe: bool) -> Option<u64> {
    if base.is_none() && keyframe {
        *base = Some(pts);
    }
    pts.checked_sub((*base)?)
}

impl Output {
    pub fn get_or_create(slot: &SessionSlot, fps: u32) -> Arc<Output> {
        slot.lock()
            .unwrap()
            .get_or_insert_with(|| {
                Arc::new(Output { t0: Instant::now(), fps, ticks: AtomicU64::new(0), want_key: AtomicBool::new(true), sinks: Mutex::default() })
            })
            .clone()
    }

    pub fn start_stream(&self, name: String, publisher: Publisher) {
        self.sinks.lock().unwrap().streams.push(Stream { name, publisher, base: None, since: Instant::now() });
        self.want_key.store(true, Ordering::Relaxed);
    }

    pub fn start_recording(&self, folder: &str, reorder: u32, asc: [u8; 2]) -> Result<(), String> {
        let dir = recording_dir(folder)?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("recording folder: {e}"))?;
        let path = dir.join(format!("live-{}.flv", timestamp()));
        let recorder = Recorder::create(&path, self.fps, reorder, asc).map_err(|e| format!("recording: {e}"))?;
        self.sinks.lock().unwrap().record = Some(Record { recorder, base: None, since: Instant::now(), path });
        self.want_key.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn is_streaming(&self) -> bool {
        !self.sinks.lock().unwrap().streams.is_empty()
    }

    /// Each destination and whether it is connected.
    pub fn connections(&self) -> Vec<(String, bool)> {
        self.sinks.lock().unwrap().streams.iter().map(|s| (s.name.clone(), s.publisher.stats.connected.load(Ordering::Relaxed))).collect()
    }

    pub fn stream_stats(&self) -> Vec<(Arc<PublisherStats>, Instant)> {
        self.sinks.lock().unwrap().streams.iter().map(|s| (s.publisher.stats.clone(), s.since)).collect()
    }

    pub fn recording(&self) -> Option<Recording> {
        self.sinks.lock().unwrap().record.as_ref().map(|r| Recording {
            path: r.path.display().to_string(),
            secs: r.since.elapsed().as_secs(),
            bytes: r.recorder.stats.bytes.load(Ordering::Relaxed),
        })
    }

    pub fn record_failure(&self) -> Option<String> {
        self.sinks.lock().unwrap().record.as_ref().and_then(|r| r.recorder.stats.failed.get().cloned())
    }

    pub fn take_keyframe_request(&self) -> bool {
        // Every flag is cleared, not only the first one set.
        let from_network = self.sinks.lock().unwrap().streams.iter().fold(false, |any, s| s.publisher.want_keyframe.swap(false, Ordering::Relaxed) | any);
        self.want_key.swap(false, Ordering::Relaxed) | from_network
    }

    pub fn next_tick(&self) -> u64 {
        self.ticks.fetch_add(1, Ordering::Relaxed)
    }

    /// True if fewer frames were encoded than the time elapsed calls for.
    pub fn behind(&self) -> bool {
        let due = (self.t0.elapsed().as_secs_f64() * self.fps as f64) as u64;
        self.ticks.load(Ordering::Relaxed) + 2 < due
    }

    pub fn send_video(&self, packet: EncodedPacket) {
        let mut sinks = self.sinks.lock().unwrap();
        let Sinks { streams, record } = &mut *sinks;
        if let Some(r) = record {
            if let Some(pts) = rebase(&mut r.base, packet.pts, packet.keyframe) {
                r.recorder.send_video(packet.data.clone(), pts);
            }
        }
        for s in streams {
            if let Some(pts) = rebase(&mut s.base, packet.pts, packet.keyframe) {
                s.publisher.send_video(packet.data.clone(), packet.keyframe, pts);
            }
        }
    }

    /// `ts_ms` is on the output timeline (since `t0`).
    pub fn send_audio(&self, aac: Vec<u8>, ts_ms: u64) {
        let mut sinks = self.sinks.lock().unwrap();
        let fps = self.fps as u64;
        let local = |base: Option<u64>| base.and_then(|b| ts_ms.checked_sub(b * 1000 / fps));
        if let Some(r) = &sinks.record {
            if let Some(ts) = local(r.base) {
                r.recorder.send_audio(aac.clone(), ts);
            }
        }
        for s in &mut sinks.streams {
            if let Some(ts) = local(s.base) {
                s.publisher.send_audio(aac.clone(), ts);
            }
        }
    }
}

fn flush(output: &Output, enc: &mut Option<VideoEncoder>) {
    if let Some(e) = enc.as_mut() {
        if let Ok(packets) = e.flush() {
            for p in packets {
                output.send_video(p);
            }
        }
    }
}

/// Remove the chosen destinations. When none remain the encoder is flushed and dropped (a flushed
/// encoder is not reused).
fn detach(slot: &SessionSlot, enc: &mut Option<VideoEncoder>, stream: bool, record: bool) {
    let Some(output) = slot.lock().unwrap().clone() else {
        *enc = None;
        return;
    };
    let last = {
        let s = output.sinks.lock().unwrap();
        (stream || s.streams.is_empty()) && (record || s.record.is_none())
    };
    if last {
        flush(&output, enc);
        slot.lock().unwrap().take();
        *enc = None;
    }
    // Take them out before dropping so the audio thread is not blocked while they close.
    let (s, r) = {
        let mut sinks = output.sinks.lock().unwrap();
        (if stream { std::mem::take(&mut sinks.streams) } else { Vec::new() }, if record { sinks.record.take() } else { None })
    };
    drop((s, r));
}

pub fn stop_stream(slot: &SessionSlot, enc: &mut Option<VideoEncoder>) {
    detach(slot, enc, true, false);
}

pub fn stop_recording(slot: &SessionSlot, enc: &mut Option<VideoEncoder>) {
    detach(slot, enc, false, true);
}

/// Drop an encoder that was prepared for a connection that failed.
pub fn release_encoder(slot: &SessionSlot, enc: &mut Option<VideoEncoder>) {
    if slot.lock().unwrap().is_none() {
        *enc = None;
    }
}

pub fn shutdown(slot: &SessionSlot, enc: &mut Option<VideoEncoder>) {
    detach(slot, enc, true, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destinations_start_at_their_first_keyframe() {
        let mut base = None;
        assert_eq!(rebase(&mut base, 598, false), None);
        assert_eq!(rebase(&mut base, 600, true), Some(0));
        assert_eq!(rebase(&mut base, 603, false), Some(3));
        assert_eq!(rebase(&mut base, 599, false), None);
    }
}
