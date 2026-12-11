#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // The UI library asks for a font that does not exist on purpose (to learn the fallback), which
    // gpui reports as a warning.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,gpui::text_system=error".into()))
        .init();
    tracing::info!("Live starting");
    live_ui::run();
}
