//! Shared types: output configuration, metrics and errors.

use serde::{Deserialize, Serialize};

/// A metric that may be unavailable. Never encode "unknown" as zero.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Metric<T> {
    Unavailable,
    Value(T),
}

impl<T> Metric<T> {
    pub fn value(&self) -> Option<&T> {
        match self {
            Metric::Value(v) => Some(v),
            Metric::Unavailable => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RateControl {
    Cbr,
    Vbr,
    Cqp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

/// Video output configuration. Defaults follow the project spec; every field is user-configurable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoOutputConfig {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub fps: u32,
    #[serde(default)]
    pub stream_delay_secs: u32,
    pub bitrate_kbps: u32,
    pub codec: Codec,
    pub rate_control: RateControl,
    pub keyframe_interval_secs: u32,
    /// Encoder preset, 1 (fastest) to 7 (best quality).
    pub nvenc_preset: u8,
    pub bframes: u8,
    pub lookahead: bool,
    pub adaptive_quantization: bool,
    #[serde(default)]
    pub encoder: EncoderChoice,
}

/// Which H.264 encoder to use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncoderChoice {
    /// The first that works: NVENC, then the GPU's encoder, then the CPU.
    #[default]
    Auto,
    Nvenc,
    /// The graphics card's encoder through Windows (AMD, Intel).
    Hardware,
    /// The CPU.
    Software,
}

impl EncoderChoice {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Nvenc, Self::Hardware, Self::Software];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Automatic",
            Self::Nvenc => "NVIDIA (NVENC)",
            Self::Hardware => "AMD / Intel GPU",
            Self::Software => "Software (CPU)",
        }
    }
}

impl Default for VideoOutputConfig {
    fn default() -> Self {
        Self {
            canvas_width: 1920,
            canvas_height: 1080,
            output_width: 1920,
            output_height: 1080,
            fps: 60,
            stream_delay_secs: 0,
            bitrate_kbps: 6500,
            codec: Codec::H264,
            rate_control: RateControl::Cbr,
            keyframe_interval_secs: 2,
            nvenc_preset: 5,
            bframes: 2,
            lookahead: false,
            adaptive_quantization: true,
            encoder: EncoderChoice::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioOutputConfig {
    pub sample_rate: u32,
    pub bitrate_kbps: u32,
}

impl Default for AudioOutputConfig {
    fn default() -> Self {
        Self { sample_rate: 48_000, bitrate_kbps: 160 }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LiveError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Serde(String),
    #[error("platform error: {0}")]
    Platform(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let c = VideoOutputConfig::default();
        assert_eq!((c.output_width, c.output_height, c.fps, c.bitrate_kbps), (1920, 1080, 60, 6500));
        assert_eq!(c.codec, Codec::H264);
        assert_eq!(c.rate_control, RateControl::Cbr);
        assert_eq!(AudioOutputConfig::default().bitrate_kbps, 160);
    }

    #[test]
    fn metric_unavailable_is_not_zero() {
        assert_eq!(Metric::<f32>::Unavailable.value(), None);
        assert_eq!(Metric::Value(0.0f32).value(), Some(&0.0));
    }
}
