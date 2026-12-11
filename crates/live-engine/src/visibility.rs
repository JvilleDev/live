//! Whether anybody can be looking at the preview: not while the window is minimized, or while
//! another program (usually a game) fills the screen it is on.

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
        System::Threading::GetCurrentProcessId,
        UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetForegroundWindow, GetShellWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible},
    },
    core::BOOL,
};

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: any window value is accepted; only `process` is written.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

fn text(window: HWND, read: unsafe fn(HWND, &mut [u16]) -> i32) -> String {
    let mut units = [0u16; 64];
    // SAFETY: the call writes no more than the buffer holds.
    let length = unsafe { read(window, &mut units) };
    String::from_utf16_lossy(&units[..length.max(0) as usize])
}

unsafe fn title(window: HWND, units: &mut [u16]) -> i32 {
    // SAFETY: forwarded with a valid buffer.
    unsafe { GetWindowTextW(window, units) }
}

unsafe fn class(window: HWND, units: &mut [u16]) -> i32 {
    // SAFETY: forwarded with a valid buffer.
    unsafe { GetClassNameW(window, units) }
}

unsafe extern "system" fn find_main(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` points at the HWND given to the enumeration, which outlives it.
    unsafe {
        if process_of(window) == GetCurrentProcessId() && IsWindowVisible(window).as_bool() && text(window, title) == "Live" {
            *(found.0 as *mut HWND) = window;
            return false.into();
        }
    }
    true.into()
}

/// The window of another program covers the whole screen `main` is on.
fn covered(main: HWND) -> bool {
    // SAFETY: plain queries; every window handle is checked by Windows and outputs are local.
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() || front == GetShellWindow() || process_of(front) == GetCurrentProcessId() {
            return false;
        }
        // The desktop itself is as large as the screen.
        if matches!(text(front, class).as_str(), "WorkerW" | "Progman") {
            return false;
        }
        let screen = MonitorFromWindow(main, MONITOR_DEFAULTTONEAREST);
        if MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) != screen {
            return false;
        }
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(screen, &mut info).as_bool() || GetWindowRect(front, &mut r).is_err() {
            return false;
        }
        let m = info.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

pub fn preview_visible() -> bool {
    let mut main = HWND::default();
    // SAFETY: the callback only runs during this call and writes to `main`.
    let _ = unsafe { EnumWindows(Some(find_main), LPARAM(&mut main as *mut HWND as isize)) };
    // Without a window to judge by, keep drawing.
    // SAFETY: a plain query on a window handle.
    main.is_invalid() || !(unsafe { IsIconic(main) }.as_bool() || covered(main))
}
