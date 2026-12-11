//! Connected displays.

use windows::Win32::{
    Foundation::{LPARAM, RECT},
    Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
};
use windows::core::BOOL;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub handle: isize,
    pub width: u32,
    pub height: u32,
}

/// Displays in the order Windows enumerates them.
pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, r: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: data is the &mut Vec passed below; r is valid during the callback.
        let (out, r) = unsafe { (&mut *(data.0 as *mut Vec<MonitorInfo>), &*r) };
        out.push(MonitorInfo { handle: m.0 as isize, width: (r.right - r.left) as u32, height: (r.bottom - r.top) as u32 });
        BOOL(1)
    }
    let mut out: Vec<MonitorInfo> = Vec::new();
    // SAFETY: the callback only runs during this call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}
