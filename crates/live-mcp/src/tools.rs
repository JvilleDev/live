//! MCP tool definitions and their implementation over the engine's public API.

use live_engine::{Command, CountdownAction, Engine, ItemPatch, MediaAction, MicFilters, PlayState, StreamState, Transition, VideoPatch, scene::{ChatMascot, Countdown, SourceKind, TextStyle}, secrets, twitch::Login};
use serde_json::{Value, json};
use uuid::Uuid;

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({ "name": name, "description": description, "inputSchema": { "type": "object", "properties": properties, "required": required } })
}

pub fn list() -> Vec<Value> {
    let id = |d: &str| json!({ "type": "string", "description": d });
    let num = |d: &str| json!({ "type": "number", "description": d });
    vec![
        tool("get_state", "Scenes and their groups, items, sources, video settings, stream status, audio meters and performance metrics.", json!({}), &[]),
        tool("countdown_control", "Pause/resume, reset or adjust a countdown that is on screen.", json!({ "item_id": id("item id"), "action": { "type": "string", "enum": ["toggle", "reset", "add"] }, "seconds": num("for add; negative removes") }), &["item_id", "action"]),
        tool("set_scene_collection", "Switch to another scene collection (see get_state).", json!({ "name": id("collection name") }), &["name"]),
        tool("set_profile", "Switch to another output profile. Not while streaming or recording, and only if the user enabled agent stream control.", json!({ "name": id("profile name") }), &["name"]),
        tool("set_overlay_scene", "Show a scene on top of every other scene (alerts, global widgets). Omit scene_id to turn it off.", json!({ "scene_id": id("scene id") }), &[]),
        tool("test_alert", "Show a sample alert on the alerts source.", json!({}), &[]),
        tool("set_channel_info", "Change the Twitch title and/or category. Only works if the user enabled agent stream control in the app.", json!({ "title": id("stream title"), "category": id("category name") }), &[]),
        tool("list_fonts", "Installed font families.", json!({}), &[]),
        tool("list_windows", "Open windows that can be captured.", json!({}), &[]),
        tool("screenshot", "PNG of the program output (what viewers would see).", json!({ "max_width": num("160..canvas width, default 960") }), &[]),
        tool("create_scene", "Create a scene.", json!({ "name": id("scene name"), "activate": { "type": "boolean" } }), &["name"]),
        tool("set_active_scene", "Switch the program scene.", json!({ "scene_id": id("scene id") }), &["scene_id"]),
        tool("set_studio_mode", "Studio mode holds scene edits back from the stream until studio_transition. Turning it off keeps the scene on air and sends the edits.", json!({ "enabled": { "type": "boolean" } }), &["enabled"]),
        tool("select_preview_scene", "Studio mode only: choose the scene being edited and previewed, without changing what is on air.", json!({ "scene_id": id("scene id") }), &["scene_id"]),
        tool("studio_transition", "Studio mode only: send the edited scenes to air. The preview scene goes on air and the one that was on air becomes the preview.",json!({}), &[]),
        tool("remove_scene", "Delete a scene and its items.", json!({ "scene_id": id("scene id") }), &["scene_id"]),
        tool(
            "add_source",
            "Create a source and place it on top of a scene (default: active scene). A name that already belongs to a source of that type places that same source instead.Needs by type: window: window_title and/or exe from list_windows (include_audio also mixes the sound of its program); display: display (0-based); image: path; video: path (looping optional); text: text; countdown, text and chat accept font, font_size, bold, color; countdown: seconds; avatar: path (silent image), talking_path; chat: channel; alerts: follow_image, sub_image, bits_image, raid_image, sound, seconds, all optional (needs Twitch connected); chat also takes background (picture while there are no messages); viewers: nothing; discord: nothing (needs Discord connected in Settings); browser: url (width, height, css optional); color: color; scene: source_scene_id; music: files, or path to a folder of them (a playlist with its own mixer channel; give scenes the same name to share it, so it keeps playing across them).",
            json!({
                "type": { "type": "string", "enum": ["window", "display", "image", "video", "text", "countdown", "avatar", "chat", "alerts", "viewers", "discord", "audio_input", "audio_output", "app_audio", "browser", "color", "scene", "music"] },
                "files": { "type": "array", "items": { "type": "string" }, "description": "music: absolute audio file paths, played in order and over again while on air" },
                "follow_image": id("alerts: picture for follows"), "sub_image": id("alerts: picture for subscriptions"), "bits_image": id("alerts: picture for bits"), "raid_image": id("alerts: picture for raids"), "sound": id("alerts: sound file"), "background": id("chat: picture shown while empty"),
                "display": num("0-based display index"), "looping": { "type": "boolean" }, "hide_after": num("chat: seconds a message stays, 0 = always"), "hide_empty": { "type": "boolean", "description": "viewers: fade out while nobody is watching" }, "text": id("text to show"), "font_size": num("8..400"), "font": id("installed font family, see list_fonts"), "bold": { "type": "boolean" },
                "seconds": num("countdown length"), "until": id("count down to this time of day, HH:MM"), "end_text": id("shown at zero"), "next_scene_id": id("scene to switch to at zero"), "talking_path": id("image shown while talking"), "channel": id("Twitch channel"), "source_scene_id": id("scene to embed"),
                "name": id("display name"), "scene_id": id("scene id"),
                "include_audio": { "type": "boolean", "description": "window: also capture the sound of its program" }, "window_title": id("window title"), "exe": id("process name, e.g. chrome.exe"),
                "path": id("absolute image or video path"), "url": id("web page address"), "css": id("extra style for the web page"), "color": id("#RRGGBB[AA]"),
                "x": num("canvas px"), "y": num("canvas px"), "width": num("canvas px"), "height": num("canvas px")
            }),
            &["type"],
        ),
        tool(
            "update_item",
            "Move, resize, crop, show/hide or change opacity of a scene item. Position/size are canvas pixels; crop is source pixels.",
            json!({ "item_id": id("item id"), "x": num("px"), "y": num("px"), "width": num("px"), "height": num("px"), "opacity": num("0..1"), "rotation": num("degrees clockwise"), "visible": { "type": "boolean" }, "locked": { "type": "boolean" }, "fit_to_canvas": { "type": "boolean" }, "crop_left": num("px"), "crop_top": num("px"), "crop_right": num("px"), "crop_bottom": num("px"), "crop_radius": num("rounded corners, source px; 0 is square"), "color": id("#RRGGBB mark for the source in the list, or \"none\"") }),
            &["item_id"],
        ),
        tool("set_chat_mascot", "Put a character beside an on-screen chat, or change it. Each new message gets the next gesture (one frame, with a hop) and it loops the idle sheet after a silence. Sheets are PNGs with a transparent background, frames in reading order. Omitted settings keep their value; an empty reaction removes the character.", json!({ "item_id": id("item id of a chat"), "reaction": id("absolute path of the sheet of gestures; its first frame is the resting pose"), "idle": id("absolute path of the sheet looped after a silence; empty for none"), "idle_after": num("5..3600 seconds without messages, default 60"), "gestures": { "type": "array", "items": { "type": "number" }, "description": "frames of the reaction sheet (from 0) used as gestures, in order; empty: all but the first" }, "bubble": { "type": "boolean", "description": "speech bubble around the messages, its tail at the character" } }), &["item_id"]),
        tool("reorder_item", "Set an item's draw order within its scene (0 = bottom).", json!({ "item_id": id("item id"), "index": num("0-based") }), &["item_id", "index"]),
        tool("remove_item", "Remove an item (and its source if unused).", json!({ "item_id": id("item id") }), &["item_id"]),
        tool("set_audio", "Mute, set linear gain or monitor a mixer channel (see get_state audio). monitor plays the channel on the user's own output (headphones) without changing the stream or recording; mute and gain apply to it too.", json!({ "channel": id("mixer channel name"), "muted": { "type": "boolean" }, "gain": num("0..4"), "monitor": { "type": "boolean" } }), &["channel"]),
        tool("music_control", "Control a playlist that is on screen (get_state audio gives its player). stop goes back to the start of the track.", json!({ "channel": id("mixer channel name of the playlist"), "action": { "type": "string", "enum": ["toggle", "play", "pause", "stop", "next", "previous", "seek"] }, "seconds": num("seek: seconds into the track") }), &["channel", "action"]),
        tool("set_video_config", "Change output settings (rejected while streaming).", json!({ "bitrate_kbps": num("500..20000"), "fps": num("30 or 60"), "output_width": num("even"), "output_height": num("even"), "encoder": { "type": "string", "enum": ["auto", "nvenc", "hardware", "software"] } }), &[]),
        tool("start_stream", "Go live on every destination the user turned on (Twitch and the others). Only works if the user enabled agent stream control in the app.", json!({}), &[]),
        tool("stop_stream", "Stop the current stream.", json!({}), &[]),
        tool("start_recording", "Record the program output to a file in the user's Videos\\Live folder.", json!({}), &[]),
        tool("stop_recording", "Stop recording.", json!({}), &[]),
        tool("set_transition", "How scene changes look.", json!({ "fade": { "type": "boolean" }, "duration_ms": num("50..5000") }), &["fade"]),
        tool("set_mic_filters", "Noise gate and compressor of every microphone source.", json!({ "gate_db": num("-90..0; omit to disable the gate"), "compressor": { "type": "boolean" } }), &["compressor"]),
        tool("import_obs", "Import an OBS scene collection file as a new collection and switch to it. Returns what could not be imported.", json!({ "path": id("absolute path of the .json") }), &["path"]),
    ]
}

fn text(v: Value) -> Result<Value, String> {
    Ok(json!([{ "type": "text", "text": v.to_string() }]))
}

fn str_arg<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a[k].as_str().ok_or_else(|| format!("missing argument: {k}"))
}

fn uuid_arg(a: &Value, k: &str) -> Result<Uuid, String> {
    Uuid::parse_str(str_arg(a, k)?).map_err(|_| format!("{k} is not a valid id"))
}

/// The chat character after applying the given settings to the current one.
fn mascot_arg(a: &Value, current: Option<ChatMascot>) -> Result<Option<ChatMascot>, String> {
    let mut mascot = current.unwrap_or(ChatMascot { reaction: String::new(), idle: String::new(), idle_after: ChatMascot::IDLE_AFTER, gestures: Vec::new(), bubble: true });
    // The frame numbers belong to the sheet they were chosen for.
    if a["reaction"].as_str().is_some_and(|p| p != mascot.reaction) {
        mascot.gestures.clear();
    }
    for (key, slot) in [("reaction", &mut mascot.reaction), ("idle", &mut mascot.idle)] {
        if let Some(path) = a[key].as_str() {
            if !path.is_empty() {
                image::image_dimensions(path).map_err(|e| format!("cannot read image: {e}"))?;
            }
            *slot = path.to_string();
        }
    }
    if let Some(seconds) = a["idle_after"].as_f64() {
        mascot.idle_after = seconds.clamp(5.0, 3600.0) as u32;
    }
    if let Some(list) = a["gestures"].as_array() {
        mascot.gestures = list.iter().take(64).map(|v| v.as_u64().and_then(|v| u32::try_from(v).ok()).ok_or("gestures must be frame numbers")).collect::<Result<_, _>>()?;
    }
    mascot.bubble = a["bubble"].as_bool().unwrap_or(mascot.bubble);
    Ok(Some(mascot).filter(|m| !m.reaction.is_empty()))
}

fn parse_color(s: &str) -> Result<Vec<u8>, String> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if !(h.len() == 6 || h.len() == 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("color must be #RRGGBB or #RRGGBBAA".into());
    }
    let mut v: Vec<u8> = (0..h.len() / 2).map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap_or(0)).collect();
    if v.len() == 3 {
        v.push(255);
    }
    Ok(v)
}

/// The sound files directly in `folder`, by name.
fn audio_files(folder: &str) -> Result<Vec<String>, String> {
    let entries = std::fs::read_dir(folder).map_err(|e| format!("cannot read folder: {e}"))?;
    let mut files: Vec<String> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.is_file() && p.extension().and_then(|x| x.to_str()).is_some_and(|x| ["mp3", "wav", "ogg", "flac", "m4a", "aac", "opus"].iter().any(|k| x.eq_ignore_ascii_case(k))))
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err("no sound files in that folder".into());
    }
    Ok(files)
}

/// "HH:MM".
fn parse_clock(s: &str) -> Result<(u8, u8), String> {
    s.split_once(':')
        .and_then(|(h, m)| Some((h.parse::<u8>().ok()?, m.parse::<u8>().ok()?)))
        .filter(|(h, m)| *h < 24 && *m < 60)
        .ok_or_else(|| "time must be HH:MM".into())
}

/// Names are chosen by other people, so only counts are given to agents.
fn discord_state(engine: &Engine) -> Value {
    let d = engine.discord().state();
    json!({
        "link": format!("{:?}", d.link).split('(').next().unwrap_or_default().to_lowercase(),
        "error": d.error,
        "in_voice_channel": d.channel.is_some(),
        "members": d.members.len(),
        "speaking": d.members.iter().filter(|m| m.speaking).count()
    })
}

fn style_arg(a: &Value, mut style: TextStyle) -> Result<TextStyle, String> {
    if let Some(f) = a["font"].as_str() {
        style.font = f.to_string();
    }
    if let Some(s) = a["font_size"].as_u64() {
        style.size = s.min(400) as u32;
    }
    if let Some(bold) = a["bold"].as_bool() {
        style.weight = if bold { 700 } else { 400 };
    }
    if let Some(c) = a["color"].as_str() {
        let c = parse_color(c)?;
        style.color = [c[0], c[1], c[2]];
    }
    Ok(style)
}

/// Widget addresses carry secret tokens: agents only see the site.
fn public_kind(kind: &SourceKind) -> Value {
    match kind {
        SourceKind::Browser { url, width, height, .. } => {
            let site = url.split("://").nth(1).and_then(|r| r.split(['/', '?', '#']).next()).unwrap_or("");
            json!({ "kind": "browser", "site": site, "width": width, "height": height })
        }
        // The token is all it takes to send video into the source.
        SourceKind::ExternalCam { .. } => json!({ "kind": "external_cam" }),
        other => json!(other),
    }
}

fn state(engine: &Engine) -> Value {
    let st = engine.studio();
    let s = engine.snapshot();
    let m = &s.metrics;
    let scenes: Vec<Value> = st
        .collection
        .scenes
        .iter()
        .map(|sc| {
            let items: Vec<Value> = sc
                .items
                .iter()
                .map(|i| {
                    let src = st.collection.sources.get(&i.source);
                    let status = s.sources.iter().find(|x| x.source == i.source);
                    let t = &i.transform;
                    json!({
                        "item_id": i.id, "name": src.map(|x| &x.name), "source": src.map(|x| public_kind(&x.kind)), "visible": i.visible, "locked": i.locked,
                        "x": t.x, "y": t.y, "size": t.size, "scale": [t.scale_x, t.scale_y], "crop": t.crop, "opacity": t.opacity, "rotation": t.rotation,
                        "native_size": status.and_then(|x| x.size), "error": status.and_then(|x| x.error.as_ref())
                    })
                })
                .collect();
            let group = st.collection.group_of(sc);
            json!({ "scene_id": sc.id, "name": sc.name, "group_id": group.map(|g| g.id), "group": group.map(|g| &g.name), "active": sc.id == st.program_scene(), "items_bottom_to_top": items })
        })
        .collect();
    let audio: Vec<Value> = s
        .audio
        .iter()
        .map(|a| {
            let mut channel = json!({ "channel": a.name, "muted": a.muted, "gain": a.gain, "monitor": a.monitor, "monitor_error": a.monitor_error, "peak_db": a.peak_db.value(), "rms_db": a.rms_db.value(), "error": a.error });
            if let Some(p) = s.players.iter().find(|p| Some(p.source) == a.source).map(|p| &p.progress) {
                let state = match p.state {
                    PlayState::Playing => "playing",
                    PlayState::Paused => "paused",
                    PlayState::Stopped => "stopped",
                };
                channel["player"] = json!({ "state": state, "track": p.track + 1, "tracks": p.tracks, "title": p.title, "position_secs": p.position_secs, "duration_secs": p.duration_secs });
            }
            channel
        })
        .collect();
    json!({
        "scenes": scenes,
        // Every group of the scene list, the empty ones too.
        "scene_groups": st.collection.groups.iter().map(|g| json!({ "group_id": g.id, "name": g.name, "collapsed": g.collapsed })).collect::<Vec<_>>(),
        "overlay_scene_id": st.overlay_scene,
        // While on, edits to scenes are not on the stream until the user sends them.
        "studio_mode": st.program.is_some(),
        // The scene being edited and previewed; the same as the one on air while studio mode is off.
        "edit_scene_id": st.active_scene,
        "scene_collection": st.collection.name, "scene_collections": st.collections(),
        "profile": st.profile, "profiles": st.profiles(),
        "video": st.video,
        "stream": {
            "state": match &s.stream { StreamState::Error(e) => format!("error: {e}"), other => format!("{other:?}").to_lowercase() },
            "uptime_secs": s.uptime_secs,
            "destinations": s.destinations.iter().map(|d| json!({ "name": d.name, "state": match &d.state { StreamState::Error(e) => format!("error: {e}"), other => format!("{other:?}").to_lowercase() } })).collect::<Vec<_>>(),
            "twitch_key_saved": secrets::has_stream_key(&st.profile),
            "agent_may_start_stream": st.allow_agent_stream_control
        },
        // Alert and chat contents are written by strangers and are not exposed to agents.
        "twitch": twitch_state(engine),
        "discord": discord_state(engine),
        "audio": audio,
        "filters": st.collection.sources.values().filter(|x| !x.filters.is_empty()).map(|x| (x.name.clone(), json!(x.filters))).collect::<serde_json::Map<_, _>>(),
        "transition": st.transition,
        "recording": s.recording.as_ref().map(|r| json!({ "path": r.path, "secs": r.secs, "bytes": r.bytes })),
        "record_error": s.record_error,
        // Chat text is written by strangers and is deliberately not exposed to agents.
        "chat": { "channel": s.chat_channel, "connected": s.chat_connected },
        // null means "not measured", never zero.
        "metrics": {
            "render_fps": m.render_fps.value(), "capture_fps": m.capture_fps.value(), "output_fps": m.output_fps.value(), "composition_gpu_ms": m.composition_gpu_ms.value(),
            "encode_cpu_ms": m.encode_cpu_ms.value(), "output_kbps": m.output_kbps.value(), "cpu_pct": m.cpu_pct.value(), "ram_mb": m.ram_mb.value(),
            "av_drift_ms": m.av_drift_ms.value(), "dropped_encoder": m.dropped_encoder, "dropped_network_video": m.dropped_network_video
        },
        "engine_error": s.engine_error
    })
}

fn twitch_state(engine: &Engine) -> Value {
    let t = engine.twitch().state();
    match t.login {
        Login::SignedIn(user) => json!({
            "signed_in": true, "login": user.login,
            "title": t.channel.as_ref().map(|c| &c.title), "category": t.channel.as_ref().map(|c| &c.category),
            "viewers": t.channel.as_ref().and_then(|c| c.viewers)
        }),
        _ => json!({ "signed_in": false }),
    }
}

fn png(engine: &Engine, max_width: u32) -> Result<Value, String> {
    let shot = engine.screenshot(max_width)?;
    let mut px = shot.bgra;
    for p in px.chunks_exact_mut(4) {
        p.swap(0, 2);
        p[3] = 255;
    }
    let img = image::RgbaImage::from_raw(shot.width, shot.height, px).ok_or("bad frame")?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(json!([{ "type": "image", "mimeType": "image/png", "data": base64(&out.into_inner()) }]))
}

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

pub fn call(engine: &Engine, name: &str, a: Value) -> Result<Value, String> {
    match name {
        "get_state" => text(state(engine)),
        "countdown_control" => {
            let item = uuid_arg(&a, "item_id")?;
            let st = engine.studio();
            let source = st.collection.scenes.iter().flat_map(|s| &s.items).find(|i| i.id == item).map(|i| i.source).ok_or("unknown item")?;
            if !engine.snapshot().countdowns.iter().any(|c| c.source == source) {
                return Err("that item is not a countdown on screen".into());
            }
            let action = match str_arg(&a, "action")? {
                "toggle" => CountdownAction::Toggle,
                "reset" => CountdownAction::Reset,
                "add" => CountdownAction::Add(a["seconds"].as_i64().ok_or("missing argument: seconds")?),
                other => return Err(format!("unknown action: {other}")),
            };
            engine.send(Command::Countdown { source, action });
            text(json!({ "ok": true }))
        }
        "set_scene_collection" => {
            let name = str_arg(&a, "name")?;
            engine.edit(|s| s.switch_collection(name))?;
            text(json!({ "ok": true }))
        }
        "set_profile" => {
            if !engine.studio().allow_agent_stream_control {
                return Err("the user has not allowed agents to control the stream (on the PC: Settings > General > Agent (MCP) > May start and stop the stream)".into());
            }
            let s = engine.snapshot();
            if s.recording.is_some() || !matches!(s.stream, StreamState::Idle | StreamState::Error(_)) {
                return Err("stop streaming and recording first".into());
            }
            let name = str_arg(&a, "name")?;
            engine.edit(|s| s.switch_profile(name))?;
            text(json!({ "ok": true }))
        }
        "set_overlay_scene" => {
            let scene = if a["scene_id"].is_string() { Some(uuid_arg(&a, "scene_id")?) } else { None };
            engine.edit(|s| s.set_overlay_scene(scene))?;
            text(json!({ "ok": true }))
        }
        "test_alert" => {
            engine.twitch().test_alert();
            text(json!({ "ok": true }))
        }
        "set_channel_info" => {
            if !engine.studio().allow_agent_stream_control {
                return Err("the user has not allowed agents to control the stream (on the PC: Settings > General > Agent (MCP) > May start and stop the stream)".into());
            }
            if !matches!(engine.twitch().state().login, Login::SignedIn(_)) {
                return Err("the user has not connected Twitch".into());
            }
            engine.twitch().set_channel(a["title"].as_str().map(str::to_string), a["category"].as_str().map(str::to_string));
            text(json!({ "ok": true, "note": "check get_state in a few seconds" }))
        }
        "list_fonts" => text(json!(live_engine::font_families())),
        "list_windows" => {
            let w: Vec<Value> = live_capture::enumerate_windows()
                .into_iter()
                .filter(|w| !live_capture::is_noise(w))
                .map(|w| json!({ "window_title": w.title, "exe": w.exe }))
                .collect();
            text(json!(w))
        }
        "screenshot" => png(engine, a["max_width"].as_u64().unwrap_or(960).min(3840) as u32),
        "create_scene" => {
            let name = str_arg(&a, "name")?;
            let activate = a["activate"].as_bool().unwrap_or(false);
            let id = engine.edit(|s| {
                let id = s.add_scene(name)?;
                if activate {
                    s.cut_to(id)?;
                }
                Ok(id)
            })?;
            text(json!({ "scene_id": id }))
        }
        "set_active_scene" => {
            let id = uuid_arg(&a, "scene_id")?;
            engine.edit(|s| s.cut_to(id))?;
            text(json!({ "ok": true }))
        }
        "set_studio_mode" => {
            let enabled = a["enabled"].as_bool().ok_or("enabled (true or false) is required")?;
            engine.edit(|s| {
                s.set_studio_mode(enabled);
                Ok(())
            })?;
            text(json!({ "ok": true }))
        }
        "select_preview_scene" => {
            let id = uuid_arg(&a, "scene_id")?;
            engine.edit(|s| s.select_preview(id))?;
            text(json!({ "ok": true }))
        }
        "studio_transition" => {
            engine.edit(|s| s.studio_transition())?;
            text(json!({ "ok": true }))
        }
        "remove_scene" => {
            let id = uuid_arg(&a, "scene_id")?;
            engine.edit(|s| s.remove_scene(id))?;
            text(json!({ "ok": true }))
        }
        "add_source" => {
            let scene = if a["scene_id"].is_string() { Some(uuid_arg(&a, "scene_id")?) } else { None };
            let (kind, default_name) = match str_arg(&a, "type")? {
                "window" => {
                    let (title, exe) = (a["window_title"].as_str(), a["exe"].as_str());
                    if title.is_none() && exe.is_none() {
                        return Err("give window_title and/or exe".into());
                    }
                    let w = live_capture::enumerate_windows()
                        .into_iter()
                        .filter(|w| !live_capture::is_noise(w))
                        .find(|w| title.is_none_or(|t| w.title == t) && exe.is_none_or(|e| w.exe.eq_ignore_ascii_case(e)))
                        .ok_or("no open window matches")?;
                    let name = w.exe.clone();
                    let audio = a["include_audio"].as_bool().unwrap_or(false);
                    (SourceKind::WindowCapture { title: w.title, class: w.class, exe: w.exe, audio }, name)
                }
                "image" => {
                    let path = str_arg(&a, "path")?;
                    image::image_dimensions(path).map_err(|e| format!("cannot read image: {e}"))?;
                    (SourceKind::Image { path: path.to_string() }, "Image".to_string())
                }
                "color" => (SourceKind::Color { rgba: parse_color(str_arg(&a, "color")?)? }, "Color".to_string()),
                "display" => (SourceKind::MonitorCapture { index: a["display"].as_u64().unwrap_or(0).min(15) as u32 }, "Display".to_string()),
                "video" => (SourceKind::Video { path: str_arg(&a, "path")?.to_string(), looping: a["looping"].as_bool().unwrap_or(true) }, "Video".to_string()),
                "text" => (SourceKind::Text { text: str_arg(&a, "text")?.to_string(), style: style_arg(&a, TextStyle::default())? }, "Text".to_string()),
                "countdown" => {
                    let until = match a["until"].as_str() {
                        Some(t) => Some(parse_clock(t)?),
                        None => None,
                    };
                    let seconds = match a["seconds"].as_u64() {
                        Some(s) => s.min(86_400) as u32,
                        None if until.is_some() => 600,
                        None => return Err("give seconds or until".into()),
                    };
                    let end_text = a["end_text"].as_str().unwrap_or("").to_string();
                    let next_scene = if a["next_scene_id"].is_string() { Some(uuid_arg(&a, "next_scene_id")?) } else { None };
                    let spec = Countdown { seconds, until, end_text, next_scene, style: style_arg(&a, TextStyle::default())?, ..Default::default() };
                    (SourceKind::Countdown(spec), "Countdown".to_string())
                }
                "avatar" => (
                    SourceKind::avatar(str_arg(&a, "path")?.to_string(), str_arg(&a, "talking_path")?.to_string(), -35.0),
                    "Avatar".to_string(),
                ),
                "chat" => {
                    let mut kind = SourceKind::chat();
                    if let SourceKind::TwitchChat { width, height, style, empty_image, hide_after, .. } = &mut kind {
                        *hide_after = a["hide_after"].as_u64().unwrap_or(0).min(3600) as u32;
                        *style = style_arg(&a, style.clone())?;
                        if let Some(path) = a["background"].as_str() {
                            // The box takes the shape of its picture.
                            (*width, *height) = image::image_dimensions(path).map_err(|e| format!("cannot read image: {e}"))?;
                            *empty_image = path.to_string();
                        }
                    }
                    (kind, "Chat".to_string())
                }
                "alerts" => {
                    let mut kind = SourceKind::alerts();
                    if let SourceKind::Alerts { width, height, style, look } = &mut kind {
                        *style = style_arg(&a, style.clone())?;
                        for (key, slot) in [("follow_image", &mut look.follow), ("sub_image", &mut look.subscribe), ("bits_image", &mut look.bits), ("raid_image", &mut look.raid)] {
                            if let Some(path) = a[key].as_str() {
                                (*width, *height) = image::image_dimensions(path).map_err(|e| format!("cannot read image: {e}"))?;
                                *slot = path.to_string();
                            }
                        }
                        look.sound = a["sound"].as_str().unwrap_or("").to_string();
                        if let Some(seconds) = a["seconds"].as_u64() {
                            look.seconds = seconds.clamp(1, 60) as u32;
                        }
                    }
                    (kind, "Alerts".to_string())
                }
                "discord" => {
                    let mut kind = SourceKind::discord_voice();
                    if let SourceKind::DiscordVoice { style, .. } = &mut kind {
                        *style = style_arg(&a, style.clone())?;
                    }
                    (kind, "Discord Voice".to_string())
                }
                "viewers" => {
                    let mut kind = SourceKind::viewers();
                    if let SourceKind::TwitchViewers { style, hide_empty, .. } = &mut kind {
                        *style = style_arg(&a, style.clone())?;
                        *hide_empty = a["hide_empty"].as_bool().unwrap_or(false);
                    }
                    (kind, "Viewers".to_string())
                }
                "browser" => {
                    let side = |k: &str, default: u64| a[k].as_u64().unwrap_or(default).min(4096) as u32;
                    // For a web page, width and height are the page's own size.
                    let (width, height) = (side("width", 800), side("height", 600));
                    (SourceKind::Browser { url: str_arg(&a, "url")?.to_string(), width, height, css: a["css"].as_str().unwrap_or("").to_string() }, "Browser".to_string())
                }
                "audio_input" => (SourceKind::AudioInput { device: String::new() }, "Mic".to_string()),
                "audio_output" => (SourceKind::AudioOutput { device: String::new() }, "Desktop".to_string()),
                "app_audio" => {
                    let exe = str_arg(&a, "exe")?.to_string();
                    let name = live_engine::channel_name(&exe);
                    (SourceKind::AppAudio { exe }, name)
                }
                "scene" => (SourceKind::NestedScene { scene: uuid_arg(&a, "source_scene_id")? }, "Scene".to_string()),
                "music" => {
                    let files: Vec<String> = match a["path"].as_str() {
                        Some(folder) => audio_files(folder)?,
                        None => serde_json::from_value(a["files"].clone()).map_err(|_| "give files or path")?,
                    };
                    if let Some(missing) = files.iter().find(|f| !std::path::Path::new(f).is_file()) {
                        return Err(format!("no such file: {missing}"));
                    }
                    (SourceKind::MusicPlaylist { files }, "Music".to_string())
                }
                other => return Err(format!("unknown source type: {other}")),
            };
            let name = a["name"].as_str().unwrap_or(&default_name).to_string();
            let patch: ItemPatch = serde_json::from_value(a.clone()).map_err(|e| e.to_string())?;
            let channel = a["channel"].as_str().map(str::to_string);
            let item = engine.edit(|s| {
                if let (SourceKind::TwitchChat { .. }, Some(c)) = (&kind, &channel) {
                    s.set_twitch_channel(c)?;
                }
                // The name of an existing source of this type places that one, with all its settings.
                let known = a["name"].as_str().and_then(|wanted| {
                    s.collection.sources.values().find(|x| x.name == wanted && std::mem::discriminant(&x.kind) == std::mem::discriminant(&kind)).map(|x| x.id)
                });
                let item = match known {
                    Some(source) => s.add_existing(scene, source)?,
                    None => s.add_source(scene, &name, kind)?,
                };
                s.update_item(item, &patch)?;
                Ok(item)
            })?;
            text(json!({ "item_id": item }))
        }
        "update_item" => {
            let id = uuid_arg(&a, "item_id")?;
            // "#RRGGBB" marks the source's row in the list; "none" takes the mark away.
            let color = match a["color"].as_str() {
                Some("none") => Some(None),
                Some(c) => Some(Some(parse_color(c)?)),
                None => None,
            };
            let patch: ItemPatch = serde_json::from_value(a).map_err(|e| e.to_string())?;
            engine.edit(|s| {
                s.update_item(id, &patch)?;
                if let Some(color) = &color {
                    let source = s.collection.scenes.iter().flat_map(|x| &x.items).find(|i| i.id == id).map(|i| i.source).ok_or("unknown item")?;
                    s.set_source_color(source, color.as_ref().map(|c| [c[0], c[1], c[2]]))?;
                }
                Ok(())
            })?;
            text(json!({ "ok": true }))
        }
        "set_chat_mascot" => {
            let id = uuid_arg(&a, "item_id")?;
            engine.edit(|s| {
                let source = s.collection.scenes.iter().flat_map(|x| &x.items).find(|i| i.id == id).map(|i| i.source).ok_or("unknown item")?;
                let mut kind = s.collection.sources.get(&source).ok_or("unknown source")?.kind.clone();
                let SourceKind::TwitchChat { mascot, .. } = &mut kind else { return Err("that item is not a chat".into()) };
                *mascot = mascot_arg(&a, mascot.take())?;
                s.update_source(source, kind)
            })?;
            text(json!({ "ok": true }))
        }
        "reorder_item" => {
            let id = uuid_arg(&a, "item_id")?;
            let index = a["index"].as_u64().ok_or("missing argument: index")? as usize;
            engine.edit(|s| s.reorder_item(id, index))?;
            text(json!({ "ok": true }))
        }
        "remove_item" => {
            let id = uuid_arg(&a, "item_id")?;
            engine.edit(|s| s.remove_item(id))?;
            text(json!({ "ok": true }))
        }
        "set_audio" => {
            let channel = str_arg(&a, "channel")?;
            let name = engine.studio().channel_names().into_iter().find(|n| n.eq_ignore_ascii_case(channel)).ok_or("unknown channel")?;
            engine.edit(|s| {
                s.set_level(&name, a["gain"].as_f64().map(|g| g as f32), a["muted"].as_bool())?;
                match a["monitor"].as_bool() {
                    Some(monitor) => s.set_monitor(&name, monitor),
                    None => Ok(()),
                }
            })?;
            text(json!({ "ok": true }))
        }
        "music_control" => {
            let channel = str_arg(&a, "channel")?;
            let snap = engine.snapshot();
            let source = snap
                .audio
                .iter()
                .filter(|m| m.name.eq_ignore_ascii_case(channel))
                .filter_map(|m| m.source)
                .find(|id| snap.players.iter().any(|p| p.source == *id))
                .ok_or("that channel is not a playlist on screen")?;
            let action = match str_arg(&a, "action")? {
                "toggle" => MediaAction::PlayPause,
                "play" => MediaAction::Play,
                "pause" => MediaAction::Pause,
                "stop" => MediaAction::Stop,
                "next" => MediaAction::Next,
                "previous" => MediaAction::Previous,
                "seek" => MediaAction::Seek(a["seconds"].as_f64().ok_or("missing argument: seconds")?),
                other => return Err(format!("unknown action: {other}")),
            };
            engine.send(Command::Media { source, action });
            text(json!({ "ok": true }))
        }
        "set_video_config" => {
            if !matches!(engine.snapshot().stream, StreamState::Idle | StreamState::Error(_)) {
                return Err("stop the stream before changing output settings".into());
            }
            let patch: VideoPatch = serde_json::from_value(a).map_err(|e| e.to_string())?;
            engine.edit(|s| s.set_video(&patch))?;
            text(json!({ "ok": true, "video": engine.studio().video }))
        }
        "start_stream" => {
            if !engine.studio().allow_agent_stream_control {
                return Err("the user has not allowed agents to start streams (on the PC: Settings > General > Agent (MCP) > May start and stop the stream)".into());
            }
            let targets = engine.stream_targets()?;
            engine.send(Command::StartStream { targets });
            text(json!({ "ok": true, "note": "connecting; check get_state" }))
        }
        "stop_stream" => {
            engine.send(Command::StopStream);
            text(json!({ "ok": true }))
        }
        "start_recording" => {
            engine.send(Command::StartRecording);
            text(json!({ "ok": true, "note": "check get_state for the file path" }))
        }
        "stop_recording" => {
            engine.send(Command::StopRecording);
            text(json!({ "ok": true }))
        }
        "set_transition" => {
            let fade = a["fade"].as_bool().ok_or("missing argument: fade")?;
            let duration_ms = a["duration_ms"].as_u64().map_or(engine.studio().transition.duration_ms, |v| v.min(5000) as u32);
            engine.edit(|s| s.set_transition(Transition { fade, duration_ms }))?;
            text(json!({ "ok": true }))
        }
        "set_mic_filters" => {
            let compressor = a["compressor"].as_bool().ok_or("missing argument: compressor")?;
            let gate_db = a["gate_db"].as_f64().map(|v| v as f32);
            engine.edit(|s| s.set_mic_filters(MicFilters { gate_db, compressor }))?;
            text(json!({ "ok": true }))
        }
        "import_obs" => {
            let path = std::path::PathBuf::from(str_arg(&a, "path")?);
            let r = engine.edit(|s| s.import_collection(&path))?;
            text(json!({ "scenes": r.scenes, "items": r.items, "notes": r.notes }))
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(parse_color("#ff0000").unwrap(), vec![255, 0, 0, 255]);
        assert!(parse_color("red").is_err());
        assert!(list().iter().all(|t| t["inputSchema"]["type"] == "object"));
        let page = SourceKind::Browser { url: "https://widgets.example/box?token=secret".into(), width: 1, height: 1, css: String::new() };
        let shown = public_kind(&page).to_string();
        assert!(shown.contains("widgets.example") && !shown.contains("secret"));
    }
}
