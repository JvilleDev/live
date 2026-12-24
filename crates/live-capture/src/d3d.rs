use crate::CaptureError;
use windows::{
    Win32::Foundation::{HANDLE, HMODULE},
    Win32::System::Threading::{ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, NORMAL_PRIORITY_CLASS, SetPriorityClass},
    Graphics::DirectX::Direct3D11::IDirect3DDevice,
    Win32::Graphics::{
        Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0},
        Direct3D11::*,
        Dxgi::*,
    },
    Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice,
    core::Interface,
};

pub const VENDOR_NVIDIA: u32 = 0x10DE;

#[derive(Debug, Clone)]
pub struct GpuInfo {
    pub name: String,
    pub vendor_id: u32,
    pub dedicated_vram_bytes: u64,
}

/// The single D3D11 device shared by capture, composition and (later) encoding.
pub struct D3dContext {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub winrt_device: IDirect3DDevice,
    pub gpu: GpuInfo,
}

// The scheduling class of a process on the GPU; no `windows` feature is needed for this one export.
#[link(name = "gdi32")]
unsafe extern "system" {
    fn D3DKMTSetProcessSchedulingPriorityClass(process: HANDLE, class: i32) -> i32;
}

const GPU_NORMAL: i32 = 2;
const GPU_ABOVE_NORMAL: i32 = 3;
const GPU_HIGH: i32 = 4;

impl D3dContext {
    /// Give up the raised priorities, so that a game comes first while nothing is being output.
    pub fn restore_gpu_priority(&self) {
        // SAFETY: the pseudo-handle of this process and a documented priority class.
        if let Err(e) = unsafe { SetPriorityClass(GetCurrentProcess(), NORMAL_PRIORITY_CLASS) } {
            tracing::debug!("CPU priority could not be restored ({e})");
        }
        // SAFETY: as in `raise_gpu_priority`.
        unsafe { D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), GPU_NORMAL) };
        // SAFETY: a valid device interface and the default priority.
        if let Err(e) = self.device.cast::<IDXGIDevice>().and_then(|d| unsafe { d.SetGPUThreadPriority(0) }) {
            tracing::debug!("GPU priority could not be restored ({e})");
        }
    }

    /// Ask Windows to serve this process' GPU work ahead of a game that keeps the GPU busy, as OBS
    /// does, so composition and encoding do not miss frames. What was granted is logged.
    pub fn raise_gpu_priority(&self) {
        // The CPU too: a game that fills it would otherwise delay the sound and the encoder.
        // SAFETY: the pseudo-handle of this process and a documented priority class.
        if let Err(e) = unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) } {
            tracing::warn!("CPU priority could not be raised ({e})");
        }
        // SAFETY: the pseudo-handle of this process is always valid, and the call only reads it.
        let class = [(GPU_HIGH, "high"), (GPU_ABOVE_NORMAL, "above normal")]
            .into_iter()
            .find(|(class, _)| unsafe { D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), *class) } >= 0)
            .map(|(_, name)| name);
        // SAFETY: a valid device interface and a priority within the documented -7..=7.
        let thread = self.device.cast::<IDXGIDevice>().and_then(|d| unsafe { d.SetGPUThreadPriority(7) });
        match (class, thread) {
            (Some(class), Ok(())) => tracing::info!("GPU priority: {class} process class, raised device priority"),
            (Some(class), Err(e)) => tracing::warn!("GPU priority: {class} process class; the device priority was refused ({e})"),
            (None, Ok(())) => tracing::warn!("GPU priority: only the device priority was raised; running as administrator allows more"),
            (None, Err(e)) => tracing::warn!("GPU priority could not be raised ({e})"),
        }
    }

    fn adapters() -> Result<Vec<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)>, CaptureError> {
        // SAFETY: DXGI returns owned adapters and writes each description by value.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            let mut adapters = Vec::new();
            let mut i = 0;
            while let Ok(adapter) = factory.EnumAdapters1(i) {
                i += 1;
                let Ok(desc) = adapter.GetDesc1() else { continue };
                if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0 {
                    adapters.push((adapter, desc));
                }
            }
            adapters.sort_by_key(|(_, d)| d.VendorId != VENDOR_NVIDIA);
            Ok(adapters)
        }
    }

    /// Query defaults without allocating a second device on the UI thread.
    pub fn prefer_low_power() -> bool {
        Self::adapters().is_ok_and(|adapters| adapters.first().is_none_or(|(_, d)| {
            low_power(d.VendorId, d.DedicatedVideoMemory as u64)
        }))
    }

    /// Try NVIDIA first, then every other hardware adapter before WARP.
    pub fn new_preferring_nvidia() -> Result<Self, CaptureError> {
        // SAFETY: adapters remain live during device creation. Outputs are owned COM interfaces.
        unsafe {
            let adapters = Self::adapters()?;
            let create = |adapter: Option<&IDXGIAdapter1>| {
                let driver = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_WARP };
                let adapter: Option<IDXGIAdapter> = adapter.and_then(|a| a.cast().ok());
                // Video support is what the GPU encoders need; some drivers refuse the flag.
                let mut result = Err(CaptureError::Windows("device missing".into()));
                for flags in [D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_CREATE_DEVICE_BGRA_SUPPORT] {
                    let (mut device, mut context) = (None, None);
                    let made = D3D11CreateDevice(
                        adapter.as_ref(),
                        driver,
                        HMODULE::default(),
                        flags,
                        Some(&[D3D_FEATURE_LEVEL_11_0]),
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    );
                    match (made, device, context) {
                        (Ok(()), Some(device), Some(context)) => return Ok((device, context)),
                        (Err(e), ..) => result = Err(e.into()),
                        _ => {}
                    }
                }
                result
            };

            let hardware = adapters.into_iter().find_map(|(adapter, desc)| match create(Some(&adapter)) {
                Ok(made) => {
                    let name_len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
                    let name = String::from_utf16_lossy(&desc.Description[..name_len]);
                    Some((made, GpuInfo { name, vendor_id: desc.VendorId, dedicated_vram_bytes: desc.DedicatedVideoMemory as u64 }))
                }
                Err(e) => {
                    tracing::warn!("the graphics adapter could not be used ({e})");
                    None
                }
            });
            let ((device, context), gpu) = match hardware {
                Some(found) => found,
                None => {
                    tracing::warn!("no usable GPU: composing on the CPU (WARP)");
                    (create(None)?, GpuInfo { name: "Software rendering (WARP)".into(), vendor_id: 0, dedicated_vram_bytes: 0 })
                }
            };

            // WGC callbacks and the render thread both touch the immediate context.
            let mt: ID3D11Multithread = device.cast()?;
            let _ = mt.SetMultithreadProtected(true);

            let dxgi: IDXGIDevice = device.cast()?;
            let winrt_device: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;
            Ok(Self {
                device,
                context,
                winrt_device,
                gpu,
            })
        }
    }
}

// SAFETY: the device is created with ID3D11Multithread protection enabled, and D3D11 devices and
// WinRT Direct3D devices are free-threaded COM objects. The immediate context is only used while
// that protection is on.
unsafe impl Send for D3dContext {}
unsafe impl Sync for D3dContext {}

fn low_power(vendor: u32, dedicated: u64) -> bool {
    vendor == 0 || (vendor == 0x8086 && dedicated < 1024 * 1024 * 1024)
}

impl GpuInfo {
    pub fn low_power(&self) -> bool {
        low_power(self.vendor_id, self.dedicated_vram_bytes)
    }
}

#[test]
fn shared_memory_intel_and_warp_use_lower_defaults() {
    assert!(low_power(0x8086, 128 << 20));
    assert!(low_power(0, 0));
    assert!(!low_power(0x8086, 4 << 30));
    assert!(!low_power(VENDOR_NVIDIA, 4 << 30));
}
