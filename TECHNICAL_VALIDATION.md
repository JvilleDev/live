# Technical validation

## Validated
- **Toolchain**: machine had only Rust GNU; windows-rs failed (`dlltool` missing). Installed VS 2022 Build Tools + Windows 11 SDK 26100 and MSVC Rust toolchain; builds OK.
- **WGC**: `capture_probe` captured a real 1920x1032 window on the RTX 4060 at ~30 fps (window's own redraw rate), non-black readback. Frames stay on GPU; one CopyResource per frame. `IsBorderRequired(false)` is best-effort.
- **gpui-kit 0.13**: compiles on Windows MSVC. Dock supports splits/tabs/drag/zoom/lock/persistence. `gpui-kit` is an umbrella over gpui-pre + gpui-component; `windows` 0.62 is pinned to match.

## Not validated yet
- Valorant capture (game was not running).
- GPUI preview of a D3D11 texture (likely needs a shared-handle surface or low-rate readback thumbnail).
- Floating native windows / multi-monitor docking: not in the dock API; needs custom detach to a second GPUI window.
- NVENC with D3D11 input (candidate: `nvidia-video-codec-sdk` 0.4 or FFmpeg `h264_nvenc` with hw frames).
- FFmpeg (`ffmpeg-next` 9.1, 7.0.2 CLI present; license/linking untested), WebM alpha (NVDEC alpha unverified; plan: libvpx software decode).
- Discord RPC command availability and authorization.

## Validated 2026-12-09 (second pass)
- **NVENC on RTX 4060 (driver 621.47)**: `nvEncodeAPI64.dll` present. FFmpeg 7.0.2 `h264_nvenc` encoded 1080p60 with the spec's settings (P5, hq, CBR 6500k, 2 B-frames, no lookahead, spatial AQ, NV12, GOP 120) successfully. `hevc_nvenc` and `av1_nvenc` also initialise. Synthetic source only: NOT yet fed from a D3D11 texture or measured for performance.
- **WebM alpha (the user's `jvillepb-stinger.webm`)**: VP9 1920x1080@60, 66 frames, `ALPHA_MODE=1`. FFmpeg's native VP9 decoder (the path hardware/NVDEC would use) exposes **no alpha plane** (`alphaextract`: "Requested planes not available"). With the `libvpx-vp9` decoder alpha is present (min alpha 0; 20 of 66 frames contain transparency). **Decision: decode alpha WebM in software with libvpx and upload RGBA/YUVA textures; use NVDEC only for opaque video.** FFmpeg must be built with libvpx for linking.
- **UI theme**: dark theme in the spirit of OBS "Yami" (neutral grays, subtle borders, red accent) applied over gpui-component, which defaults to light mode. Rendered and checked visually: dock layout with 6 tab groups displays correctly. A thin white strip at the very top of the window (native title bar area) is not yet themed.

## Validated 2026-12-09 (third pass): capture -> compositor -> NVENC vertical slice
`cargo run -p live-encoder --example capture_to_h264 -- "<window>" 10 out.h264` (debug build, RTX 4060, window "Claude" 1920x1032):
- WGC texture -> D3D11 compositor (letterbox into 1920x1080 BGRA slot) -> NVENC H.264 via a native D3D11 session (no CPU readback, no FFmpeg). `nvEncodeAPI64.dll` is loaded at runtime; bindings (SDK 12.1 headers, MIT) vendored in `live-encoder/src/sys`.
- Output clock 59.9 fps from a 60 Hz timer while capture delivered 30.7 fps: 296 of 600 ticks reused the latest frame. 0 dropped, 600/600 frames encoded.
- ffprobe of the result: H.264 High, 1920x1080, 2 B-frames, BT.709 primaries/transfer/matrix, `tv` (limited) range, exactly 5 IDR frames in 10 s (2 s GOP, 120 frames).
- Composition GPU time (D3D11 timestamp queries): 0.243 ms. EncodePicture CPU time avg 5.9 ms / max 23 ms in a debug build (includes synchronous wait; not representative of release).
- Actual bitrate was 1221 kbps because the content was nearly static; NVENC CBR does not pad. Not a saturated-bitrate test.
- Limitation: NVENC is given BGRA and converts to NV12 internally. A dedicated NV12 shader pass is still planned. No RTMPS, audio or A/V sync yet.
- Engineering note: bindgen NVENC structs contain enums without a zero variant, so `mem::zeroed` panics in debug; a `write_bytes`-based helper is used (same as the bindgen `Default` impls).

## Validated 2026-12-09 (fourth pass): audio + RTMP publishing
Test: `stream_to_rtmp` (debug build) publishing 15 s of 1080p60 window capture + system audio to a local RTMP server (ffmpeg `-listen 1`), then probing the received FLV.
- **Protocol**: own RTMP client (handshake, chunk stream, AMF0 connect/createStream/publish, FLV H.264/AAC tags, graceful FCUnpublish/deleteStream). ffmpeg received H.264 High 1920x1080 60 fps + AAC-LC 48 kHz stereo. 900 video frames sent, 0 dropped at encoder or network.
- **Timestamps**: DTS derived from decode order, PTS = (tick + reorder delay); no PTS<DTS violations. Last video DTS 14.983 s vs last audio 14.956 s; measured audio-clock drift -34 ms over 15 s (about one pending 21 ms AAC frame, not drift growth). Audio uses its own sample clock anchored to the device's first-sample QPC timestamp.
- **Audio**: WASAPI shared-mode event-driven capture (mic and loopback) converted by WASAPI to 48 kHz f32 stereo, wait-free SPSC ring to a mixer with per-source gain/mute/peak/RMS/clip meters and a soft limiter; AAC-LC via the Windows Media Foundation MFT at 160 kbps. A 440 Hz test tone played through the default output was captured via loopback and arrived in the FLV (max -26.9 dB). The default microphone delivered only silence in the test (meter 0.000): mic level metering is therefore **not yet verified with real signal**.
- **RTMPS**: TCP + TLS (Schannel via native-tls) + RTMP handshake against Twitch's public ingest host succeeded in 423 ms. A real publish to Twitch was NOT attempted (needs the user's stream key; supply it via `LIVE_RTMP_URL`, it is never printed).
- **Gaps**: publisher does not read server messages after publish (no acknowledgement handling); reconnection logic exists but was not exercised by a network fault test; no WASAPI process loopback (app-specific audio), device selection or hotplug recovery; no noise gate/suppression/compressor/sidechain yet; Enhanced RTMP (HEVC/AV1 in FLV) not implemented.

## Validated 2026-12-09 (fifth pass): engine wired into the app
- New crate `live-engine` owns capture, compositor, NVENC, audio and the publisher on its own threads; the UI only sends `Command`s and reads 10 Hz `Snapshot`s.
- `engine_probe` example and the running debug app: window capture of a real window at 59.9 fps, 640x360 preview via double-buffered staging readback at 30 fps (composition 0.13-0.44 ms GPU), process CPU/RAM from Windows counters. Mic/desktop meters read -96 dB (silence) since nothing was playing; metrics that cannot be measured (GPU 3D %, NVENC %, VRAM, output fps while idle) show `Unavailable`.
- UI panels now real: Sources (live window list, click to capture), Preview, Audio Mixer (meters + mute), Performance, Stream controls, Stream Info, Properties. Everything else is an explicit "Not available yet" state. Stream key entry is not implemented: the key is taken from `LIVE_RTMP_URL` at launch.
- Not yet verified from the UI: an actual Start Streaming click (the engine path mirrors the validated `stream_to_rtmp` example), mute button effect on the stream.

## Validated 2026-12-09 (sixth pass): scenes, sources and MCP
- Scenes and items live in `%APPDATA%\Live\studio.json` and drive the compositor (window capture, image, solid color; position, size, opacity, visibility, order).
- MCP exercised against a running debug app: initialize, 14 tools listed, request without token gets 401, color/image/window sources added and moved, program screenshot returned as PNG and inspected, `start_stream` refused by default, invalid fps rejected.
- Not verified: image file picker and add-source menu clicks, MCP from a real agent client, `start_stream` against Twitch.
- Known issue: the "Composition GPU" metric sometimes reads ~30-65 ms, implausible for these few draws; the timestamp query needs investigation before that number is trusted.
- Not implemented: crop, rotation, filters, text sources, nested-scene rendering.
