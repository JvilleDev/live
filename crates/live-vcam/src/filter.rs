//! The DirectShow source filter: one output pin that hands out, 30 times a second, the picture
//! Live last published.

// Method names and pointer arguments are the ones DirectShow declares.
#![allow(non_snake_case, clippy::not_unsafe_ptr_arg_deref)]

use crate::{
    FPS, HEIGHT, NAME, WIDTH,
    frame::{NV12_LEN, YUY2_LEN, black_nv12, nv12_to_yuy2},
    shared::Reader,
};
use std::{
    ffi::c_void,
    mem::ManuallyDrop,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::BITMAPINFOHEADER,
        Media::{DirectShow::*, IReferenceClock, KernelStreaming::*, MediaFoundation::*},
        System::Com::*,
    },
    core::{BOOL, GUID, HRESULT, IUnknown, Interface, OutRef, PCWSTR, PWSTR, Ref, Result, implement},
};
use windows_core::IUnknownImpl;

/// The camera's COM class.
pub(crate) const CLSID: GUID = GUID::from_u128(0x6d0b1f3a_9c52_4e8d_a1f4_7b2c5e90d318);

/// 100 ns units, DirectShow's time.
const FRAME_TIME: i64 = 10_000_000 / FPS as i64;
const PIN_NAME: &str = "Capture";

#[derive(Debug, Clone, Copy, PartialEq)]
enum Format {
    Nv12,
    Yuy2,
}

const FORMATS: [Format; 2] = [Format::Nv12, Format::Yuy2];

impl Format {
    fn subtype(self) -> GUID {
        match self {
            Self::Nv12 => MEDIASUBTYPE_NV12,
            Self::Yuy2 => MEDIASUBTYPE_YUY2,
        }
    }

    fn bytes(self) -> usize {
        match self {
            Self::Nv12 => NV12_LEN,
            Self::Yuy2 => YUY2_LEN,
        }
    }

    /// The media type; its format block belongs to the caller (`free_type`).
    fn media_type(self) -> Result<AM_MEDIA_TYPE> {
        let (fourcc, bits) = match self {
            Self::Nv12 => (b"NV12", 12),
            Self::Yuy2 => (b"YUY2", 16),
        };
        let whole = RECT { left: 0, top: 0, right: WIDTH as i32, bottom: HEIGHT as i32 };
        let info = VIDEOINFOHEADER {
            rcSource: whole,
            rcTarget: whole,
            dwBitRate: (self.bytes() * 8 * FPS as usize) as u32,
            dwBitErrorRate: 0,
            AvgTimePerFrame: FRAME_TIME,
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: WIDTH as i32,
                biHeight: HEIGHT as i32,
                biPlanes: 1,
                biBitCount: bits,
                biCompression: u32::from_le_bytes(*fourcc),
                biSizeImage: self.bytes() as u32,
                ..Default::default()
            },
        };
        // SAFETY: the block is exactly the size of what is written into it.
        let block = unsafe {
            let block = CoTaskMemAlloc(size_of::<VIDEOINFOHEADER>()) as *mut VIDEOINFOHEADER;
            if block.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            block.write_unaligned(info);
            block
        };
        Ok(AM_MEDIA_TYPE {
            majortype: MEDIATYPE_Video,
            subtype: self.subtype(),
            bFixedSizeSamples: true.into(),
            bTemporalCompression: false.into(),
            lSampleSize: self.bytes() as u32,
            formattype: FORMAT_VideoInfo,
            pUnk: ManuallyDrop::new(None),
            cbFormat: size_of::<VIDEOINFOHEADER>() as u32,
            pbFormat: block.cast(),
        })
    }

    /// The media type in memory of its own, for the calls that give it away.
    fn allocated(self) -> Result<*mut AM_MEDIA_TYPE> {
        let media = self.media_type()?;
        // SAFETY: as above.
        unsafe {
            let out = CoTaskMemAlloc(size_of::<AM_MEDIA_TYPE>()) as *mut AM_MEDIA_TYPE;
            if out.is_null() {
                free_type(&media);
                return Err(E_OUTOFMEMORY.into());
            }
            out.write(media);
            Ok(out)
        }
    }

    /// Whether `media`, which may leave things open, asks for this format.
    fn satisfies(self, media: &AM_MEDIA_TYPE) -> bool {
        let open = GUID::zeroed();
        if (media.majortype != open && media.majortype != MEDIATYPE_Video) || (media.subtype != open && media.subtype != self.subtype()) {
            return false;
        }
        if media.formattype != FORMAT_VideoInfo || media.pbFormat.is_null() || (media.cbFormat as usize) < size_of::<VIDEOINFOHEADER>() {
            return media.formattype == open;
        }
        // SAFETY: a VideoInfo block of at least that size.
        let info = unsafe { (media.pbFormat as *const VIDEOINFOHEADER).read_unaligned() };
        let header = info.bmiHeader;
        header.biWidth == WIDTH as i32 && header.biHeight.unsigned_abs() == HEIGHT
    }
}

fn free_type(media: &AM_MEDIA_TYPE) {
    // SAFETY: the format block came from `CoTaskMemAlloc`.
    unsafe { CoTaskMemFree(Some(media.pbFormat as *const c_void)) };
}

fn co_string(text: &str) -> Result<PWSTR> {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: room for the string and its terminator.
    unsafe {
        let out = CoTaskMemAlloc(wide.len() * 2) as *mut u16;
        if out.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        out.copy_from_nonoverlapping(wide.as_ptr(), wide.len());
        Ok(PWSTR(out))
    }
}

fn name_array(text: &str) -> [u16; 128] {
    let mut out = [0; 128];
    for (o, c) in out.iter_mut().take(127).zip(text.encode_utf16()) {
        *o = c;
    }
    out
}

struct Connection {
    peer: IPin,
    input: IMemInputPin,
    allocator: IMemAllocator,
    format: Format,
}

struct Streaming {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

struct State {
    /// Not counted: the filter clears it when it goes, and the graph outlives it.
    filter: *mut c_void,
    graph: *mut c_void,
    name: String,
    clock: Option<IReferenceClock>,
    run: FILTER_STATE,
    connection: Option<Connection>,
    preferred: Format,
    streaming: Option<Streaming>,
}

struct Shared(Mutex<State>);

// SAFETY: the filter is registered as free threaded ("Both"): DirectShow calls it from any thread,
// and every access to the state goes through the mutex.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

struct Sender(IMemInputPin, IMemAllocator);

// SAFETY: the downstream pin and its allocator are meant to be used from a streaming thread.
unsafe impl Send for Sender {}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start(&self) {
        let mut state = self.lock();
        if state.streaming.is_some() {
            return;
        }
        let Some(c) = &state.connection else { return };
        let (sender, format) = (Sender(c.input.clone(), c.allocator.clone()), c.format);
        // SAFETY: the allocator was agreed on when the pin connected.
        let _ = unsafe { c.allocator.Commit() };
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let thread = std::thread::Builder::new().name("live-vcam".into()).spawn(move || stream(sender, format, &stopping));
        state.streaming = thread.ok().map(|thread| Streaming { stop, thread });
    }

    fn halt(&self) {
        let (streaming, allocator) = {
            let mut state = self.lock();
            (state.streaming.take(), state.connection.as_ref().map(|c| c.allocator.clone()))
        };
        if let Some(s) = &streaming {
            s.stop.store(true, Ordering::Relaxed);
        }
        // Releases a thread waiting for a free buffer.
        if let Some(allocator) = allocator {
            // SAFETY: decommitting is allowed at any time.
            let _ = unsafe { allocator.Decommit() };
        }
        // Outside the lock: the thread may be inside a call that comes back here.
        if let Some(s) = streaming {
            let _ = s.thread.join();
        }
    }
}

fn stream(sender: Sender, format: Format, stop: &AtomicBool) {
    // SAFETY: balanced below on the same thread.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    {
        let Sender(input, allocator) = &sender;
        let reader = Reader::new();
        let black = black_nv12();
        let mut nv12 = black.clone();
        let mut converted = vec![0; if format == Format::Yuy2 { YUY2_LEN } else { 0 }];
        let period = Duration::from_nanos(1_000_000_000 / FPS as u64);
        let mut next = Instant::now();
        let mut frame = 0i64;
        while !stop.load(Ordering::Relaxed) {
            next += period;
            match next.checked_duration_since(Instant::now()) {
                Some(wait) => std::thread::sleep(wait),
                None => next = Instant::now(),
            }
            reader.read(&mut nv12, &black);
            let picture = match format {
                Format::Nv12 => &nv12,
                Format::Yuy2 => {
                    nv12_to_yuy2(&nv12, &mut converted);
                    &converted
                }
            };
            let mut sample = None;
            // SAFETY: COM calls on the agreed allocator and pin; the copy is bounded by the
            // sample's own size.
            unsafe {
                if allocator.GetBuffer(&mut sample, None, None, 0).is_err() {
                    continue;
                }
                let Some(sample) = sample else { continue };
                let Ok(data) = sample.GetPointer() else { continue };
                let size = (sample.GetSize().max(0) as usize).min(picture.len());
                std::ptr::copy_nonoverlapping(picture.as_ptr(), data, size);
                let _ = sample.SetActualDataLength(size as i32);
                let (start, end) = (frame * FRAME_TIME, (frame + 1) * FRAME_TIME);
                let _ = sample.SetTime(Some(&start), Some(&end));
                let _ = sample.SetSyncPoint(true);
                frame += 1;
                // A refusal (the graph is flushing or stopping) just loses this picture.
                let _ = input.Receive(&sample);
            }
        }
    }
    drop(sender);
    if com.is_ok() {
        // SAFETY: matches the successful initialisation above.
        unsafe { CoUninitialize() };
    }
}

#[implement(IBaseFilter)]
struct Filter {
    shared: Arc<Shared>,
    pin: Mutex<Option<IPin>>,
}

impl Filter {
    fn new() -> Self {
        let state = State {
            filter: std::ptr::null_mut(),
            graph: std::ptr::null_mut(),
            name: NAME.into(),
            clock: None,
            run: State_Stopped,
            connection: None,
            preferred: Format::Nv12,
            streaming: None,
        };
        Self { shared: Arc::new(Shared(Mutex::new(state))), pin: Mutex::default() }
    }
}

impl Filter_Impl {
    fn pin(&self) -> IPin {
        let filter: IBaseFilter = self.to_interface();
        self.shared.lock().filter = filter.as_raw();
        self.pin.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| Pin { shared: self.shared.clone() }.into()).clone()
    }
}

impl Drop for Filter {
    fn drop(&mut self) {
        self.shared.halt();
        let connection = {
            let mut state = self.shared.lock();
            state.filter = std::ptr::null_mut();
            state.connection.take()
        };
        drop(connection);
    }
}

impl IPersist_Impl for Filter_Impl {
    fn GetClassID(&self) -> Result<GUID> {
        Ok(CLSID)
    }
}

impl IMediaFilter_Impl for Filter_Impl {
    fn Stop(&self) -> Result<()> {
        self.shared.lock().run = State_Stopped;
        self.shared.halt();
        Ok(())
    }

    fn Pause(&self) -> Result<()> {
        // A live source sends nothing while paused.
        self.shared.halt();
        self.shared.lock().run = State_Paused;
        Ok(())
    }

    fn Run(&self, _start: i64) -> Result<()> {
        self.shared.lock().run = State_Running;
        self.shared.start();
        Ok(())
    }

    fn GetState(&self, _timeout: u32) -> Result<FILTER_STATE> {
        Ok(self.shared.lock().run)
    }

    fn SetSyncSource(&self, clock: Ref<IReferenceClock>) -> Result<()> {
        self.shared.lock().clock = clock.cloned();
        Ok(())
    }

    fn GetSyncSource(&self) -> Result<IReferenceClock> {
        // S_OK with no clock is what "none set" looks like.
        self.shared.lock().clock.clone().ok_or_else(windows::core::Error::empty)
    }
}

impl IBaseFilter_Impl for Filter_Impl {
    fn EnumPins(&self) -> Result<IEnumPins> {
        Ok(Pins { pin: self.pin(), at: AtomicUsize::new(0) }.into())
    }

    fn FindPin(&self, id: &PCWSTR) -> Result<IPin> {
        // SAFETY: the caller passes a NUL-terminated string.
        match unsafe { id.to_string() } {
            Ok(id) if id == PIN_NAME => Ok(self.pin()),
            _ => Err(VFW_E_NOT_FOUND.into()),
        }
    }

    fn QueryFilterInfo(&self, info: *mut FILTER_INFO) -> Result<()> {
        if info.is_null() {
            return Err(E_POINTER.into());
        }
        let state = self.shared.lock();
        // SAFETY: an out structure of the caller; the graph gets a reference for them to release.
        unsafe {
            let graph = IFilterGraph::from_raw_borrowed(&state.graph).cloned();
            info.write(FILTER_INFO { achName: name_array(&state.name), pGraph: ManuallyDrop::new(graph) });
        }
        Ok(())
    }

    fn JoinFilterGraph(&self, graph: Ref<IFilterGraph>, name: &PCWSTR) -> Result<()> {
        let mut state = self.shared.lock();
        state.graph = graph.as_ref().map_or(std::ptr::null_mut(), |g| g.as_raw());
        // SAFETY: the caller passes a NUL-terminated string or null.
        state.name = if name.is_null() { NAME.into() } else { unsafe { name.to_string() }.unwrap_or_else(|_| NAME.into()) };
        Ok(())
    }

    fn QueryVendorInfo(&self) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }
}

#[implement(IPin, IAMStreamConfig, IKsPropertySet)]
struct Pin {
    shared: Arc<Shared>,
}

impl Pin_Impl {
    /// Offer `format` to `peer` and agree on buffers.
    fn connect(&self, peer: &IPin, format: Format) -> Result<Connection> {
        let me: IPin = self.to_interface();
        let media = format.media_type()?;
        // SAFETY: standard connection calls; the media type lives until after them.
        let result = unsafe {
            peer.ReceiveConnection(&me, &media).and_then(|()| {
                let agreed = (|| {
                    let input: IMemInputPin = peer.cast()?;
                    let allocator: IMemAllocator = match input.GetAllocator() {
                        Ok(a) => a,
                        Err(_) => CoCreateInstance(&CLSID_MemoryAllocator, None, CLSCTX_INPROC_SERVER)?,
                    };
                    let wanted = ALLOCATOR_PROPERTIES { cBuffers: 4, cbBuffer: format.bytes() as i32, cbAlign: 1, cbPrefix: 0 };
                    let got = allocator.SetProperties(&wanted)?;
                    if (got.cbBuffer as usize) < format.bytes() {
                        return Err(VFW_E_BUFFER_OVERFLOW.into());
                    }
                    input.NotifyAllocator(&allocator, false)?;
                    Ok(Connection { peer: peer.clone(), input, allocator, format })
                })();
                if agreed.is_err() {
                    let _ = peer.Disconnect();
                }
                agreed
            })
        };
        free_type(&media);
        result
    }
}

impl IPin_Impl for Pin_Impl {
    fn Connect(&self, peer: Ref<IPin>, wanted: *const AM_MEDIA_TYPE) -> Result<()> {
        let peer = peer.ok()?;
        let preferred = {
            let state = self.shared.lock();
            if state.connection.is_some() {
                return Err(VFW_E_ALREADY_CONNECTED.into());
            }
            if state.run != State_Stopped {
                return Err(VFW_E_NOT_STOPPED.into());
            }
            state.preferred
        };
        // SAFETY: null or a media type of the caller.
        let wanted = unsafe { wanted.as_ref() };
        let mut order = FORMATS;
        order.sort_by_key(|f| *f != preferred);
        for format in order.into_iter().filter(|f| wanted.is_none_or(|m| f.satisfies(m))) {
            if let Ok(connection) = self.connect(peer, format) {
                self.shared.lock().connection = Some(connection);
                return Ok(());
            }
        }
        Err(VFW_E_NO_ACCEPTABLE_TYPES.into())
    }

    fn ReceiveConnection(&self, _: Ref<IPin>, _: *const AM_MEDIA_TYPE) -> Result<()> {
        // Only for input pins.
        Err(E_UNEXPECTED.into())
    }

    fn Disconnect(&self) -> Result<()> {
        if self.shared.lock().run != State_Stopped {
            return Err(VFW_E_NOT_STOPPED.into());
        }
        self.shared.halt();
        let connection = self.shared.lock().connection.take();
        drop(connection);
        Ok(())
    }

    fn ConnectedTo(&self) -> Result<IPin> {
        self.shared.lock().connection.as_ref().map(|c| c.peer.clone()).ok_or_else(|| VFW_E_NOT_CONNECTED.into())
    }

    fn ConnectionMediaType(&self, out: *mut AM_MEDIA_TYPE) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        let format = self.shared.lock().connection.as_ref().map(|c| c.format).ok_or(VFW_E_NOT_CONNECTED)?;
        // SAFETY: an out structure of the caller.
        unsafe { out.write(format.media_type()?) };
        Ok(())
    }

    fn QueryPinInfo(&self, info: *mut PIN_INFO) -> Result<()> {
        if info.is_null() {
            return Err(E_POINTER.into());
        }
        let state = self.shared.lock();
        // SAFETY: the filter pointer is cleared before the filter goes; the clone is the reference
        // the caller releases.
        unsafe {
            let filter = IBaseFilter::from_raw_borrowed(&state.filter).cloned();
            info.write(PIN_INFO { pFilter: ManuallyDrop::new(filter), dir: PINDIR_OUTPUT, achName: name_array(PIN_NAME) });
        }
        Ok(())
    }

    fn QueryDirection(&self) -> Result<PIN_DIRECTION> {
        Ok(PINDIR_OUTPUT)
    }

    fn QueryId(&self) -> Result<PWSTR> {
        co_string(PIN_NAME)
    }

    fn QueryAccept(&self, media: *const AM_MEDIA_TYPE) -> HRESULT {
        // SAFETY: null or a media type of the caller.
        match unsafe { media.as_ref() } {
            Some(media) if FORMATS.iter().any(|f| f.satisfies(media)) => S_OK,
            _ => S_FALSE,
        }
    }

    fn EnumMediaTypes(&self) -> Result<IEnumMediaTypes> {
        let preferred = self.shared.lock().preferred;
        Ok(Types { preferred, at: AtomicUsize::new(0) }.into())
    }

    fn QueryInternalConnections(&self, _: OutRef<IPin>, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EndOfStream(&self) -> Result<()> {
        Err(E_UNEXPECTED.into())
    }

    fn BeginFlush(&self) -> Result<()> {
        Err(E_UNEXPECTED.into())
    }

    fn EndFlush(&self) -> Result<()> {
        Err(E_UNEXPECTED.into())
    }

    fn NewSegment(&self, _: i64, _: i64, _: f64) -> Result<()> {
        Ok(())
    }
}

impl IAMStreamConfig_Impl for Pin_Impl {
    fn SetFormat(&self, media: *const AM_MEDIA_TYPE) -> Result<()> {
        // SAFETY: null or a media type of the caller.
        let Some(media) = (unsafe { media.as_ref() }) else { return Ok(()) };
        let format = FORMATS.into_iter().find(|f| f.satisfies(media)).ok_or(VFW_E_INVALIDMEDIATYPE)?;
        let mut state = self.shared.lock();
        // A connected pin keeps what it agreed on.
        if state.connection.as_ref().is_some_and(|c| c.format != format) {
            return Err(VFW_E_ALREADY_CONNECTED.into());
        }
        state.preferred = format;
        Ok(())
    }

    fn GetFormat(&self) -> Result<*mut AM_MEDIA_TYPE> {
        let state = self.shared.lock();
        state.connection.as_ref().map_or(state.preferred, |c| c.format).allocated()
    }

    fn GetNumberOfCapabilities(&self, count: *mut i32, size: *mut i32) -> Result<()> {
        if count.is_null() || size.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: out parameters of the caller.
        unsafe {
            *count = FORMATS.len() as i32;
            *size = size_of::<VIDEO_STREAM_CONFIG_CAPS>() as i32;
        }
        Ok(())
    }

    fn GetStreamCaps(&self, index: i32, media: *mut *mut AM_MEDIA_TYPE, caps: *mut u8) -> Result<()> {
        if media.is_null() || caps.is_null() {
            return Err(E_POINTER.into());
        }
        let format = *usize::try_from(index).ok().and_then(|i| FORMATS.get(i)).ok_or(E_INVALIDARG)?;
        let size = SIZE { cx: WIDTH as i32, cy: HEIGHT as i32 };
        let rate = (format.bytes() * 8 * FPS as usize) as i32;
        let only = VIDEO_STREAM_CONFIG_CAPS {
            guid: FORMAT_VideoInfo,
            InputSize: size,
            MinCroppingSize: size,
            MaxCroppingSize: size,
            CropGranularityX: 1,
            CropGranularityY: 1,
            MinOutputSize: size,
            MaxOutputSize: size,
            MinFrameInterval: FRAME_TIME,
            MaxFrameInterval: FRAME_TIME,
            MinBitsPerSecond: rate,
            MaxBitsPerSecond: rate,
            ..Default::default()
        };
        // SAFETY: the caller gives room for the size reported above.
        unsafe {
            *media = format.allocated()?;
            (caps as *mut VIDEO_STREAM_CONFIG_CAPS).write_unaligned(only);
        }
        Ok(())
    }
}

/// Apps look for the capture category to tell a camera's pin apart.
impl IKsPropertySet_Impl for Pin_Impl {
    fn Set(&self, _: *const GUID, _: u32, _: *const c_void, _: u32, _: *const c_void, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Get(&self, set: *const GUID, id: u32, _: *const c_void, _: u32, data: *mut c_void, size: u32, returned: *mut u32) -> Result<()> {
        // SAFETY: the pointers are the caller's and checked before use.
        unsafe {
            if set.as_ref() != Some(&AMPROPSETID_Pin) {
                return Err(E_PROP_SET_UNSUPPORTED.into());
            }
            if id != AMPROPERTY_PIN_CATEGORY.0 as u32 {
                return Err(E_PROP_ID_UNSUPPORTED.into());
            }
            if !returned.is_null() {
                *returned = size_of::<GUID>() as u32;
            }
            if !data.is_null() {
                if (size as usize) < size_of::<GUID>() {
                    return Err(E_UNEXPECTED.into());
                }
                (data as *mut GUID).write_unaligned(PIN_CATEGORY_CAPTURE);
            }
        }
        Ok(())
    }

    fn QuerySupported(&self, set: *const GUID, id: u32) -> Result<u32> {
        // SAFETY: null or the caller's GUID.
        if unsafe { set.as_ref() } != Some(&AMPROPSETID_Pin) {
            return Err(E_PROP_SET_UNSUPPORTED.into());
        }
        if id != AMPROPERTY_PIN_CATEGORY.0 as u32 {
            return Err(E_PROP_ID_UNSUPPORTED.into());
        }
        // KSPROPERTY_SUPPORT_GET
        Ok(1)
    }
}

/// Fill the caller's array from `items`, reporting `S_FALSE` when fewer were left than asked.
fn next<T>(at: &AtomicUsize, len: usize, count: u32, out: *mut T, fetched: *mut u32, mut item: impl FnMut(usize) -> Result<T>) -> HRESULT {
    if out.is_null() || (fetched.is_null() && count > 1) {
        return E_POINTER;
    }
    let mut done = 0;
    while done < count {
        let i = at.load(Ordering::Relaxed);
        if i >= len {
            break;
        }
        match item(i) {
            // SAFETY: the caller's array has `count` places.
            Ok(value) => unsafe { out.add(done as usize).write(value) },
            Err(e) => return e.code(),
        }
        at.store(i + 1, Ordering::Relaxed);
        done += 1;
    }
    if !fetched.is_null() {
        // SAFETY: an out parameter of the caller.
        unsafe { *fetched = done };
    }
    if done == count { S_OK } else { S_FALSE }
}

#[implement(IEnumPins)]
struct Pins {
    pin: IPin,
    at: AtomicUsize,
}

impl IEnumPins_Impl for Pins_Impl {
    fn Next(&self, count: u32, out: *mut Option<IPin>, fetched: *mut u32) -> HRESULT {
        next(&self.at, 1, count, out, fetched, |_| Ok(Some(self.pin.clone())))
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.at.fetch_add(count as usize, Ordering::Relaxed);
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.at.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumPins> {
        Ok(Pins { pin: self.pin.clone(), at: AtomicUsize::new(self.at.load(Ordering::Relaxed)) }.into())
    }
}

#[implement(IEnumMediaTypes)]
struct Types {
    preferred: Format,
    at: AtomicUsize,
}

impl IEnumMediaTypes_Impl for Types_Impl {
    fn Next(&self, count: u32, out: *mut *mut AM_MEDIA_TYPE, fetched: *mut u32) -> HRESULT {
        let mut order = FORMATS;
        order.sort_by_key(|f| *f != self.preferred);
        next(&self.at, order.len(), count, out, fetched, |i| order[i].allocated())
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.at.fetch_add(count as usize, Ordering::Relaxed);
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.at.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumMediaTypes> {
        Ok(Types { preferred: self.preferred, at: AtomicUsize::new(self.at.load(Ordering::Relaxed)) }.into())
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let filter: IBaseFilter = Filter::new().into();
        // SAFETY: COM's own arguments, forwarded to QueryInterface.
        unsafe { filter.query(iid, out).ok() }
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Called by COM with valid pointers.
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(class: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: COM passes valid or null pointers.
    unsafe {
        if class.is_null() || iid.is_null() || out.is_null() {
            return E_POINTER;
        }
        *out = std::ptr::null_mut();
        if *class != CLSID {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory.into();
        factory.query(iid, out)
    }
}

/// The DLL stays for as long as the app: its streaming thread must never lose its code.
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_offers_a_capture_pin_with_two_formats() {
        let filter: IBaseFilter = Filter::new().into();
        // SAFETY: calls on objects created here; what they hand out is released.
        unsafe {
            let pins = filter.EnumPins().unwrap();
            let mut found = [None];
            assert_eq!(pins.Next(&mut found, None), S_OK);
            let pin = found[0].take().unwrap();
            assert_eq!(pin.QueryDirection().unwrap(), PINDIR_OUTPUT);
            let config: IAMStreamConfig = pin.cast().unwrap();
            let (mut count, mut size) = (0, 0);
            config.GetNumberOfCapabilities(&mut count, &mut size).unwrap();
            assert_eq!((count, size as usize), (2, size_of::<VIDEO_STREAM_CONFIG_CAPS>()));
            let media = config.GetFormat().unwrap();
            assert!(Format::Nv12.satisfies(&*media) && !Format::Yuy2.satisfies(&*media));
            free_type(&*media);
            CoTaskMemFree(Some(media as *const c_void));
        }
    }
}
