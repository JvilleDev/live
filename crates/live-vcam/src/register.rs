//! Making the DLL a camera for the current user (no administrator needed), and undoing it.

use crate::{DLL, NAME, filter::CLSID};
use std::{
    hash::{DefaultHasher, Hasher},
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        Media::MediaFoundation::CLSID_VideoInputDeviceCategory,
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW},
    },
    core::{GUID, HSTRING},
};

fn braced(guid: &GUID) -> String {
    format!("{{{guid:?}}}")
}

fn class_key() -> String {
    format!(r"Software\Classes\CLSID\{}", braced(&CLSID))
}

fn camera_key() -> String {
    format!(r"Software\Classes\CLSID\{}\Instance\{}", braced(&CLSID_VideoInputDeviceCategory), braced(&CLSID))
}

/// Where the registered copy lives: apps keep the DLL they loaded open, so it is never the one in
/// the install folder, which an update has to replace.
fn folder() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("no local app data folder")?;
    Ok(PathBuf::from(local).join("Live").join("vcam"))
}

fn set(key: &str, name: &str, value: &str) -> Result<(), String> {
    let data: Vec<u16> = value.encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated strings, and `data` is `len * 2` bytes long.
    let status = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(data.as_ptr().cast()), (data.len() * 2) as u32)
    };
    if status != ERROR_SUCCESS {
        return Err(format!("could not write the camera to the registry ({})", status.0));
    }
    Ok(())
}

/// Register the filter found at `dll`, so that apps list the camera from now on.
pub fn register(dll: &Path) -> Result<(), String> {
    let bytes = std::fs::read(dll).map_err(|e| format!("{DLL}: {e}"))?;
    let mut hash = DefaultHasher::new();
    hash.write(&bytes);
    let folder = folder()?;
    std::fs::create_dir_all(&folder).map_err(|e| format!("camera folder: {e}"))?;
    let copy = folder.join(format!("live_vcam-{:016x}.dll", hash.finish()));
    if std::fs::read(&copy).ok().as_deref() != Some(&bytes[..]) {
        std::fs::write(&copy, &bytes).map_err(|e| format!("camera file: {e}"))?;
    }
    let server = format!(r"{}\InprocServer32", class_key());
    set(&class_key(), "", NAME)?;
    set(&server, "", &copy.display().to_string())?;
    set(&server, "ThreadingModel", "Both")?;
    set(&camera_key(), "FriendlyName", NAME)?;
    set(&camera_key(), "CLSID", &braced(&CLSID))?;
    // Older copies, except those an app still has open.
    for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        if entry.path() != copy {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Remove the camera from the list, for the uninstaller.
pub fn unregister() -> Result<(), String> {
    for key in [camera_key(), class_key()] {
        // SAFETY: a NUL-terminated key name under HKCU.
        let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            return Err(format!("could not remove the camera from the registry ({})", status.0));
        }
    }
    if let Ok(folder) = folder() {
        let _ = std::fs::remove_dir_all(folder);
    }
    Ok(())
}
