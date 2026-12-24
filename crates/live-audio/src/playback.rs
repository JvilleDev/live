//! Playing samples on an output device, for the channels the streamer monitors.

use crate::{AAC_FRAME, AudioError, CHANNELS, SAMPLE_RATE, ring::Consumer};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        Media::Audio::*,
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
            Threading::{CreateEventW, WaitForSingleObject},
        },
    },
    core::HSTRING,
};

/// Samples queued before playing starts or resumes, so that uneven delivery does not crackle.
const PRIME: usize = AAC_FRAME * CHANNELS * 2;
/// More than this queued means the output is falling behind: the oldest are dropped.
const BACKLOG: usize = AAC_FRAME * CHANNELS * 8;

/// What the device is given next: the queued samples, or silence while too few are there.
struct Jitter {
    rx: Consumer,
    primed: bool,
}

impl Jitter {
    fn fill(&mut self, out: &mut [f32]) {
        let queued = self.rx.available();
        if queued > BACKLOG {
            self.rx.skip(queued - PRIME);
        }
        self.primed |= queued >= PRIME;
        let got = if self.primed { self.rx.pop(out) } else { 0 };
        if got < out.len() {
            out[got..].fill(0.0);
            self.primed = false;
        }
    }
}

pub struct AudioPlayback {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AudioPlayback {
    /// Play the 48 kHz stereo f32 samples that arrive in `rx` on the output `device_id`.
    pub fn start(device_id: &str, rx: Consumer) -> Result<Self, AudioError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
        let (stop_t, id) = (stop.clone(), device_id.to_string());
        let thread = std::thread::Builder::new()
            .name("wasapi-monitor".into())
            .spawn(move || {
                // SAFETY: COM is initialised and uninitialised on this thread only.
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                crate::prioritize_audio_thread();
                let result = unsafe { run(&id, Jitter { rx, primed: false }, &stop_t, &ready_tx) };
                if let Err(e) = result {
                    let _ = ready_tx.send(Err(e));
                }
                if com.is_ok() {
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| AudioError::Windows(e.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Self { stop, thread: Some(thread) }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(AudioError::Windows("audio playback did not start".into())),
        }
    }

    /// False once the playback thread has ended, for instance because the device was unplugged.
    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for AudioPlayback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// SAFETY: COM must be initialised on the calling thread.
unsafe fn run(device_id: &str, mut samples: Jitter, stop: &AtomicBool, ready: &mpsc::Sender<Result<(), AudioError>>) -> Result<(), AudioError> {
    // SAFETY: COM calls on interfaces owned here; `fmt` and the id string outlive the calls using them.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = enumerator.GetDevice(&HSTRING::from(device_id))?.Activate(CLSCTX_ALL, None)?;
        let block = (CHANNELS * 4) as u16;
        let fmt = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * block as u32,
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 300_000, 0, &fmt, None)?; // 30 ms buffer
        let event: HANDLE = CreateEventW(None, false, false, None)?;
        client.SetEventHandle(event)?;
        let render: IAudioRenderClient = client.GetService()?;
        let size = client.GetBufferSize()?;
        client.Start()?;
        let _ = ready.send(Ok(()));
        while !stop.load(Ordering::Relaxed) {
            if WaitForSingleObject(event, 100) != WAIT_OBJECT_0 {
                continue;
            }
            let frames = size - client.GetCurrentPadding()?;
            if frames == 0 {
                continue;
            }
            let data = render.GetBuffer(frames)?;
            // SAFETY: WASAPI gives room for `frames` frames of f32 in the format we requested.
            samples.fill(std::slice::from_raw_parts_mut(data as *mut f32, frames as usize * CHANNELS));
            render.ReleaseBuffer(frames, 0)?;
        }
        let _ = client.Stop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::ring;

    #[test]
    fn playing_waits_for_a_cushion_and_drops_a_backlog() {
        let (tx, rx) = ring(BACKLOG * 4);
        let mut j = Jitter { rx, primed: false };
        let mut out = vec![9.0; AAC_FRAME * CHANNELS];
        tx.push(&vec![0.5; PRIME / 2]);
        j.fill(&mut out);
        assert!(out.iter().all(|v| *v == 0.0));
        tx.push(&vec![0.5; PRIME / 2]);
        j.fill(&mut out);
        assert!(out.iter().all(|v| *v == 0.5));
        // Run dry: silence again until the cushion is back.
        j.fill(&mut out);
        j.fill(&mut out);
        tx.push(&vec![0.5; AAC_FRAME * CHANNELS]);
        j.fill(&mut out);
        assert!(out.iter().all(|v| *v == 0.0));
        tx.push(&vec![0.5; BACKLOG]);
        j.fill(&mut out);
        assert!(j.rx.available() < PRIME);
    }
}
