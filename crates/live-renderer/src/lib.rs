//! GPU compositor (Direct3D 11). Draws textured, alpha-blended layers into a render target.
//!
//! Takes a device/context from the caller so one D3D device is shared by capture, composition and
//! encoding. Everything stays on the GPU; the only CPU work is issuing draw calls.

#[cfg(windows)]
mod compositor;
#[cfg(windows)]
mod preview;
#[cfg(windows)]
pub use preview::PreviewReader;
#[cfg(windows)]
pub use compositor::{Compositor, Layer, Wipe, Look};

/// A rounded box that cuts the corners of a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Round {
    /// x, y, width and height of the box, as fractions of the layer's `dest`.
    pub frame: [f32; 4],
    /// Corner radius in target pixels; 0 cuts nothing.
    pub radius: f32,
}

impl Default for Round {
    fn default() -> Self {
        Self { frame: [0.0, 0.0, 1.0, 1.0], radius: 0.0 }
    }
}

/// Axis-aligned rectangle in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Largest rectangle with the source aspect ratio that fits the canvas, centred (letterbox).
pub fn fit_rect(src_w: u32, src_h: u32, canvas_w: u32, canvas_h: u32) -> Rect {
    let (sw, sh, cw, ch) = (src_w as f32, src_h as f32, canvas_w as f32, canvas_h as f32);
    let s = (cw / sw).min(ch / sh);
    let (w, h) = (sw * s, sh * s);
    Rect { x: (cw - w) / 2.0, y: (ch - h) / 2.0, w, h }
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("windows API error: {0}")]
    Windows(String),
    #[error("shader compilation failed: {0}")]
    Shader(String),
}

#[cfg(windows)]
impl From<windows::core::Error> for RenderError {
    fn from(e: windows::core::Error) -> Self {
        RenderError::Windows(e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_wide_and_tall() {
        let r = fit_rect(1920, 1032, 1920, 1080);
        assert!((r.w - 1920.0).abs() < 0.01 && (r.h - 1032.0).abs() < 0.01 && (r.y - 24.0).abs() < 0.01);
        let r = fit_rect(1000, 2000, 1920, 1080);
        assert!((r.h - 1080.0).abs() < 0.01 && (r.w - 540.0).abs() < 0.01 && (r.x - 690.0).abs() < 0.01);
    }
}
