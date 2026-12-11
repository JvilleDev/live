# Performance

No benchmarks yet. Only measured number so far: WGC capture delivered ~30 fps from a 1920x1032 window (limited by that window's redraw rate) on RTX 4060, debug harness.
Metrics policy: unavailable metrics use `Metric::Unavailable`, never zero. Targets (aspirational): comp < 2-3 ms, CPU < 5%, VRAM < 400 MB. Phase 6 compares against OBS (game avg/1% low FPS, CPU/GPU, dropped frames, A/V drift).

## Measurements (debug build, RTX 4060, 2026-12-09) - capture_to_h264, 10 s, 1080p60
| Metric | Value |
|---|---|
| Output FPS | 59.9 (600 ticks, 0 dropped) |
| Capture FPS | 30.7 (source window redraw rate) |
| Ticks reusing latest frame | 296 / 600 |
| Composition GPU time | 0.243 ms |
| EncodePicture CPU time | avg 5.9 ms, max 23 ms (debug) |
| Actual bitrate | 1221 kbps (static content; CBR target 6500) |
Not measured yet: CPU %, GPU %, VRAM, RAM, game FPS impact. Re-run in release builds when permitted.

## Streaming run (debug build, 15 s, local RTMP sink)
| Metric | Value |
|---|---|
| Output FPS | 59.9 (900 ticks) |
| Frames dropped (encoder / network) | 0 / 0 |
| Audio frames sent / dropped | 702 / 0 |
| A/V clock drift | -34 ms (one pending AAC frame) |
| Average sent bitrate | 1565 kbps (mostly static content; target 6500) |
