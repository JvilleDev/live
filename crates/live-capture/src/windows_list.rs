use windows::{
    Win32::Foundation::{CloseHandle, HWND, LPARAM, MAX_PATH},
    Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    Win32::UI::WindowsAndMessaging::*,
    core::{BOOL as CBOOL, PWSTR},
};

#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub class: String,
    pub exe: String,
}

/// Visible, titled, top-level windows (capturable candidates).
pub fn enumerate_windows() -> Vec<WindowInfo> {
    let mut out: Vec<WindowInfo> = Vec::new();
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> CBOOL {
        // SAFETY: lparam is a &mut Vec<WindowInfo> that outlives EnumWindows.
        let out = unsafe { &mut *(lparam.0 as *mut Vec<WindowInfo>) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return CBOOL(1);
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_TOOLWINDOW.0 != 0 {
                return CBOOL(1);
            }
            // Skip cloaked windows (other virtual desktops, suspended UWP shells).
            let mut cloaked = 0u32;
            let _ = windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(hwnd, windows::Win32::Graphics::Dwm::DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            if cloaked != 0 {
                return CBOOL(1);
            }
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(hwnd, &mut buf);
            if n == 0 {
                return CBOOL(1);
            }
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            let n = GetClassNameW(hwnd, &mut buf);
            let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut exe = String::new();
            if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut p = [0u16; MAX_PATH as usize];
                let mut len = p.len() as u32;
                if QueryFullProcessImageNameW(h, PROCESS_NAME_FORMAT(0), PWSTR(p.as_mut_ptr()), &mut len).is_ok() {
                    let full = String::from_utf16_lossy(&p[..len as usize]);
                    exe = full.rsplit('\\').next().unwrap_or("").to_string();
                }
                let _ = CloseHandle(h);
            }
            out.push(WindowInfo { hwnd: hwnd.0 as isize, title, class, exe });
        }
        CBOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

/// Windows that are never a useful capture target (shell hosts, input panels, this app itself).
pub fn is_noise(w: &WindowInfo) -> bool {
    const NOISE: [&str; 6] = ["textinputhost.exe", "applicationframehost.exe", "systemsettings.exe", "searchhost.exe", "startmenuexperiencehost.exe", "shellexperiencehost.exe"];
    let exe = w.exe.to_lowercase();
    NOISE.contains(&exe.as_str()) || exe == "live.exe" || w.class == "Progman" || w.class == "Windows.UI.Core.CoreWindow"
}
