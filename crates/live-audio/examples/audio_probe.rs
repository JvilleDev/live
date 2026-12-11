//! Lists devices and applications; with an executable name, measures what that application plays
//! for a few seconds. Nothing is recorded or played.
//! cargo run -p live-audio --example audio_probe -- [app.exe]

fn main() {
    for input in [true, false] {
        println!("{}:", if input { "Inputs" } else { "Outputs" });
        let default = live_audio::default_device(input);
        for d in live_audio::devices(input) {
            println!("  {}{}", d.name, if Some(&d.id) == default.as_ref() { "  (default)" } else { "" });
        }
    }
    println!("Applications with audio: {:?}", live_audio::playing_applications());
    let Some(exe) = std::env::args().nth(1) else { return };
    let Some(pid) = live_audio::root_process(&live_audio::processes(), &exe) else {
        println!("{exe} is not running");
        return;
    };
    let (tx, rx) = live_audio::ring(48_000 * 4);
    match live_audio::AudioCapture::start(live_audio::CaptureKind::Process(pid), tx) {
        Ok(capture) => {
            let (mut peak, mut samples) = (0.0f32, 0usize);
            let mut buf = vec![0.0f32; 4096];
            for _ in 0..300 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                loop {
                    let n = rx.pop(&mut buf);
                    if n == 0 {
                        break;
                    }
                    samples += n;
                    peak = buf[..n].iter().fold(peak, |p, v| p.max(v.abs()));
                }
            }
            println!("{exe}: {} frames, peak {peak:.4}, alive {}", samples / 2, capture.alive());
        }
        Err(e) => println!("{exe}: {e}"),
    }
}
