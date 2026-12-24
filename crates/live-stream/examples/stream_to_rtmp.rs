//! End-to-end: window capture + microphone -> compositor -> NVENC H.264 + AAC -> RTMP(S).
//!
//!   set LIVE_RTMP_URL=rtmp://127.0.0.1:19350/live/test        (or rtmps://.../app/<key>)
//!   cargo run -p live-stream --example stream_to_rtmp -- "<window title/exe>" 15
//!
//! The URL (which contains the stream key for Twitch) is read from the environment only and is
//! never printed.

use live_audio::{AAC_FRAME, AudioCapture, CaptureKind, Mixer, SAMPLE_RATE, ring};
use live_capture::{D3dContext, WindowCapture, enumerate_windows};
use live_core::VideoOutputConfig;
use live_encoder::{EncodeError, EncoderSettings, NvencH264, aac::{AacEncoder, audio_specific_config}};
use live_renderer::{Compositor, Layer, fit_rect};
use live_stream::{Publisher, PublisherConfig};
use std::{
    sync::{Arc, Mutex, atomic::{AtomicBool, AtomicU64, Ordering}},
    time::{Duration, Instant},
};

fn main() {
    tracing_subscriber::fmt().with_env_filter("info").init();
    let url = std::env::var("LIVE_RTMP_URL").expect("set LIVE_RTMP_URL");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let needle = args.first().expect("usage: <window> [seconds]").to_lowercase();
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(15);
    let loopback = std::env::var("LIVE_AUDIO").map(|v| v == "loopback").unwrap_or(false);

    let cfg = VideoOutputConfig::default();
    let win = enumerate_windows().into_iter().find(|w| w.title.to_lowercase().contains(&needle) || w.exe.to_lowercase().contains(&needle)).expect("window not found");
    println!("capturing window: {}", win.exe);

    let d3d = Arc::new(D3dContext::new_preferring_nvidia().expect("d3d"));
    let cap = WindowCapture::start(d3d.clone(), win.hwnd).expect("capture");
    let mut comp = Compositor::new(&d3d.device, &d3d.context).expect("compositor");
    let mut enc = NvencH264::new(&d3d.device, &EncoderSettings::from(&cfg)).expect("nvenc");

    let publisher = Arc::new(Mutex::new(
        Publisher::start(PublisherConfig {
            url,
            width: cfg.output_width,
            height: cfg.output_height,
            fps: cfg.fps,
            video_kbps: cfg.bitrate_kbps,
            audio_kbps: 160,
            sample_rate: SAMPLE_RATE,
            reorder_delay: 2,
            audio_specific_config: audio_specific_config(SAMPLE_RATE, 2),
        })
        .expect("RTMP connect/publish"),
    ));
    let stats = publisher.lock().unwrap().stats.clone();
    let want_key = publisher.lock().unwrap().want_keyframe.clone();

    // --- audio: WASAPI -> ring -> mixer (own sample clock) -> AAC -> publisher
    let (tx, rx) = ring(SAMPLE_RATE as usize * 2 * 2);
    let mut audio = AudioCapture::start(if loopback { CaptureKind::DefaultLoopback } else { CaptureKind::DefaultMicrophone }, tx).expect("audio capture");
    let audio_stats = audio.stats.clone();
    let mut mixer = Mixer::new();
    let mic = mixer.add_source("input", rx, 1.0);
    let t0 = Instant::now();
    let stop = Arc::new(AtomicBool::new(false));
    let audio_frames_out = Arc::new(AtomicU64::new(0));
    let audio_thread = {
        let (publisher, stop, audio_frames_out, audio_stats) = (publisher.clone(), stop.clone(), audio_frames_out.clone(), audio_stats.clone());
        std::thread::spawn(move || {
            let mut aac = AacEncoder::new(SAMPLE_RATE, 2, 160).expect("aac");
            let mut aac_idx = 0u64;
            let mut base_ms: Option<u64> = None;
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
                let Some(first) = audio_stats.first_sample.get() else { continue };
                let base = *base_ms.get_or_insert_with(|| first.saturating_duration_since(t0).as_millis() as u64);
                // Pad with silence only if the device stopped delivering (e.g. loopback with nothing playing).
                let produced = aac_idx * AAC_FRAME as u64;
                let due = (first.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
                let force_pad = due > produced + 3 * AAC_FRAME as u64;
                let mut pad = force_pad; // at most one silence chunk per wake-up, never an endless loop
                while let Some(chunk) = mixer.next_chunk(pad) {
                    pad = false;
                    let pcm: Vec<i16> = chunk.samples.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
                    for frame in aac.encode(&pcm).expect("aac encode") {
                        let ts = base + aac_idx * AAC_FRAME as u64 * 1000 / SAMPLE_RATE as u64;
                        aac_idx += 1;
                        publisher.lock().unwrap().send_audio(frame, ts);
                    }
                    audio_frames_out.store(aac_idx, Ordering::Relaxed);
                }
            }
        })
    };

    // --- video: 60 Hz output clock
    let frame_dt = Duration::from_nanos(1_000_000_000 / cfg.fps as u64);
    let mut next = t0;
    let (mut ticks, mut dropped_enc, mut reused) = (0u64, 0u64, 0u64);
    let (mut last_seq, mut last_ptr) = (0u64, 0usize);
    while t0.elapsed() < Duration::from_secs(secs) {
        next += frame_dt;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
        ticks += 1;
        let Some((tex, info)) = cap.latest() else { continue };
        if info.sequence == last_seq {
            reused += 1;
        }
        last_seq = info.sequence;
        let p = windows::core::Interface::as_raw(&tex) as usize;
        if p != last_ptr {
            comp.clear_caches();
            last_ptr = p;
        }
        let slot = match enc.begin_frame() {
            Ok(s) => s,
            Err(EncodeError::NoFreeSlot) => {
                dropped_enc += 1;
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        let dest = fit_rect(info.width, info.height, cfg.canvas_width, cfg.canvas_height);
        comp.render(enc.slot_texture(slot), [0.0, 0.0, 0.0, 1.0], &[Layer { texture: &tex, uv: [0.0, 0.0, 1.0, 1.0], dest, opacity: 1.0, opaque: true, wipe: None, look: Default::default(), rotation: 0.0, origin: [0.0; 2], round: Default::default() }]).expect("render");
        let idr = want_key.swap(false, Ordering::Relaxed);
        let pkts = enc.submit(slot, ticks - 1, idr).expect("submit");
        let mut pb = publisher.lock().unwrap();
        for pk in pkts {
            pb.send_video(pk.data, pk.keyframe, pk.pts);
        }
    }
    for pk in enc.flush().expect("flush") {
        publisher.lock().unwrap().send_video(pk.data, pk.keyframe, pk.pts);
    }
    let stop_instant = Instant::now();
    stop.store(true, Ordering::Relaxed);
    audio_thread.join().unwrap();
    audio.stop();
    let el = t0.elapsed().as_secs_f64();
    let aframes = audio_frames_out.load(Ordering::Relaxed);
    publisher.lock().unwrap().stop();

    println!("--- {el:.1}s");
    println!("video: ticks {ticks} ({:.1} fps), repeated-latest {reused}, dropped at encoder {dropped_enc}, sent {}, dropped at network {}", ticks as f64 / el, stats.video_sent.load(Ordering::Relaxed), stats.dropped_video.load(Ordering::Relaxed));
    println!("audio: {aframes} AAC frames sent {}, dropped {}, capture dropped samples {}, mixer underruns {}", stats.audio_sent.load(Ordering::Relaxed), stats.dropped_audio.load(Ordering::Relaxed), audio_stats.dropped_samples.load(Ordering::Relaxed), mic.underruns());
    println!("audio meter: last peak {:.3}, rms {:.4}, clipped {}", mic.peak(), mic.rms(), mic.clipped());
    let audio_secs = aframes as f64 * AAC_FRAME as f64 / SAMPLE_RATE as f64;
    let audio_wall = audio_stats.first_sample.get().map(|f| stop_instant.saturating_duration_since(*f).as_secs_f64()).unwrap_or(0.0);
    println!("A/V clock check: audio produced {audio_secs:.3}s over {audio_wall:.3}s wall (drift {:+.0} ms)", (audio_secs - audio_wall) * 1000.0);
    println!("network: sent {} bytes -> {:.0} kbps avg, reconnects {}, last error: {:?}", stats.bytes_sent.load(Ordering::Relaxed), stats.bytes_sent.load(Ordering::Relaxed) as f64 * 8.0 / el / 1000.0, stats.reconnects.load(Ordering::Relaxed), stats.last_error.lock().unwrap().as_ref().map(|_| "(see logs)"));
}
