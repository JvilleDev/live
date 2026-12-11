//! The H.264 encoder in use: NVENC, or one of the encoders Windows offers through Media Foundation
//! (the GPU's own on AMD and Intel, or Microsoft's on the CPU).

use crate::{EncodeError, EncodedPacket, EncoderSettings, NvencH264, mf::MfH264};
use live_core::EncoderChoice;
use windows::{
    Win32::Graphics::{Direct3D11::{ID3D11Device, ID3D11Texture2D}, Dxgi::IDXGIDevice},
    core::Interface,
};

const VENDOR_NVIDIA: u32 = 0x10DE;

pub enum VideoEncoder {
    Nvenc { encoder: NvencH264, bframes: u32 },
    MediaFoundation(MfH264),
}

fn vendor_of(device: &ID3D11Device) -> Option<u32> {
    let dxgi: IDXGIDevice = device.cast().ok()?;
    // SAFETY: plain getters on a live device and its adapter.
    unsafe { dxgi.GetAdapter().ok()?.GetDesc().ok().map(|d| d.VendorId) }
}

impl VideoEncoder {
    /// Open the encoder the settings ask for. `Auto` takes the first that works: NVENC on an
    /// NVIDIA card, then the GPU's encoder, then the CPU.
    pub fn open(device: &ID3D11Device, s: &EncoderSettings) -> Result<Self, EncodeError> {
        let nvenc = || NvencH264::new(device, s).map(|encoder| Self::Nvenc { encoder, bframes: s.bframes as u32 });
        let gpu = || MfH264::new(device, s, true).map(Self::MediaFoundation);
        let cpu = || MfH264::new(device, s, false).map(Self::MediaFoundation);
        match s.choice {
            EncoderChoice::Nvenc => nvenc(),
            EncoderChoice::Hardware => gpu(),
            EncoderChoice::Software => cpu(),
            EncoderChoice::Auto => {
                let mut failures = Vec::new();
                if vendor_of(device) == Some(VENDOR_NVIDIA) {
                    match nvenc() {
                        Ok(e) => return Ok(e),
                        Err(e) => failures.push(format!("NVENC: {e}")),
                    }
                }
                match gpu() {
                    Ok(e) => return Ok(e),
                    Err(e) => failures.push(format!("GPU: {e}")),
                }
                if !failures.is_empty() {
                    tracing::warn!("no GPU encoder, using the CPU ({})", failures.join("; "));
                }
                cpu().map_err(|e| {
                    failures.push(format!("CPU: {e}"));
                    EncodeError::Unavailable(failures.join("; "))
                })
            }
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Nvenc { .. } => "NVENC H.264",
            Self::MediaFoundation(e) => e.name(),
        }
    }

    /// Frames by which presentation lags decoding (B-frames). The muxers need it for timestamps.
    pub fn reorder_delay(&self) -> u32 {
        match self {
            Self::Nvenc { bframes, .. } => *bframes,
            Self::MediaFoundation(_) => 0,
        }
    }

    pub fn codecs(&self) -> Vec<String> {
        match self {
            Self::Nvenc { encoder, .. } => encoder.supported_codecs.iter().map(|c| c.to_string()).collect(),
            Self::MediaFoundation(_) => vec!["h264".into()],
        }
    }

    /// Reserve an input slot. Render into `slot_texture(slot)`, then call `submit(slot, pts)`.
    pub fn begin_frame(&mut self) -> Result<usize, EncodeError> {
        match self {
            Self::Nvenc { encoder, .. } => encoder.begin_frame(),
            Self::MediaFoundation(e) => e.begin_frame().map(|()| 0),
        }
    }

    pub fn slot_texture(&self, slot: usize) -> &ID3D11Texture2D {
        match self {
            Self::Nvenc { encoder, .. } => encoder.slot_texture(slot),
            Self::MediaFoundation(e) => e.target(),
        }
    }

    /// Release a slot that was reserved but not submitted.
    pub fn cancel_frame(&mut self, slot: usize) {
        if let Self::Nvenc { encoder, .. } = self {
            encoder.cancel_frame(slot);
        }
    }

    pub fn submit(&mut self, slot: usize, pts: u64, force_idr: bool) -> Result<Vec<EncodedPacket>, EncodeError> {
        match self {
            Self::Nvenc { encoder, .. } => encoder.submit(slot, pts, force_idr),
            Self::MediaFoundation(e) => e.submit(pts, force_idr),
        }
    }

    pub fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        match self {
            Self::Nvenc { encoder, .. } => encoder.flush(),
            Self::MediaFoundation(e) => e.flush(),
        }
    }
}
