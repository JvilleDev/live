//! Text rasterization with GDI into straight-alpha BGRA, using any installed or bundled font.

use crate::fonts;
use live_scene::TextStyle;
use windows::Win32::{
    Foundation::{COLORREF, LPARAM, SIZE},
    Graphics::Gdi::*,
};

pub type Bitmap = (u32, u32, Vec<u8>);

/// A piece of one line drawn in a single color.
struct Run {
    x: i32,
    y: i32,
    w: i32,
    text: Vec<u16>,
    rgb: [u8; 3],
}

/// A device context with the requested font selected.
struct Canvas {
    dc: HDC,
    font: HFONT,
    old: HGDIOBJ,
    line_height: i32,
}

/// Make the bundled fonts available to GDI in this process, once.
fn register_bundled() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for data in fonts::STREAM_FILES {
            let mut count = 0u32;
            // SAFETY: `data` is a whole font file of the given length, and `count` outlives the call.
            let handle = unsafe { AddFontMemResourceEx(data.as_ptr().cast(), data.len() as u32, None, &mut count) };
            if handle.is_invalid() {
                tracing::warn!("a bundled font could not be loaded");
            }
        }
    });
}

impl Canvas {
    fn new(style: &TextStyle) -> Self {
        register_bundled();
        let mut face = [0u16; 32];
        for (to, from) in face.iter_mut().zip(style.font.encode_utf16().take(31)) {
            *to = from;
        }
        // SAFETY: `face` is NUL-terminated (at most 31 units copied); objects are released in Drop.
        unsafe {
            let dc = CreateCompatibleDC(None);
            // A positive height is the cell height, which is what OBS uses.
            let font = CreateFontW(
                style.size.clamp(8, 400) as i32,
                0,
                0,
                0,
                style.weight.clamp(100, 900) as i32,
                style.italic as u32,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                windows::core::PCWSTR(face.as_ptr()),
            );
            let old = SelectObject(dc, font.into());
            let mut metrics = TEXTMETRICW::default();
            let _ = GetTextMetricsW(dc, &mut metrics);
            Self { dc, font, old, line_height: metrics.tmHeight.max(1) }
        }
    }

    fn width(&self, text: &[u16]) -> i32 {
        let mut size = SIZE::default();
        // SAFETY: valid DC and slice.
        let _ = unsafe { GetTextExtentPoint32W(self.dc, text, &mut size) };
        size.cx
    }

    /// Draw the runs into a `width` x `height` bitmap. Text is rendered white on black to obtain
    /// coverage (the alpha channel), then each run's rectangle takes its color.
    fn paint(&self, runs: &[Run], width: i32, height: i32) -> Result<Bitmap, String> {
        let (width, height) = (width.clamp(1, 8192), height.clamp(1, 8192));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: the DIB bits are only read while the bitmap is alive and within
        // width*height*4 bytes.
        unsafe {
            let bmp = CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).map_err(|e| e.to_string())?;
            let old = SelectObject(self.dc, bmp.into());
            SetTextColor(self.dc, COLORREF(0x00ff_ffff));
            SetBkMode(self.dc, TRANSPARENT);
            for r in runs {
                let _ = TextOutW(self.dc, r.x, r.y, &r.text);
            }
            let _ = GdiFlush();
            let src = std::slice::from_raw_parts(bits as *const u8, (width * height * 4) as usize);
            let mut out = vec![0u8; src.len()];
            for r in runs {
                for y in r.y.max(0)..(r.y + self.line_height).min(height) {
                    // A little slack for italic overhang.
                    for x in r.x.max(0)..(r.x + r.w + self.line_height / 4).min(width) {
                        let i = ((y * width + x) * 4) as usize;
                        out[i..i + 4].copy_from_slice(&[r.rgb[2], r.rgb[1], r.rgb[0], src[i + 1]]);
                    }
                }
            }
            SelectObject(self.dc, old);
            let _ = DeleteObject(bmp.into());
            Ok((width as u32, height as u32, out))
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: releases the objects created in `new`.
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.font.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Render `text` (may contain newlines); the bitmap is as large as the text.
pub fn rasterize(text: &str, style: &TextStyle) -> Result<Bitmap, String> {
    let canvas = Canvas::new(style);
    let runs: Vec<Run> = text
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            let text: Vec<u16> = line.trim_end_matches('\r').encode_utf16().collect();
            Run { x: 2, y: 2 + i as i32 * canvas.line_height, w: canvas.width(&text), text, rgb: style.color }
        })
        .collect();
    let width = runs.iter().map(|r| r.w).max().unwrap_or(0) + 4 + canvas.line_height / 4;
    canvas.paint(&runs, width, runs.len() as i32 * canvas.line_height + 4)
}

/// Centered lines on a dark plate inside a fixed-size, otherwise transparent box.
pub fn rasterize_alert(text: &str, style: &TextStyle, width: u32, height: u32) -> Result<Bitmap, String> {
    let canvas = Canvas::new(style);
    let (width, height) = (width.clamp(64, 4096) as i32, height.clamp(64, 4096) as i32);
    let pad = canvas.line_height / 3;
    let lines: Vec<Vec<u16>> = text
        .split('\n')
        .map(|l| {
            let mut units: Vec<u16> = l.encode_utf16().collect();
            while units.len() > 1 && canvas.width(&units) > width - 2 * pad {
                units.truncate(units.len() * 3 / 4);
            }
            units
        })
        .collect();
    let block = lines.len() as i32 * canvas.line_height;
    let top = (height - block) / 2;
    let widest = lines.iter().map(|l| canvas.width(l)).max().unwrap_or(0);
    let runs: Vec<Run> = lines
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let w = canvas.width(&text);
            Run { x: (width - w) / 2, y: top + i as i32 * canvas.line_height, w, text, rgb: style.color }
        })
        .collect();
    let (w, h, mut px) = canvas.paint(&runs, width, height)?;
    let plate_x = ((width - widest) / 2 - pad).max(0)..((width + widest) / 2 + pad).min(width);
    for y in (top - pad).max(0)..(top + block + pad).min(height) {
        for x in plate_x.clone() {
            let i = ((y * width + x) * 4) as usize;
            // Text over a mostly opaque dark plate (BGRA, straight alpha).
            let ink = px[i + 3] as u32;
            for c in 0..3 {
                px[i + c] = ((px[i + c] as u32 * ink + [25, 23, 22][c] * (255 - ink)) / 255) as u8;
            }
            px[i + 3] = (ink + 215 * (255 - ink) / 255) as u8;
        }
    }
    Ok((w, h, px))
}

/// `text` broken into lines no wider than `room`; the bitmap is as wide as the longest line.
pub fn rasterize_wrapped(text: &str, style: &TextStyle, room: u32) -> Result<Bitmap, String> {
    rasterize_wrapped_hiding(text, style, room, &[])
}

/// Like [`rasterize_wrapped`], leaving blank the words whose index is set in `hidden`. They keep
/// their room, so the other words are exactly where they are with every word drawn.
pub fn rasterize_wrapped_hiding(text: &str, style: &TextStyle, room: u32, hidden: &[bool]) -> Result<Bitmap, String> {
    let canvas = Canvas::new(style);
    let room = room.clamp(32, 4096) as i32;
    let units = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let mut lines: Vec<String> = vec![String::new()];
    for word in text.split_whitespace() {
        let mut word: String = word.to_string();
        // A word wider than the box is cut.
        while word.chars().count() > 1 && canvas.width(&units(&word)) > room {
            word = word.chars().take(word.chars().count() * 3 / 4).collect();
        }
        let line = lines.last_mut().expect("never empty");
        let joined = if line.is_empty() { word.clone() } else { format!("{line} {word}") };
        if line.is_empty() || canvas.width(&units(&joined)) <= room {
            *line = joined;
        } else {
            lines.push(word);
        }
    }
    let runs: Vec<Run> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let text = units(line);
            Run { x: 0, y: i as i32 * canvas.line_height, w: canvas.width(&text), text, rgb: style.color }
        })
        .collect();
    let width = runs.iter().map(|r| r.w).max().unwrap_or(0) + canvas.line_height / 4;
    let (width, height, mut px) = canvas.paint(&runs, width, runs.len() as i32 * canvas.line_height)?;
    let mut index = 0;
    for (row, line) in lines.iter().enumerate() {
        let mut start = 0;
        for word in line.split(' ').filter(|word| !word.is_empty()) {
            if hidden.get(index) == Some(&true) {
                let left = canvas.width(&units(&line[..start])).max(0) as u32;
                let right = (canvas.width(&units(&line[..start + word.len()])).max(0) as u32).min(width);
                let top = row as u32 * canvas.line_height as u32;
                for y in top..(top + canvas.line_height as u32).min(height) {
                    for x in left..right {
                        px[((y * width + x) * 4 + 3) as usize] = 0;
                    }
                }
            }
            start += word.len() + 1;
            index += 1;
        }
    }
    Ok((width, height, px))
}

/// Installed and bundled font family names, sorted.
pub fn font_families() -> Vec<String> {
    register_bundled();
    unsafe extern "system" fn collect(font: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, data: LPARAM) -> i32 {
        // SAFETY: GDI passes a valid LOGFONTW; `data` is the Vec given to the enumeration below.
        let (font, out) = unsafe { (&*font, &mut *(data.0 as *mut Vec<String>)) };
        let len = font.lfFaceName.iter().position(|&c| c == 0).unwrap_or(font.lfFaceName.len());
        let name = String::from_utf16_lossy(&font.lfFaceName[..len]);
        // "@Name" are the rotated variants for vertical writing.
        if !name.starts_with('@') {
            out.push(name);
        }
        1
    }
    // GDI does not enumerate fonts loaded from memory.
    let mut out: Vec<String> = fonts::FOR_STREAM.map(String::from).to_vec();
    // SAFETY: the callback only runs during this call.
    unsafe {
        let dc = CreateCompatibleDC(None);
        let all = LOGFONTW { lfCharSet: DEFAULT_CHARSET, ..Default::default() };
        EnumFontFamiliesExW(dc, &all, Some(collect), LPARAM(&mut out as *mut _ as isize), 0);
        let _ = DeleteDC(dc);
    }
    out.sort_by_key(|n| n.to_lowercase());
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(font: &str, color: [u8; 3]) -> TextStyle {
        TextStyle { font: font.into(), size: 48, color, ..Default::default() }
    }

    #[test]
    fn text_has_ink_and_transparency() {
        let (w, h, px) = rasterize("Live 12:00", &style("Segoe UI", [255, 0, 0])).unwrap();
        assert!(w > 100 && h > 40);
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert!(px.chunks_exact(4).any(|p| p[3] > 200 && p[..3] == [0, 0, 255]));
        assert!(px.chunks_exact(4).any(|p| p[3] == 0));
    }

    #[test]
    fn the_font_choice_changes_the_picture() {
        let fonts = font_families();
        assert!(fonts.iter().any(|f| f == "Consolas") && fonts.iter().any(|f| f == "Arial"));
        let a = rasterize("iiii WWWW", &style("Consolas", [255; 3])).unwrap();
        let b = rasterize("iiii WWWW", &style("Arial", [255; 3])).unwrap();
        assert_ne!((a.0, a.2), (b.0, b.2));
    }

    #[test]
    fn alert_is_centered_on_a_plate() {
        let (w, h, px) = rasterize_alert("Hola\nAnn", &style("Segoe UI", [255; 3]), 600, 300).unwrap();
        assert_eq!((w, h), (600, 300));
        assert_eq!(px[3], 0);
        let middle = ((150 * 600 + 300) * 4) as usize;
        assert!(px[middle + 3] >= 215);
    }

    #[test]
    fn long_text_wraps_inside_the_room() {
        let (w, h, _) = rasterize_wrapped("one two three four five six seven eight nine ten", &style("Segoe UI", [255; 3]), 120).unwrap();
        let one = rasterize_wrapped("one", &style("Segoe UI", [255; 3]), 120).unwrap();
        assert!(w <= 120 + one.1 && h >= one.1 * 2);
    }
}
