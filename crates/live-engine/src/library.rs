//! Scene collections and profiles, as in OBS. A collection holds scenes, sources, transition,
//! microphone filters and the overlay scene; a profile holds output settings, the recording folder
//! and the stream key. `studio.json` holds the ones in use; the others wait in `scenes/` and
//! `profiles/` and are swapped in when chosen.

use crate::{
    secrets,
    studio::{MicFilters, Studio, Transition, config_dir},
    transitions::Custom,
};
use live_core::VideoOutputConfig;
use live_scene::{SceneCollection, SceneId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::PathBuf;

pub const DEFAULT_NAME: &str = "Default";

#[derive(Serialize, Deserialize)]
struct CollectionFile {
    collection: SceneCollection,
    active_scene: SceneId,
    #[serde(default)]
    overlay_scene: Option<SceneId>,
    #[serde(default)]
    transition: Transition,
    #[serde(default)]
    custom_transitions: Vec<Custom>,
    #[serde(default)]
    custom_in_use: Option<String>,
    #[serde(default)]
    mic_filters: MicFilters,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct ProfileFile {
    video: VideoOutputConfig,
    record_dir: String,
}

#[derive(Clone, Copy)]
enum Shelf {
    Collections,
    Profiles,
}

impl Shelf {
    fn dir(self) -> Result<PathBuf, String> {
        let folder = match self {
            Self::Collections => "scenes",
            Self::Profiles => "profiles",
        };
        Ok(config_dir().ok_or("no configuration directory")?.join(folder))
    }

    fn file(self, name: &str) -> Result<PathBuf, String> {
        check_name(name)?;
        Ok(self.dir()?.join(format!("{name}.json")))
    }

    /// Stored names plus the one in use, sorted.
    fn names(self, current: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .dir()
            .ok()
            .and_then(|d| std::fs::read_dir(d).ok())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .filter_map(|p| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
            .filter(|n| !same(n, current))
            .collect();
        out.push(current.to_string());
        out.sort_by_key(|n| n.to_lowercase());
        out
    }

    fn write<T: Serialize>(self, name: &str, value: &T) -> Result<(), String> {
        let path = self.file(name)?;
        std::fs::create_dir_all(self.dir()?).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    fn read<T: DeserializeOwned>(self, name: &str) -> Result<T, String> {
        let bytes = std::fs::read(self.file(name)?).map_err(|_| format!("\"{name}\" was not found"))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("\"{name}\" cannot be read: {e}"))
    }

    fn delete(self, name: &str) {
        if let Ok(p) = self.file(name) {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Names are file names, compared like Windows does.
fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn check_name(name: &str) -> Result<(), String> {
    let device = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (device.len() == 4 && (device.starts_with("COM") || device.starts_with("LPT")) && device.ends_with(|c: char| c.is_ascii_digit()));
    let bad = |c: char| c.is_control() || "\\/:*?\"<>|".contains(c);
    if name.is_empty() || name.chars().count() > 64 || name != name.trim() || name.starts_with('.') || name.ends_with('.') || name.chars().any(bad) || reserved {
        return Err("use up to 64 characters, without \\ / : * ? \" < > |".into());
    }
    Ok(())
}

/// A valid name not yet taken, as close to `wanted` as possible.
fn free_name(wanted: &str, taken: &[String]) -> String {
    let clean: String = wanted.chars().filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c)).take(56).collect();
    let clean = clean.trim().trim_matches('.').trim();
    let base = if check_name(clean).is_ok() { clean } else { "Imported" };
    std::iter::once(base.to_string())
        .chain((2..).map(|i| format!("{base} {i}")))
        .find(|n| !taken.iter().any(|t| same(t, n)))
        .unwrap_or_else(|| base.to_string())
}

fn new_name(name: &str, taken: &[String]) -> Result<String, String> {
    let name = name.trim();
    check_name(name)?;
    if taken.iter().any(|t| same(t, name)) {
        return Err(format!("\"{name}\" already exists"));
    }
    Ok(name.to_string())
}

impl Studio {
    pub fn collections(&self) -> Vec<String> {
        Shelf::Collections.names(&self.collection.name)
    }

    pub fn profiles(&self) -> Vec<String> {
        Shelf::Profiles.names(&self.profile)
    }

    /// Nothing has been put in the collection in use.
    pub(crate) fn collection_is_untouched(&self) -> bool {
        self.collection.sources.is_empty() && self.collection.groups.is_empty() && self.collection.scenes.len() == 1 && self.collection.scenes[0].items.is_empty()
    }

    fn stash_collection(&self) -> Result<(), String> {
        let file = CollectionFile {
            collection: self.collection.clone(),
            active_scene: self.active_scene,
            overlay_scene: self.overlay_scene,
            transition: self.transition,
            custom_transitions: self.custom_transitions.clone(),
            custom_in_use: self.custom_in_use.clone(),
            mic_filters: self.mic_filters,
        };
        Shelf::Collections.write(&self.collection.name, &file)
    }

    fn take_collection(&mut self, from: Studio) {
        self.collection = from.collection;
        self.active_scene = from.active_scene;
        self.overlay_scene = from.overlay_scene;
        self.transition = from.transition;
        self.custom_transitions = from.custom_transitions;
        self.custom_in_use = from.custom_in_use;
        self.mic_filters = from.mic_filters;
    }

    fn load_collection(&mut self, name: &str) -> Result<(), String> {
        let file: CollectionFile = Shelf::Collections.read(name)?;
        if file.collection.format_version != live_scene::COLLECTION_FORMAT_VERSION || !file.collection.scenes.iter().any(|s| s.id == file.active_scene) {
            return Err(format!("\"{name}\" is damaged or from another version"));
        }
        self.collection = file.collection;
        self.collection.name = name.to_string();
        self.active_scene = file.active_scene;
        self.overlay_scene = file.overlay_scene;
        self.transition = file.transition;
        self.custom_transitions = file.custom_transitions;
        self.custom_in_use = file.custom_in_use;
        self.mic_filters = file.mic_filters;
        self.migrate_mic_filters();
        Ok(())
    }

    pub fn switch_collection(&mut self, name: &str) -> Result<(), String> {
        if same(name, &self.collection.name) {
            return Ok(());
        }
        let mut next = self.clone();
        next.load_collection(name)?;
        self.stash_collection()?;
        *self = next;
        Ok(())
    }

    /// Put a new collection in use under a free name close to `wanted`. An untouched "Default"
    /// is discarded instead of kept.
    pub(crate) fn adopt_collection(&mut self, from: Studio, wanted: &str) -> Result<String, String> {
        let discard = same(&self.collection.name, DEFAULT_NAME) && self.collection_is_untouched();
        let mut taken = self.collections();
        if discard {
            taken.retain(|n| !same(n, &self.collection.name));
            Shelf::Collections.delete(&self.collection.name);
        } else {
            self.stash_collection()?;
        }
        let name = free_name(wanted, &taken);
        self.take_collection(from);
        self.collection.name = name.clone();
        self.stash_collection()?;
        Ok(name)
    }

    pub fn new_collection(&mut self, name: &str) -> Result<(), String> {
        let name = new_name(name, &self.collections())?;
        self.stash_collection()?;
        self.take_collection(Studio::default());
        self.collection.name = name;
        self.stash_collection()
    }

    pub fn duplicate_collection(&mut self, name: &str) -> Result<(), String> {
        let name = new_name(name, &self.collections())?;
        self.stash_collection()?;
        self.collection.name = name;
        self.stash_collection()
    }

    pub fn rename_collection(&mut self, name: &str) -> Result<(), String> {
        let name = new_name(name, &self.collections())?;
        let old = std::mem::replace(&mut self.collection.name, name);
        Shelf::Collections.delete(&old);
        self.stash_collection()
    }

    pub fn remove_collection(&mut self, name: &str) -> Result<(), String> {
        let others: Vec<String> = self.collections().into_iter().filter(|n| !same(n, name)).collect();
        let Some(next) = others.first() else { return Err("the only scene collection cannot be removed".into()) };
        if same(name, &self.collection.name) {
            self.load_collection(next)?;
        }
        Shelf::Collections.delete(name);
        Ok(())
    }

    fn stash_profile(&self) -> Result<(), String> {
        Shelf::Profiles.write(&self.profile, &ProfileFile { video: self.video.clone(), record_dir: self.record_dir.clone() })
    }

    fn load_profile(&mut self, name: &str) -> Result<(), String> {
        let file: ProfileFile = Shelf::Profiles.read(name)?;
        self.video = file.video;
        self.record_dir = file.record_dir;
        self.profile = name.to_string();
        Ok(())
    }

    pub fn switch_profile(&mut self, name: &str) -> Result<(), String> {
        if same(name, &self.profile) {
            return Ok(());
        }
        let mut next = self.clone();
        next.load_profile(name)?;
        self.stash_profile()?;
        *self = next;
        Ok(())
    }

    /// Put a new profile in use under a free name close to `wanted`.
    pub(crate) fn adopt_profile(&mut self, video: VideoOutputConfig, record_dir: String, wanted: &str) -> Result<String, String> {
        let name = free_name(wanted, &self.profiles());
        self.stash_profile()?;
        (self.video, self.record_dir, self.profile) = (video, record_dir, name.clone());
        self.stash_profile()?;
        Ok(name)
    }

    /// A new profile with default output settings and no stream key.
    pub fn new_profile(&mut self, name: &str) -> Result<(), String> {
        let name = new_name(name, &self.profiles())?;
        self.stash_profile()?;
        (self.video, self.record_dir, self.profile) = (VideoOutputConfig::default(), String::new(), name);
        self.stash_profile()
    }

    pub fn duplicate_profile(&mut self, name: &str) -> Result<(), String> {
        let name = new_name(name, &self.profiles())?;
        self.stash_profile()?;
        secrets::copy_stream_key(&self.profile, &name)?;
        self.profile = name;
        self.stash_profile()
    }

    pub fn rename_profile(&mut self, name: &str) -> Result<(), String> {
        let name = new_name(name, &self.profiles())?;
        secrets::copy_stream_key(&self.profile, &name)?;
        secrets::delete_stream_key(&self.profile);
        let old = std::mem::replace(&mut self.profile, name);
        Shelf::Profiles.delete(&old);
        self.stash_profile()
    }

    pub fn remove_profile(&mut self, name: &str) -> Result<(), String> {
        let others: Vec<String> = self.profiles().into_iter().filter(|n| !same(n, name)).collect();
        let Some(next) = others.first() else { return Err("the only profile cannot be removed".into()) };
        if same(name, &self.profile) {
            self.load_profile(next)?;
        }
        Shelf::Profiles.delete(name);
        secrets::delete_stream_key(name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(check_name("Jvillepb · 1").is_ok() && check_name("El_Equipo_de_Triunfo").is_ok());
        for bad in ["", " a", "a/b", "..", "x.", "CON", "com1.txt", "a:b"] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        let taken = vec!["Main".to_string(), "main 2".to_string()];
        assert_eq!(free_name("Main", &taken), "Main 3");
        assert_eq!(free_name("a/b?", &taken), "ab");
        assert_eq!(free_name("///", &taken), "Imported");
    }
}
