//! AAC-LC encoder using the Windows Media Foundation AAC MFT (no third-party codec dependency).
//! Input: interleaved 16-bit PCM. Output: raw AAC frames (no ADTS), ready for FLV/RTMP.

use crate::EncodeError;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx},
    },
};

pub struct AacEncoder {
    mft: IMFTransform,
    out_size: u32,
    sample_rate: u32,
    channels: u32,
    /// Raw AAC frames produced so far (1024 PCM frames each).
    pub frames_out: u64,
    pcm_frames_in: u64,
}

// SAFETY: MFT instances created in the MTA are free-threaded; the encoder is used by one thread.
unsafe impl Send for AacEncoder {}

/// AudioSpecificConfig for AAC-LC (2 bytes), the payload of the FLV AAC sequence header.
pub fn audio_specific_config(sample_rate: u32, channels: u8) -> [u8; 2] {
    let idx: u16 = match sample_rate {
        96000 => 0, 88200 => 1, 64000 => 2, 48000 => 3, 44100 => 4, 32000 => 5,
        24000 => 6, 22050 => 7, 16000 => 8, 12000 => 9, 11025 => 10, 8000 => 11,
        _ => 15,
    };
    let v: u16 = (2 << 11) | (idx << 7) | ((channels as u16) << 3);
    v.to_be_bytes()
}

fn mf<T>(r: windows::core::Result<T>, what: &str) -> Result<T, EncodeError> {
    r.map_err(|e| EncodeError::Windows(format!("{what}: {e}")))
}

impl AacEncoder {
    pub fn new(sample_rate: u32, channels: u32, bitrate_kbps: u32) -> Result<Self, EncodeError> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            mf(MFStartup(MF_VERSION, MFSTARTUP_FULL), "MFStartup")?;
            let mft: IMFTransform = mf(CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER), "create AAC MFT")?;

            let out_t = mf(MFCreateMediaType(), "MFCreateMediaType")?;
            mf(out_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio), "major")?;
            mf(out_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC), "subtype")?;
            mf(out_t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16), "bits")?;
            mf(out_t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate), "rate")?;
            mf(out_t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels), "channels")?;
            mf(out_t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bitrate_kbps * 1000 / 8), "bitrate")?;
            mf(out_t.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0), "payload raw")?;
            mf(out_t.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29), "profile")?;
            mf(mft.SetOutputType(0, &out_t, 0), "SetOutputType (is the bitrate valid for AAC: 96/128/160/192 kbps?)")?;

            let in_t = mf(MFCreateMediaType(), "MFCreateMediaType")?;
            mf(in_t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio), "major")?;
            mf(in_t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM), "subtype")?;
            mf(in_t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16), "bits")?;
            mf(in_t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate), "rate")?;
            mf(in_t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels), "channels")?;
            mf(in_t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 2), "align")?;
            mf(in_t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, sample_rate * channels * 2), "avg")?;
            mf(mft.SetInputType(0, &in_t, 0), "SetInputType")?;

            mf(mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0), "begin streaming")?;
            mf(mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0), "start of stream")?;
            let info = mf(mft.GetOutputStreamInfo(0), "GetOutputStreamInfo")?;
            Ok(Self { mft, out_size: info.cbSize.max(8192), sample_rate, channels, frames_out: 0, pcm_frames_in: 0 })
        }
    }

    /// Feed interleaved i16 PCM; returns the raw AAC frames that became ready.
    pub fn encode(&mut self, pcm: &[i16]) -> Result<Vec<Vec<u8>>, EncodeError> {
        unsafe {
            let bytes = pcm.len() * 2;
            let buf = mf(MFCreateMemoryBuffer(bytes as u32), "MFCreateMemoryBuffer")?;
            let mut p = std::ptr::null_mut();
            mf(buf.Lock(&mut p, None, None), "Lock")?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, p, bytes);
            mf(buf.Unlock(), "Unlock")?;
            mf(buf.SetCurrentLength(bytes as u32), "SetCurrentLength")?;
            let sample = mf(MFCreateSample(), "MFCreateSample")?;
            mf(sample.AddBuffer(&buf), "AddBuffer")?;
            let n_frames = (pcm.len() / self.channels as usize) as u64;
            mf(sample.SetSampleTime((self.pcm_frames_in * 10_000_000 / self.sample_rate as u64) as i64), "SetSampleTime")?;
            mf(sample.SetSampleDuration((n_frames * 10_000_000 / self.sample_rate as u64) as i64), "SetSampleDuration")?;
            self.pcm_frames_in += n_frames;
            mf(self.mft.ProcessInput(0, &sample, 0), "ProcessInput")?;
            self.drain()
        }
    }

    fn drain(&mut self) -> Result<Vec<Vec<u8>>, EncodeError> {
        let mut frames = vec![];
        loop {
            unsafe {
                let out_buf = mf(MFCreateMemoryBuffer(self.out_size), "out buffer")?;
                let out_sample = mf(MFCreateSample(), "out sample")?;
                mf(out_sample.AddBuffer(&out_buf), "AddBuffer")?;
                let mut db = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: std::mem::ManuallyDrop::new(Some(out_sample.clone())), dwStatus: 0, pEvents: std::mem::ManuallyDrop::new(None) }];
                let mut status = 0u32;
                let r = self.mft.ProcessOutput(0, &mut db, &mut status);
                // Reclaim ownership of what the MFT filled in so it is released.
                let _ = std::mem::ManuallyDrop::into_inner(std::mem::replace(&mut db[0].pSample, std::mem::ManuallyDrop::new(None)));
                let _ = std::mem::ManuallyDrop::into_inner(std::mem::replace(&mut db[0].pEvents, std::mem::ManuallyDrop::new(None)));
                match r {
                    Ok(()) => {
                        let b = mf(out_sample.ConvertToContiguousBuffer(), "contiguous")?;
                        let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
                        mf(b.Lock(&mut p, None, Some(&mut len)), "Lock out")?;
                        frames.push(std::slice::from_raw_parts(p, len as usize).to_vec());
                        mf(b.Unlock(), "Unlock out")?;
                        self.frames_out += 1;
                    }
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => break,
                    Err(e) => return Err(EncodeError::Windows(format!("ProcessOutput: {e}"))),
                }
            }
        }
        Ok(frames)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }
    pub fn channels(&self) -> u32 {
        self.channels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asc_48k_stereo_is_1190() {
        assert_eq!(audio_specific_config(48000, 2), [0x11, 0x90]);
        assert_eq!(audio_specific_config(44100, 2), [0x12, 0x10]);
    }

    #[test]
    fn encodes_a_sine_to_raw_aac_frames() {
        let mut enc = AacEncoder::new(48000, 2, 160).expect("MF AAC encoder");
        let mut total = 0usize;
        for chunk in 0..40 {
            let mut pcm = Vec::with_capacity(2048);
            for i in 0..1024 {
                let t = (chunk * 1024 + i) as f32 / 48000.0;
                let v = ((t * 440.0 * std::f32::consts::TAU).sin() * 12000.0) as i16;
                pcm.extend_from_slice(&[v, v]);
            }
            for f in enc.encode(&pcm).unwrap() {
                assert!(!f.is_empty() && f.len() < 2000);
                total += f.len();
            }
        }
        assert!(enc.frames_out >= 35, "got {} frames", enc.frames_out);
        // 160 kbps over ~0.85 s of audio is ~17 KB; allow wide tolerance for a pure tone.
        assert!(total > 2000);
    }
}
