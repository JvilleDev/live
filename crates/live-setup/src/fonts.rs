//! The fonts the installer shares with Live (see `assets/fonts`).

/// Body text, labels and buttons.
pub const TEXT: &str = "Geologica Roman";
/// Paths and versions.
pub const MONO: &str = "Azeret Mono";

/// Every bundled font file, for the interface to load.
pub fn files() -> impl Iterator<Item = &'static [u8]> {
    const FILES: [&[u8]; 5] = [
        include_bytes!("../../../assets/fonts/Geologica-Regular.ttf"),
        include_bytes!("../../../assets/fonts/Geologica-Medium.ttf"),
        include_bytes!("../../../assets/fonts/Geologica-SemiBold.ttf"),
        include_bytes!("../../../assets/fonts/Geologica-Bold.ttf"),
        include_bytes!("../../../assets/fonts/AzeretMono.ttf"),
    ];
    FILES.into_iter()
}
