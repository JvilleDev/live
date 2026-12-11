use crate::{EncodeError, EncodedPacket, EncoderSettings, gop_length, sys::*};
use std::{collections::VecDeque, ffi::c_void, ptr};

/// All-zero FFI struct, the NVENC convention for "version + defaults". Same approach as the
/// bindgen `Default` impls. Some enum fields have no zero variant; every such field is either
/// assigned before use here or written by the driver before it is read (never matched on
/// while still zero).
unsafe fn zeroed<T>() -> T {
    let mut s = std::mem::MaybeUninit::<T>::uninit();
    unsafe {
        ptr::write_bytes(s.as_mut_ptr(), 0, 1);
        s.assume_init()
    }
}
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM},
        System::LibraryLoader::{GetProcAddress, LoadLibraryW},
    },
    core::{Interface, w, s},
};

const RING: usize = 8;
const OUT_BUFFERS: usize = 8;

struct Pending {
    out_idx: usize,
    slot: usize,
    mapped: NV_ENC_INPUT_PTR,
}

pub struct NvencH264 {
    _lib: HMODULE,
    api: NV_ENCODE_API_FUNCTION_LIST,
    enc: *mut c_void,
    textures: Vec<ID3D11Texture2D>,
    registered: Vec<NV_ENC_REGISTERED_PTR>,
    slot_busy: [bool; RING],
    out_bufs: Vec<NV_ENC_OUTPUT_PTR>,
    out_busy: [bool; OUT_BUFFERS],
    pending: VecDeque<Pending>,
    width: u32,
    height: u32,
    /// Codec GUIDs this GPU/driver reports (runtime capability detection).
    pub supported_codecs: Vec<&'static str>,
    pub submitted: u64,
}

// SAFETY: the encoder is used from a single encode thread at a time; the raw pointers are NVENC
// session handles with no thread affinity for the D3D11 device type.
unsafe impl Send for NvencH264 {}

macro_rules! call {
    ($self:ident, $name:ident, $label:literal, $($arg:expr),*) => {{
        let f = $self.api.$name.ok_or_else(|| EncodeError::Unavailable(concat!($label, " missing from driver").into()))?;
        // Some call sites are already inside an `unsafe` block, others are not.
        #[allow(unused_unsafe)]
        let st = unsafe { f($self.enc, $($arg),*) };
        $self.check(st, $label)?
    }};
}

fn codec_name(g: &GUID) -> &'static str {
    if *g == NV_ENC_CODEC_H264_GUID { "h264" } else if *g == NV_ENC_CODEC_HEVC_GUID { "hevc" } else if *g == NV_ENC_CODEC_AV1_GUID { "av1" } else { "other" }
}

fn preset_guid(p: u8) -> Result<GUID, EncodeError> {
    Ok(match p {
        1 => NV_ENC_PRESET_P1_GUID,
        2 => NV_ENC_PRESET_P2_GUID,
        3 => NV_ENC_PRESET_P3_GUID,
        4 => NV_ENC_PRESET_P4_GUID,
        5 => NV_ENC_PRESET_P5_GUID,
        6 => NV_ENC_PRESET_P6_GUID,
        7 => NV_ENC_PRESET_P7_GUID,
        _ => return Err(EncodeError::Unsupported(format!("NVENC preset P{p} (valid: P1..P7)"))),
    })
}

impl NvencH264 {
    pub fn new(device: &ID3D11Device, s: &EncoderSettings) -> Result<Self, EncodeError> {
        let preset = preset_guid(s.preset)?;
        unsafe {
            let lib = LoadLibraryW(w!("nvEncodeAPI64.dll")).map_err(|e| EncodeError::Unavailable(format!("nvEncodeAPI64.dll: {e}")))?;
            let create = GetProcAddress(lib, s!("NvEncodeAPICreateInstance")).ok_or_else(|| EncodeError::Unavailable("NvEncodeAPICreateInstance not exported".into()))?;
            let create: unsafe extern "C" fn(*mut NV_ENCODE_API_FUNCTION_LIST) -> NVENCSTATUS = std::mem::transmute(create);
            let mut api: NV_ENCODE_API_FUNCTION_LIST = zeroed();
            api.version = NV_ENCODE_API_FUNCTION_LIST_VER;
            let st = create(&mut api);
            if st != NVENCSTATUS::NV_ENC_SUCCESS {
                return Err(EncodeError::Nvenc { call: "NvEncodeAPICreateInstance", status: format!("{st:?}"), detail: "driver may be older than the SDK headers (12.1)".into() });
            }

            let mut me = Self {
                _lib: lib,
                api,
                enc: ptr::null_mut(),
                textures: vec![],
                registered: vec![],
                slot_busy: [false; RING],
                out_bufs: vec![],
                out_busy: [false; OUT_BUFFERS],
                pending: VecDeque::new(),
                width: s.width,
                height: s.height,
                supported_codecs: vec![],
                submitted: 0,
            };

            // Open a session on our D3D11 device.
            let mut sp: NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS = zeroed();
            sp.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
            sp.deviceType = NV_ENC_DEVICE_TYPE::NV_ENC_DEVICE_TYPE_DIRECTX;
            sp.device = device.as_raw();
            sp.apiVersion = NVENCAPI_VERSION;
            let open = me.api.nvEncOpenEncodeSessionEx.ok_or_else(|| EncodeError::Unavailable("OpenEncodeSessionEx missing".into()))?;
            let st = open(&mut sp, &mut me.enc);
            if st != NVENCSTATUS::NV_ENC_SUCCESS {
                // NVENC requires destroying the handle even on a failed open, if one was returned.
                let status = format!("{st:?}");
                if !me.enc.is_null() {
                    if let Some(d) = me.api.nvEncDestroyEncoder {
                        d(me.enc);
                    }
                    me.enc = ptr::null_mut();
                }
                return Err(EncodeError::Nvenc { call: "OpenEncodeSessionEx", status, detail: String::new() });
            }

            // Capability detection.
            let mut count = 0u32;
            call!(me, nvEncGetEncodeGUIDCount, "GetEncodeGUIDCount", &mut count);
            let mut guids: Vec<GUID> = vec![zeroed(); count as usize];
            let mut got = 0u32;
            call!(me, nvEncGetEncodeGUIDs, "GetEncodeGUIDs", guids.as_mut_ptr(), count, &mut got);
            me.supported_codecs = guids[..got as usize].iter().map(codec_name).collect();
            if !me.supported_codecs.contains(&"h264") {
                return Err(EncodeError::Unsupported("this GPU does not report H.264 encode".into()));
            }

            // Start from the preset's config, then override per settings.
            let mut pc: NV_ENC_PRESET_CONFIG = zeroed();
            pc.version = NV_ENC_PRESET_CONFIG_VER;
            pc.presetCfg.version = NV_ENC_CONFIG_VER;
            call!(me, nvEncGetEncodePresetConfigEx, "GetEncodePresetConfigEx", NV_ENC_CODEC_H264_GUID, preset, NV_ENC_TUNING_INFO::NV_ENC_TUNING_INFO_HIGH_QUALITY, &mut pc);
            let mut cfg = pc.presetCfg;
            let gop = gop_length(s.fps, s.keyframe_interval_secs);
            cfg.gopLength = gop;
            cfg.frameIntervalP = s.bframes as i32 + 1;
            cfg.rcParams.rateControlMode = NV_ENC_PARAMS_RC_MODE::NV_ENC_PARAMS_RC_CBR;
            cfg.rcParams.averageBitRate = s.bitrate_kbps * 1000;
            cfg.rcParams.maxBitRate = s.bitrate_kbps * 1000;
            cfg.rcParams.vbvBufferSize = s.bitrate_kbps * 1000; // 1 s VBV, typical for Twitch
            cfg.rcParams.vbvInitialDelay = s.bitrate_kbps * 1000;
            cfg.rcParams.multiPass = NV_ENC_MULTI_PASS::NV_ENC_MULTI_PASS_DISABLED;
            cfg.rcParams.set_enableAQ(s.adaptive_quantization as u32);
            cfg.rcParams.set_enableLookahead(s.lookahead as u32);
            if !s.lookahead {
                cfg.rcParams.lookaheadDepth = 0;
            }
            {
                let h = &mut cfg.encodeCodecConfig.h264Config;
                h.idrPeriod = gop;
                h.set_repeatSPSPPS(1);
                h.chromaFormatIDC = 1;
                let v = &mut h.h264VUIParameters;
                v.videoSignalTypePresentFlag = 1;
                v.videoFormat = NV_ENC_VUI_VIDEO_FORMAT::NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
                v.videoFullRangeFlag = 0; // limited range
                v.colourDescriptionPresentFlag = 1;
                v.colourPrimaries = NV_ENC_VUI_COLOR_PRIMARIES::NV_ENC_VUI_COLOR_PRIMARIES_BT709;
                v.transferCharacteristics = NV_ENC_VUI_TRANSFER_CHARACTERISTIC::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
                v.colourMatrix = NV_ENC_VUI_MATRIX_COEFFS::NV_ENC_VUI_MATRIX_COEFFS_BT709;
            }

            let mut ip: NV_ENC_INITIALIZE_PARAMS = zeroed();
            ip.version = NV_ENC_INITIALIZE_PARAMS_VER;
            ip.encodeGUID = NV_ENC_CODEC_H264_GUID;
            ip.presetGUID = preset;
            ip.encodeWidth = s.width;
            ip.encodeHeight = s.height;
            ip.darWidth = s.width;
            ip.darHeight = s.height;
            ip.frameRateNum = s.fps;
            ip.frameRateDen = 1;
            ip.enableEncodeAsync = 0;
            ip.enablePTD = 1;
            ip.encodeConfig = &mut cfg;
            ip.tuningInfo = NV_ENC_TUNING_INFO::NV_ENC_TUNING_INFO_HIGH_QUALITY;
            ip.bufferFormat = NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_ARGB;
            call!(me, nvEncInitializeEncoder, "InitializeEncoder", &mut ip);

            // Input ring: BGRA render targets, registered once.
            for _ in 0..RING {
                let desc = D3D11_TEXTURE2D_DESC {
                    Width: s.width,
                    Height: s.height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    ..Default::default()
                };
                let mut tex = None;
                device.CreateTexture2D(&desc, None, Some(&mut tex))?;
                let tex = tex.ok_or_else(|| EncodeError::Windows("texture".into()))?;
                let mut rr: NV_ENC_REGISTER_RESOURCE = zeroed();
                rr.version = NV_ENC_REGISTER_RESOURCE_VER;
                rr.resourceType = NV_ENC_INPUT_RESOURCE_TYPE::NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
                rr.width = s.width;
                rr.height = s.height;
                rr.pitch = 0;
                rr.resourceToRegister = tex.as_raw();
                rr.bufferFormat = NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_ARGB;
                rr.bufferUsage = NV_ENC_BUFFER_USAGE::NV_ENC_INPUT_IMAGE;
                call!(me, nvEncRegisterResource, "RegisterResource", &mut rr);
                me.registered.push(rr.registeredResource);
                me.textures.push(tex);
            }
            for _ in 0..OUT_BUFFERS {
                let mut bb: NV_ENC_CREATE_BITSTREAM_BUFFER = zeroed();
                bb.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
                call!(me, nvEncCreateBitstreamBuffer, "CreateBitstreamBuffer", &mut bb);
                me.out_bufs.push(bb.bitstreamBuffer);
            }
            tracing::info!(codecs = ?me.supported_codecs, w = s.width, h = s.height, fps = s.fps, kbps = s.bitrate_kbps, "NVENC H.264 session ready");
            Ok(me)
        }
    }

    fn check(&self, st: NVENCSTATUS, call: &'static str) -> Result<(), EncodeError> {
        if st == NVENCSTATUS::NV_ENC_SUCCESS {
            return Ok(());
        }
        let detail = self
            .api
            .nvEncGetLastErrorString
            .map(|f| unsafe {
                let p = f(self.enc);
                if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
            })
            .unwrap_or_default();
        Err(EncodeError::Nvenc { call, status: format!("{st:?}"), detail })
    }

    /// Reserve an input slot. Render into `slot_texture(slot)`, then call `submit(slot, pts)`.
    pub fn begin_frame(&mut self) -> Result<usize, EncodeError> {
        let slot = self.slot_busy.iter().position(|b| !b).ok_or(EncodeError::NoFreeSlot)?;
        if self.out_busy.iter().all(|b| *b) {
            return Err(EncodeError::NoFreeSlot);
        }
        self.slot_busy[slot] = true;
        Ok(slot)
    }

    pub fn slot_texture(&self, slot: usize) -> &ID3D11Texture2D {
        &self.textures[slot]
    }

    /// Release a slot that was reserved but not submitted.
    pub fn cancel_frame(&mut self, slot: usize) {
        self.slot_busy[slot] = false;
    }

    /// Submit the slot for encoding and return any packets that became available.
    pub fn submit(&mut self, slot: usize, pts: u64, force_idr: bool) -> Result<Vec<EncodedPacket>, EncodeError> {
        let out_idx = self.out_busy.iter().position(|b| !b).ok_or(EncodeError::NoFreeSlot)?;
        let mut map: NV_ENC_MAP_INPUT_RESOURCE = unsafe { zeroed() };
        map.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
        map.registeredResource = self.registered[slot];
        call!(self, nvEncMapInputResource, "MapInputResource", &mut map);

        let mut pic: NV_ENC_PIC_PARAMS = unsafe { zeroed() };
        pic.version = NV_ENC_PIC_PARAMS_VER;
        pic.inputWidth = self.width;
        pic.inputHeight = self.height;
        pic.inputPitch = 0;
        pic.inputBuffer = map.mappedResource;
        pic.outputBitstream = self.out_bufs[out_idx];
        pic.bufferFmt = map.mappedBufferFmt;
        pic.pictureStruct = NV_ENC_PIC_STRUCT::NV_ENC_PIC_STRUCT_FRAME;
        pic.inputTimeStamp = pts;
        if force_idr {
            pic.encodePicFlags = NV_ENC_PIC_FLAGS::NV_ENC_PIC_FLAG_FORCEIDR as u32 | NV_ENC_PIC_FLAGS::NV_ENC_PIC_FLAG_OUTPUT_SPSPPS as u32;
        }
        self.out_busy[out_idx] = true;
        self.pending.push_back(Pending { out_idx, slot, mapped: map.mappedResource });
        self.submitted += 1;

        let f = self.api.nvEncEncodePicture.ok_or_else(|| EncodeError::Unavailable("EncodePicture missing".into()))?;
        let st = unsafe { f(self.enc, &mut pic) };
        match st {
            NVENCSTATUS::NV_ENC_SUCCESS => self.drain(),
            NVENCSTATUS::NV_ENC_ERR_NEED_MORE_INPUT => Ok(vec![]),
            other => Err(self.check(other, "EncodePicture").unwrap_err()),
        }
    }

    fn drain(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        let mut out = vec![];
        while let Some(p) = self.pending.pop_front() {
            let mut lock: NV_ENC_LOCK_BITSTREAM = unsafe { zeroed() };
            lock.version = NV_ENC_LOCK_BITSTREAM_VER;
            lock.outputBitstream = self.out_bufs[p.out_idx];
            call!(self, nvEncLockBitstream, "LockBitstream", &mut lock);
            // SAFETY: NVENC guarantees bitstreamBufferPtr is valid for bitstreamSizeInBytes until unlock.
            let data = unsafe { std::slice::from_raw_parts(lock.bitstreamBufferPtr as *const u8, lock.bitstreamSizeInBytes as usize) }.to_vec();
            out.push(EncodedPacket {
                data,
                pts: lock.outputTimeStamp,
                keyframe: matches!(lock.pictureType, NV_ENC_PIC_TYPE::NV_ENC_PIC_TYPE_IDR | NV_ENC_PIC_TYPE::NV_ENC_PIC_TYPE_I),
            });
            call!(self, nvEncUnlockBitstream, "UnlockBitstream", self.out_bufs[p.out_idx]);
            call!(self, nvEncUnmapInputResource, "UnmapInputResource", p.mapped);
            self.out_busy[p.out_idx] = false;
            self.slot_busy[p.slot] = false;
        }
        Ok(out)
    }

    /// Flush the encoder at end of stream and return remaining packets.
    pub fn flush(&mut self) -> Result<Vec<EncodedPacket>, EncodeError> {
        let mut pic: NV_ENC_PIC_PARAMS = unsafe { zeroed() };
        pic.version = NV_ENC_PIC_PARAMS_VER;
        pic.encodePicFlags = NV_ENC_PIC_FLAGS::NV_ENC_PIC_FLAG_EOS as u32;
        call!(self, nvEncEncodePicture, "EncodePicture(EOS)", &mut pic);
        self.drain()
    }
}

impl Drop for NvencH264 {
    fn drop(&mut self) {
        unsafe {
            while let Some(p) = self.pending.pop_front() {
                if let Some(f) = self.api.nvEncUnmapInputResource {
                    f(self.enc, p.mapped);
                }
            }
            if self.enc.is_null() {
                return;
            }
            if let Some(f) = self.api.nvEncDestroyBitstreamBuffer {
                for b in &self.out_bufs {
                    f(self.enc, *b);
                }
            }
            if let Some(f) = self.api.nvEncUnregisterResource {
                for r in &self.registered {
                    f(self.enc, *r);
                }
            }
            if let Some(f) = self.api.nvEncDestroyEncoder {
                f(self.enc);
            }
        }
    }
}
