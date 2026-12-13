//! Persistent stream-key store. The key is encrypted with Windows DPAPI (current user scope), so
//! the file is useless to any other user or machine. It is never logged or shown after saving.

use std::path::PathBuf;
use windows::Win32::{
    Foundation::{HLOCAL, LocalFree},
    Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData},
};

/// One key per profile; the default profile keeps the original file.
fn path(profile: &str) -> Option<PathBuf> {
    let dir = crate::studio::config_dir()?;
    Some(if profile == crate::library::DEFAULT_NAME { dir.join("twitch.key") } else { dir.join("profiles").join(format!("{profile}.key")) })
}

fn blob(d: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: d.len() as u32, pbData: d.as_ptr() as *mut u8 }
}

fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    // SAFETY: DPAPI allocated `out` with LocalAlloc; we copy it and free it exactly once.
    unsafe {
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        v
    }
}

pub fn has_stream_key(profile: &str) -> bool {
    path(profile).is_some_and(|p| p.exists())
}

pub(crate) fn copy_stream_key(from: &str, to: &str) -> Result<(), String> {
    let (Some(from), Some(to)) = (path(from), path(to)) else { return Ok(()) };
    if !from.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(to.parent().ok_or("bad path")?).map_err(|e| e.to_string())?;
    std::fs::copy(from, to).map(|_| ()).map_err(|e| e.to_string())
}

fn write_protected(path: PathBuf, secret: &str) -> Result<(), String> {
    let input = blob(secret.as_bytes());
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input points at `secret` for the call; out is a valid out-param.
    unsafe { CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.map_err(|e| e.to_string())?;
    let enc = take(out);
    std::fs::create_dir_all(path.parent().ok_or("bad path")?).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, enc).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn read_protected(path: PathBuf) -> Option<String> {
    let enc = std::fs::read(path).ok()?;
    let input = blob(&enc);
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as above.
    unsafe { CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) }.ok()?;
    String::from_utf8(take(out)).ok()
}

/// Keep another secret of the app (the network access key) encrypted the same way.
pub fn save_protected(path: &std::path::Path, secret: &str) -> Result<(), String> {
    write_protected(path.to_path_buf(), secret)
}

pub fn load_protected(path: &std::path::Path) -> Option<String> {
    read_protected(path.to_path_buf())
}

pub fn save_stream_key(profile: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("empty key".into());
    }
    write_protected(path(profile).ok_or("no configuration directory")?, key)
}

pub fn load_stream_key(profile: &str) -> Option<String> {
    read_protected(path(profile)?)
}

fn destination_path(id: uuid::Uuid) -> Option<PathBuf> {
    Some(crate::studio::config_dir()?.join("destinations").join(format!("{id}.key")))
}

/// The stream key of a destination added by the user, encrypted the same way.
pub fn save_destination_key(id: uuid::Uuid, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("empty key".into());
    }
    write_protected(destination_path(id).ok_or("no configuration directory")?, key)
}

pub fn load_destination_key(id: uuid::Uuid) -> Option<String> {
    read_protected(destination_path(id)?)
}

pub fn has_destination_key(id: uuid::Uuid) -> bool {
    destination_path(id).is_some_and(|p| p.exists())
}

pub fn delete_destination_key(id: uuid::Uuid) {
    if let Some(p) = destination_path(id) {
        let _ = std::fs::remove_file(p);
    }
}

/// The Twitch sign-in, encrypted the same way as the stream key.
pub(crate) struct SessionStore;

fn session_path() -> Option<PathBuf> {
    Some(crate::studio::config_dir()?.join("twitch.session"))
}

impl live_twitch::TokenStore for SessionStore {
    fn load(&self) -> Option<String> {
        read_protected(session_path()?)
    }

    fn save(&self, value: &str) -> Result<(), String> {
        write_protected(session_path().ok_or("no configuration directory")?, value)
    }

    fn clear(&self) {
        if let Some(p) = session_path() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The user's Discord application and its sign-in, encrypted the same way.
pub(crate) struct DiscordStore;

fn discord_path() -> Option<PathBuf> {
    Some(crate::studio::config_dir()?.join("discord.session"))
}

impl live_discord::Store for DiscordStore {
    fn load(&self) -> Option<String> {
        read_protected(discord_path()?)
    }

    fn save(&self, value: &str) -> Result<(), String> {
        write_protected(discord_path().ok_or("no configuration directory")?, value)
    }

    fn clear(&self) {
        if let Some(p) = discord_path() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// A platform's application and sign-in, encrypted the same way, in a file of that name.
pub(crate) fn load_account(name: &str) -> Option<String> {
    read_protected(crate::studio::config_dir()?.join(name))
}

pub(crate) fn save_account(name: &str, value: &str) -> Result<(), String> {
    write_protected(crate::studio::config_dir().ok_or("no configuration directory")?.join(name), value)
}

pub(crate) fn delete_account(name: &str) {
    if let Some(dir) = crate::studio::config_dir() {
        let _ = std::fs::remove_file(dir.join(name));
    }
}

pub fn delete_stream_key(profile: &str) {
    if let Some(p) = path(profile) {
        let _ = std::fs::remove_file(p);
    }
}

pub const TWITCH_INGEST: &str = "rtmps://ingest.global-contribute.live-video.net:443/app";

/// Full publish URL for Twitch from the saved key (None if no key is stored).
pub fn twitch_url(profile: &str) -> Option<String> {
    load_stream_key(profile).map(|k| format!("{TWITCH_INGEST}/{k}"))
}
