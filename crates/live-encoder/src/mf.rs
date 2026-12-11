//! H.264 through Media Foundation: the encoder the GPU driver registers (AMD, Intel), fed with
//! D3D11 NV12 textures, or Microsoft's software encoder, fed from memory.
//!
//! Direct3D work happens on the caller's thread; the transform lives on its own thread, so a slow
//! encoder never stalls composition. No B-frames: packets come out in submission order.

use crate::{EncodeError, EncodedPacket, EncoderSettings, gop_length, has_nal, nv12};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel, sync_channel},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIDevice},
        },
        Media::MediaFoundation::*,
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree},
            Variant::VARIANT,
        },
    },
    core::{GUID, Interface, PWSTR},
};

/// NV12 textures given to a hardware encoder, and the most frames it may hold at once. The margin
/// between both keeps a texture from being overwritten while the encoder still reads it.
const RING: usize = 16;
const MAX_IN_FLIGHT: usize = 12;

/// A Direct3D object handed to the encode thread.
struct Shared<T>(T);
// SAFETY: D3D11 devices and textures are free-threaded, and the device these belong to is created
// with multithread protection.
unsafe impl<T> Send for Shared<T> {}

enum Picture {
    Texture(Shared<ID3D11Texture2D>),
    Memory(Vec<u8>),
}

struct Job {
    pts: u64,
    force_idr: bool,
    picture: Picture,
}

type Output = Result<EncodedPacket, String>;

enum Feed {
    /// Convert on the GPU with the video processor.
    Gpu {
        context: ID3D11VideoContext,
        processor: ID3D11VideoProcessor,
        input: ID3D11VideoProcessorInputView,
        ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
        next: usize,
    },
    /// Read back and convert on the CPU. Each picture is read one frame after it was copied, so
    /// the caller does not wait for the GPU.
    Cpu {
        context: ID3D11DeviceContext,
        staging: [ID3D11Texture2D; 2],
        next: usize,
        waiting: Option<(usize, u64, bool)>,
    },
}

pub struct MfH264 {
    name: String,
    width: u32,
    height: u32,
    target: ID3D11Texture2D,
    feed: Feed,
    jobs: Option<Sender<Job>>,
    packets: Receiver<Output>,
    thread: Option<JoinHandle<()>>,
    /// Timestamps submitted and not yet encoded.
    in_flight: VecDeque<u64>,
    /// Encoded and not yet handed out.
    ready: Vec<EncodedPacket>,
}

// SAFETY: used by one thread at a time; the D3D11 objects it holds are free-threaded and their
// device has multithread protection.
unsafe impl Send for MfH264 {}

fn texture(device: &ID3D11Device, width: u32, height: u32, format: DXGI_FORMAT, staging: bool) -> Result<ID3D11Texture2D, EncodeError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
        BindFlags: if staging {
            0
        } else if format == DXGI_FORMAT_NV12 {
            D3D11_BIND_RENDER_TARGET.0 as u32
        } else {
            (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32
        },
        CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        ..Default::default()
    };
    let mut out = None;
    // SAFETY: a complete description and a valid out pointer.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut out))? };
    out.ok_or_else(|| EncodeError::Windows("texture".into()))
}

fn gpu_feed(device: &ID3D11Device, target: &ID3D11Texture2D, s: &EncoderSettings) -> Result<Feed, EncodeError> {
    // SAFETY: valid interfaces, complete descriptions and valid out pointers throughout.
    unsafe {
        let video: ID3D11VideoDevice = device.cast()?;
        let context: ID3D11VideoContext = device.GetImmediateContext()?.cast()?;
        let rate = DXGI_RATIONAL { Numerator: s.fps, Denominator: 1 };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: s.width,
            InputHeight: s.height,
            OutputFrameRate: rate,
            OutputWidth: s.width,
            OutputHeight: s.height,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let list = video.CreateVideoProcessorEnumerator(&content)?;
        let processor = video.CreateVideoProcessor(&list, 0)?;
        // Full-range RGB in; BT.709 matrix (bit 2) and 16-235 (bits 4-5) out.
        context.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
        context.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: (1 << 2) | (1 << 4) });

        let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV::default() },
        };
        let mut input = None;
        video.CreateVideoProcessorInputView(target, &list, &input_desc, Some(&mut input))?;
        let input = input.ok_or_else(|| EncodeError::Windows("video input view".into()))?;

        let output_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV::default() },
        };
        let mut ring = Vec::with_capacity(RING);
        for _ in 0..RING {
            let nv12 = texture(device, s.width, s.height, DXGI_FORMAT_NV12, false)?;
            let mut view = None;
            video.CreateVideoProcessorOutputView(&nv12, &list, &output_desc, Some(&mut view))?;
            ring.push((nv12, view.ok_or_else(|| EncodeError::Windows("video output view".into()))?));
        }
        Ok(Feed::Gpu { context, processor, input, ring, next: 0 })
    }
}

impl MfH264 {
    pub fn new(device: &ID3D11Device, s: &EncoderSettings, hardware: bool) -> Result<Self, EncodeError> {
        let target = texture(device, s.width, s.height, DXGI_FORMAT_B8G8R8A8_UNORM, false)?;
        let feed = if hardware {
            gpu_feed(device, &target, s)?
        } else {
            let staging = || texture(device, s.width, s.height, DXGI_FORMAT_B8G8R8A8_UNORM, true);
            // SAFETY: plain getter on a live device.
            let context = unsafe { device.GetImmediateContext()? };
            Feed::Cpu { context, staging: [staging()?, staging()?], next: 0, waiting: None }
        };
        let (jobs, job_rx) = channel();
        let (out_tx, packets) = channel();
        let (ready_tx, ready_rx) = sync_channel(1);
        let shared = hardware.then(|| Shared(device.clone()));
        let settings = s.clone();
        let thread = std::thread::Builder::new()
            .name("live-encode".into())
            .spawn(move || {
                // Move the whole wrapper into the thread, not only the device inside it.
                let shared = shared;
                match Transform::open(shared.as_ref().map(|d| &d.0), &settings) {
                    Ok(transform) => {
                        let _ = ready_tx.send(Ok(transform.name.clone()));
                        if let Err(e) = transform.run(&job_rx, &out_tx) {
                            let _ = out_tx.send(Err(e.to_string()));
                        }
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| EncodeError::Windows(format!("encode thread: {e}")))?;
        let name = ready_rx.recv_timeout(Duration::from_secs(10)).map_err(|_| EncodeError::Unavailable("the encoder did not start".into()))??;
        tracing::info!(encoder = %name, w = s.width, h = s.height, fps = s.fps, kbps = s.bitrate_kbps, "Media Foundation H.264 encoder ready");
        Ok(Self { name, width: s.width, height: s.height, target, feed, jobs: Some(jobs), packets, thread: Some(thread), in_flight: VecDeque::new(), ready: Vec::new() })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The BGRA texture to render the next frame into.
    pub fn target(&self) -> &ID3D11Texture2D {
        &self.target
    }

    pub fn begin_frame(&mut self) -> Result<(), EncodeError> {
        let ended = self.thread.as_ref().is_none_or(|t| t.is_finished());
        self.receive()?;
        if ended {
            return Err(EncodeError::Dead("the encode thread ended".into()));
        }
        if self.in_flight.len() >= MAX_IN_FLIGHT {
            return Err(EncodeError::NoFreeSlot);
        }
        Ok(())
    }

    pub fn submit(&mut self, pts: u64, force_idr: bool) -> Result<Vec<EncodedPacket>, EncodeError> {
        let job = match &mut self.feed {
            Feed::Gpu { context, processor, input, ring, next } => {
                let (nv12, view) = &ring[*next];
                let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(Some(input.clone())), ..Default::default() };
                // SAFETY: processor, views and context belong to one device; the stream's extra
                // reference is released right after the call.
                let result = unsafe {
                    let result = context.VideoProcessorBlt(&*processor, view, 0, std::slice::from_ref(&stream));
                    ManuallyDrop::drop(&mut stream.pInputSurface);
                    result
                };
                result?;
                *next = (*next + 1) % RING;
                Some(Job { pts, force_idr, picture: Picture::Texture(Shared(nv12.clone())) })
            }
            Feed::Cpu { context, staging, next, waiting } => {
                // SAFETY: two textures of the same size and format on this context's device.
                unsafe { context.CopyResource(&staging[*next], &self.target) };
                let previous = waiting.replace((*next, pts, force_idr));
                *next ^= 1;
                previous.map(|(i, pts, force_idr)| read_back(context, &staging[i], self.width, self.height).map(|p| Job { pts, force_idr, picture: Picture::Memory(p) })).transpose()?
            }
        };
        if let Some(job) = job {
            self.send(job);
        }
        self.collect()
    }

    fn send(&mut self, job: Job) {
        self.in_flight.push_back(job.pts);
        if let Some(jobs) = &self.jobs {
            // A closed channel means the thread failed; `begin_frame` reports why.
            let _ = jobs.send(job);
        }
    }

    fn collect(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        self.receive()?;
        Ok(std::mem::take(&mut self.ready))
    }

    /// Move what the thread has produced into `ready`.
    fn receive(&mut self) -> Result<(), EncodeError> {
        loop {
            match self.packets.try_recv() {
                Ok(Ok(packet)) => {
                    while self.in_flight.front().is_some_and(|p| *p <= packet.pts) {
                        self.in_flight.pop_front();
                    }
                    self.ready.push(packet);
                }
                Ok(Err(e)) => return Err(EncodeError::Dead(e)),
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return Ok(()),
            }
        }
    }

    pub fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        if let Feed::Cpu { context, staging, waiting, .. } = &mut self.feed {
            if let Some((i, pts, force_idr)) = waiting.take() {
                let picture = Picture::Memory(read_back(context, &staging[i], self.width, self.height)?);
                self.send(Job { pts, force_idr, picture });
            }
        }
        self.stop();
        self.collect()
    }

    /// Let the thread encode what it has and end.
    fn stop(&mut self) {
        self.jobs = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for MfH264 {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_back(context: &ID3D11DeviceContext, staging: &ID3D11Texture2D, width: u32, height: u32) -> Result<Vec<u8>, EncodeError> {
    // SAFETY: a CPU-readable staging texture; the mapped memory holds `height` rows of `RowPitch`
    // bytes and is only read before `Unmap`.
    unsafe {
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let bytes = std::slice::from_raw_parts(map.pData as *const u8, map.RowPitch as usize * height as usize);
        let out = nv12::from_bgra(bytes, map.RowPitch as usize, width as usize, height as usize);
        context.Unmap(staging, 0);
        Ok(out)
    }
}

/// The Media Foundation transform, owned by the encode thread.
struct Transform {
    name: String,
    mft: IMFTransform,
    codec: Option<ICodecAPI>,
    /// Present for hardware transforms, which are asynchronous.
    events: Option<IMFMediaEventGenerator>,
    _manager: Option<IMFDXGIDeviceManager>,
    fps: u32,
}

fn mf<T>(r: windows::core::Result<T>, what: &str) -> Result<T, EncodeError> {
    r.map_err(|e| EncodeError::Windows(format!("{what}: {e}")))
}

/// The hardware H.264 encoders of the adapter `device` runs on.
fn hardware_encoders(device: &ID3D11Device) -> Result<Vec<IMFActivate>, EncodeError> {
    // SAFETY: valid in/out pointers; the returned array is read for `count` entries, each taken
    // exactly once, and then freed with the COM allocator as documented.
    unsafe {
        let luid = mf(device.cast::<IDXGIDevice>().and_then(|d| d.GetAdapter()).and_then(|a| a.GetDesc()), "adapter")?.AdapterLuid;
        let mut attributes = None;
        mf(MFCreateAttributes(&mut attributes, 1), "MFCreateAttributes")?;
        let attributes = attributes.ok_or_else(|| EncodeError::Windows("attributes".into()))?;
        let mut id = [0u8; 8];
        id[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
        id[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
        mf(attributes.SetBlob(&MFT_ENUM_ADAPTER_LUID, &id), "adapter LUID")?;
        let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_NV12 };
        let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
        let (mut list, mut count) = (std::ptr::null_mut::<Option<IMFActivate>>(), 0u32);
        mf(
            MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), Some(&output), &attributes, &mut list, &mut count),
            "MFTEnum2",
        )?;
        if list.is_null() {
            return Ok(vec![]);
        }
        let found = (0..count as usize).filter_map(|i| std::ptr::read(list.add(i))).collect();
        CoTaskMemFree(Some(list as *const _));
        Ok(found)
    }
}

fn friendly_name(activate: &IMFActivate) -> String {
    // SAFETY: the string is allocated by the call and freed here.
    unsafe {
        let (mut text, mut length) = (PWSTR::null(), 0u32);
        if activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut text, &mut length).is_err() {
            return "GPU H.264 encoder".into();
        }
        let name = text.to_string().unwrap_or_else(|_| "GPU H.264 encoder".into());
        CoTaskMemFree(Some(text.0 as *const _));
        name
    }
}

impl Transform {
    /// `device` selects the hardware encoder; without it, the software one.
    fn open(device: Option<&ID3D11Device>, s: &EncoderSettings) -> Result<Self, EncodeError> {
        // SAFETY: COM and Media Foundation initialisation for this thread.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            mf(MFStartup(MF_VERSION, MFSTARTUP_FULL), "MFStartup")?;
        }
        let Some(device) = device else {
            // SAFETY: creating an in-process COM object.
            let mft: IMFTransform = mf(unsafe { CoCreateInstance(&CMSH264EncoderMFT, None, CLSCTX_INPROC_SERVER) }, "create the software H.264 encoder")?;
            return Self::configure("Software H.264 (CPU)".into(), mft, None, s);
        };
        let mut failure = EncodeError::Unavailable("this GPU offers no H.264 encoder".into());
        for activate in hardware_encoders(device)? {
            let name = friendly_name(&activate);
            // SAFETY: activating a transform that was just enumerated.
            let opened = mf(unsafe { activate.ActivateObject::<IMFTransform>() }, "activate").and_then(|mft| Self::configure(name.clone(), mft, Some(device), s));
            match opened {
                Ok(t) => return Ok(t),
                Err(e) => failure = EncodeError::Unavailable(format!("{name}: {e}")),
            }
        }
        Err(failure)
    }

    fn configure(name: String, mft: IMFTransform, device: Option<&ID3D11Device>, s: &EncoderSettings) -> Result<Self, EncodeError> {
        // SAFETY: calls on a live transform with valid arguments; the device manager outlives the
        // transform because both are stored in `Self`.
        unsafe {
            let (mut manager, mut events) = (None, None);
            if let Some(device) = device {
                let attributes = mf(mft.GetAttributes(), "attributes")?;
                mf(attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1), "unlock")?;
                let (mut token, mut created) = (0u32, None);
                mf(MFCreateDXGIDeviceManager(&mut token, &mut created), "device manager")?;
                let created: IMFDXGIDeviceManager = created.ok_or_else(|| EncodeError::Windows("device manager".into()))?;
                mf(created.ResetDevice(device, token), "ResetDevice")?;
                mf(mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, created.as_raw() as usize), "set D3D manager")?;
                manager = Some(created);
                events = Some(mf(mft.cast::<IMFMediaEventGenerator>(), "event generator")?);
            }

            let codec = mft.cast::<ICodecAPI>().ok();
            if let Some(codec) = &codec {
                let set = |key: &GUID, value: VARIANT, what: &str| {
                    if let Err(e) = codec.SetValue(key, &value) {
                        tracing::warn!("{name}: {what} was not accepted ({e})");
                    }
                };
                let bits = s.bitrate_kbps * 1000;
                // Software encoding competes with the game for the CPU: cap it at the middle.
                let top = if device.is_some() { 100 } else { 50 };
                set(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32), "constant bitrate");
                set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bits), "bitrate");
                set(&CODECAPI_AVEncCommonBufferSize, VARIANT::from(bits / 8), "buffer size");
                set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(gop_length(s.fps, s.keyframe_interval_secs)), "keyframe interval");
                set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32), "no B-frames");
                set(&CODECAPI_AVEncCommonQualityVsSpeed, VARIANT::from((s.preset.clamp(1, 7) as u32 - 1) * top / 6), "preset");
                set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true), "low latency");
            }

            let video_type = |subtype: &GUID| -> Result<IMFMediaType, EncodeError> {
                let t = mf(MFCreateMediaType(), "MFCreateMediaType")?;
                mf(t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video), "major")?;
                mf(t.SetGUID(&MF_MT_SUBTYPE, subtype), "subtype")?;
                mf(t.SetUINT64(&MF_MT_FRAME_SIZE, (s.width as u64) << 32 | s.height as u64), "size")?;
                mf(t.SetUINT64(&MF_MT_FRAME_RATE, (s.fps as u64) << 32 | 1), "rate")?;
                mf(t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1), "aspect")?;
                mf(t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32), "progressive")?;
                mf(t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32), "range")?;
                mf(t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32), "matrix")?;
                mf(t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32), "primaries")?;
                mf(t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32), "transfer")?;
                Ok(t)
            };
            // Encoders need the output type first.
            let output = video_type(&MFVideoFormat_H264)?;
            mf(output.SetUINT32(&MF_MT_AVG_BITRATE, s.bitrate_kbps * 1000), "bitrate")?;
            mf(output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32), "profile")?;
            mf(mft.SetOutputType(0, &output, 0), "SetOutputType")?;
            mf(mft.SetInputType(0, &video_type(&MFVideoFormat_NV12)?, 0), "SetInputType")?;
            mf(mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0), "begin streaming")?;
            mf(mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0), "start of stream")?;
            Ok(Self { name, mft, codec, events, _manager: manager, fps: s.fps })
        }
    }

    fn run(&self, jobs: &Receiver<Job>, out: &Sender<Output>) -> Result<(), EncodeError> {
        match &self.events {
            Some(events) => self.run_async(events, jobs, out),
            None => self.run_sync(jobs, out),
        }
    }

    fn run_sync(&self, jobs: &Receiver<Job>, out: &Sender<Output>) -> Result<(), EncodeError> {
        for job in jobs {
            self.input(job)?;
            while self.output(out)? {}
        }
        // SAFETY: messages without parameters on a streaming transform.
        unsafe {
            mf(self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0), "end of stream")?;
            mf(self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0), "drain")?;
        }
        while self.output(out)? {}
        Ok(())
    }

    fn run_async(&self, events: &IMFMediaEventGenerator, jobs: &Receiver<Job>, out: &Sender<Output>) -> Result<(), EncodeError> {
        let mut wanted = 0u32;
        let mut draining: Option<Instant> = None;
        loop {
            loop {
                // SAFETY: non-blocking read of the transform's event queue.
                let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                    Ok(e) => e,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                    Err(e) => return Err(EncodeError::Windows(format!("GetEvent: {e}"))),
                };
                // SAFETY: getters on a valid event.
                let (kind, status) = unsafe { (mf(event.GetType(), "event type")?, mf(event.GetStatus(), "event status")?) };
                mf(status.ok(), "encoder event")?;
                if kind == METransformNeedInput.0 as u32 {
                    wanted += 1;
                } else if kind == METransformHaveOutput.0 as u32 {
                    self.output(out)?;
                } else if kind == METransformDrainComplete.0 as u32 {
                    return Ok(());
                }
            }
            if let Some(since) = draining {
                if since.elapsed() > Duration::from_secs(2) {
                    return Err(EncodeError::Windows("the encoder did not finish draining".into()));
                }
                std::thread::sleep(Duration::from_millis(1));
            } else if wanted > 0 {
                match jobs.recv_timeout(Duration::from_millis(1)) {
                    Ok(job) => {
                        self.input(job)?;
                        wanted -= 1;
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => {
                        // SAFETY: messages without parameters on a streaming transform.
                        unsafe {
                            mf(self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0), "end of stream")?;
                            mf(self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0), "drain")?;
                        }
                        draining = Some(Instant::now());
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn input(&self, job: Job) -> Result<(), EncodeError> {
        // SAFETY: the memory buffer is filled within the length it was created with while locked;
        // the texture buffer holds its own reference to the texture.
        unsafe {
            let buffer = match job.picture {
                Picture::Texture(texture) => {
                    let buffer = mf(MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture.0, 0, false), "surface buffer")?;
                    let length = mf(buffer.cast::<IMF2DBuffer>().and_then(|b| b.GetContiguousLength()), "surface length")?;
                    mf(buffer.SetCurrentLength(length), "SetCurrentLength")?;
                    buffer
                }
                Picture::Memory(bytes) => {
                    let buffer = mf(MFCreateMemoryBuffer(bytes.len() as u32), "MFCreateMemoryBuffer")?;
                    let mut p = std::ptr::null_mut();
                    mf(buffer.Lock(&mut p, None, None), "Lock")?;
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                    mf(buffer.Unlock(), "Unlock")?;
                    mf(buffer.SetCurrentLength(bytes.len() as u32), "SetCurrentLength")?;
                    buffer
                }
            };
            let sample = mf(MFCreateSample(), "MFCreateSample")?;
            mf(sample.AddBuffer(&buffer), "AddBuffer")?;
            let fps = self.fps as u64;
            mf(sample.SetSampleTime((job.pts * 10_000_000 / fps) as i64), "SetSampleTime")?;
            mf(sample.SetSampleDuration((10_000_000 / fps) as i64), "SetSampleDuration")?;
            if job.force_idr {
                if let Some(codec) = &self.codec {
                    if let Err(e) = codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)) {
                        tracing::debug!("a keyframe could not be forced ({e})");
                    }
                }
            }
            mf(self.mft.ProcessInput(0, &sample, 0), "ProcessInput")
        }
    }

    /// Take one packet out. False when the transform needs more input.
    fn output(&self, out: &Sender<Output>) -> Result<bool, EncodeError> {
        // SAFETY: the output sample is ours or the transform's as its stream info says, ownership of
        // what comes back is reclaimed once, and locked memory is only read within its length.
        unsafe {
            let info = mf(self.mft.GetOutputStreamInfo(0), "GetOutputStreamInfo")?;
            let own = if info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0 {
                None
            } else {
                let buffer = mf(MFCreateMemoryBuffer(info.cbSize.max(1 << 20)), "out buffer")?;
                let sample = mf(MFCreateSample(), "out sample")?;
                mf(sample.AddBuffer(&buffer), "AddBuffer")?;
                Some(sample)
            };
            let mut data = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(own), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
            let mut status = 0u32;
            let result = self.mft.ProcessOutput(0, &mut data, &mut status);
            let sample = ManuallyDrop::take(&mut data[0].pSample);
            drop(ManuallyDrop::take(&mut data[0].pEvents));
            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let changed = mf(self.mft.GetOutputAvailableType(0, 0), "new output type")?;
                    mf(self.mft.SetOutputType(0, &changed, 0), "SetOutputType")?;
                    return Ok(true);
                }
                Err(e) => return Err(EncodeError::Windows(format!("ProcessOutput: {e}"))),
            }
            let sample = sample.ok_or_else(|| EncodeError::Windows("the encoder returned no sample".into()))?;
            let time = mf(sample.GetSampleTime(), "GetSampleTime")?.max(0) as u64;
            let buffer = mf(sample.ConvertToContiguousBuffer(), "contiguous")?;
            let (mut p, mut length) = (std::ptr::null_mut(), 0u32);
            mf(buffer.Lock(&mut p, None, Some(&mut length)), "Lock out")?;
            let mut bytes = std::slice::from_raw_parts(p, length as usize).to_vec();
            mf(buffer.Unlock(), "Unlock out")?;
            let keyframe = has_nal(&bytes, 5);
            // Viewers can join at any keyframe, so each one carries the parameter sets.
            if keyframe && !has_nal(&bytes, 7) {
                let mut header = self.parameter_sets()?;
                header.append(&mut bytes);
                bytes = header;
            }
            let pts = (time * self.fps as u64 + 5_000_000) / 10_000_000;
            let _ = out.send(Ok(EncodedPacket { data: bytes, pts, keyframe }));
            Ok(true)
        }
    }

    fn parameter_sets(&self) -> Result<Vec<u8>, EncodeError> {
        // SAFETY: the blob is read into a buffer of the size just reported.
        unsafe {
            let current = mf(self.mft.GetOutputCurrentType(0), "output type")?;
            let size = mf(current.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER), "sequence header")?;
            let mut header = vec![0u8; size as usize];
            mf(current.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None), "sequence header")?;
            Ok(header)
        }
    }
}
