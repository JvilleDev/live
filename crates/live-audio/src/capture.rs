use crate::{AudioError, CHANNELS, SAMPLE_RATE, ring::Producer};
use std::{
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    core::{HRESULT, HSTRING, IUnknown, Interface, Ref, implement},
    Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        Media::Audio::*,
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
            Variant::VT_BLOB,
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
            Threading::{CreateEventW, WaitForSingleObject},
        },
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureKind {
    /// Default communications/console capture device.
    DefaultMicrophone,
    /// Everything the default render device plays (WASAPI loopback).
    DefaultLoopback,
    /// A chosen microphone, by endpoint id.
    Input(String),
    /// What a chosen output plays, by endpoint id.
    Output(String),
    /// Only what one process and its children play (Windows 10 2004 or later).
    Process(u32),
    /// Everything that plays except one process and its children, on every output.
    AllBut(u32),
}

#[derive(Default)]
pub struct CaptureStats {
    pub frames: AtomicU64,
    /// Samples discarded because the consumer was too slow (ring overrun).
    pub dropped_samples: AtomicU64,
    pub silent_packets: AtomicU64,
    pub peak_bits: AtomicU32,
    /// Instant corresponding to the first captured sample (device QPC timestamp mapped to `Instant`).
    pub first_sample: OnceLock<Instant>,
}

impl CaptureStats {
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }
}

pub struct AudioCapture {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub stats: Arc<CaptureStats>,
}

impl AudioCapture {
    /// Start capturing 48 kHz stereo f32 (WASAPI converts from the device mix format) into `tx`.
    pub fn start(kind: CaptureKind, tx: Producer) -> Result<Self, AudioError> {
        let stop = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(CaptureStats::default());
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
        let (stop_t, stats_t) = (stop.clone(), stats.clone());
        let thread = std::thread::Builder::new()
            .name(format!("wasapi-{kind:?}"))
            .spawn(move || {
                // SAFETY: COM is initialised and uninitialised on this thread only.
                let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                crate::prioritize_audio_thread();
                let result = unsafe { run(kind, tx, &stop_t, &stats_t, &ready_tx) };
                if let Err(e) = result {
                    let _ = ready_tx.send(Err(e));
                }
                if com.is_ok() {
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|e| AudioError::Windows(e.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(Self { stop, thread: Some(thread), stats }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(AudioError::Windows("audio capture thread did not start".into())),
        }
    }

    /// False once the capture thread has ended, for instance because the device was unplugged.
    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe fn run(
    kind: CaptureKind,
    tx: Producer,
    stop: &AtomicBool,
    stats: &CaptureStats,
    ready: &mpsc::Sender<Result<(), AudioError>>,
) -> Result<(), AudioError> {
    unsafe {
        let (client, extra) = open(&kind)?;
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
        let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | extra;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &fmt, None)?; // 20 ms buffer
        let event: HANDLE = CreateEventW(None, false, false, None)?;
        client.SetEventHandle(event)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let _ = ready.send(Ok(()));

        let mut freq = 0i64;
        let _ = QueryPerformanceFrequency(&mut freq);
        let zeros = vec![0.0f32; 48_000 * CHANNELS / 10];
        while !stop.load(Ordering::Relaxed) {
            if WaitForSingleObject(event, 100) != WAIT_OBJECT_0 {
                continue; // timeout: loopback with nothing playing delivers no packets
            }
            loop {
                let n = capture.GetNextPacketSize()?;
                if n == 0 {
                    break;
                }
                let (mut data, mut frames, mut bflags, mut qpc_hns) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                capture.GetBuffer(&mut data, &mut frames, &mut bflags, None, Some(&mut qpc_hns))?;
                if stats.first_sample.get().is_none() && freq > 0 {
                    let mut now_qpc = 0i64;
                    let _ = QueryPerformanceCounter(&mut now_qpc);
                    let now_hns = (now_qpc as i128 * 10_000_000 / freq as i128) as i128;
                    let age_ns = ((now_hns - qpc_hns as i128).max(0) as u64).saturating_mul(100);
                    let _ = stats.first_sample.set(Instant::now() - Duration::from_nanos(age_ns));
                }
                let samples = frames as usize * CHANNELS;
                let written = if bflags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    stats.silent_packets.fetch_add(1, Ordering::Relaxed);
                    tx.push(&zeros[..samples.min(zeros.len())])
                } else {
                    // SAFETY: WASAPI returns `frames` frames of f32 in the format we requested.
                    let slice = std::slice::from_raw_parts(data as *const f32, samples);
                    let mut peak = 0.0f32;
                    for v in slice {
                        peak = peak.max(v.abs());
                    }
                    stats.peak_bits.store(peak.to_bits(), Ordering::Relaxed);
                    tx.push(slice)
                };
                if written < samples {
                    stats.dropped_samples.fetch_add((samples - written) as u64, Ordering::Relaxed);
                }
                stats.frames.fetch_add(frames as u64, Ordering::Relaxed);
                capture.ReleaseBuffer(frames)?;
            }
        }
        let _ = client.Stop();
    }
    Ok(())
}

/// The audio client for `kind`, and the stream flags it needs.
unsafe fn open(kind: &CaptureKind) -> Result<(IAudioClient, u32), AudioError> {
    if let CaptureKind::Process(pid) = kind {
        return Ok((unsafe { process_client(*pid, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE)? }, AUDCLNT_STREAMFLAGS_LOOPBACK));
    }
    if let CaptureKind::AllBut(pid) = kind {
        return Ok((unsafe { process_client(*pid, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE)? }, AUDCLNT_STREAMFLAGS_LOOPBACK));
    }
    // SAFETY: COM calls on interfaces owned here; the id string outlives the call using it.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = match kind {
            CaptureKind::Input(id) | CaptureKind::Output(id) => enumerator.GetDevice(&HSTRING::from(id.as_str()))?,
            CaptureKind::DefaultMicrophone => enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)?,
            _ => enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?,
        };
        let loopback = matches!(kind, CaptureKind::DefaultLoopback | CaptureKind::Output(_));
        Ok((device.Activate(CLSCTX_ALL, None)?, if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 }))
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(mpsc::SyncSender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Ref<'_, IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}

/// Memory layout of a `PROPVARIANT` holding a blob. Declared here so that nothing tries to free
/// the blob, which lives on the stack.
#[repr(C)]
struct BlobVariant {
    vt: u16,
    reserved: [u16; 3],
    size: u32,
    data: *const u8,
}

unsafe fn process_client(pid: u32, mode: PROCESS_LOOPBACK_MODE) -> Result<IAudioClient, AudioError> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: mode },
        },
    };
    let variant = BlobVariant { vt: VT_BLOB.0, reserved: [0; 3], size: size_of_val(&params) as u32, data: (&raw const params).cast() };
    let (tx, rx) = mpsc::sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
    // SAFETY: `variant` has the layout of a PROPVARIANT and, with `params`, outlives the activation,
    // which has completed once the handler fires (we wait for it below).
    unsafe {
        let operation = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some((&raw const variant).cast()), &handler)?;
        rx.recv_timeout(Duration::from_secs(3)).map_err(|_| AudioError::Windows("application audio did not start".into()))?;
        let mut result = HRESULT(0);
        let mut unknown: Option<IUnknown> = None;
        operation.GetActivateResult(&mut result, &mut unknown)?;
        result.ok()?;
        Ok(unknown.ok_or_else(|| AudioError::Windows("application audio is not available".into()))?.cast()?)
    }
}
