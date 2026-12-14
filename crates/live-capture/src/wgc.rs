use crate::{CaptureError, d3d::D3dContext};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU32, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::DirectXPixelFormat,
        SizeInt32,
    },
    Win32::{
        Foundation::HWND,
        Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, Gdi::HMONITOR},
        System::WinRT::{Direct3D11::IDirect3DDxgiInterfaceAccess, Graphics::Capture::IGraphicsCaptureItemInterop},
        UI::WindowsAndMessaging::IsIconic,
    },
    core::Interface,
};

/// Frames per second the output needs.
static WANTED_RATE: AtomicU32 = AtomicU32::new(60);

/// Tell captures started from now on how often a new frame is of any use.
pub fn set_capture_rate(fps: u32) {
    WANTED_RATE.store(fps.max(1), Ordering::Relaxed);
}

#[derive(Debug, Default)]
pub struct CaptureStats {
    /// Frames delivered by WGC (captured FPS = delta / time).
    pub frames: AtomicU64,
}

#[derive(Debug, Clone, Copy)]
pub struct FrameInfo {
    pub width: u32,
    pub height: u32,
    /// Monotonically increasing sequence of delivered frames.
    pub sequence: u64,
    /// WGC SystemRelativeTime in 100ns units (QPC-based, monotonic).
    pub system_time_100ns: i64,
}

struct Shared {
    latest: Option<ID3D11Texture2D>,
    info: Option<FrameInfo>,
    closed: bool,
}

/// One still picture of a window as tightly packed BGRA, for choosing which one to capture. `None`
/// when there is nothing to show: it is minimized, closed or delivers no frame within `wait`.
/// Blocks, so call it away from the UI thread.
pub fn snapshot(d3d: Arc<D3dContext>, hwnd: isize, wait: Duration) -> Option<(u32, u32, Vec<u8>)> {
    // SAFETY: the call only reads the window's state; a stale handle answers "no".
    if unsafe { IsIconic(HWND(hwnd as *mut _)) }.as_bool() {
        return None;
    }
    let capture = WindowCapture::start(d3d, hwnd).ok()?;
    let since = Instant::now();
    while capture.latest().is_none() {
        if since.elapsed() > wait || capture.is_closed() {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    capture.read_back_bgra()
}

/// Capture of a single window into a GPU-resident "latest frame" texture.
pub struct WindowCapture {
    d3d: Arc<D3dContext>,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    item: GraphicsCaptureItem,
    shared: Arc<Mutex<Shared>>,
    pub stats: Arc<CaptureStats>,
}

// SAFETY: WinRT capture objects created with a free-threaded frame pool are agile; the D3D device
// is multithread-protected (see D3dContext::new_preferring_nvidia).
unsafe impl Send for WindowCapture {}

impl WindowCapture {
    pub fn start(d3d: Arc<D3dContext>, hwnd: isize) -> Result<Self, CaptureError> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: hwnd is a window handle supplied by the caller; failure is reported as an error.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(HWND(hwnd as *mut _))? };
        Self::from_item(d3d, item)
    }

    /// Capture a whole display (`handle` from `enumerate_monitors`).
    pub fn start_monitor(d3d: Arc<D3dContext>, handle: isize) -> Result<Self, CaptureError> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: handle is an HMONITOR from EnumDisplayMonitors; failure is reported as an error.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(HMONITOR(handle as *mut _))? };
        Self::from_item(d3d, item)
    }

    fn from_item(d3d: Arc<D3dContext>, item: GraphicsCaptureItem) -> Result<Self, CaptureError> {
        if !GraphicsCaptureSession::IsSupported()? {
            return Err(CaptureError::Unsupported);
        }
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &d3d.winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let shared = Arc::new(Mutex::new(Shared { latest: None, info: None, closed: false }));
        let stats = Arc::new(CaptureStats::default());

        let (d3d_cb, shared_cb, stats_cb) = (d3d.clone(), shared.clone(), stats.clone());
        let last_size = Mutex::new(size);
        pool.FrameArrived(&TypedEventHandler::new(move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
            let Some(pool) = pool.as_ref() else { return Ok(()) };
            let frame = pool.TryGetNextFrame()?;
            let content = frame.ContentSize()?;
            let mut ls = last_size.lock().unwrap();
            if content.Width != ls.Width || content.Height != ls.Height {
                *ls = content;
                pool.Recreate(
                    &d3d_cb.winrt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    2,
                    SizeInt32 { Width: content.Width, Height: content.Height },
                )?;
            }
            let surface = frame.Surface()?;
            let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
            // SAFETY: the surface is backed by an ID3D11Texture2D on our device.
            let src: ID3D11Texture2D = unsafe { access.GetInterface()? };
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            unsafe { src.GetDesc(&mut desc) };

            let mut g = shared_cb.lock().unwrap();
            let needs_new = match &g.latest {
                Some(t) => {
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    unsafe { t.GetDesc(&mut d) };
                    d.Width != desc.Width || d.Height != desc.Height
                }
                None => true,
            };
            if needs_new {
                let td = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: desc.SampleDesc,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                    ..Default::default()
                };
                let mut tex = None;
                unsafe { d3d_cb.device.CreateTexture2D(&td, None, Some(&mut tex))? };
                g.latest = tex;
            }
            if let Some(dst) = &g.latest {
                unsafe { d3d_cb.context.CopyResource(dst, &src) };
            }
            let seq = stats_cb.frames.fetch_add(1, Ordering::Relaxed) + 1;
            g.info = Some(FrameInfo {
                width: desc.Width,
                height: desc.Height,
                sequence: seq,
                system_time_100ns: frame.SystemRelativeTime()?.Duration,
            });
            Ok(())
        }))?;

        let shared_closed = shared.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            shared_closed.lock().unwrap().closed = true;
            Ok(())
        }))?;

        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        let _ = session.SetIsBorderRequired(false); // no yellow border; ignore if refused
        // Without this a fast display has every one of its frames copied. The interval is under one
        // output frame, so that a 144 or 165 Hz display still delivers at least one for each.
        let interval = TimeSpan { Duration: 7_000_000 / WANTED_RATE.load(Ordering::Relaxed) as i64 };
        if let Err(e) = session.SetMinUpdateInterval(interval) {
            tracing::debug!("this Windows cannot limit the capture rate: {e}");
        }
        session.StartCapture()?;
        tracing::info!(width = size.Width, height = size.Height, "window capture started");
        Ok(Self { d3d, pool, session, item, shared, stats })
    }

    /// The latest frame texture (GPU resident) and its metadata, if any frame arrived yet.
    pub fn latest(&self) -> Option<(ID3D11Texture2D, FrameInfo)> {
        let g = self.shared.lock().unwrap();
        Some((g.latest.clone()?, g.info?))
    }

    /// True once the captured window was closed (source invalidation).
    pub fn is_closed(&self) -> bool {
        self.shared.lock().unwrap().closed
    }

    /// Copy the latest frame to the CPU as tightly packed BGRA. Not for the capture path: it waits
    /// for the GPU.
    pub fn read_back_bgra(&self) -> Option<(u32, u32, Vec<u8>)> {
        let (tex, info) = self.latest()?;
        unsafe {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging = None;
            self.d3d.device.CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
            let staging = staging?;
            self.d3d.context.CopyResource(&staging, &tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.d3d.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut m)).ok()?;
            let (w, h) = (info.width as usize, info.height as usize);
            let mut out = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let row = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w * 4);
                out.extend_from_slice(row);
            }
            self.d3d.context.Unmap(&staging, 0);
            Some((info.width, info.height, out))
        }
    }
}

impl Drop for WindowCapture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
        let _ = &self.item;
    }
}
