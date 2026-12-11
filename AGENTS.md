# Agent guide
- Build/test in debug: `cargo build`, `cargo test`. Do not run release builds unless asked.
- MSVC toolchain only (`rust-toolchain.toml`).
- No fake data, fake metrics or simulated streaming in production code; mark unimplemented UI as such.
- Unsafe only in FFI-facing code with a `SAFETY` comment. No DLL injection or game hooks.
- Panel names and layout schema are persisted: bump `LAYOUT_VERSION` on incompatible changes.
- Never log tokens or stream keys.
