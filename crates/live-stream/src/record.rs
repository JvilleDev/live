//! Local recording to an FLV file (the same H.264 + AAC packets that are streamed).
//! Writing happens on its own thread behind a bounded queue, so a slow disk cannot stall video.

use crate::{StreamError, flv};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
};

const AUDIO: u8 = 8;
const VIDEO: u8 = 9;

enum Item {
    Video { annexb: Vec<u8>, pts_ms: u64 },
    Audio { aac: Vec<u8>, ts_ms: u64 },
}

#[derive(Debug, Default)]
pub struct RecorderStats {
    pub bytes: AtomicU64,
    pub dropped: AtomicU64,
    pub failed: std::sync::OnceLock<String>,
}

pub struct Recorder {
    tx: Option<SyncSender<Item>>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub stats: Arc<RecorderStats>,
    fps: u32,
    reorder_delay: u32,
}

fn tag(w: &mut impl Write, kind: u8, ts: u32, body: &[u8]) -> std::io::Result<u64> {
    let len = (body.len() as u32).to_be_bytes();
    let t = ts.to_be_bytes();
    w.write_all(&[kind, len[1], len[2], len[3], t[1], t[2], t[3], t[0], 0, 0, 0])?;
    w.write_all(body)?;
    w.write_all(&(body.len() as u32 + 11).to_be_bytes())?;
    Ok(body.len() as u64 + 15)
}

impl Recorder {
    pub fn create(path: &Path, fps: u32, reorder_delay: u32, audio_specific_config: [u8; 2]) -> Result<Self, StreamError> {
        let mut w = BufWriter::new(File::create(path)?);
        // "FLV", version 1, has audio + video, header size 9, PreviousTagSize0.
        w.write_all(&[b'F', b'L', b'V', 1, 5, 0, 0, 0, 9, 0, 0, 0, 0])?;
        tag(&mut w, AUDIO, 0, &flv::audio_sequence_header(audio_specific_config))?;
        let stats = Arc::new(RecorderStats::default());
        let (tx, rx) = mpsc::sync_channel::<Item>(600);
        let st = stats.clone();
        let thread = std::thread::Builder::new().name("live-recorder".into()).spawn(move || {
            let (mut configured, mut index) = (false, 0u64);
            for item in rx {
                let written = match item {
                    Item::Audio { aac, ts_ms } => tag(&mut w, AUDIO, ts_ms as u32, &flv::audio_raw_tag(&aac)),
                    Item::Video { annexb, pts_ms } => (|| {
                        let au = flv::annexb_to_avcc(&annexb);
                        let mut n = 0;
                        if !configured {
                            let (Some(sps), Some(pps)) = (&au.sps, &au.pps) else { return Ok(0) };
                            n += tag(&mut w, VIDEO, 0, &flv::video_sequence_header(sps, pps))?;
                            configured = true;
                        }
                        let dts = if reorder_delay == 0 { pts_ms } else { index * 1000 / fps as u64 };
                        index += 1;
                        let cts = pts_ms.saturating_sub(dts) as i32;
                        Ok(n + tag(&mut w, VIDEO, dts as u32, &flv::video_nalu_tag(&au.avcc, au.keyframe, cts))?)
                    })(),
                };
                match written {
                    Ok(n) => {
                        st.bytes.fetch_add(n, Ordering::Relaxed);
                    }
                    Err(e) => {
                        let _ = st.failed.set(e.to_string());
                        break;
                    }
                }
            }
            if let Err(e) = w.flush() {
                let _ = st.failed.set(e.to_string());
            }
        })?;
        Ok(Self { tx: Some(tx), thread: Some(thread), stats, fps, reorder_delay })
    }

    fn push(&self, item: Item) {
        if let Some(tx) = &self.tx {
            if tx.try_send(item).is_err() {
                self.stats.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// `pts_ticks`: frame index since this recording's first frame.
    pub fn send_video(&self, annexb: Vec<u8>, pts_ticks: u64) {
        let pts_ms = (pts_ticks + self.reorder_delay as u64) * 1000 / self.fps as u64;
        self.push(Item::Video { annexb, pts_ms });
    }

    pub fn send_audio(&self, aac: Vec<u8>, ts_ms: u64) {
        self.push(Item::Audio { aac, ts_ms });
    }
}

impl Drop for Recorder {
    /// Flushes everything queued before returning.
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_well_formed_tag_chain() {
        let path = std::env::temp_dir().join(format!("live-rec-{}.flv", std::process::id()));
        let r = Recorder::create(&path, 60, 2, [0x11, 0x90]).unwrap();
        // SPS, PPS and an IDR slice.
        let au = [0, 0, 0, 1, 0x67, 0x64, 0, 0x2a, 0xAC, 0, 0, 0, 1, 0x68, 0xEB, 0xE3, 0, 0, 0, 1, 0x65, 0x88, 0x84];
        r.send_video(au.to_vec(), 0);
        r.send_audio(vec![1, 2, 3], 21);
        drop(r);
        let b = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(&b[..3], b"FLV");
        let (mut at, mut kinds) = (13, Vec::new());
        while at < b.len() {
            let len = u32::from_be_bytes([0, b[at + 1], b[at + 2], b[at + 3]]) as usize;
            kinds.push(b[at]);
            let back = u32::from_be_bytes(b[at + 11 + len..at + 15 + len].try_into().unwrap());
            assert_eq!(back as usize, len + 11);
            at += 15 + len;
        }
        assert_eq!(kinds, [8, 9, 9, 8]);
    }
}
