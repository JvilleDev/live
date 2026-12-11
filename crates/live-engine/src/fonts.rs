//! The fonts that ship with Live (see `assets/fonts`). Change the families here.

/// Body text, labels and buttons; also the default of new text sources.
pub const TEXT: &str = "Geologica Roman";
/// Headings and big figures.
pub const TITLE: &str = "Geologica Roman";
/// Code, addresses and sign-in codes.
pub const MONO: &str = "Azeret Mono";

/// The families that text drawn on the stream can use. `MONO` is a variable font, whose weights
/// GDI cannot pick, so it is left to the interface.
pub(crate) const FOR_STREAM: [&str; 1] = [TEXT];

pub(crate) const STREAM_FILES: [&[u8]; 4] = [
    include_bytes!("../../../assets/fonts/Geologica-Regular.ttf"),
    include_bytes!("../../../assets/fonts/Geologica-Medium.ttf"),
    include_bytes!("../../../assets/fonts/Geologica-SemiBold.ttf"),
    include_bytes!("../../../assets/fonts/Geologica-Bold.ttf"),
];

/// Every bundled font file, for the interface to load.
pub fn files() -> impl Iterator<Item = &'static [u8]> {
    let mono: &'static [u8] = include_bytes!("../../../assets/fonts/AzeretMono.ttf");
    STREAM_FILES.into_iter().chain([mono])
}
