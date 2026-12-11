//! Exercise the engine without any window: import a collection, screenshot scenes, transition,
//! record, and join a chat. Always set `LIVE_CONFIG_DIR` and `LIVE_RECORD_DIR` to scratch folders.
//!
//! `cargo run -p live-engine --example headless_check -- <collection.json | obs> <out_dir> [channel]`

use live_engine::{Command, Engine, Screenshot, discover_obs};
use std::{path::Path, thread::sleep, time::Duration};

fn save(shot: Screenshot, path: &Path) {
    let mut px = shot.bgra;
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        p[3] = 255;
    }
    image::save_buffer(path, &px, shot.width, shot.height, image::ColorType::Rgba8).expect("write png");
}

fn main() {
    assert!(std::env::var_os("LIVE_CONFIG_DIR").is_some() && std::env::var_os("LIVE_RECORD_DIR").is_some(), "set scratch folders first");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = Path::new(&args[1]).to_path_buf();
    let engine = Engine::start();
    // "obs" imports everything the installed OBS has; anything else is a collection file.
    let report = if args[0] == "obs" { engine.edit(|s| s.import_all(&discover_obs())) } else { engine.edit(|s| s.import_collection(Path::new(&args[0]))) }.expect("import");
    for note in &report.notes {
        println!("note {note}");
    }
    let s = engine.studio();
    println!("collections {:?} (using {}), profiles {:?} (using {}): {} fps {} kbps", s.collections(), s.collection.name, s.profiles(), s.profile, s.video.fps, s.video.bitrate_kbps);

    // Web pages load in the background for every scene.
    sleep(Duration::from_secs(10));
    let scenes: Vec<_> = engine.studio().collection.scenes.iter().map(|s| (s.id, s.name.clone())).collect();
    for (i, (id, name)) in scenes.iter().enumerate() {
        engine.edit(|s| s.set_active(*id)).expect("switch");
        if name.contains("Alert") {
            engine.twitch().test_alert();
        }
        sleep(Duration::from_secs(3));
        save(engine.screenshot(640).expect("screenshot"), &out.join(format!("scene{i}.png")));
        let errors: Vec<_> = engine.snapshot().sources.iter().filter_map(|s| s.error.clone()).collect();
        println!("scene{i} {name}: {} sources, errors {errors:?}", engine.snapshot().sources.len());
    }

    engine.send(Command::StartRecording);
    sleep(Duration::from_secs(2));
    engine.edit(|s| s.set_active(scenes[1.min(scenes.len() - 1)].0)).expect("switch");
    sleep(Duration::from_secs(4));
    let s = engine.snapshot();
    println!("recording {:?}\nerror {:?}\nmetrics: render {:?}, preview {:?}, output {:?} fps, encode {:?} ms, gpu {:?} ms, cpu {:?} %, drift {:?} ms", s.recording, s.record_error, s.metrics.render_fps, s.metrics.preview_fps, s.metrics.output_fps, s.metrics.encode_cpu_ms, s.metrics.composition_gpu_ms, s.metrics.cpu_pct, s.metrics.av_drift_ms);
    engine.send(Command::StopRecording);

    if let Some(channel) = args.get(2) {
        engine.edit(|s| s.set_twitch_channel(channel)).expect("channel");
        sleep(Duration::from_secs(8));
        let s = engine.snapshot();
        println!("chat connected={} messages={}", s.chat_connected, s.chat.len());
    }
    println!("engine error: {:?}", engine.snapshot().engine_error);
}
