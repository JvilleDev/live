//! Phase 0 probe: capture a real window with WGC, report FPS and save one frame as BMP.
//!
//!   cargo run -p live-capture --example capture_probe --release -- --list
//!   cargo run -p live-capture --example capture_probe --release -- "VALORANT" 10 frame.bmp

use live_capture::{D3dContext, WindowCapture, enumerate_windows};
use std::{sync::Arc, sync::atomic::Ordering, time::{Duration, Instant}};

fn write_bmp(path: &str, w: u32, h: u32, bgra: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let size = 54 + bgra.len() as u32;
    f.write_all(b"BM")?;
    f.write_all(&size.to_le_bytes())?;
    f.write_all(&[0; 4])?;
    f.write_all(&54u32.to_le_bytes())?;
    f.write_all(&40u32.to_le_bytes())?;
    f.write_all(&(w as i32).to_le_bytes())?;
    f.write_all(&(-(h as i32)).to_le_bytes())?; // top-down
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(&[0; 24])?;
    f.write_all(bgra)
}

fn main() {
    tracing_subscriber::fmt().with_env_filter("info").init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let windows = enumerate_windows();
    if args.first().map(String::as_str) == Some("--list") || args.is_empty() {
        for w in &windows {
            println!("{:#x}  [{}] {}  ({})", w.hwnd, w.exe, w.title, w.class);
        }
        return;
    }
    let needle = args[0].to_lowercase();
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5);
    let out = args.get(2).cloned();
    let Some(win) = windows.iter().find(|w| w.title.to_lowercase().contains(&needle) || w.exe.to_lowercase().contains(&needle)) else {
        eprintln!("no window matching {needle:?}; run with --list");
        std::process::exit(2);
    };
    println!("capturing: {} [{}] {}", win.title, win.exe, win.class);
    let d3d = Arc::new(D3dContext::new_preferring_nvidia().expect("d3d"));
    println!("GPU: {} ({} MiB VRAM)", d3d.gpu.name, d3d.gpu.dedicated_vram_bytes / 1024 / 1024);
    let cap = WindowCapture::start(d3d, win.hwnd).expect("start capture");
    let t0 = Instant::now();
    let mut last = (t0, 0u64);
    while t0.elapsed() < Duration::from_secs(secs) {
        std::thread::sleep(Duration::from_secs(1));
        let n = cap.stats.frames.load(Ordering::Relaxed);
        let dt = last.0.elapsed().as_secs_f64();
        println!("captured fps: {:.1}  (total {n})", (n - last.1) as f64 / dt);
        last = (Instant::now(), n);
        if cap.is_closed() {
            println!("source closed");
            break;
        }
    }
    match (cap.latest(), out) {
        (Some((_, info)), Some(path)) => {
            let (w, h, px) = cap.read_back_bgra().expect("readback");
            write_bmp(&path, w, h, &px).expect("write bmp");
            let nonzero = px.chunks(4).filter(|p| p[0] | p[1] | p[2] != 0).count();
            println!("saved {path}: {}x{} seq {} (non-black pixels: {nonzero})", info.width, info.height, info.sequence);
        }
        (None, _) => println!("no frame was delivered"),
        _ => {}
    }
}
