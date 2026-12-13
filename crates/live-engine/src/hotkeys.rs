//! System-wide shortcuts, registered with `RegisterHotKey` (no keyboard hook), so they work while a
//! game has focus. A registered combination is taken away from every other program.

use crate::{Command, Engine, StreamState};
use std::{sync::Arc, time::Duration};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey},
    WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
};

pub const RECORD: &str = "record";
pub const STREAM: &str = "stream";

/// "Ctrl+Alt+1" as modifier flags and a virtual key. Keys that games and typing use need a
/// modifier; function keys do not.
pub fn parse(combo: &str) -> Result<(u32, u32), String> {
    let mut modifiers = 0;
    let mut key = None;
    for part in combo.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" => modifiers |= MOD_CONTROL.0,
            "alt" => modifiers |= MOD_ALT.0,
            "shift" => modifiers |= MOD_SHIFT.0,
            "win" => modifiers |= MOD_WIN.0,
            other => key = Some(virtual_key(other).ok_or_else(|| format!("the key \"{other}\" cannot be used"))?),
        }
    }
    let key = key.ok_or("press a key, not only Ctrl, Alt or Shift")?;
    let function_key = (0x70..=0x87).contains(&key);
    if !function_key && modifiers & (MOD_CONTROL.0 | MOD_ALT.0 | MOD_WIN.0) == 0 {
        return Err("add Ctrl or Alt, or use a function key: the combination is taken from games too".into());
    }
    Ok((modifiers, key))
}

fn virtual_key(name: &str) -> Option<u32> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return c.is_ascii_alphanumeric().then(|| c.to_ascii_uppercase() as u32);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then(|| 0x70 + n - 1);
    }
    Some(match name {
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "insert" => 0x2D,
        "delete" => 0x2E,
        _ => return None,
    })
}

fn act(engine: &Arc<Engine>, action: &str) {
    let snap = engine.snapshot();
    match action {
        RECORD => engine.send(if snap.recording.is_some() { Command::StopRecording } else { Command::StartRecording }),
        STREAM if matches!(snap.stream, StreamState::Idle | StreamState::Error(_)) => {
            // Asking Twitch for its key may wait on the network.
            let engine = engine.clone();
            std::thread::spawn(move || match engine.stream_targets() {
                Ok(targets) => engine.send(Command::StartStream { targets }),
                Err(e) => tracing::warn!("hotkey could not start the stream: {e}"),
            });
        }
        STREAM => engine.send(Command::StopStream),
        _ => {
            let result = match action.split_once(':') {
                Some(("scene", id)) => match id.parse() {
                    Ok(id) => engine.edit(|s| s.cut_to(id)),
                    Err(_) => return,
                },
                Some(("mute", channel)) => engine.edit(|s| {
                    let muted = s.audio.level(channel).muted;
                    s.set_level(channel, None, Some(!muted))
                }),
                _ => return,
            };
            if let Err(e) = result {
                tracing::warn!("hotkey failed: {e}");
            }
        }
    }
}

/// Keep the shortcuts of the document registered for as long as the engine lives.
pub fn start(engine: &Arc<Engine>) {
    let weak = Arc::downgrade(engine);
    let spawned = std::thread::Builder::new().name("live-hotkeys".into()).spawn(move || {
        let mut wanted = std::collections::BTreeMap::new();
        let mut registered: Vec<String> = Vec::new();
        loop {
            std::thread::sleep(Duration::from_millis(30));
            let Some(engine) = weak.upgrade() else { break };
            let now = engine.studio().hotkeys;
            if now != wanted {
                wanted = now;
                // SAFETY: ids belong to this thread, which also reads the messages.
                unsafe {
                    for id in 0..registered.len() {
                        let _ = UnregisterHotKey(None, id as i32 + 1);
                    }
                }
                registered.clear();
                let mut failed = Vec::new();
                for (action, combo) in &wanted {
                    let id = registered.len() as i32 + 1;
                    let ok = parse(combo).is_ok_and(|(modifiers, key)| {
                        // SAFETY: as above.
                        unsafe { RegisterHotKey(None, id, HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT, key).is_ok() }
                    });
                    if ok {
                        registered.push(action.clone());
                    } else {
                        failed.push(combo.clone());
                    }
                }
                engine.set_hotkey_failures(failed);
            }
            let mut message = MSG::default();
            // SAFETY: reads this thread's own message queue into a local.
            while unsafe { PeekMessageW(&mut message, None, WM_HOTKEY, WM_HOTKEY, PM_REMOVE) }.as_bool() {
                if let Some(action) = (message.wParam.0).checked_sub(1).and_then(|i| registered.get(i)) {
                    act(&engine, action);
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("hotkeys not started: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_combinations() {
        assert_eq!(parse("Ctrl+Alt+1").unwrap(), (MOD_CONTROL.0 | MOD_ALT.0, 0x31));
        assert_eq!(parse("f13").unwrap(), (0, 0x7C));
        assert!(parse("w").is_err() && parse("shift+w").is_err() && parse("ctrl").is_err() && parse("ctrl+tab").is_err());
    }
}
