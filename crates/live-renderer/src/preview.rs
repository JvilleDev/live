//! Low-rate preview path: render the scene into a small BGRA texture and read it back through
//! double-buffered staging textures, so the CPU never waits on the GPU for the frame it just drew.
//! This is the only GPU->CPU readback in the application and it is off the encode path.

use crate::RenderError;
use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC}};

pub struct PreviewReader {
    ctx: ID3D11DeviceContext,
    pub target: ID3D11Texture2D,
    staging: [ID3D11Texture2D; 2],
    idx: usize,
    primed: bool,
    pub width: u32,
    pub height: u32,
}

fn tex(device: &ID3D11Device, w: u32, h: u32, staging: bool) -> Result<ID3D11Texture2D, RenderError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
        BindFlags: if staging { 0 } else { D3D11_BIND_RENDER_TARGET.0 as u32 },
        CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        ..Default::default()
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut t))? };
    t.ok_or_else(|| RenderError::Windows("texture".into()))
}

impl PreviewReader {
    pub fn new(device: &ID3D11Device, ctx: &ID3D11DeviceContext, width: u32, height: u32) -> Result<Self, RenderError> {
        Ok(Self {
            ctx: ctx.clone(),
            target: tex(device, width, height, false)?,
            staging: [tex(device, width, height, true)?, tex(device, width, height, true)?],
            idx: 0,
            primed: false,
            width,
            height,
        })
    }

    /// Call after rendering into `self.target`. Queues a GPU copy of this frame and returns the
    /// *previous* frame's pixels (BGRA, tightly packed), or None for the very first call.
    /// With `wait` false it also gives None, rather than stall, while the GPU is still busy.
    pub fn read_previous(&mut self, wait: bool) -> Option<Vec<u8>> {
        unsafe {
            self.ctx.CopyResource(&self.staging[self.idx], &self.target);
            // Send the copy on its way now, or a check without waiting may never find it done.
            self.ctx.Flush();
            let prev = self.idx ^ 1;
            self.idx = prev;
            if !self.primed {
                self.primed = true;
                return None;
            }
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            let flags = if wait { 0 } else { D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32 };
            self.ctx.Map(&self.staging[prev], 0, D3D11_MAP_READ, flags, Some(&mut m)).ok()?;
            let (w, h) = (self.width as usize, self.height as usize);
            let mut out = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                out.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), w * 4));
            }
            self.ctx.Unmap(&self.staging[prev], 0);
            Some(out)
        }
    }
}
