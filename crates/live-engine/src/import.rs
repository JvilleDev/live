//! Import an OBS Studio scene collection. What Live cannot reproduce is listed in the report,
//! never silently dropped. Only names are reported: URLs and other settings may hold secrets.

use crate::studio::{MicFilters, Studio, Transition};
use crate::transitions::{Custom, Direction, Effect, Shape};
use live_scene::{Countdown, Crop, Filter, FilterKind, SceneId, SourceId, SourceKind, TextStyle, Transform};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct ImportReport {
    pub scenes: usize,
    pub items: usize,
    /// Human-readable list of what was left out or only approximated.
    pub notes: Vec<String>,
}

impl ImportReport {
    pub(crate) fn note(&mut self, n: String) {
        if !self.notes.contains(&n) {
            self.notes.push(n);
        }
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn number(v: &Value, path: &[&str], default: f64) -> f64 {
    path.iter().try_fold(v, |v, k| v.get(k)).and_then(Value::as_f64).unwrap_or(default)
}

/// The files of an OBS list setting (`[{"value": path}]`); folders and web addresses are left out.
fn file_list(s: &Value, key: &str) -> Vec<String> {
    let entries = s.get(key).and_then(Value::as_array);
    entries.into_iter().flatten().map(|e| text(e, "value")).filter(|p| std::path::Path::new(p).extension().is_some() && !p.contains("://")).take(100).map(str::to_string).collect()
}

/// OBS stores a window as `Title:Class:exe` with `#` and `:` escaped as `#22` and `#3A`.
fn window(spec: &str) -> Option<SourceKind> {
    let mut parts = spec.split(':').map(|p| p.replace("#3A", ":").replace("#22", "#"));
    let (title, class, exe) = (parts.next()?, parts.next()?, parts.next()?);
    (!exe.is_empty()).then_some(SourceKind::WindowCapture { title, class, exe, audio: false })
}

/// OBS colors are 0xAABBGGRR.
fn rgba(color: u64) -> [u8; 4] {
    (color as u32).to_le_bytes()
}

/// OBS keeps the weight in the style name ("ExtraBold Italic") plus a bold/italic bit field.
fn text_style(s: &Value) -> TextStyle {
    let font = s.get("font").unwrap_or(&Value::Null);
    let name = text(font, "style").to_ascii_lowercase().replace([' ', '-'], "");
    let flags = number(font, &["flags"], 0.0) as u32;
    let weights = [("thin", 100), ("extralight", 200), ("light", 300), ("medium", 500), ("semibold", 600), ("extrabold", 800), ("bold", 700), ("black", 900)];
    let weight = weights.iter().find(|(n, _)| name.contains(n)).map(|(_, w)| *w).unwrap_or(if flags & 1 != 0 { 700 } else { 400 });
    let [r, g, b, _] = rgba(number(s, &["color"], 4_294_967_295.0) as u64);
    let face = text(font, "face");
    // Windows often installs heavy weights as their own family ("Azeret Mono ExtraBold").
    let own_family = format!("{face} {}", text(font, "style"));
    let own_family = crate::text::font_families().into_iter().find(|f| f.eq_ignore_ascii_case(&own_family));
    TextStyle {
        font: own_family.unwrap_or_else(|| if face.is_empty() { "Arial".into() } else { face.to_string() }),
        size: (number(font, &["size"], 72.0) as u32).clamp(8, 400),
        weight,
        italic: flags & 2 != 0 || name.contains("italic"),
        color: [r, g, b],
    }
}

/// The "advanced countdown" Lua script writes the time into a text source: turn that source into
/// a countdown with the same settings.
fn countdown_scripts(root: &Value, studio: &mut Studio, imported: &[SourceId], scene_names: &HashMap<&str, SceneId>, report: &mut ImportReport) {
    let scripts = root.get("modules").and_then(|m| m.get("scripts-tool")).and_then(Value::as_array);
    for script in scripts.into_iter().flatten() {
        if !text(script, "path").to_ascii_lowercase().contains("countdown") {
            continue;
        }
        let Some(s) = script.get("settings") else { continue };
        let target = text(s, "source");
        let Some(source) = studio.collection.sources.values_mut().find(|x| x.name == target && imported.contains(&x.id)) else { continue };
        let SourceKind::Text { style, .. } = &source.kind else { continue };
        // The script leaves defaults unsaved: "Specific time" and "%hh:%mm:%ss".
        let int = |k: &str| number(s, &[k], 0.0).max(0.0) as u32;
        let (seconds, until) = match text(s, "mode") {
            "" | "Specific time" => (600, Some((int("hour").min(23) as u8, int("minutes").min(59) as u8))),
            "Countdown" => (int("duration").clamp(1, 86_400), None),
            _ => {
                report.note(format!("\"{target}\": only countdowns are supported, not the script's other timer modes"));
                continue;
            }
        };
        let format = if text(s, "format").is_empty() { "%hh:%mm:%ss" } else { text(s, "format") };
        let countdown = Countdown {
            seconds,
            until,
            format: format.to_string(),
            end_text: text(s, "stop_text").to_string(),
            next_scene: scene_names.get(text(s, "next_scene")).copied(),
            style: style.clone(),
        };
        source.kind = SourceKind::Countdown(countdown);
        report.note(format!("\"{target}\": the countdown script is now a Live countdown (it starts when its scene goes on screen)"));
    }
}

fn convert(source: &Value, scenes: &HashMap<&str, SceneId>, report: &mut ImportReport) -> Option<SourceKind> {
    let name = text(source, "name");
    let s = source.get("settings").unwrap_or(&Value::Null);
    let kind = match text(source, "id") {
        "scene" => scenes.get(text(source, "uuid")).map(|id| SourceKind::NestedScene { scene: *id }),
        "window_capture" | "game_capture" => window(text(s, "window")),
        "monitor_capture" => Some(SourceKind::MonitorCapture { index: 0 }),
        "ffmpeg_source" => Some(SourceKind::Video { path: text(s, "local_file").to_string(), looping: s.get("looping").and_then(Value::as_bool).unwrap_or(false) })
            .filter(|_| !text(s, "local_file").is_empty()),
        "flood_tuber_source" => {
            let (idle, talking) = (text(s, "path_idle"), text(s, "path_talk_1"));
            (!idle.is_empty() && !talking.is_empty()).then(|| {
                let files = |keys: &[&str]| keys.iter().map(|k| text(s, k)).filter(|p| !p.is_empty()).map(str::to_string).collect::<Vec<_>>();
                SourceKind::Avatar {
                    idle: idle.to_string(),
                    talking: talking.to_string(),
                    threshold_db: number(s, &["threshold"], -35.0).clamp(-90.0, 0.0) as f32,
                    blink: text(s, "path_blink").to_string(),
                    mouths: files(&["path_talk_2", "path_talk_3"]),
                    talking_blinks: files(&["path_talk_1_blink", "path_talk_2_blink", "path_talk_3_blink"]),
                    happy: text(s, "path_action").to_string(),
                    motion: 100,
                    microphone: None,
                }
            })
        }
        "image_source" => Some(SourceKind::Image { path: text(s, "file").to_string() }).filter(|_| !text(s, "file").is_empty()),
        "color_source" | "color_source_v2" | "color_source_v3" => {
            Some(SourceKind::Color { rgba: rgba(number(s, &["color"], 4_294_967_295.0) as u64).to_vec() })
        }
        "text_gdiplus" | "text_gdiplus_v2" | "text_gdiplus_v3" | "text_ft2_source" | "text_ft2_source_v2" => {
            let style = text_style(s);
            if !crate::text::font_families().iter().any(|f| f.eq_ignore_ascii_case(&style.font)) {
                report.note(format!("\"{name}\": the font {} is not installed, Windows will substitute it", style.font));
            }
            Some(SourceKind::Text { text: text(s, "text").to_string(), style }).filter(|_| !text(s, "text").trim().is_empty())
        }
        // OBS stores the device as "Name:path".
        "dshow_input" => text(s, "video_device_id").split(':').next().filter(|n| !n.is_empty()).map(|n| SourceKind::Camera { device: n.replace("#3A", ":").replace("#22", "#") }),
        "slideshow" | "slideshow_v2" => {
            let files = file_list(s, "files");
            let seconds = (number(s, &["slide_time"], 8000.0) / 1000.0).clamp(1.0, 3600.0) as u32;
            (!files.is_empty()).then_some(SourceKind::Slideshow { files, seconds })
        }
        "vlc_source" | "media_playlist_source_codeyan" => Some(file_list(s, "playlist")).filter(|f| !f.is_empty()).map(|files| SourceKind::MusicPlaylist { files }),
        // The page itself is shown, so widgets keep their own look and behaviour.
        "browser_source" => {
            let url = text(s, "url").trim();
            let side = |k: &str, default: f64| (number(s, &[k], default) as u32).clamp(16, 4096);
            (url.starts_with("http://") || url.starts_with("https://")).then(|| SourceKind::Browser {
                url: url.to_string(),
                width: side("width", 800.0),
                height: side("height", 600.0),
                css: text(s, "css").to_string(),
            })
        }
        _ => None,
    };
    if kind.is_none() {
        let what = match text(source, "id") {
            "browser_source" => "it has no web address (local files are not supported)",
            "vlc_source" | "media_playlist_source_codeyan" => "the playlist has no local files",
            // Handled below as mixer channels, not as scene items.
            "wasapi_process_output_capture" | "wasapi_input_capture" => return None,
            "wasapi_output_capture" => "the Desktop channel follows the output chosen in Settings",
            "flood_tuber_source" => "add it again as an Avatar source with two images",
            _ => "not supported or incomplete",
        };
        report.note(format!("\"{name}\": {what}"));
    }
    kind
}

fn transform(item: &Value, name: &str, report: &mut ImportReport) -> Transform {
    let crop = |k: &str| number(item, &[k], 0.0).max(0.0) as u32;
    let mut t = Transform {
        x: number(item, &["pos", "x"], 0.0) as f32,
        y: number(item, &["pos", "y"], 0.0) as f32,
        scale_x: number(item, &["scale", "x"], 1.0) as f32,
        scale_y: number(item, &["scale", "y"], 1.0) as f32,
        crop: Crop { left: crop("crop_left"), top: crop("crop_top"), right: crop("crop_right"), bottom: crop("crop_bottom"), radius: 0 },
        native_scale: true,
        ..Default::default()
    };
    // Alignment bits: 1 left, 2 right, 4 top, 8 bottom; none means centred on that axis.
    let align = number(item, &["align"], 5.0) as u32;
    if number(item, &["bounds_type"], 0.0) as u32 != 0 {
        let (w, h) = (number(item, &["bounds", "x"], 0.0) as f32, number(item, &["bounds", "y"], 0.0) as f32);
        if w >= 1.0 && h >= 1.0 {
            t.size = Some((w, h));
            t.x -= if align & 1 != 0 { 0.0 } else if align & 2 != 0 { w } else { w / 2.0 };
            t.y -= if align & 4 != 0 { 0.0 } else if align & 8 != 0 { h } else { h / 2.0 };
            report.note(format!("\"{name}\": its bounding box is filled (stretched), check its proportions"));
        }
    } else if align != 5 {
        report.note(format!("\"{name}\": its position is anchored differently in OBS, check it"));
    }
    // OBS turns an item around the point its position is given for, here its top left corner.
    t.rotation = (number(item, &["rot"], 0.0) as f32).rem_euclid(360.0);
    if t.rotation != 0.0 && align != 5 {
        report.note(format!("\"{name}\": it is rotated around a different point in OBS, check it"));
    }
    t
}

/// Add the collection's scenes to the studio. An untouched default studio is replaced.
pub fn import_obs(studio: &mut Studio, json: &str) -> Result<ImportReport, String> {
    let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).map_err(|e| format!("not a JSON file: {e}"))?;
    let list = root.get("sources").and_then(Value::as_array).ok_or("not an OBS scene collection")?;
    let by_uuid: HashMap<&str, &Value> = list.iter().map(|s| (text(s, "uuid"), s)).collect();
    let by_name: HashMap<&str, &Value> = list.iter().map(|s| (text(s, "name"), s)).collect();
    let order: Vec<&Value> = root
        .get("scene_order")
        .and_then(Value::as_array)
        .ok_or("not an OBS scene collection")?
        .iter()
        .filter_map(|e| by_name.get(text(e, "name")).copied())
        .filter(|s| text(s, "id") == "scene")
        .collect();
    if order.is_empty() {
        return Err("the collection has no scenes".into());
    }
    let pristine = studio.collection.sources.is_empty() && studio.collection.scenes.len() == 1 && studio.collection.scenes[0].items.is_empty();
    let placeholder = pristine.then(|| studio.collection.scenes[0].id);

    let mut report = ImportReport::default();
    let mut scene_ids: HashMap<&str, SceneId> = HashMap::new();
    for scene in &order {
        scene_ids.insert(text(scene, "uuid"), studio.collection.add_scene(text(scene, "name")));
        report.scenes += 1;
    }
    let mut made: HashMap<&str, Option<SourceId>> = HashMap::new();
    for scene in &order {
        let target = scene_ids[text(scene, "uuid")];
        let items = scene.get("settings").and_then(|s| s.get("items")).and_then(Value::as_array);
        for item in items.into_iter().flatten() {
            let uuid = text(item, "source_uuid");
            let Some(source) = by_uuid.get(uuid).or_else(|| by_name.get(text(item, "name"))).copied() else { continue };
            let key = text(source, "uuid");
            let id = *made.entry(key).or_insert_with(|| {
                convert(source, &scene_ids, &mut report).map(|kind| studio.collection.add_source(text(source, "name"), kind))
            });
            let Some(id) = id else { continue };
            let name = text(source, "name");
            let Ok(item_id) = studio.collection.add_item(target, id) else {
                report.note(format!("\"{name}\": skipped because it would nest a scene inside itself"));
                continue;
            };
            let t = transform(item, name, &mut report);
            let visible = item.get("visible").and_then(Value::as_bool).unwrap_or(true);
            let locked = item.get("locked").and_then(Value::as_bool).unwrap_or(false);
            if let Some(it) = studio.collection.scenes.iter_mut().flat_map(|s| s.items.iter_mut()).find(|i| i.id == item_id) {
                it.transform = t;
                it.visible = visible;
                it.locked = locked;
            }
            report.items += 1;
        }
    }
    let imported: Vec<SourceId> = made.values().flatten().copied().collect();
    let names: HashMap<&str, SceneId> = order.iter().map(|s| (text(s, "name"), scene_ids[text(s, "uuid")])).collect();
    countdown_scripts(&root, studio, &imported, &names, &mut report);
    // A downstream keyer draws a scene over all the others (typically the alerts).
    let keyers = root.get("modules").and_then(|m| m.get("downstream_keyers")).and_then(Value::as_array);
    let keyed = keyers.into_iter().flatten().filter_map(|k| names.get(text(k, "scene")).copied().map(|id| (text(k, "scene"), id)));
    for (i, (scene, id)) in keyed.enumerate() {
        if i == 0 {
            studio.overlay_scene = Some(id);
            report.note(format!("\"{scene}\" is shown over every scene, as your downstream keyer did"));
        } else {
            report.note(format!("\"{scene}\": only one scene can be shown over the others"));
        }
    }
    if let Some(old) = placeholder {
        studio.collection.scenes.retain(|s| s.id != old);
    }
    let current = text(&root, "current_program_scene");
    studio.active_scene = order
        .iter()
        .find(|s| text(s, "name") == current)
        .map(|s| scene_ids[text(s, "uuid")])
        .or_else(|| placeholder.map(|_| scene_ids[text(order[0], "uuid")]))
        .unwrap_or(studio.active_scene);

    if let Some(ms) = root.get("transition_duration").and_then(Value::as_u64) {
        studio.transition = Transition { fade: true, duration_ms: (ms as u32).clamp(50, 5000) };
    }
    let current = text(&root, "current_transition");
    for t in root.get("transitions").and_then(Value::as_array).into_iter().flatten() {
        let Some(effect) = effect_of(text(t, "id"), t.get("settings").unwrap_or(&Value::Null)) else { continue };
        let name = text(t, "name").to_string();
        let before = studio.custom_in_use.clone();
        let old = studio.custom_transitions.iter().any(|c| c.name == name).then_some(name.as_str());
        if studio.save_custom(old, Custom { name: name.clone(), effect }).is_ok() && name != current {
            studio.custom_in_use = before;
        }
    }
    // OBS's global devices and its application captures become audio sources.
    let mut sounds: Vec<(String, SourceKind)> = Vec::new();
    let device_of = |source: &Value| {
        let id = text(source.get("settings").unwrap_or(&Value::Null), "device_id").to_string();
        if id == "default" { String::new() } else { id }
    };
    if let Some(desktop) = root.get("DesktopAudioDevice1") {
        sounds.push(("Desktop".into(), SourceKind::AudioOutput { device: device_of(desktop) }));
    }
    for source in list.iter().chain(root.get("AuxAudioDevice1")) {
        let s = source.get("settings").unwrap_or(&Value::Null);
        match text(source, "id") {
            "wasapi_process_output_capture" => {
                if let Some(SourceKind::WindowCapture { exe, .. }) = window(text(s, "window")) {
                    sounds.push((crate::studio::channel_name(&exe), SourceKind::AppAudio { exe }));
                }
            }
            "wasapi_input_capture" => sounds.push(("Mic".into(), SourceKind::AudioInput { device: device_of(source) })),
            _ => {}
        }
    }
    studio.add_sound_everywhere(&sounds);
    // Microphone filters live on the global mic device or on an input capture source.
    let mics = list.iter().filter(|s| text(s, "id") == "wasapi_input_capture").chain(root.get("AuxAudioDevice1"));
    let mut suppress = false;
    for filter in mics.flat_map(|s| s.get("filters").and_then(Value::as_array).into_iter().flatten()) {
        match text(filter, "id") {
            "compressor_filter" => studio.mic_filters = MicFilters { compressor: true, ..studio.mic_filters },
            "noise_gate_filter" => {
                let open = number(filter, &["settings", "open_threshold"], -26.0).clamp(-90.0, 0.0) as f32;
                studio.mic_filters = MicFilters { gate_db: Some(open), ..studio.mic_filters };
            }
            "noise_suppress_filter" | "noise_suppress_filter_v2" => suppress = true,
            _ => {}
        }
    }
    studio.migrate_mic_filters();
    if suppress {
        for source in studio.collection.sources.values_mut().filter(|s| matches!(s.kind, SourceKind::AudioInput { .. })) {
            if !source.filters.iter().any(|f| f.kind == FilterKind::NoiseSuppression) {
                // First, so that the gate hears the voice without the noise.
                source.filters.insert(0, Filter { id: uuid::Uuid::new_v4(), enabled: true, kind: FilterKind::NoiseSuppression });
            }
        }
    }
    Ok(report)
}

/// An OBS transition's settings, for the types Live has.
fn effect_of(id: &str, s: &Value) -> Option<Effect> {
    let direction = match text(s, "direction") {
        "right" => Direction::Right,
        "up" => Direction::Up,
        "down" => Direction::Down,
        _ => Direction::Left,
    };
    let flag = |key: &str| s.get(key).and_then(Value::as_bool).unwrap_or(false);
    Some(match id {
        "swipe_transition" => Effect::Swipe { direction, swipe_in: flag("swipe_in") },
        "slide_transition" => Effect::Slide { direction },
        "fade_to_color_transition" => {
            // Stored as 0xAABBGGRR.
            let [r, g, b, _] = (number(s, &["color"], 0.0) as u64 as u32).to_le_bytes();
            Effect::FadeToColor { color: [r, g, b], point_pct: number(s, &["switch_point"], 50.0).clamp(0.0, 100.0) as u8 }
        }
        "wipe_transition" => {
            // OBS uses a picture per pattern; the closest of Live's shapes is taken.
            let image = text(s, "luma_image");
            let has = |part: &str| image.contains(part);
            let shape = if has("clock") {
                Shape::Clock
            } else if has("circle") || has("iris") {
                Shape::Circle
            } else if has("blind") {
                Shape::Blinds
            } else if has("diagonal") || has("topleft") || has("topright") {
                Shape::Diagonal
            } else if has("linear-v") || has("vertical") {
                Shape::Vertical
            } else {
                Shape::Horizontal
            };
            let softness_pct = (number(s, &["luma_softness"], 0.03) * 100.0).clamp(0.0, 100.0) as u8;
            Effect::LumaWipe { shape, softness_pct, invert: flag("luma_invert") }
        }
        "obs_stinger_transition" => {
            let point = number(s, &["transition_point"], 0.0).max(0.0);
            // A frame number is read as a frame of a 60 fps video.
            let point_ms = if number(s, &["tp_type"], 0.0) == 1.0 { point * 1000.0 / 60.0 } else { point };
            Effect::Stinger { path: text(s, "path").to_string(), point_ms: point_ms.min(20_000.0) as u32 }
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
      "current_program_scene": "Game", "transition_duration": 400, "current_transition": "Stinger",
      "scene_order": [{"name": "Game"}, {"name": "Chat part"}],
      "modules": {"downstream_keyers": [{"name": "Alerts", "scene": "Chat part"}], "scripts-tool": [{"path": "C:/x/advanced-countdown.lua", "settings": {"source": "Clock", "hour": 23, "minutes": 10, "format": "%mm:%ss", "stop_text": "00:00", "next_scene": "Chat part"}}]},
      "sources": [
        {"name": "Game", "uuid": "a", "id": "scene", "settings": {"items": [
          {"source_uuid": "w", "pos": {"x": 10, "y": 20}, "scale": {"x": 0.5, "y": 0.5}, "crop_left": 4, "align": 5},
          {"source_uuid": "b", "visible": false},
          {"source_uuid": "x"}, {"source_uuid": "t"}, {"source_uuid": "k"}]}},
        {"name": "Chat part", "uuid": "b", "id": "scene", "settings": {"items": [{"source_uuid": "c"}]}},
        {"name": "Val", "uuid": "w", "id": "window_capture", "settings": {"window": "A#3AB:Cls:game.exe"}},
        {"name": "Bg", "uuid": "c", "id": "color_source_v3", "settings": {"color": 4280557342}},
        {"name": "Alerts", "uuid": "x", "id": "browser_source", "settings": {"url": "https://example.invalid/secret-token", "width": 1920, "height": 600, "css": "body{}"}},
        {"name": "Web chat", "uuid": "t", "id": "browser_source", "settings": {"width": 400, "height": 900, "url": ""}},
        {"name": "Clock", "uuid": "k", "id": "text_gdiplus", "settings": {"text": "00:00", "font": {"face": "Arial", "style": "ExtraBold", "size": 256, "flags": 1}}},
        {"name": "Mic", "uuid": "m", "id": "wasapi_input_capture", "filters": [{"id": "compressor_filter"}]}
      ]}"#;

    #[test]
    fn imports_scenes_nesting_and_transforms() {
        let mut s = Studio::default();
        let r = import_obs(&mut s, SAMPLE).unwrap();
        assert_eq!((r.scenes, r.items), (2, 5));
        assert!(s.collection.sources.values().any(|x| matches!(&x.kind, SourceKind::Browser { width: 1920, height: 600, css, .. } if css == "body{}")));
        assert_eq!(s.overlay_scene, s.collection.scenes.iter().find(|x| x.name == "Chat part").map(|x| x.id));
        let clock = s.collection.sources.values().find_map(|x| x.kind.text_style().filter(|_| x.name == "Clock")).unwrap();
        assert_eq!((clock.font.as_str(), clock.weight, clock.size), ("Arial", 800, 256));
        let count = s.collection.sources.values().find_map(|x| match &x.kind { SourceKind::Countdown(c) => Some(c), _ => None }).unwrap();
        assert_eq!((count.until, count.format.as_str(), count.end_text.as_str()), (Some((23, 10)), "%mm:%ss", "00:00"));
        assert_eq!(count.next_scene, s.collection.scenes.iter().find(|x| x.name == "Chat part").map(|x| x.id));
        assert_eq!(s.collection.scenes.len(), 2);
        assert_eq!(s.active().name, "Game");
        // Audio sources sit at the bottom of the scene; what is drawn follows in OBS's order.
        let drawn: Vec<_> = s.active().items.iter().filter(|i| !s.collection.sources[&i.source].kind.is_audio()).collect();
        let first = drawn[0];
        assert_eq!((first.transform.x, first.transform.scale_x, first.transform.crop.left), (10.0, 0.5, 4));
        assert!(first.transform.native_scale);
        assert_eq!(s.collection.sources[&first.source].kind, SourceKind::WindowCapture { title: "A:B".into(), class: "Cls".into(), exe: "game.exe".into(), audio: false });
        assert!(matches!(s.collection.sources[&drawn[1].source].kind, SourceKind::NestedScene { .. }));
        assert!(!drawn[1].visible);
        assert!(s.collection.sources.values().any(|x| x.kind == SourceKind::Color { rgba: vec![0x1e, 0x1f, 0x24, 0xff] }));
        let compressed = |x: &live_scene::Source| x.filters.iter().any(|f| matches!(f.kind, live_scene::FilterKind::Compressor { .. }));
        assert!(s.collection.sources.values().any(compressed) && s.transition.duration_ms == 400);
        assert!(r.notes.iter().any(|n| n.contains("Web chat")) && !r.notes.iter().any(|n| n.contains("secret-token")));
    }

    #[test]
    fn rejects_other_files() {
        assert!(import_obs(&mut Studio::default(), "{}").is_err());
        assert!(import_obs(&mut Studio::default(), "nope").is_err());
    }

    /// Manual check against a real collection: set `LIVE_OBS_FILE`. Nothing is saved.
    #[test]
    #[ignore]
    fn real_collection() {
        let json = std::fs::read_to_string(std::env::var("LIVE_OBS_FILE").unwrap()).unwrap();
        let mut s = Studio::default();
        let r = import_obs(&mut s, &json).unwrap();
        println!("{} scenes, {} items, active {}", r.scenes, r.items, s.active().name);
        println!("filters {:?}", s.collection.sources.values().flat_map(|x| &x.filters).collect::<Vec<_>>());
        r.notes.iter().for_each(|n| println!("- {n}"));
    }
}
