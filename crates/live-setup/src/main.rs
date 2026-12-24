#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ffmpeg;
mod fonts;
mod install;
mod payload;
mod system;
mod ui;

fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--update")) {
        if let Some(path) = args.next() {
            install::update(std::path::Path::new(&path));
        }
        return;
    }
    let uninstall = std::env::args().any(|a| a == "--uninstall");
    ui::run(if uninstall { ui::Mode::Uninstall } else { ui::Mode::Install });
}
