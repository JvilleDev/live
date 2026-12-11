//! Machine checks and installation lookups (registry, processes). All blocking.

use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, FreeLibrary, HANDLE, MAX_PATH},
        Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1},
        System::{
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
            LibraryLoader::LoadLibraryW,
            Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
            Threading::{OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
        },
    },
    core::{HSTRING, PWSTR, w},
};

const VENDOR_NVIDIA: u32 = 0x10DE;
/// First Windows 11 build.
const WINDOWS_11_BUILD: u32 = 22000;
/// Uninstall entry under HKCU, shared with `install.rs`.
pub(crate) const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Live";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Requirement {
    Required,
    Recommended,
    Optional,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Ok,
    Missing,
}

#[derive(Clone, Debug)]
pub struct Check {
    pub label: &'static str,
    pub hint: String,
    pub requirement: Requirement,
    pub status: Status,
}

impl Check {
    fn new(label: &'static str, requirement: Requirement, ok: bool, hint: String) -> Self {
        Self { label, hint, requirement, status: if ok { Status::Ok } else { Status::Missing } }
    }
}

/// Blocking (DXGI, LoadLibrary, filesystem): call off the UI thread.
pub fn run_checks() -> Vec<Check> {
    vec![check_windows(), check_gpu(), check_edge(), check_ffmpeg()]
}

/// All Required checks are Ok.
pub fn can_install(checks: &[Check]) -> bool {
    checks.iter().filter(|c| c.requirement == Requirement::Required).all(|c| c.status == Status::Ok)
}

/// %LOCALAPPDATA%\Programs\Live
pub fn default_install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(r"AppData\Local")))
        .unwrap_or_else(|| PathBuf::from(r"C:\"));
    base.join(r"Programs\Live")
}

/// InstallLocation from HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Live, if installed.
pub fn installed_dir() -> Option<PathBuf> {
    let dir = reg_string(HKEY_CURRENT_USER, UNINSTALL_KEY, "InstallLocation")?;
    (!dir.is_empty()).then(|| PathBuf::from(dir))
}

/// A live.exe process whose image path is inside `dir` is running.
pub fn live_running_in(dir: &Path) -> bool {
    let mut prefix = dir.to_string_lossy().replace('/', "\\").to_lowercase();
    while prefix.ends_with('\\') {
        prefix.pop();
    }
    prefix.push('\\');

    let mut pids = Vec::new();
    // SAFETY: the snapshot handle is closed below; `entry` carries its own size as required.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case("live.exe") {
                pids.push(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    pids.into_iter().filter_map(process_image).any(|image| image.to_lowercase().starts_with(&prefix))
}

/// Full image path of a process, if it can be queried.
fn process_image(pid: u32) -> Option<String> {
    // SAFETY: the process handle is closed before returning; the buffer outlives the call and `len` is its capacity.
    unsafe {
        let handle: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; MAX_PATH as usize];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_FORMAT(0), PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(handle);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// A REG_SZ value, or `None` when the key or value does not exist.
fn reg_string(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let subkey = HSTRING::from(subkey);
    let name = HSTRING::from(name);
    let mut bytes = 0u32;
    // SAFETY: both strings are NUL-terminated HSTRINGs; the first call only queries the size in bytes.
    let status = unsafe { RegGetValueW(root, &subkey, &name, RRF_RT_REG_SZ, None, None, Some(&mut bytes)) };
    if status != ERROR_SUCCESS || bytes == 0 {
        return None;
    }
    let mut buf = vec![0u16; bytes as usize / 2 + 1];
    let mut cap = (buf.len() * 2) as u32;
    // SAFETY: `buf` holds `cap` bytes, which is passed as the buffer capacity.
    let status = unsafe { RegGetValueW(root, &subkey, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut cap)) };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn check_windows() -> Check {
    const LABEL: &str = "Windows 11 x64";
    const HINT: &str = "Necesario para Windows Graphics Capture.";
    let build = reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion", "CurrentBuildNumber").and_then(|s| s.trim().parse::<u32>().ok());
    // This binary is x86_64, so it only runs on a 64-bit (or emulating) OS.
    let x64 = cfg!(target_arch = "x86_64");
    match build {
        Some(b) if b >= WINDOWS_11_BUILD && x64 => Check::new(LABEL, Requirement::Required, true, format!("{HINT} Compilación {b}.")),
        Some(b) => Check::new(LABEL, Requirement::Required, false, format!("{HINT} Se encontró la compilación {b}; hace falta la {WINDOWS_11_BUILD} o superior.")),
        None => Check::new(LABEL, Requirement::Required, false, format!("{HINT} No se pudo leer la versión de Windows.")),
    }
}

fn check_gpu() -> Check {
    const LABEL: &str = "GPU NVIDIA con NVENC";
    const HINT: &str = "Codificación H.264 por hardware.";
    let adapter = nvidia_adapter();
    let nvenc = nvenc_loads();
    match (adapter, nvenc) {
        (Some(name), true) => Check::new(LABEL, Requirement::Required, true, format!("{HINT} {name}.")),
        (Some(name), false) => Check::new(LABEL, Requirement::Required, false, format!("{HINT} {name}, pero falta nvEncodeAPI64.dll: actualiza el controlador de NVIDIA.")),
        (None, _) => Check::new(LABEL, Requirement::Required, false, format!("{HINT} No se encontró ninguna GPU NVIDIA.")),
    }
}

/// Name of the first hardware NVIDIA adapter.
fn nvidia_adapter() -> Option<String> {
    // SAFETY: plain DXGI enumeration; every interface returned is owned and released on drop.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut i = 0;
        while let Ok(adapter) = factory.EnumAdapters1(i) {
            i += 1;
            let Ok(desc) = adapter.GetDesc1() else { continue };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || desc.VendorId != VENDOR_NVIDIA {
                continue;
            }
            let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
            return Some(String::from_utf16_lossy(&desc.Description[..len]));
        }
        None
    }
}

fn nvenc_loads() -> bool {
    // SAFETY: loads a system DLL by name only to prove it is present, then releases it again.
    unsafe {
        match LoadLibraryW(w!("nvEncodeAPI64.dll")) {
            Ok(lib) => {
                let _ = FreeLibrary(lib);
                true
            }
            Err(_) => false,
        }
    }
}

fn check_edge() -> Check {
    let found = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|root| PathBuf::from(root).join(r"Microsoft\Edge\Application\msedge.exe"))
        .any(|p| p.is_file());
    Check::new("Microsoft Edge", Requirement::Recommended, found, "Para fuentes web: widgets de Streamlabs, Discord StreamKit.".into())
}

fn check_ffmpeg() -> Check {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::var_os("LIVE_FFMPEG_DIR") {
        dirs.push(dir.into());
    }
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    let found = dirs.iter().any(|d| d.join("ffmpeg.exe").is_file() && d.join("ffprobe.exe").is_file());
    Check::new("FFmpeg y ffprobe", Requirement::Optional, found, "Para video, cámara y playlist.".into())
}
