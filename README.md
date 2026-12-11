# Live

Native, GPU-first streaming studio for Windows x64, written in Rust. Personal alternative to OBS focused on gaming streams (Valorant -> Twitch, H.264, 1080p60 CBR 6500 kbps). Encodes with NVENC, with AMD or Intel graphics through Windows, or on the CPU.

## Install and update

Download `live-setup-windows-x64.exe` from [GitHub Releases](https://github.com/JvilleDev/live/releases/latest).
Live checks for stable releases at startup and under **Settings → General → Updates**.
After downloading an update, select **Install** to restart Live and apply it.

GitHub Actions builds and tests Windows x64 with MSVC. To publish a stable release,
set the workspace version in `Cargo.toml`, update `Cargo.lock`, and push the matching
`vX.Y.Z` tag. The workflow packages Live inside the installer and publishes it as
the release asset.

The watch script and GitHub Actions select the matching Sherpa ONNX `/MD` runtime.
For a manual build in PowerShell, run
`$env:SHERPA_ONNX_LIB_DIR = & ./scripts/setup-sherpa-runtime.ps1` before `cargo build`.

### Avatar and live captions

Choose a microphone in the **Avatar** source properties. The selected device drives
the animation independently of the audio mixer.

Run `powershell -ExecutionPolicy Bypass -File scripts/setup-captions.ps1` once to
install the optional local Parakeet model. Add **Live Captions**,
select a microphone, and choose an avatar in the same scene or **Manual position**.
Partial captions appear during speech. The bubble fades in with a bounce and
each new word animates into place. Audio stays on the computer and this
source does not add the microphone to the audio mix.

**Status: Phase 0/1.** Working today: Windows Graphics Capture of a real window into a D3D11 texture on the NVIDIA GPU, scene data model, and a GPUI docking workspace with 17 panels (placeholders, marked as such). No preview, encoding or streaming yet. See `ROADMAP.md`.

## Build (debug only for now)

Requirements: Windows 11 x64, Rust via rustup, VS 2022 Build Tools (C++ workload + Windows 11 SDK).

```powershell
cargo build            # debug
cargo run -p live-app  # docking workspace
cargo test -p live-core -p live-scene
cargo run -p live-capture --example capture_probe -- --list
cargo run -p live-capture --example capture_probe -- "<title or exe>" 5
```

`rust-toolchain.toml` pins the MSVC host toolchain (the GNU toolchain cannot build windows-rs/GPUI).

## Docs
ARCHITECTURE.md, ROADMAP.md, TECHNICAL_VALIDATION.md, PERFORMANCE.md, AGENTS.md

## Agent control (MCP)
The running app serves MCP over HTTP on `http://127.0.0.1:47800/mcp` (`LIVE_MCP_PORT` changes the port). Register it in Claude Code with:

```powershell
.\scripts\mcp-connect.ps1 -Apply
```

Tools: `get_state`, `list_windows`, `screenshot`, `create_scene`, `set_active_scene`, `remove_scene`, `add_source` (window, image, color), `update_item`, `reorder_item`, `remove_item`, `set_audio`, `set_video_config`, `start_stream`, `stop_stream`.

Security: loopback only, bearer token in `%APPDATA%\Live\mcp.json`, browser origins rejected, the stream key is never returned. `start_stream` is refused unless you switch on "Agent (MCP) may go live" in the Stream panel.

## Audio, editing and shortcuts

- Settings > Audio: choose the microphone and desktop devices (or turn them off) and give
  applications (Discord, the game, web widgets) a mixer channel of their own. With Desktop on, those
  applications are also in the Desktop channel. Video and playlist sound goes to "Media"; it is
  streamed but not played on your speakers.
- Preview: click to select, drag to move, handles to resize (Shift: free proportions, Alt: crop,
  Ctrl: no snapping), arrows to nudge. Lock sources to protect them.
- Double-click a scene to rename it, or a source to open its properties; right-click a source (in
  the list or the preview) for its menu. As in OBS, Properties (the source itself: address, CSS,
  files, avatar pictures) and Transform (its place in the scene) are dialogs.
- Scene transitions: cut and fade, plus any number of swipe, slide, fade to color, luma wipe and
  stinger (a video with transparency and a transition point) transitions, each with its settings.
- Ctrl+Z / Ctrl+Y (or the title bar) undo and redo.
- Settings > Hotkeys: system-wide shortcuts for streaming, recording, mute and scenes.
- `cargo run -p live-audio --example audio_probe` lists devices and applications with sound.

## External Cam (phone camera)

- Add source > External Cam, then open its link on a phone on the same network. Video only.
- The link is `https://<this computer>:47801/<secret>`; browsers only give out the camera over
  HTTPS. The certificate is self-signed, so the phone warns once: continue to the page.
- Allow Live in the Windows firewall (TCP 47801 and the UDP media ports) if asked.
- The phone sends H.264 over WebRTC directly to this computer; nothing leaves the network.
- With the phone connected, the source's properties switch lens and set whatever its browser offers
  (zoom, exposure, focus, torch…; it varies by phone). Brightness, contrast and saturation are
  adjusted on this computer and work with any phone. The properties show the picture;
  Cancel puts the settings back as they were.

## Video, recording and OBS import

- Video, camera and playlist sources need `ffmpeg` and `ffprobe` on `PATH` (or `LIVE_FFMPEG_DIR`).
- Recordings are written to `%USERPROFILE%\Videos\Live` (or `LIVE_RECORD_DIR`) as FLV.
- Scenes panel > Import OBS reads a collection from `%APPDATA%\obs-studio\basic\scenes`.
- `cargo run -p live-engine --example headless_check -- <collection.json> <out_dir>` exercises the
  engine without a window (set `LIVE_CONFIG_DIR` and `LIVE_RECORD_DIR` to scratch folders).
