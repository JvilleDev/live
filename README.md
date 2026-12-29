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

Add **Live Captions**, select a microphone, and choose an avatar in the same scene
or **Manual position**. The optional local Parakeet model (about 670 MB) is downloaded
once with **Download model** in the source's properties. While nobody speaks, the
preview marks where a manually placed bubble will appear so you can move it.
Partial captions appear during speech. The bubble fades in with a bounce and
each new word animates into place. Audio stays on the computer and this
source does not add the microphone to the audio mix.

## Integrated graphics

NVIDIA is optional. Setup checks Direct3D 11. On shared-memory Intel graphics
(such as UHD 620), new studios start at 1280×720, 30 fps, 3500 kbps with a 360p
preview. The preview runs at 15 fps between edits. Automatic encoding tries
the driver's H.264 encoder via Media Foundation before falling back to the CPU.
Install the Intel graphics driver to enable hardware encoding.

For saved studios, stop streaming and recording, then select **Settings → Video →
Integrated graphics → Apply 720p30**. This preserves the canvas and source positions.

## Build (debug)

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
AGENTS.md

## Agent control (MCP)
The running app serves MCP over HTTP on `http://127.0.0.1:47800/mcp` (`LIVE_MCP_PORT` changes the port). Register it in Claude Code with:

```powershell
.\scripts\mcp-connect.ps1 -Apply
```

Tools: `get_state`, `list_windows`, `screenshot`, `create_scene`, `set_active_scene`, `remove_scene`, `add_source` (window, image, color), `update_item`, `reorder_item`, `remove_item`, `set_audio`, `set_video_config`, `start_stream`, `stop_stream`.

Security: this endpoint is loopback only (the network access below is a separate one), bearer token in `%APPDATA%\Live\mcp.json`, browser origins rejected, the stream key is never returned. `start_stream` is refused unless you switch on **Settings > General > Agent (MCP) > May start and stop the stream**.

## Remote control from the local network

Off by default. Switch on **Settings > General > Remote control > Allow on this network**, and allow
Live in the Windows firewall (TCP 47802, UDP 47803) on private networks. The USB way (`adb reverse`
to port 47800) keeps working and does not need it.

- Each phone asks to connect and you accept it on the PC after comparing a six digit code. Each one
  gets its own token; **Remove** in the same settings takes it back. `mcp.json` is never used here.
- HTTPS with a certificate made by this computer, which the phone pins when pairing. Its key is
  encrypted for your Windows user.
- Only private and link-local IPv4 peers are served, `Host` must be the literal address and port
  (no names: DNS rebinding) and requests with an `Origin` are refused.
- `start_stream` still needs "May start and stop the stream".

A paired device can do everything an agent can (see the picture, change scenes, sound and output)
and also watch the live view below.

### Studio mode

`/mcp` has `set_studio_mode {enabled}`, `select_preview_scene {scene_id}` and `studio_transition {}`
(the last two fail while studio mode is off). The transition swaps: the previewed scene goes on air
and the one that was on air becomes the preview. With the same scene on both, it only sends the
edits. `set_active_scene` still cuts straight to air. In
`get_state`, `scenes[].active` marks the scene on air and `edit_scene_id` the one being edited.

### Live view: `/ws`

A WebSocket at `wss://<ip>:47802/ws` (and `ws://127.0.0.1:47800/ws` over the cable, with the token in
`mcp.json`), with the same `Authorization: Bearer` header and `Host`/`Origin` checks. It is not part
of the MCP tools. Up to four network views at once (`409` beyond that); a removed device, or access
turned off, closes its view.

The client sends text: `{"type":"preview","fps":8}`. `fps` is limited to 30; `fps` 0 stops. Pictures are
as tall as the PC's preview (360p, 720p or 1080p, in the canvas's shape), also after it is changed. With `"edit":true` every binary message starts with one byte, `0` for
what is on air and `1` for the scene being edited (sent only in studio mode, and after choosing a
scene only once its sources have a picture, at most 250 ms later; a video file counts with its
first frame, read in advance), followed by the JPEG;
without it they are bare JPEGs. Live renders these pictures only while somebody asks, also while its
window is minimized. Each picture is followed by a ping and at most three per stream go unanswered,
so a slow client gets fewer pictures rather than late ones; JPEG quality moves between 40 and 75 to
keep the pace. Clients must answer pings, as WebSocket libraries do by themselves.

Text messages from Live: `audio` ten times a second (`channels`, each with `channel` and `peak_db`,
`null` while muted or without sound), `stats` every second and `chat` as lines arrive.

Live sends:

- binary: one JPEG of what is on air (or of the edited scene, see `edit`).
- every second: `{"type":"stats","pc":{"cpu_pct","ram_used_mb","ram_total_mb","gpu_pct"},`
  `"live":{"cpu_pct","ram_mb","render_fps","dropped_encoder"},`
  `"stream":{"kbps","fps","dropped_network","viewers","twitch_viewers","tiktok_viewers"}}`. `pc` is the whole computer (`gpu_pct` is its
  busiest 3D engine), `live` this program. `null` means not measured: `stream` while not streaming,
  `dropped_encoder` while nothing is encoding, `viewers` (Twitch and TikTok LIVE together) while neither platform tells.
- `{"type":"chat","connected":true,"can_moderate":true,"can_send":true,"messages":[{"id","author","color","text",`
  `"user_id","message_id","moderator","vip","broadcaster","platform"}],"deleted":["12"]}`: up to 50 recent lines on connecting,
  then only new ones, and again when `can_moderate` or `can_send` changes or a line is deleted. `deleted` holds
  the `id` of every line a moderator took out. `color` is `#RRGGBB` or `null`.
  `can_moderate` means the chat is the channel of the Twitch account signed in on the PC, with
  moderation granted. `platform` is `null` for Twitch's own lines and names the others (`"TikTok"`,
  `"YouTube"`…). A line with an empty `user_id` and `message_id`, such as TikTok's, cannot be moderated:
  offer no moderation for it.

While `can_send` (the chat is the channel of the account signed in on the PC), a client may send
`{"type":"chat_send","text":"hello"}` and the PC says it there. Each ends in
`{"type":"chat_sent","ok":true}`, or `"ok":false` with the reason in `text`, sent to every client.

While `can_moderate`, a client may send
`{"type":"moderate","action":"timeout","user_id":"42","seconds":600}` and the PC does it with its
account; the account and its token stay there. `action` is `delete` (with `message_id`), `timeout`
(with `seconds`), `ban`, `unban`, `warn` (with `reason`), `mod`, `unmod`, `vip`, `unvip` or
`shoutout`. Each ends in `{"type":"moderation","ok":true,"text":"User banned"}`, sent to every
client.

### How a client connects

1. **Discover**: broadcast the bytes `LIVE_DISCOVER 1` to UDP 47803. Live answers
   `{"live":1,"name":"<computer>","port":47802}`.
2. **TLS**: connect to `https://<ip>:47802`. The certificate is self-signed: while pairing, accept it
   and remember the SHA-256 of its DER; from then on accept only that one.
3. `POST /pair/start` `{"device":"<model>","commit":"<hex SHA-256 of client_nonce>"}`, where
   `client_nonce` is 16 random bytes. Answer: `{"pairing_id":"...","server_nonce":"<hex, 16 bytes>"}`.
4. Show the code: `SHA-256(cert_sha256 || client_nonce || server_nonce)`, first 4 bytes as a
   big-endian unsigned number, modulo 1000000, six digits with leading zeros. For `cert_sha256` =
   SHA-256 of the text `cert`, client nonce bytes `00`..`0f` and server nonce `10`..`1f` it is `235962`.
5. `POST /pair/finish` `{"pairing_id":"...","client_nonce":"<hex>"}`. It answers when the user does
   (read timeout of more than 60 s): `200 {"token":"..."}`. Keep the token encrypted.
6. `POST /mcp` with `Authorization: Bearer <token>`: the same JSON-RPC as the local endpoint.

Every request is one connection, sends `Content-Length` and gets `Connection: close`.

| Status | Meaning |
|---|---|
| 400 | Malformed, or `client_nonce` does not match `commit` |
| 401 | Unknown or removed token: pair again |
| 403 | Refused by the user, access off, or wrong `Host`/`Origin` |
| 404 | Unknown path or `pairing_id` |
| 408 | No answer in 60 s, or `finish` came more than 30 s after `start` |
| 409 | Another request is waiting, or too many live views |
| 429 | Just refused or ignored: wait 10 s |

## Audio, editing and shortcuts

- Settings > Audio: choose the microphone and desktop devices (or turn them off) and give
  applications (Discord, the game, web widgets) a mixer channel of their own. With Desktop on, those
  applications are also in the Desktop channel. Video and playlist sound goes to "Media"; it is
  streamed but not played on your speakers.
- Preview: click to select, drag to move, handles to resize keeping the proportions (a side grows
  around its middle; Shift: free proportions, Alt: crop, Ctrl: no snapping), arrows to nudge. The
  Transform dialog's Crop section also rounds the corners. Lock sources to protect them.
- Double-click a scene to rename it, or a source to open its properties; right-click a source (in
  the list or the preview) for its menu. As in OBS, Properties (the source itself: address, CSS,
  files, avatar pictures) and Transform (its place in the scene) are dialogs.
- Scene groups: the folder button of the Scenes panel makes one; right-click a scene to move it in
  or out. A click on a group folds it, a double click renames it, and deleting it keeps its scenes.
  They are saved with the scene collection; `get_state` gives each scene's `group` and `group_id`.
- Scene transitions: cut and fade, plus any number of swipe, slide, fade to color, luma wipe and
  stinger (a video with transparency and a transition point) transitions, each with its settings.
- Microphone filters include noise suppression. The mixer says when somebody talks into a muted
  microphone (the live view's `audio` message then carries `talking_muted`), and the arrow button
  of a channel lowers it while you talk.
- The headphones button of a mixer channel (`set_audio`'s `monitor`) plays it on your default
  output, without changing the stream or recording. You hear what the channel adds to the mix:
  filters, ducking, volume and mute included, and nothing while it is off screen. It is saved with
  the settings.
  - So that it does not come back through the Desktop channel, while any channel is monitored Live
    captures everything that plays on the computer except itself (on every output, not only the
    chosen one), plus its web widgets' browser. With application channels, the desktop is captured
    program by program as usual, leaving Live out.
  - Desktop, application and web widget channels already play on your device, so monitoring them
    sounds twice. With speakers instead of headphones, a microphone picks the monitor up again;
    so does a virtual device that records what you hear (such as "Stereo Mix") when it is a source.
- Every video, playlist and overlay with sound has a mixer channel of its own, and so do alerts
  ("Alerts") and the stinger transition ("Stinger"). They start from the level the single "Media"
  channel had. "Alerts" is monitored unless you turn that off, which is how you hear them; alert
  sounds need FFmpeg.
- Next to a playlist's channel: track name, progress bar (drag it to jump), elapsed and remaining
  time, previous, play/pause, stop (back to the start of the track) and next. Over MCP:
  `music_control`, and `get_state` gives each playlist's `player`.
- Recordings are written as MKV and turned into MP4 (without re-encoding) when they end. The MKV is
  deleted once the MP4 is ready; it stays if FFmpeg is missing or fails.
- Rotate a source from its menu or the Transform dialog; a rotated one is moved with the pointer
  but not resized with it.
- After a stream, Stream Controls shows its length, peak viewers, dropped frames and reconnects.
- Settings > Connections > Chat commands answers `!name` in your own chat.
- Ctrl+Z / Ctrl+Y (or the title bar) undo and redo.
- Settings > Hotkeys: system-wide shortcuts for streaming, recording, mute and scenes.
- `cargo run -p live-audio --example audio_probe` lists devices and applications with sound.
- Settings > Chat commands > Text to speech reads `!tts message` aloud, from any
  chat. It is off by default. The voice (Supertonic 3, about 145 MB, downloaded
  on request) runs on this PC. Each viewer waits between messages, at most five
  wait their turn, links are left out, and **Skip TTS** in the chat panel cuts
  the current one. Its volume and mute are the `TTS` channel of the mixer.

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
- Recordings are written to `%USERPROFILE%\Videos\Live` (or `LIVE_RECORD_DIR`) as MP4.
- Scenes panel > Import OBS reads a collection from `%APPDATA%\obs-studio\basic\scenes`.
- `cargo run -p live-engine --example headless_check -- <collection.json> <out_dir>` exercises the
  engine without a window (set `LIVE_CONFIG_DIR` and `LIVE_RECORD_DIR` to scratch folders).
