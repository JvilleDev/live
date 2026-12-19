//! What the installer carries: `live.exe` (embedded at build time) and the MCP helper script.

include!(concat!(env!("OUT_DIR"), "/payload.rs")); // defines `LIVE_EXE` and `LIVE_VCAM`

/// Script behind the optional "Conectar Live con Claude Code" shortcut.
pub const MCP_SCRIPT: &str = include_str!("../../../scripts/mcp-connect.ps1");

/// The embedded `live.exe`, or `None` when the installer was built without `LIVE_SETUP_PAYLOAD`.
pub fn live_exe() -> Option<&'static [u8]> {
    LIVE_EXE
}

/// The virtual camera's DLL, present whenever `live_exe` is.
pub fn live_vcam() -> Option<&'static [u8]> {
    LIVE_VCAM
}

/// Bytes the installation takes: live.exe + this setup exe (copied as uninstall.exe) + mcp-connect.ps1.
pub fn install_size_bytes() -> u64 {
    let live = live_exe().map_or(0, |b| b.len() as u64);
    let setup = std::env::current_exe().and_then(std::fs::metadata).map_or(0, |m| m.len());
    live + setup + (live_vcam().map_or(0, <[u8]>::len) + MCP_SCRIPT.len()) as u64
}
