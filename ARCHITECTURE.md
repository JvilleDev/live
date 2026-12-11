# Architecture

## Principles
Engine independent of UI; bounded queues; monotonic clock; output clock independent of capture/preview rates; GPU-resident frames; no injection or hooks (Vanguard-safe: only Windows Graphics Capture).

## Crates (current)
| Crate | Role |
|---|---|
| live-core | Output/encoder config defaults, `Metric<T>` (Unavailable != 0), errors |
| live-scene | Scene graph: sources vs. items, shared sources, nested scenes with cycle rejection, serde |
| live-capture | D3D11 device (prefers NVIDIA, then any GPU, then WARP), WGC window capture to a latest-frame GPU texture |
| live-renderer | D3D11 compositor: textured alpha-blended layers, letterbox, GPU timestamp timing |
| live-encoder | AAC-LC (Media Foundation) and H.264 on a D3D11 device: NVENC (vendored sys bindings), the GPU's Media Foundation encoder (AMD, Intel) or Microsoft's software encoder, chosen per profile or automatically |
| live-audio | WASAPI capture (mic, loopback), wait-free ring, mixer on its own sample clock, meters, limiter |
| live-stream | RTMP/RTMPS client, AMF0, FLV muxing, publisher thread (bounded queue, drop-until-keyframe, reconnect) |
| live-engine | Owns the pipeline; studio document (scenes, sources, settings), secrets (DPAPI), snapshots |
| live-mcp | Local MCP server over loopback HTTP with bearer token |
| live-ui | GPUI docking workspace (gpui-kit dock), panel kinds, layout persistence |
| live-app | Entry point (`live.exe`) |

Planned, created only when they hold code: live-media, live-avatar, live-integrations, live-importer.

## Video pipeline (target)
WGC -> D3D11 texture (one GPU copy out of the pool) -> compositor (D3D11) -> NV12 convert -> H.264 encoder -> RTMPS. The output thread ticks at the configured FPS and re-uses the latest frame when capture is slower.

## UI
`gpui-kit` 0.13 (bundles GPUI 0.3.x "gpui-pre" + gpui-component). Dock: nested splits, tab groups, drag, resize, lock, zoom, `dump`/`load` of a versioned `DockAreaState`. Layout is saved atomically to `%APPDATA%\Live\workspace.json`; corrupt or wrong-version files fall back to the default layout. Floating native windows are not provided by this dock (see TECHNICAL_VALIDATION.md).
