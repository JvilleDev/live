//! H.264 encoders fed from Direct3D 11 textures, and AAC.
//!
//! [`VideoEncoder`] picks one of: NVENC (`nvEncodeAPI64.dll`, installed with the NVIDIA driver),
//! the GPU's Media Foundation encoder (AMD, Intel), or Microsoft's software encoder. All render
//! from a BGRA texture and produce Annex-B H.264 in BT.709 limited range.

#![allow(clippy::missing_safety_doc)]

#[cfg(windows)]
mod mf;
mod nv12;
#[cfg(windows)]
mod nvenc;
#[cfg(windows)]
mod video;
#[cfg(windows)]
pub mod aac;
#[cfg(windows)]
pub mod sys;

#[cfg(windows)]
pub use nvenc::NvencH264;
#[cfg(windows)]
pub use video::VideoEncoder;

use live_core::{EncoderChoice, VideoOutputConfig};

#[derive(Debug, Clone)]
pub struct EncodedPacket {
    pub data: Vec<u8>,
    /// The `pts` passed to `submit`.
    pub pts: u64,
    pub keyframe: bool,
}

/// Whether an Annex-B stream holds a NAL unit of this type.
fn has_nal(data: &[u8], kind: u8) -> bool {
    data.windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == kind)
}

#[derive(Debug, thiserror::Error)]
pub enum EncodeError {
    #[error("encoder unavailable: {0}")]
    Unavailable(String),
    #[error("NVENC call {call} failed: {status} {detail}")]
    Nvenc { call: &'static str, status: String, detail: String },
    #[error("the video encoder stopped: {0}")]
    Dead(String),
    #[error("windows API error: {0}")]
    Windows(String),
    #[error("no free input slot (encoder is behind): frame dropped")]
    NoFreeSlot,
    #[error("unsupported configuration: {0}")]
    Unsupported(String),
}

#[cfg(windows)]
impl From<windows::core::Error> for EncodeError {
    fn from(e: windows::core::Error) -> Self {
        EncodeError::Windows(e.to_string())
    }
}

/// Encoder settings derived from the user's output config.
#[derive(Debug, Clone)]
pub struct EncoderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub keyframe_interval_secs: u32,
    pub preset: u8,
    pub bframes: u8,
    pub lookahead: bool,
    pub adaptive_quantization: bool,
    pub choice: EncoderChoice,
}

impl From<&VideoOutputConfig> for EncoderSettings {
    fn from(c: &VideoOutputConfig) -> Self {
        Self {
            width: c.output_width,
            height: c.output_height,
            fps: c.fps,
            bitrate_kbps: c.bitrate_kbps,
            keyframe_interval_secs: c.keyframe_interval_secs,
            preset: c.nvenc_preset,
            bframes: c.bframes,
            lookahead: c.lookahead,
            adaptive_quantization: c.adaptive_quantization,
            choice: c.encoder,
        }
    }
}

/// GOP length in frames for the given settings.
pub fn gop_length(fps: u32, keyframe_interval_secs: u32) -> u32 {
    (fps * keyframe_interval_secs).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_defaults_give_120_frame_gop() {
        let s = EncoderSettings::from(&VideoOutputConfig::default());
        assert_eq!(gop_length(s.fps, s.keyframe_interval_secs), 120);
        assert_eq!((s.preset, s.bframes, s.lookahead), (5, 2, false));
    }
}
