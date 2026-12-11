use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=live.rc");
    println!("cargo:rerun-if-changed=../../assets/live.ico");
    println!("cargo:rerun-if-changed=../../scripts/mcp-connect.ps1");
    println!("cargo:rerun-if-env-changed=LIVE_SETUP_PAYLOAD");
    // Resource id 1 is the icon GPUI gives the window and the taskbar.
    embed_resource::compile("live.rc", embed_resource::NONE).manifest_optional().expect("embed icon");

    // The installer carries a built live.exe; its path comes from LIVE_SETUP_PAYLOAD.
    let payload = env::var_os("LIVE_SETUP_PAYLOAD")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .and_then(|p| std::path::absolute(&p).ok())
        .filter(|p| p.is_file());
    let source = match &payload {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", path.display());
            format!("pub static LIVE_EXE: Option<&[u8]> = Some(include_bytes!({:?}));\n", path.to_string_lossy())
        }
        None => {
            println!("cargo:warning=LIVE_SETUP_PAYLOAD is unset or not a file: live-setup is built without live.exe and cannot install");
            "pub static LIVE_EXE: Option<&[u8]> = None;\n".to_string()
        }
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("payload.rs");
    fs::write(out, source).expect("write payload.rs");
}
