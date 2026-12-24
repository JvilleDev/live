use crate::{Rect, RenderError, Round};
use std::collections::HashMap;
use windows::{
    Win32::Graphics::{
        Direct3D::{
            Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile},
            ID3DBlob, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
        },
        Direct3D11::*,
    },
    core::{Interface, PCSTR, s},
};

const HLSL: &str = r#"
cbuffer C : register(b0) { float4 rect; float4 params; float4 src; float4 wipe; float4 tint; float4 key; float4 spin; float4 pivot; float4 box0; float4 box1; };   // rect: ndc x0,y0,w,h ; params: opacity, opaque, key smoothness, key on ; src: u0,v0,du,dv ; wipe: shape, progress, softness, invert
// tint: brightness, contrast, saturation ; key: r, g, b, similarity
// spin: cos, sin, target width, target height ; pivot: xy the point turned around, as a fraction of rect, zw the two corner radii in pixels
// box0, box1: the rounded boxes, x, y, w, h as fractions of rect
Texture2D tex : register(t0);
SamplerState samp : register(s0);
struct VSOut { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; float2 at : TEXCOORD1; };
VSOut vs(uint id : SV_VertexID) {
    float2 uv = float2(id & 1, id >> 1);
    VSOut o;
    float2 about = rect.xy + pivot.xy * rect.zw;
    // Turned clockwise in pixels, where x and y measure the same.
    float2 pixels = float2(spin.z, -spin.w) * 0.5;
    float2 d = (rect.xy + uv * rect.zw - about) * pixels;
    d = float2(d.x * spin.x - d.y * spin.y, d.x * spin.y + d.y * spin.x);
    o.pos = float4(about + d / pixels, 0, 1);
    o.uv = src.xy + uv * src.zw;
    o.at = uv;
    return o;
}
float2 chroma(float3 v) {
    return float2(dot(v, float3(-0.1146, -0.3854, 0.5)), dot(v, float3(0.5, -0.4542, -0.0458)));
}
// How much of the pixel at `at` (a fraction of rect) is inside a box with rounded corners.
float rounded(float2 at, float4 area, float radius) {
    float2 size = abs(rect.zw * spin.zw * 0.5);
    float2 halfSize = area.zw * size * 0.5;
    float r = min(radius, min(halfSize.x, halfSize.y));
    float2 d = abs((at - area.xy) * size - halfSize) - halfSize + r;
    return saturate(0.5 - (length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - r));
}
float4 ps(VSOut i) : SV_TARGET {
    float4 c = tex.Sample(samp, i.uv);
    c.a = (params.y > 0.5) ? params.x : c.a * params.x;
    float3 luma = float3(0.2126, 0.7152, 0.0722);
    if (params.w > 0.5) {
        // Distance in color only, so shadows on the screen key out too.
        float d = distance(chroma(c.rgb), chroma(key.rgb));
        float kept = saturate((d - key.w) / params.z);
        c.a *= kept;
        // Take the screen's cast off the edges that stay.
        float spill = saturate((d - key.w) / (params.z + 0.1));
        c.rgb = lerp(dot(c.rgb, luma).xxx, c.rgb, spill);
    }
    c.rgb = lerp(dot(c.rgb, luma).xxx, c.rgb, tint.z);
    c.rgb = saturate((c.rgb - 0.5) * tint.y + 0.5 + tint.x);
    if (wipe.x > 0.5) {
        // When each point of the picture is uncovered, 0 first and 1 last.
        float2 p = i.uv - 0.5;
        float at = i.uv.x;
        if (wipe.x > 5.5) at = frac(i.uv.x * 10.0);
        else if (wipe.x > 4.5) at = frac(atan2(p.x, -p.y) / 6.2831853 + 1.0);
        else if (wipe.x > 3.5) at = length(p * float2(16.0, 9.0)) / length(float2(8.0, 4.5));
        else if (wipe.x > 2.5) at = (i.uv.x + i.uv.y) * 0.5;
        else if (wipe.x > 1.5) at = i.uv.y;
        if (wipe.w > 0.5) at = 1.0 - at;
        float soft = max(wipe.z, 0.001);
        c.a *= saturate((wipe.y * (1.0 + soft) - at) / soft);
    }
    if (pivot.z > 0.0) c.a *= rounded(i.at, box0, pivot.z);
    if (pivot.w > 0.0) c.a *= rounded(i.at, box1, pivot.w);
    return c;
}
"#;

pub struct Layer<'a> {
    pub texture: &'a ID3D11Texture2D,
    /// Destination in canvas pixels.
    pub dest: Rect,
    pub opacity: f32,
    /// Part of the texture to draw: u0, v0, width, height in 0..1.
    pub uv: [f32; 4],
    /// Ignore the source alpha channel (window captures are opaque).
    pub opaque: bool,
    /// Draw only the part a luma wipe has uncovered so far.
    pub wipe: Option<Wipe>,
    /// The source's picture filters.
    pub look: Look,
    /// Degrees clockwise around `origin`.
    pub rotation: f32,
    /// The point of `dest` that stays put, as fractions of its size.
    pub origin: [f32; 2],
    /// Rounded corners; a pixel has to be inside both boxes.
    pub round: [Round; 2],
}

/// How a layer's colors are changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    /// Color to make transparent, its similarity and smoothness.
    pub key: Option<([u8; 3], f32, f32)>,
}

impl Default for Look {
    fn default() -> Self {
        Self { brightness: 0.0, contrast: 1.0, saturation: 1.0, key: None }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Wipe {
    /// 1 left to right, 2 top to bottom, 3 diagonal, 4 circle, 5 clock, 6 blinds.
    pub shape: u32,
    pub progress: f32,
    pub softness: f32,
    pub invert: bool,
}

pub struct Compositor {
    device: ID3D11Device,
    ctx: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    cbuf: ID3D11Buffer,
    srv_cache: HashMap<usize, (ID3D11Texture2D, ID3D11ShaderResourceView)>,
    rtv_cache: HashMap<usize, (ID3D11Texture2D, ID3D11RenderTargetView)>,
    // GPU timing (disjoint timestamp queries, read one frame late, never blocking).
    q_disjoint: ID3D11Query,
    q_start: ID3D11Query,
    q_end: ID3D11Query,
    q_in_flight: bool,
    last_gpu_ms: Option<f32>,
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob, RenderError> {
    let mut code = None;
    let mut err = None;
    let r = unsafe {
        D3DCompile(HLSL.as_ptr() as _, HLSL.len(), None, None, None, entry, target, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &mut code, Some(&mut err))
    };
    if r.is_err() {
        let msg = err
            .map(|e| unsafe { String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize())).into_owned() })
            .unwrap_or_default();
        return Err(RenderError::Shader(msg));
    }
    code.ok_or_else(|| RenderError::Shader("no bytecode".into()))
}

fn blob_bytes(b: &ID3DBlob) -> &[u8] {
    // SAFETY: the blob owns the buffer for its lifetime.
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

impl Compositor {
    pub fn new(device: &ID3D11Device, ctx: &ID3D11DeviceContext) -> Result<Self, RenderError> {
        unsafe {
            let vs_blob = compile(s!("vs"), s!("vs_5_0"))?;
            let ps_blob = compile(s!("ps"), s!("ps_5_0"))?;
            let mut vs = None;
            device.CreateVertexShader(blob_bytes(&vs_blob), None, Some(&mut vs))?;
            let mut ps = None;
            device.CreatePixelShader(blob_bytes(&ps_blob), None, Some(&mut ps))?;

            let mut sampler = None;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;

            let mut rt = D3D11_RENDER_TARGET_BLEND_DESC::default();
            rt.BlendEnable = true.into();
            rt.SrcBlend = D3D11_BLEND_SRC_ALPHA;
            rt.DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
            rt.BlendOp = D3D11_BLEND_OP_ADD;
            rt.SrcBlendAlpha = D3D11_BLEND_ONE;
            rt.DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
            rt.BlendOpAlpha = D3D11_BLEND_OP_ADD;
            rt.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let mut bd = D3D11_BLEND_DESC::default();
            bd.RenderTarget[0] = rt;
            let mut blend = None;
            device.CreateBlendState(&bd, Some(&mut blend))?;

            let mut cbuf = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC { ByteWidth: 160, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() },
                None,
                Some(&mut cbuf),
            )?;

            let mk = |kind| -> Result<ID3D11Query, RenderError> {
                let mut q = None;
                device.CreateQuery(&D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 }, Some(&mut q))?;
                q.ok_or_else(|| RenderError::Windows("query".into()))
            };
            let none = || RenderError::Windows("resource creation returned null".into());
            Ok(Self {
                device: device.clone(),
                ctx: ctx.clone(),
                vs: vs.ok_or_else(none)?,
                ps: ps.ok_or_else(none)?,
                sampler: sampler.ok_or_else(none)?,
                blend: blend.ok_or_else(none)?,
                cbuf: cbuf.ok_or_else(none)?,
                srv_cache: HashMap::new(),
                rtv_cache: HashMap::new(),
                q_disjoint: mk(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
                q_start: mk(D3D11_QUERY_TIMESTAMP)?,
                q_end: mk(D3D11_QUERY_TIMESTAMP)?,
                q_in_flight: false,
                last_gpu_ms: None,
            })
        }
    }

    /// GPU time of the most recent completed composition, or None until a measurement completes.
    pub fn last_gpu_ms(&self) -> Option<f32> {
        self.last_gpu_ms
    }

    fn srv(&mut self, tex: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView, RenderError> {
        let key = tex.as_raw() as usize;
        if let Some((_, v)) = self.srv_cache.get(&key) {
            return Ok(v.clone());
        }
        let mut v = None;
        unsafe { self.device.CreateShaderResourceView(tex, None, Some(&mut v))? };
        let v = v.ok_or_else(|| RenderError::Windows("srv".into()))?;
        self.srv_cache.insert(key, (tex.clone(), v.clone()));
        Ok(v)
    }

    fn rtv(&mut self, tex: &ID3D11Texture2D) -> Result<ID3D11RenderTargetView, RenderError> {
        let key = tex.as_raw() as usize;
        if let Some((_, v)) = self.rtv_cache.get(&key) {
            return Ok(v.clone());
        }
        let mut v = None;
        unsafe { self.device.CreateRenderTargetView(tex, None, Some(&mut v))? };
        let v = v.ok_or_else(|| RenderError::Windows("rtv".into()))?;
        self.rtv_cache.insert(key, (tex.clone(), v.clone()));
        Ok(v)
    }

    /// Drop all cached views (call after the capture texture was recreated, e.g. on resize).
    pub fn clear_caches(&mut self) {
        self.srv_cache.clear();
        self.rtv_cache.clear();
    }

    /// Clear `target` and draw `layers` bottom to top.
    pub fn render(&mut self, target: &ID3D11Texture2D, clear: [f32; 4], layers: &[Layer]) -> Result<(), RenderError> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { target.GetDesc(&mut desc) };
        let (cw, ch) = (desc.Width as f32, desc.Height as f32);
        let rtv = self.rtv(target)?;
        unsafe {
            // Harvest the previous frame's GPU timing without blocking.
            if self.q_in_flight {
                let mut dj = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
                let ok = query_ready(&self.ctx, &self.q_disjoint, &mut dj as *mut _ as *mut _, size_of_val(&dj) as u32, D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32);
                if ok {
                    let (mut t0, mut t1) = (0u64, 0u64);
                    let a = query_ready(&self.ctx, &self.q_start, &mut t0 as *mut _ as *mut _, 8, 0);
                    let b = query_ready(&self.ctx, &self.q_end, &mut t1 as *mut _ as *mut _, 8, 0);
                    if a && b && !dj.Disjoint.as_bool() && dj.Frequency > 0 {
                        self.last_gpu_ms = Some((t1.saturating_sub(t0)) as f32 * 1000.0 / dj.Frequency as f32);
                    }
                    self.q_in_flight = false;
                }
            }
            let measure = !self.q_in_flight;
            if measure {
                self.ctx.Begin(&self.q_disjoint);
                self.ctx.End(&self.q_start);
            }

            self.ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            self.ctx.ClearRenderTargetView(&rtv, &clear);
            self.ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: cw, Height: ch, MinDepth: 0.0, MaxDepth: 1.0 }]));
            self.ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            self.ctx.IASetInputLayout(None);
            self.ctx.VSSetShader(&self.vs, None);
            self.ctx.PSSetShader(&self.ps, None);
            self.ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            self.ctx.OMSetBlendState(&self.blend, None, 0xffff_ffff);
            self.ctx.VSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));
            self.ctx.PSSetConstantBuffers(0, Some(&[Some(self.cbuf.clone())]));

            for l in layers {
                let srv = self.srv(l.texture)?;
                let r = l.dest;
                let w = l.wipe.map_or([0.0; 4], |w| [w.shape as f32, w.progress, w.softness, if w.invert { 1.0 } else { 0.0 }]);
                let (key, smoothness, keyed) = match l.look.key {
                    Some(([r, g, b], similarity, smoothness)) => ([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, similarity], smoothness.max(0.001), 1.0),
                    None => ([0.0; 4], 1.0, 0.0),
                };
                let (sin, cos) = l.rotation.to_radians().sin_cos();
                let [a, b] = l.round;
                let data: [f32; 40] = [
                    r.x / cw * 2.0 - 1.0,
                    1.0 - r.y / ch * 2.0,
                    r.w / cw * 2.0,
                    -(r.h / ch * 2.0),
                    l.opacity,
                    if l.opaque { 1.0 } else { 0.0 },
                    smoothness,
                    keyed,
                    l.uv[0],
                    l.uv[1],
                    l.uv[2],
                    l.uv[3],
                    w[0],
                    w[1],
                    w[2],
                    w[3],
                    l.look.brightness,
                    l.look.contrast,
                    l.look.saturation,
                    0.0,
                    key[0],
                    key[1],
                    key[2],
                    key[3],
                    cos,
                    sin,
                    cw,
                    ch,
                    l.origin[0],
                    l.origin[1],
                    a.radius,
                    b.radius,
                    a.frame[0],
                    a.frame[1],
                    a.frame[2],
                    a.frame[3],
                    b.frame[0],
                    b.frame[1],
                    b.frame[2],
                    b.frame[3],
                ];
                self.ctx.UpdateSubresource(&self.cbuf, 0, None, data.as_ptr() as *const _, 0, 0);
                self.ctx.PSSetShaderResources(0, Some(&[Some(srv)]));
                self.ctx.Draw(4, 0);
            }
            // Unbind so the target can be consumed by the encoder / re-bound as a source.
            self.ctx.PSSetShaderResources(0, Some(&[None]));
            self.ctx.OMSetRenderTargets(None, None);

            if measure {
                self.ctx.End(&self.q_end);
                self.ctx.End(&self.q_disjoint);
                self.q_in_flight = true;
            }
        }
        Ok(())
    }
}

/// `GetData` returns S_FALSE while the result is pending; windows-rs folds S_FALSE into `Ok(())`,
/// so call the vtable entry directly to tell "ready" (S_OK) from "not ready yet".
fn query_ready(ctx: &ID3D11DeviceContext, q: &ID3D11Query, data: *mut core::ffi::c_void, size: u32, flags: u32) -> bool {
    // SAFETY: `data` points to a live buffer of `size` bytes owned by the caller.
    unsafe { (Interface::vtable(ctx).GetData)(ctx.as_raw(), q.as_raw(), data, size, flags).0 == 0 }
}
