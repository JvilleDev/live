//! Local recording to a Matroska file (the same H.264 + AAC packets that are streamed).
//! Writing happens on its own thread behind a bounded queue, so a slow disk cannot stall video.
//! Matroska stays readable if the app or the machine stops half way: only the cluster being
//! built (one keyframe interval) is lost.

use crate::{StreamError, flv};
use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
};

const VIDEO: u8 = 1;
const AUDIO: u8 = 2;

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const INFO: u32 = 0x1549_A966;
const DURATION: u32 = 0x4489;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const CLUSTER: u32 = 0x1F43_B675;
const CLUSTER_TIME: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;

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
}

fn id(out: &mut Vec<u8>, id: u32) {
    let bytes = id.to_be_bytes();
    out.extend_from_slice(&bytes[id.leading_zeros() as usize / 8..]);
}

/// One EBML element. Sizes are always written in eight bytes, which the format allows.
fn element(out: &mut Vec<u8>, name: u32, body: &[u8]) {
    id(out, name);
    out.extend_from_slice(&(body.len() as u64 | 1 << 56).to_be_bytes());
    out.extend_from_slice(body);
}

fn uint(out: &mut Vec<u8>, name: u32, value: u64) {
    element(out, name, &value.to_be_bytes());
}

/// Sample rate and channel count from an AAC AudioSpecificConfig.
fn audio_format(asc: [u8; 2]) -> (f64, u64) {
    const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
    let index = ((asc[0] & 7) << 1 | asc[1] >> 7) as usize;
    (RATES.get(index).copied().unwrap_or(48000) as f64, ((asc[1] >> 3) & 0xF) as u64)
}

struct Muxer<W: Write + Seek> {
    w: W,
    size: (u32, u32),
    fps: u32,
    asc: [u8; 2],
    /// Where the duration goes once it is known; `None` until the header is written.
    duration_at: Option<u64>,
    /// Blocks of the cluster being built, and its time.
    cluster: Vec<u8>,
    cluster_ms: u64,
    end_ms: u64,
}

impl<W: Write + Seek> Muxer<W> {
    fn new(w: W, size: (u32, u32), fps: u32, asc: [u8; 2]) -> Self {
        Self { w, size, fps, asc, duration_at: None, cluster: Vec::new(), cluster_ms: 0, end_ms: 0 }
    }

    /// Written at the first keyframe: the video track needs its SPS and PPS.
    fn header(&mut self, sps: &[u8], pps: &[u8]) -> std::io::Result<()> {
        let mut head = Vec::new();
        let mut ebml = Vec::new();
        uint(&mut ebml, 0x4286, 1); // EBMLVersion
        uint(&mut ebml, 0x42F7, 1); // EBMLReadVersion
        uint(&mut ebml, 0x42F2, 4); // EBMLMaxIDLength
        uint(&mut ebml, 0x42F3, 8); // EBMLMaxSizeLength
        element(&mut ebml, 0x4282, b"matroska");
        uint(&mut ebml, 0x4287, 4); // DocTypeVersion
        uint(&mut ebml, 0x4285, 2); // DocTypeReadVersion
        element(&mut head, EBML, &ebml);
        // A segment of unknown size: it runs to the end of the file.
        id(&mut head, SEGMENT);
        head.extend_from_slice(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);

        let mut info = Vec::new();
        // First, so its value sits at a known place.
        element(&mut info, DURATION, &0f64.to_be_bytes());
        uint(&mut info, 0x2AD7B1, 1_000_000); // TimestampScale: milliseconds
        element(&mut info, 0x4D80, b"Live"); // MuxingApp
        element(&mut info, 0x5741, b"Live"); // WritingApp
        // Past the ids and sizes of Info (4 + 8) and Duration (2 + 8).
        self.duration_at = Some(head.len() as u64 + 22);
        element(&mut head, INFO, &info);

        let mut tracks = Vec::new();
        let mut video = Vec::new();
        uint(&mut video, 0xD7, VIDEO as u64); // TrackNumber
        uint(&mut video, 0x73C5, VIDEO as u64); // TrackUID
        uint(&mut video, 0x83, 1); // TrackType: video
        element(&mut video, 0x86, b"V_MPEG4/ISO/AVC");
        element(&mut video, 0x63A2, &flv::avc_decoder_config(sps, pps));
        uint(&mut video, 0x23E383, 1_000_000_000 / self.fps as u64); // DefaultDuration, ns
        let mut picture = Vec::new();
        uint(&mut picture, 0xB0, self.size.0 as u64);
        uint(&mut picture, 0xBA, self.size.1 as u64);
        element(&mut video, 0xE0, &picture);
        element(&mut tracks, TRACK_ENTRY, &video);

        let (rate, channels) = audio_format(self.asc);
        let mut audio = Vec::new();
        uint(&mut audio, 0xD7, AUDIO as u64);
        uint(&mut audio, 0x73C5, AUDIO as u64);
        uint(&mut audio, 0x83, 2); // TrackType: audio
        element(&mut audio, 0x86, b"A_AAC");
        element(&mut audio, 0x63A2, &self.asc);
        let mut sound = Vec::new();
        element(&mut sound, 0xB5, &rate.to_be_bytes());
        uint(&mut sound, 0x9F, channels);
        element(&mut audio, 0xE1, &sound);
        element(&mut tracks, TRACK_ENTRY, &audio);
        element(&mut head, TRACKS, &tracks);

        self.w.write_all(&head)
    }

    fn end_cluster(&mut self) -> std::io::Result<()> {
        if self.cluster.is_empty() {
            return Ok(());
        }
        let mut body = Vec::with_capacity(self.cluster.len() + 17);
        uint(&mut body, CLUSTER_TIME, self.cluster_ms);
        body.append(&mut self.cluster);
        let mut out = Vec::with_capacity(body.len() + 12);
        element(&mut out, CLUSTER, &body);
        self.w.write_all(&out)
    }

    fn block(&mut self, track: u8, ts_ms: u64, keyframe: bool, data: &[u8]) -> std::io::Result<u64> {
        // A block's time is a signed 16-bit offset from its cluster's.
        let full = ts_ms.saturating_sub(self.cluster_ms) > i16::MAX as u64;
        if self.cluster.is_empty() || full || (track == VIDEO && keyframe) {
            self.end_cluster()?;
            self.cluster_ms = ts_ms;
        }
        let offset = (ts_ms as i64 - self.cluster_ms as i64) as i16;
        let mut body = Vec::with_capacity(data.len() + 4);
        body.push(0x80 | track);
        body.extend_from_slice(&offset.to_be_bytes());
        body.push(if keyframe { 0x80 } else { 0 });
        body.extend_from_slice(data);
        let before = self.cluster.len();
        element(&mut self.cluster, SIMPLE_BLOCK, &body);
        self.end_ms = self.end_ms.max(ts_ms);
        Ok((self.cluster.len() - before) as u64)
    }

    /// Returns the bytes added to the file.
    fn push(&mut self, item: Item) -> std::io::Result<u64> {
        match item {
            // Sound from before the first picture has nowhere to go yet.
            Item::Audio { .. } if self.duration_at.is_none() => Ok(0),
            Item::Audio { aac, ts_ms } => self.block(AUDIO, ts_ms, true, &aac),
            Item::Video { annexb, pts_ms } => {
                let au = flv::annexb_to_avcc(&annexb);
                if self.duration_at.is_none() {
                    let (Some(sps), Some(pps)) = (&au.sps, &au.pps) else { return Ok(0) };
                    self.header(sps, pps)?;
                }
                self.block(VIDEO, pts_ms, au.keyframe, &au.avcc)
            }
        }
    }

    fn finish(&mut self) -> std::io::Result<()> {
        self.end_cluster()?;
        if let Some(at) = self.duration_at {
            let duration = self.end_ms as f64 + 1000.0 / self.fps as f64;
            self.w.seek(SeekFrom::Start(at))?;
            self.w.write_all(&duration.to_be_bytes())?;
        }
        self.w.flush()
    }
}

impl Recorder {
    pub fn create(path: &Path, size: (u32, u32), fps: u32, audio_specific_config: [u8; 2]) -> Result<Self, StreamError> {
        let mut muxer = Muxer::new(BufWriter::new(File::create(path)?), size, fps, audio_specific_config);
        let stats = Arc::new(RecorderStats::default());
        let (tx, rx) = mpsc::sync_channel::<Item>(600);
        let st = stats.clone();
        let thread = std::thread::Builder::new().name("live-recorder".into()).spawn(move || {
            for item in rx {
                match muxer.push(item) {
                    Ok(n) => {
                        st.bytes.fetch_add(n, Ordering::Relaxed);
                    }
                    Err(e) => {
                        let _ = st.failed.set(e.to_string());
                        break;
                    }
                }
            }
            if let Err(e) = muxer.finish() {
                let _ = st.failed.set(e.to_string());
            }
        })?;
        Ok(Self { tx: Some(tx), thread: Some(thread), stats, fps })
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
        self.push(Item::Video { annexb, pts_ms: pts_ticks * 1000 / self.fps as u64 });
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

    /// The elements in `data`, which must be filled exactly (the segment's unknown size aside).
    fn elements(mut data: &[u8]) -> Vec<(u32, &[u8])> {
        let mut out = Vec::new();
        while !data.is_empty() {
            let id_len = data[0].leading_zeros() as usize + 1;
            let name = data[..id_len].iter().fold(0u32, |n, b| n << 8 | *b as u32);
            data = &data[id_len..];
            let size = u64::from_be_bytes(data[..8].try_into().unwrap()) & 0x00FF_FFFF_FFFF_FFFF;
            data = &data[8..];
            let size = if name == SEGMENT { data.len() } else { size as usize };
            out.push((name, &data[..size]));
            data = &data[size..];
        }
        out
    }

    #[test]
    fn writes_a_well_formed_matroska_file() {
        let path = std::env::temp_dir().join(format!("live-rec-{}.mkv", std::process::id()));
        let r = Recorder::create(&path, (1920, 1080), 60, [0x11, 0x90]).unwrap();
        // SPS, PPS and an IDR slice.
        let au = [0, 0, 0, 1, 0x67, 0x64, 0, 0x2a, 0xAC, 0, 0, 0, 1, 0x68, 0xEB, 0xE3, 0, 0, 0, 1, 0x65, 0x88, 0x84];
        r.send_video(au.to_vec(), 0);
        r.send_audio(vec![1, 2, 3], 21);
        r.send_video(au.to_vec(), 120);
        drop(r);
        let b = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        let top = elements(&b);
        assert_eq!(top.iter().map(|e| e.0).collect::<Vec<_>>(), [EBML, SEGMENT]);
        let segment = elements(top[1].1);
        // One cluster for each keyframe.
        assert_eq!(segment.iter().map(|e| e.0).collect::<Vec<_>>(), [INFO, TRACKS, CLUSTER, CLUSTER]);
        let duration = f64::from_be_bytes(elements(segment[0].1)[0].1.try_into().unwrap());
        assert!((duration - (2000.0 + 1000.0 / 60.0)).abs() < 0.001);
        let first = elements(segment[2].1);
        assert_eq!(first.iter().map(|e| e.0).collect::<Vec<_>>(), [CLUSTER_TIME, SIMPLE_BLOCK, SIMPLE_BLOCK]);
        // Track 2, 21 ms into the cluster.
        assert_eq!(first[2].1, [0x82, 0, 21, 0x80, 1, 2, 3]);
    }

    #[test]
    fn reads_the_audio_format() {
        assert_eq!(audio_format([0x11, 0x90]), (48000.0, 2));
    }
}
