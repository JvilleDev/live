//! What the installed OBS has (scene collections and profiles) and importing it the way OBS does:
//! each import becomes its own collection or profile.

use crate::{
    import::{ImportReport, import_obs},
    secrets,
    studio::Studio,
};
use live_core::VideoOutputConfig;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct ObsEntry {
    pub name: String,
    /// The collection's `.json` file, or the profile's folder.
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct ObsLibrary {
    pub collections: Vec<ObsEntry>,
    pub profiles: Vec<ObsEntry>,
    pub current_collection: String,
    pub current_profile: String,
}

/// `%APPDATA%\obs-studio`, overridable with `LIVE_OBS_DIR`.
fn obs_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("LIVE_OBS_DIR") {
        return Some(d.into());
    }
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("obs-studio"))
}

/// `Section.Key` -> value. OBS writes a byte-order mark and doubles backslashes.
fn ini(text: &str) -> HashMap<String, String> {
    let mut section = "";
    let mut out = HashMap::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if let Some((key, value)) = line.split_once('=') {
            out.insert(format!("{section}.{key}"), value.replace("\\\\", "\\"));
        }
    }
    out
}

fn read_ini(path: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(path).map(|t| ini(&t)).unwrap_or_default()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(std::fs::read_to_string(path).ok()?.trim_start_matches('\u{feff}')).ok()
}

fn collection_name(path: &Path, json: Option<&Value>) -> String {
    json.and_then(|v| v["name"].as_str())
        .map(str::to_string)
        .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .unwrap_or_default()
}

fn profile_name(dir: &Path, ini: &HashMap<String, String>) -> String {
    ini.get("General.Name").cloned().or_else(|| dir.file_name().and_then(|s| s.to_str()).map(str::to_string)).unwrap_or_default()
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

/// Empty if OBS is not installed.
pub fn discover_obs() -> ObsLibrary {
    obs_dir().map(|d| discover_in(&d)).unwrap_or_default()
}

fn discover_in(root: &Path) -> ObsLibrary {
    let mut out = ObsLibrary::default();
    for path in entries(&root.join("basic").join("scenes")) {
        if path.extension().is_some_and(|e| e == "json") {
            out.collections.push(ObsEntry { name: collection_name(&path, read_json(&path).as_ref()), path });
        }
    }
    for path in entries(&root.join("basic").join("profiles")) {
        let config = path.join("basic.ini");
        if config.is_file() {
            out.profiles.push(ObsEntry { name: profile_name(&path, &read_ini(&config)), path });
        }
    }
    out.collections.sort_by_key(|e| e.name.to_lowercase());
    out.profiles.sort_by_key(|e| e.name.to_lowercase());
    // OBS 31 keeps the selection in user.ini; older versions in global.ini.
    for file in ["user.ini", "global.ini"] {
        let ini = read_ini(&root.join(file));
        if out.current_collection.is_empty() {
            out.current_collection = ini.get("Basic.SceneCollection").cloned().unwrap_or_default();
        }
        if out.current_profile.is_empty() {
            out.current_profile = ini.get("Basic.Profile").cloned().unwrap_or_default();
        }
    }
    out
}

/// Output settings of an OBS profile folder. `base` supplies what OBS does not say.
fn profile_settings(dir: &Path, name: &str, base: VideoOutputConfig, report: &mut ImportReport) -> Result<(VideoOutputConfig, String), String> {
    let config = read_ini(&dir.join("basic.ini"));
    if config.is_empty() {
        return Err("this is not an OBS profile folder (no basic.ini)".into());
    }
    let get = |k: &str| config.get(k).map(String::as_str).unwrap_or("");
    let number = |k: &str| get(k).parse::<f64>().ok();
    let mut video = base;
    let size = |w: &str, h: &str, to: (&mut u32, &mut u32)| {
        if let (Some(w), Some(h)) = (number(w), number(h)) {
            if (320.0..=3840.0).contains(&w) && (180.0..=2160.0).contains(&h) {
                (*to.0, *to.1) = (w as u32 & !1, h as u32 & !1);
            }
        }
    };
    size("Video.BaseCX", "Video.BaseCY", (&mut video.canvas_width, &mut video.canvas_height));
    size("Video.OutputCX", "Video.OutputCY", (&mut video.output_width, &mut video.output_height));
    let fps = match get("Video.FPSType") {
        "1" => number("Video.FPSInt"),
        "2" => number("Video.FPSNum").zip(number("Video.FPSDen")).map(|(n, d)| n / d.max(1.0)),
        _ => get("Video.FPSCommon").split_whitespace().next().and_then(|v| v.parse().ok()),
    };
    if let Some(fps) = fps {
        video.fps = if fps > 45.0 { 60 } else { 30 };
        if (fps - video.fps as f64).abs() > 0.5 {
            report.note(format!("\"{name}\": {fps} fps is not available, {} is used", video.fps));
        }
    }
    let advanced = get("Output.Mode") == "Advanced";
    let (bitrate, encoder, folder) = if advanced {
        let bitrate = read_json(&dir.join("streamEncoder.json")).and_then(|v| v["bitrate"].as_f64());
        (bitrate, get("AdvOut.Encoder"), get("AdvOut.RecFilePath"))
    } else {
        (number("SimpleOutput.VBitrate"), get("SimpleOutput.StreamEncoder"), get("SimpleOutput.FilePath"))
    };
    match bitrate {
        Some(k) => video.bitrate_kbps = (k as u32).clamp(500, 20_000),
        None => report.note(format!("\"{name}\": no bitrate was set in OBS, {} kbps is used", video.bitrate_kbps)),
    }
    if !encoder.is_empty() && !encoder.to_ascii_lowercase().contains("nvenc") {
        report.note(format!("\"{name}\": OBS used the {encoder} encoder; choose Live's encoder in Settings > Output"));
    }
    Ok((video, folder.to_string()))
}

/// The Twitch stream key of an OBS profile, if it has one. Never logged.
fn stream_key(dir: &Path, name: &str, report: &mut ImportReport) -> Option<String> {
    let service = read_json(&dir.join("service.json"))?;
    let settings = &service["settings"];
    let key = settings["key"].as_str().filter(|k| !k.trim().is_empty())?;
    if settings["service"].as_str().is_some_and(|s| !s.eq_ignore_ascii_case("Twitch")) || service["type"] != "rtmp_common" {
        report.note(format!("\"{name}\": only Twitch is supported, its stream key was not imported"));
        return None;
    }
    Some(key.to_string())
}

impl Studio {
    /// Import an OBS scene collection file as a new collection and switch to it.
    pub fn import_collection(&mut self, path: &Path) -> Result<ImportReport, String> {
        let json = std::fs::read_to_string(path).map_err(|e| format!("could not read the file: {e}"))?;
        let mut fresh = Studio::default();
        let mut report = import_obs(&mut fresh, &json)?;
        let value: Option<Value> = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok();
        let name = self.adopt_collection(fresh, &collection_name(path, value.as_ref()))?;
        report.notes.insert(0, format!("Scene collection \"{name}\": {} scenes, {} items", report.scenes, report.items));
        Ok(report)
    }

    /// Import an OBS profile folder as a new profile and switch to it.
    pub fn import_profile(&mut self, dir: &Path) -> Result<ImportReport, String> {
        let mut report = ImportReport::default();
        let wanted = profile_name(dir, &read_ini(&dir.join("basic.ini")));
        let (video, folder) = profile_settings(dir, &wanted, VideoOutputConfig::default(), &mut report)?;
        let key = stream_key(dir, &wanted, &mut report);
        let summary = format!("{}\u{00d7}{} @ {} fps, {} kbps", video.output_width, video.output_height, video.fps, video.bitrate_kbps);
        let name = self.adopt_profile(video, folder, &wanted)?;
        let keyed = match key {
            Some(k) => match secrets::save_stream_key(&name, &k) {
                Ok(()) => ", stream key saved (encrypted)",
                Err(_) => ", the stream key could not be saved",
            },
            None => "",
        };
        report.notes.insert(0, format!("Profile \"{name}\": {summary}{keyed}"));
        Ok(report)
    }

    /// Everything OBS has that Live does not have yet, ending on the pair OBS had selected.
    pub fn import_all(&mut self, library: &ObsLibrary) -> Result<ImportReport, String> {
        if library.collections.is_empty() && library.profiles.is_empty() {
            return Err("no OBS collections or profiles were found".into());
        }
        let mut total = ImportReport::default();
        let mut add = |r: Result<ImportReport, String>, name: &str| match r {
            Ok(r) => {
                total.scenes += r.scenes;
                total.items += r.items;
                total.notes.extend(r.notes);
            }
            Err(e) => total.notes.push(format!("\"{name}\": {e}")),
        };
        let has = |list: &[String], name: &str| list.iter().any(|n| n.eq_ignore_ascii_case(name));
        for e in &library.collections {
            if has(&self.collections(), &e.name) {
                add(Ok(ImportReport { notes: vec![format!("\"{}\" is already in Live, left as it is", e.name)], ..Default::default() }), &e.name);
            } else {
                add(self.import_collection(&e.path), &e.name);
            }
        }
        for e in &library.profiles {
            if has(&self.profiles(), &e.name) {
                add(Ok(ImportReport { notes: vec![format!("\"{}\" is already in Live, left as it is", e.name)], ..Default::default() }), &e.name);
            } else {
                add(self.import_profile(&e.path), &e.name);
            }
        }
        if has(&self.collections(), &library.current_collection) {
            self.switch_collection(&library.current_collection)?;
        }
        if has(&self.profiles(), &library.current_profile) {
            self.switch_profile(&library.current_profile)?;
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up OBS folder.
    fn fake_obs(root: &Path) {
        let scenes = root.join("basic").join("scenes");
        std::fs::create_dir_all(&scenes).unwrap();
        let collection = |name: &str| format!(r#"{{"name":"{name}","current_program_scene":"A","scene_order":[{{"name":"A"}}],"sources":[{{"name":"A","uuid":"a","id":"scene","settings":{{"items":[]}}}}]}}"#);
        std::fs::write(scenes.join("Main.json"), collection("Main")).unwrap();
        std::fs::write(scenes.join("Other_one.json"), collection("Other one")).unwrap();
        std::fs::write(scenes.join("Main.json.bak"), "x").unwrap();
        let profile = root.join("basic").join("profiles").join("Adv");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("basic.ini"), "\u{feff}[General]\nName=Adv 30\n[Output]\nMode=Advanced\n[AdvOut]\nEncoder=obs_x264\nRecFilePath=C:\\\\Rec\n[Video]\nBaseCX=1920\nBaseCY=1080\nOutputCX=1280\nOutputCY=720\nFPSType=0\nFPSCommon=30\n").unwrap();
        std::fs::write(profile.join("streamEncoder.json"), r#"{"bitrate":4500}"#).unwrap();
        std::fs::write(root.join("user.ini"), "[Basic]\nSceneCollection=Main\nProfile=Adv 30\n").unwrap();
    }

    #[test]
    fn finds_and_reads_an_obs_folder() {
        let root = std::env::temp_dir().join(format!("live-obs-test-{}", std::process::id()));
        fake_obs(&root);
        let library = discover_in(&root);
        assert_eq!(library.collections.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Main", "Other one"]);
        assert_eq!((library.profiles[0].name.as_str(), library.current_collection.as_str(), library.current_profile.as_str()), ("Adv 30", "Main", "Adv 30"));
        let mut report = ImportReport::default();
        let (video, folder) = profile_settings(&library.profiles[0].path, "Adv 30", VideoOutputConfig::default(), &mut report).unwrap();
        assert_eq!((video.output_width, video.output_height, video.fps, video.bitrate_kbps, folder.as_str()), (1280, 720, 30, 4500, "C:\\Rec"));
        assert!(report.notes.iter().any(|n| n.contains("x264")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn only_a_twitch_key_is_taken() {
        let dir = std::env::temp_dir().join(format!("live-obs-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut report = ImportReport::default();
        let mut with = |json: &str| {
            std::fs::write(dir.join("service.json"), json).unwrap();
            stream_key(&dir, "p", &mut report)
        };
        assert_eq!(with(r#"{"type":"rtmp_common","settings":{"service":"Twitch","key":"fake_key"}}"#).as_deref(), Some("fake_key"));
        assert_eq!(with(r#"{"type":"rtmp_common","settings":{"service":"YouTube","key":"fake_key"}}"#), None);
        assert_eq!(with(r#"{"type":"rtmp_custom","settings":{"key":"fake_key"}}"#), None);
        assert!(!report.notes.iter().any(|n| n.contains("fake_key")));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Everything that writes files, in one test: it redirects the configuration folder, which is
    /// shared by the whole process, so it only runs when asked for.
    #[test]
    #[ignore]
    fn library_round_trip() {
        let root = std::env::temp_dir().join(format!("live-lib-test-{}", std::process::id()));
        fake_obs(&root.join("obs"));
        // SAFETY: run alone (`--ignored library_round_trip`), no other thread reads the environment.
        unsafe { std::env::set_var("LIVE_CONFIG_DIR", root.join("cfg")) };
        let mut s = Studio::default();
        let report = s.import_all(&discover_in(&root.join("obs"))).unwrap();
        // The untouched default collection is replaced; the default profile stays.
        assert_eq!(s.collections(), ["Main", "Other one"], "{:?}", report.notes);
        assert_eq!(s.profiles(), ["Adv 30", "Default"]);
        assert_eq!((s.collection.name.as_str(), s.profile.as_str(), s.video.fps), ("Main", "Adv 30", 30));
        let scenes = s.collection.scenes.len();
        s.add_scene("Extra").unwrap();
        s.switch_collection("Other one").unwrap();
        assert_eq!(s.collection.scenes.len(), scenes);
        s.switch_collection("main").unwrap();
        assert_eq!(s.collection.scenes.len(), scenes + 1);
        s.switch_profile("Default").unwrap();
        assert_eq!(s.video.fps, 60);
        s.duplicate_profile("Copy").unwrap();
        s.rename_profile("Renamed").unwrap();
        assert_eq!(s.profiles(), ["Adv 30", "Default", "Renamed"]);
        s.remove_profile("Renamed").unwrap();
        assert_eq!(s.profile, "Adv 30");
        assert!(s.new_collection("Other one").is_err());
        s.remove_collection("Main").unwrap();
        assert_eq!(s.collections(), ["Other one"]);
        assert!(s.remove_collection("Other one").is_err());
        s.save().unwrap();
        assert_eq!(Studio::load().collection.name, "Other one");
        let _ = std::fs::remove_dir_all(root);
    }
}
