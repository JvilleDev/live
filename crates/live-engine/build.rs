//! Gives the program the Restream application it ships with, so anyone can sign in without
//! registering their own. The values come from the environment (CI) or from `restream.env` at the
//! repository's root, which git ignores. Without them the app asks each user for an application.

use std::path::Path;

const NAMES: [&str; 2] = ["LIVE_RESTREAM_CLIENT_ID", "LIVE_RESTREAM_CLIENT_SECRET"];

fn main() {
    let file = Path::new("../../restream.env");
    println!("cargo:rerun-if-changed=build.rs");
    // A missing file would make cargo run this on every build.
    if file.exists() {
        println!("cargo:rerun-if-changed=../../restream.env");
    }
    let text = std::fs::read_to_string(file).unwrap_or_default();
    for name in NAMES {
        println!("cargo:rerun-if-env-changed={name}");
        let written = text.lines().find_map(|line| line.trim().strip_prefix(name)?.trim_start().strip_prefix('=').map(str::trim));
        let value = std::env::var(name).ok().filter(|v| !v.trim().is_empty()).or_else(|| written.map(str::to_string));
        if let Some(value) = value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
            println!("cargo:rustc-env={name}={value}");
        }
    }
}
