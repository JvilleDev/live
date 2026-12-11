# Roadmap

- [x] Phase 0 (partial): MSVC build, WGC capture validated, GPUI dock evaluated
- [ ] Phase 0 remaining: GPUI<->D3D11 preview interop, NVENC from a D3D11 texture, FFmpeg+libvpx linking from Rust, Discord RPC PoC, capture of Valorant (NVENC encode and WebM alpha behaviour already validated, see TECHNICAL_VALIDATION.md)
- [~] Phase 1: workspace, scene model, layout persistence done; floating windows, named workspaces, scene collection persistence, config files pending
- [~] Phase 2: D3D11 compositor (single and multi-layer, alpha, letterbox, GPU timing) and frame scheduler slice done; preview, image sources, scene-driven rendering, metrics panel pending
- [~] Phase 3: NVENC H.264, WASAPI (mic + loopback), mixer, AAC (Media Foundation), A/V sync and an own RTMP/RTMPS client (queue, drops, reconnect logic) validated against a local RTMP server. Pending: real Twitch test with a stream key, process-loopback app audio, fault-injection reconnect test, audio filters, device selection and hotplug
- [ ] Phase 4: media/WebM alpha, nested scenes UI, transitions, PNG-Tuber, filters, music, countdown, global overlays
- [ ] Phase 5: Discord overlay, Twitch chat/alerts, OBS importer
- [ ] Phase 6: benchmarks vs OBS

Next concrete step: stream-key entry UI, scene-driven rendering (live-scene -> compositor), process-loopback audio, fault-injected reconnect test.

## Status on 2026-12-09

Done: window and display capture, image, video (through FFmpeg, no sound), text with any installed
font, countdown (duration or time of day, end text, next scene, pause/reset), color,
two-image avatar, nested scenes, crop, fade/cut transitions, noise gate and compressor, FLV
recording, scene collections and profiles as in OBS, import from an installed OBS (collections,
profiles, countdown script, web widgets), read-only Twitch
chat (panel and on-screen source), web page sources (hidden Microsoft Edge: Streamlabs widgets,\nDiscord StreamKit), a scene shown over all others, Twitch sign-in (viewers, title/category, sending chat, stream
key) and on-screen alerts (text only, no sound or image), MCP control.

Added later the same day: device selection and per-channel volume, per-application audio, video
sound and music playlist, camera (FFmpeg/DirectShow) and slideshow sources, mouse editing in the
preview, rename/reorder/duplicate/lock, undo, system-wide hotkeys.

Not done: local-file web sources, sound and images for the built-in alerts, noise suppression,
rotation, hand-drawn avatar transitions, thumbnails in Add source, local monitoring of media
sound, floating windows.

Not verified: the new preview, mixer, hotkey and source dialogs on screen; an opened camera; a
hotkey press; a real Twitch broadcast; a completed Twitch sign-in and real alerts; the newest UI (dialog, chat, recording and filter controls).
