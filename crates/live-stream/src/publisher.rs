//! Publisher thread: bounded queue, drop accounting, FLV muxing, automatic reconnection.

use crate::{
    StreamError,
    amf0::{self, Value},
    flv,
    rtmp::{self, CSID_AUDIO, CSID_DATA, CSID_VIDEO, MSG_AUDIO, MSG_DATA_AMF0, MSG_VIDEO, Rtmp, RtmpUrl},
};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread::JoinHandle,
    time::Duration,
};

#[derive(Debug, Clone)]
pub struct PublisherConfig {
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub sample_rate: u32,
    /// Maximum frame reordering depth of the encoder (B-frames); used to derive DTS.
    pub reorder_delay: u32,
    /// AudioSpecificConfig for the AAC sequence header.
    pub audio_specific_config: [u8; 2],
}

#[derive(Default)]
pub struct PublisherStats {
    pub connected: AtomicBool,
    pub bytes_sent: AtomicU64,
    pub video_sent: AtomicU64,
    pub audio_sent: AtomicU64,
    pub dropped_video: AtomicU64,
    pub dropped_audio: AtomicU64,
    pub queue_depth: AtomicU64,
    pub reconnects: AtomicU64,
    pub last_error: Mutex<Option<String>>,
}

enum Item {
    Video { annexb: Vec<u8>, pts_ms: u64 },
    Audio { aac: Vec<u8>, ts_ms: u64 },
}

pub struct Publisher {
    tx: Option<SyncSender<Item>>,
    pub stats: Arc<PublisherStats>,
    /// Set after a (re)connect: the video encoder should emit an IDR frame soon.
    pub want_keyframe: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    drop_video_until_key: bool,
    decode_index: u64,
    cfg: PublisherConfig,
}

const QUEUE: usize = 512;

impl Publisher {
    /// Connect (blocking) and start the sender thread. Returns an error if the first connect
    /// fails; later failures are retried automatically with backoff.
    pub fn start(cfg: PublisherConfig) -> Result<Self, StreamError> {
        let url = RtmpUrl::parse(&cfg.url)?;
        let stats = Arc::new(PublisherStats::default());
        let want_keyframe = Arc::new(AtomicBool::new(true));
        let (session, stream_id) = open_session(&url, &cfg)?;
        stats.connected.store(true, Ordering::Relaxed);
        tracing::info!(target = %url.redacted(), "RTMP publish started");
        let (tx, rx) = mpsc::sync_channel::<Item>(QUEUE);
        let (st, wk, cfg_t) = (stats.clone(), want_keyframe.clone(), cfg.clone());
        let thread = std::thread::Builder::new()
            .name("rtmp-sender".into())
            .spawn(move || sender_loop(rx, session, stream_id, url, cfg_t, st, wk))
            .map_err(StreamError::Io)?;
        Ok(Self { tx: Some(tx), stats, want_keyframe, thread: Some(thread), drop_video_until_key: false, decode_index: 0, cfg })
    }

    /// `pts_ticks`: frame index on the output clock (as given to the encoder).
    pub fn send_video(&mut self, annexb: Vec<u8>, keyframe: bool, pts_ticks: u64) {
        let Some(tx) = &self.tx else { return };
        if self.drop_video_until_key && !keyframe {
            self.stats.dropped_video.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let pts_ms = (pts_ticks + self.cfg.reorder_delay as u64) * 1000 / self.cfg.fps as u64;
        self.decode_index += 1;
        match tx.try_send(Item::Video { annexb, pts_ms }) {
            Ok(()) => {
                self.drop_video_until_key = false;
                self.stats.queue_depth.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                // Network is behind: drop this frame and everything until the next keyframe,
                // since later P/B frames reference it.
                self.stats.dropped_video.fetch_add(1, Ordering::Relaxed);
                self.drop_video_until_key = true;
                self.want_keyframe.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn send_audio(&mut self, aac: Vec<u8>, ts_ms: u64) {
        let Some(tx) = &self.tx else { return };
        match tx.try_send(Item::Audio { aac, ts_ms }) {
            Ok(()) => {
                self.stats.queue_depth.fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => {
                self.stats.dropped_audio.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn stop(&mut self) {
        self.tx = None; // closes the channel; the thread drains and exits
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn open_session(url: &RtmpUrl, cfg: &PublisherConfig) -> Result<(Rtmp, u32), StreamError> {
    let io = rtmp::connect_io(url)?;
    let mut s = Rtmp::new(io);
    s.handshake()?;
    let id = s.publish(url)?;
    let meta = amf0::encode_all(&[
        Value::String("@setDataFrame".into()),
        Value::String("onMetaData".into()),
        Value::EcmaArray(vec![
            ("width".into(), Value::Number(cfg.width as f64)),
            ("height".into(), Value::Number(cfg.height as f64)),
            ("framerate".into(), Value::Number(cfg.fps as f64)),
            ("videocodecid".into(), Value::Number(7.0)),
            ("videodatarate".into(), Value::Number(cfg.video_kbps as f64)),
            ("audiocodecid".into(), Value::Number(10.0)),
            ("audiodatarate".into(), Value::Number(cfg.audio_kbps as f64)),
            ("audiosamplerate".into(), Value::Number(cfg.sample_rate as f64)),
            ("audiosamplesize".into(), Value::Number(16.0)),
            ("stereo".into(), Value::Bool(true)),
            ("encoder".into(), Value::String("Live".into())),
        ]),
    ]);
    s.send(CSID_DATA, 0, MSG_DATA_AMF0, id, &meta)?;
    s.send(CSID_AUDIO, 0, MSG_AUDIO, id, &flv::audio_sequence_header(cfg.audio_specific_config))?;
    s.flush()?;
    Ok((s, id))
}

fn sender_loop(rx: mpsc::Receiver<Item>, mut session: Rtmp, mut stream_id: u32, url: RtmpUrl, cfg: PublisherConfig, stats: Arc<PublisherStats>, want_keyframe: Arc<AtomicBool>) {
    let mut sent_video_config = false;
    let mut have_keyframe = false;
    let mut connected = true;
    let mut backoff = Duration::from_secs(1);
    let mut next_attempt = std::time::Instant::now();
    let mut dts_index: u64 = 0;
    let dt_ms = |n: u64| n * 1000 / cfg.fps as u64;
    loop {
        let item = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(i) => i,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        stats.queue_depth.fetch_sub(1, Ordering::Relaxed);

        if !connected {
            if std::time::Instant::now() >= next_attempt {
                match open_session(&url, &cfg) {
                    Ok((s, id)) => {
                        session = s;
                        stream_id = id;
                        connected = true;
                        sent_video_config = false;
                        have_keyframe = false;
                        backoff = Duration::from_secs(1);
                        stats.connected.store(true, Ordering::Relaxed);
                        stats.reconnects.fetch_add(1, Ordering::Relaxed);
                        want_keyframe.store(true, Ordering::Relaxed);
                        tracing::info!("RTMP reconnected");
                    }
                    Err(e) => {
                        *stats.last_error.lock().unwrap() = Some(e.to_string());
                        next_attempt = std::time::Instant::now() + backoff;
                        backoff = (backoff * 2).min(Duration::from_secs(30));
                    }
                }
            }
            if !connected {
                match item {
                    Item::Video { .. } => stats.dropped_video.fetch_add(1, Ordering::Relaxed),
                    Item::Audio { .. } => stats.dropped_audio.fetch_add(1, Ordering::Relaxed),
                };
                continue;
            }
        }

        let result: Result<(), StreamError> = (|| match &item {
            Item::Audio { aac, ts_ms } => {
                session.send(CSID_AUDIO, *ts_ms as u32, MSG_AUDIO, stream_id, &flv::audio_raw_tag(aac))?;
                stats.audio_sent.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
            Item::Video { annexb, pts_ms } => {
                let au = flv::annexb_to_avcc(annexb);
                if !sent_video_config {
                    if let (Some(sps), Some(pps)) = (&au.sps, &au.pps) {
                        session.send(CSID_VIDEO, 0, MSG_VIDEO, stream_id, &flv::video_sequence_header(sps, pps))?;
                        sent_video_config = true;
                    }
                }
                if au.keyframe {
                    have_keyframe = true;
                }
                if !sent_video_config || !have_keyframe {
                    stats.dropped_video.fetch_add(1, Ordering::Relaxed);
                    return Ok(()); // cannot start mid-GOP
                }
                // Without B-frames both are the same, and stay so across skipped frames.
                let dts = if cfg.reorder_delay == 0 { *pts_ms } else { dt_ms(dts_index) };
                dts_index += 1;
                let cts = pts_ms.saturating_sub(dts) as i32;
                session.send(CSID_VIDEO, dts as u32, MSG_VIDEO, stream_id, &flv::video_nalu_tag(&au.avcc, au.keyframe, cts))?;
                stats.video_sent.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        })();
        let flushed = result.and_then(|_| if rx.is_empty_hint() { session.flush() } else { Ok(()) });
        stats.bytes_sent.store(session.bytes_sent, Ordering::Relaxed);
        if let Err(e) = flushed {
            tracing::warn!("RTMP send failed: {e}; will reconnect");
            *stats.last_error.lock().unwrap() = Some(e.to_string());
            stats.connected.store(false, Ordering::Relaxed);
            connected = false;
            next_attempt = std::time::Instant::now() + backoff;
        }
    }
    let _ = session.flush();
    if connected {
        let _ = session.unpublish(&url.key, stream_id);
    }
}

trait EmptyHint {
    fn is_empty_hint(&self) -> bool;
}
impl<T> EmptyHint for mpsc::Receiver<T> {
    /// Always flush: simple and keeps latency low (TCP_NODELAY is on).
    fn is_empty_hint(&self) -> bool {
        true
    }
}
