fn main() {
    println!("cargo:rerun-if-changed=live.rc");
    println!("cargo:rerun-if-changed=../../assets/live.ico");
    // Resource id 1 is the icon GPUI gives the window and the taskbar.
    embed_resource::compile("live.rc", embed_resource::NONE).manifest_optional().expect("embed icon");
}
