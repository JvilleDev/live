//! Windows capture backends. Currently: Windows Graphics Capture (WGC) for windows.
//!
//! Frames stay on the GPU: each WGC frame is copied (GPU-to-GPU) into a persistent texture owned
//! by this crate; the pool buffer is released immediately. No CPU readback happens on the capture
//! path. `read_back_bgra` and `snapshot` are for still pictures and diagnostics only.

#[cfg(windows)]
mod d3d;
#[cfg(windows)]
mod monitors;
#[cfg(windows)]
mod wgc;
#[cfg(windows)]
mod windows_list;

#[cfg(windows)]
pub use d3d::{D3dContext, GpuInfo};
#[cfg(windows)]
pub use monitors::{MonitorInfo, enumerate_monitors};
#[cfg(windows)]
pub use wgc::{CaptureStats, FrameInfo, WindowCapture, set_capture_rate, snapshot};
#[cfg(windows)]
pub use windows_list::{WindowInfo, enumerate_windows, is_noise};

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("windows API error: {0}")]
    Windows(String),
    #[error("Windows Graphics Capture is not supported on this system")]
    Unsupported,
    #[error("window not found: {0}")]
    WindowNotFound(String),
}

#[cfg(windows)]
impl From<windows::core::Error> for CaptureError {
    fn from(e: windows::core::Error) -> Self {
        CaptureError::Windows(e.to_string())
    }
}
