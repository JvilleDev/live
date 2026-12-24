//! Vertical slice: WGC window -> D3D11 compositor (letterbox into 1080p) -> NVENC H.264 -> .h264 file.
//! The output clock is a 60 Hz timer independent of the capture rate; the latest captured frame is
//! reused when capture is slower.
//!
//!   cargo run -p live-encoder --example capture_to_h264 -- "<title or exe>" 10 out.h264

use live_capture::{D3dContext, WindowCapture, enumerate_windows};
use live_core::VideoOutputConfig;
use live_encoder::{EncodeError, EncoderSettings, NvencH264};
use live_renderer::{Compositor, Layer, fit_rect};
use std::{
    io::Write,
    sync::Arc,
    time::{Duration, Instant},
};

fn main() {
    tracing_subscriber::fmt().with_env_filter("info").init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let needle = args.first().expect("usage: <window title/exe> [seconds] [out.h264]").to_lowercase();
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let out_path = args.get(2).cloned().unwrap_or_else(|| "out.h264".into());

    let win = enumerate_windows().into_iter().find(|w| w.title.to_lowercase().contains(&needle) || w.exe.to_lowercase().contains(&needle)).expect("window not found");
    println!("capturing: {} [{}]", win.title, win.exe);

    let cfg = VideoOutputConfig::default();
    let d3d = Arc::new(D3dContext::new_preferring_nvidia().expect("d3d"));
    println!("GPU: {}", d3d.gpu.name);
    let cap = WindowCapture::start(d3d.clone(), win.hwnd).expect("capture");
    let mut comp = Compositor::new(&d3d.device, &d3d.context).expect("compositor");
    let mut enc = NvencH264::new(&d3d.device, &EncoderSettings::from(&cfg)).expect("nvenc");
    println!("NVENC codecs reported by driver: {:?}", enc.supported_codecs);

    let mut file = std::io::BufWriter::new(std::fs::File::create(&out_path).unwrap());
    let frame_dt = Duration::from_nanos(1_000_000_000 / cfg.fps as u64);
    let start = Instant::now();
    let mut next = start;
    let (mut ticks, mut dropped, mut reused, mut bytes) = (0u64, 0u64, 0u64, 0usize);
    let mut last_seq = 0u64;
    let mut max_submit = Duration::ZERO;
    let mut sum_submit = Duration::ZERO;
    let mut last_tex_ptr = 0usize;

    while start.elapsed() < Duration::from_secs(secs) {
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
        let ptr = windows::core::Interface::as_raw(&tex) as usize;
        if ptr != last_tex_ptr {
            comp.clear_caches();
            last_tex_ptr = ptr;
        }

        let slot = match enc.begin_frame() {
            Ok(s) => s,
            Err(EncodeError::NoFreeSlot) => {
                dropped += 1;
                continue;
            }
            Err(e) => panic!("{e}"),
        };
        let dest = fit_rect(info.width, info.height, cfg.canvas_width, cfg.canvas_height);
        comp.render(enc.slot_texture(slot), [0.0, 0.0, 0.0, 1.0], &[Layer { texture: &tex, uv: [0.0, 0.0, 1.0, 1.0], dest, opacity: 1.0, opaque: true, wipe: None, look: Default::default(), rotation: 0.0, origin: [0.0; 2], round: Default::default() }]).expect("render");
        let t = Instant::now();
        let pts = ticks - 1;
        let pkts = enc.submit(slot, pts, ticks == 1).expect("submit");
        let dt = t.elapsed();
        max_submit = max_submit.max(dt);
        sum_submit += dt;
        for p in pkts {
            bytes += p.data.len();
            file.write_all(&p.data).unwrap();
        }
    }
    for p in enc.flush().expect("flush") {
        bytes += p.data.len();
        file.write_all(&p.data).unwrap();
    }
    file.flush().unwrap();
    let el = start.elapsed().as_secs_f64();
    let frames = cap.stats.frames.load(std::sync::atomic::Ordering::Relaxed);
    println!("--- {el:.1}s: ticks {ticks} (output fps {:.1}), submitted {}, dropped {dropped}, repeated-latest-frame ticks {reused}", ticks as f64 / el, enc.submitted);
    println!("capture delivered {frames} frames ({:.1} fps)", frames as f64 / el);
    println!("output {bytes} bytes -> {:.0} kbps actual", bytes as f64 * 8.0 / el / 1000.0);
    println!("EncodePicture CPU time: avg {:.2} ms, max {:.2} ms", sum_submit.as_secs_f64() * 1000.0 / enc.submitted.max(1) as f64, max_submit.as_secs_f64() * 1000.0);
    match comp.last_gpu_ms() {
        Some(ms) => println!("composition GPU time (last): {ms:.3} ms"),
        None => println!("composition GPU time: unavailable"),
    }
}
