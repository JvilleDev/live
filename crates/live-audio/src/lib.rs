//! Audio engine: WASAPI capture (microphone, system loopback), lock-free hand-off to a mixer that
//! runs on its own sample clock, peak/RMS metering and a limiter.
//!
//! Real-time rule: the capture callback thread only touches atomics and a lock-free ring. It never
//! allocates or takes locks after setup.

mod ring;

#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod devices;
mod mixer;
mod dynamics;

#[cfg(windows)]
pub use capture::{AudioCapture, CaptureKind, CaptureStats};
#[cfg(windows)]
pub use devices::{AudioDevice, Process, default_device, devices, playing_applications, playing_processes, processes, rest_of_system, root_process};
pub use mixer::{MixedChunk, Mixer, SourceHandle};
pub use dynamics::AudioFilter;
pub use ring::{Consumer, Producer, ring};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// AAC-LC frame size in samples per channel.
pub const AAC_FRAME: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("WASAPI error: {0}")]
    Windows(String),
}

#[cfg(windows)]
impl From<windows::core::Error> for AudioError {
    fn from(e: windows::core::Error) -> Self {
        AudioError::Windows(e.to_string())
    }
}
