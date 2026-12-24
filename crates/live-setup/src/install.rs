//! Per-user installation and removal: files, shortcuts and the Add/Remove Programs entry.

use std::{
    ffi::c_void,
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

use windows::{
    Win32::{
        Foundation::ERROR_SUCCESS,
        System::{
            Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile},
            Registry::{HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW},
        },
        UI::{
            Shell::{FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink},
            WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
        },
    },
    core::{GUID, HSTRING, Interface, PCWSTR},
};

use crate::{
    payload::{self, MCP_SCRIPT},
    system::{self, UNINSTALL_KEY},
};

pub const REPO_URL: &str = "https://github.com/JvilleDev/live";
pub const RELEASE_NOTES_URL: &str = concat!("https://github.com/JvilleDev/live/releases/tag/v", env!("CARGO_PKG_VERSION"));

pub const INSTALL_TASKS: [&str; 6] = [
    "Comprobando e instalando FFmpeg y ffprobe",
    "Copiando live.exe",
    "Copiando el desinstalador",
    "Creando accesos directos",
    "Registrando el desinstalador",
    "Preparando %APPDATA%\\Live",
];
pub const UNINSTALL_TASKS: [&str; 3] = ["Quitando accesos directos", "Quitando el registro", "Borrando archivos"];

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CHUNK: usize = 256 * 1024;
const START_MENU_FOLDER: &str = "Live";

pub struct Options {
    pub dir: PathBuf,
    pub desktop_shortcut: bool,
    pub start_menu: bool,
    pub mcp_shortcut: bool,
}

#[derive(Clone, Debug)]
pub enum Event {
    /// Task `i` (index into `INSTALL_TASKS` / `UNINSTALL_TASKS`) started.
    Task(usize),
    /// Overall progress, 0.0..=1.0.
    Progress(f32),
    Done,
    Failed(String),
}

type Report<'a> = &'a mut dyn FnMut(Event);

/// Blocking; run on a std::thread. Calls `report` with `Task(i)` when task i starts, `Progress` as bytes are
/// written, then exactly one of `Done` / `Failed`.
pub fn install(opts: Options, mut report: impl FnMut(Event) + Send + 'static) {
    match run_install(&opts, &mut report) {
        Ok(()) => {
            report(Event::Progress(1.0));
            report(Event::Done);
        }
        Err(msg) => report(Event::Failed(msg)),
    }
}

/// Blocking. Removes shortcuts, the registry key, files in the install dir except the running uninstall.exe
/// (and %APPDATA%\Live when `remove_user_data`). Same event contract with `UNINSTALL_TASKS`.
pub fn uninstall(remove_user_data: bool, mut report: impl FnMut(Event) + Send + 'static) {
    match run_uninstall(remove_user_data, &mut report) {
        Ok(()) => {
            report(Event::Progress(1.0));
            report(Event::Done);
        }
        Err(msg) => report(Event::Failed(msg)),
    }
}

/// After uninstall, just before the process exits: deletes the install dir (including the running exe) a moment
/// later, from a hidden cmd.
pub fn schedule_dir_removal(dir: &Path) {
    let _ = Command::new("cmd")
        .raw_arg(format!("/C ping -n 3 127.0.0.1 >nul & rmdir /s /q \"{}\"", dir.display()))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub fn launch_live(dir: &Path) -> std::io::Result<()> {
    Command::new(dir.join("live.exe")).current_dir(dir).spawn().map(|_| ())
}

/// Update the running installation without recreating its shortcuts or touching user data.
pub fn update(live: &Path) {
    let Some(dir) = live.parent().filter(|_| live.is_absolute() && live.file_name().is_some_and(|name| name.eq_ignore_ascii_case("live.exe"))) else {
        update_error("Could not locate the Live installation.");
        return;
    };
    let setup = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            update_error(&format!("Could not locate the installer: {error}"));
            return;
        }
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while system::live_running_in(dir) {
        if std::time::Instant::now() >= deadline {
            update_error("Live is still running. Close any other Live windows and try again.");
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    if let Err(error) = replace_installation(live, dir, &setup) {
        update_error(&error);
    }
    if !system::live_running_in(dir) {
        let mut app = Command::new(live);
        app.current_dir(dir);
        if let Some(id) = setup.file_stem() {
            app.arg("--update-cleanup").arg(id);
        }
        if let Err(error) = app.spawn() {
            update_error(&format!("Could not reopen Live: {error}"));
        }
    }
}

fn replace_installation(live: &Path, dir: &Path, setup: &Path) -> Result<(), String> {
    let mut payload = payload::live_exe().ok_or("The installer does not contain live.exe.")?;
    // Leave the old app in place if refreshing the uninstaller fails.
    let installed = system::installed_dir().is_some_and(|installed| same_file(&installed, dir));
    crate::ffmpeg::ensure(dir, |_| {})?;
    if installed {
        let mut uninstaller = fs::File::open(setup).map_err(|error| error.to_string())?;
        write_atomic(&dir.join("uninstall.exe"), &mut |_| {}, &mut uninstaller)
            .map_err(|error| format!("Could not update the uninstaller: {error}"))?;
    }
    write_camera(dir).map_err(|error| format!("Could not update the virtual camera: {error}"))?;
    write_atomic(live, &mut |_| {}, &mut payload).map_err(|error| format!("Could not update live.exe: {error}"))?;
    if installed {
        RegKey::create(UNINSTALL_KEY)?.set_string("DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    }
    Ok(())
}

fn update_error(message: &str) {
    // SAFETY: both HSTRINGs are valid for the duration of the call and the dialog has no owner.
    unsafe { MessageBoxW(None, &HSTRING::from(message), &HSTRING::from("Update Live"), MB_OK | MB_ICONERROR) };
}

// ---------------------------------------------------------------------------------------------------------------
// Install

fn run_install(opts: &Options, report: Report) -> Result<(), String> {
    let live = payload::live_exe().ok_or("Este instalador se compiló sin live.exe; no puede instalar.")?;
    let dir = &opts.dir;
    if dir.as_os_str().is_empty() {
        return Err("Elige una carpeta de instalación.".into());
    }
    if system::live_running_in(dir) {
        return Err("Live se está ejecutando desde esa carpeta. Ciérralo e inténtalo de nuevo.".into());
    }
    fs::create_dir_all(dir).map_err(|e| format!("No se pudo crear {}: {e}", dir.display()))?;

    let setup = std::env::current_exe().map_err(|e| format!("No se pudo localizar el instalador: {e}"))?;
    let setup_len = fs::metadata(&setup).map_err(|e| format!("No se pudo leer el instalador: {e}"))?.len();
    let total = (live.len() as u64 + setup_len).max(1);
    let mut done = 0u64;

    report(Event::Task(0));
    crate::ffmpeg::ensure(dir, |p| report(Event::Progress(0.5 * p)))?;
    report(Event::Task(1));
    let live_path = dir.join("live.exe");
    let mut src: &[u8] = live;
    write_atomic(&live_path, &mut |n| bump(report, &mut done, total, n), &mut src)
        .map_err(|e| format!("No se pudo escribir live.exe: {e}"))?;
    write_camera(dir).map_err(|e| format!("No se pudo escribir la cámara virtual: {e}"))?;

    report(Event::Task(2));
    let uninstaller = dir.join("uninstall.exe");
    if same_file(&setup, &uninstaller) {
        bump(report, &mut done, total, setup_len as usize);
    } else {
        let mut src = fs::File::open(&setup).map_err(|e| format!("No se pudo leer el instalador: {e}"))?;
        write_atomic(&uninstaller, &mut |n| bump(report, &mut done, total, n), &mut src)
            .map_err(|e| format!("No se pudo escribir uninstall.exe: {e}"))?;
    }

    report(Event::Task(3));
    if opts.mcp_shortcut {
        fs::write(dir.join("mcp-connect.ps1"), MCP_SCRIPT).map_err(|e| format!("No se pudo escribir mcp-connect.ps1: {e}"))?;
    }
    create_shortcuts(opts, &live_path, &uninstaller)?;
    report(Event::Progress(0.93));

    report(Event::Task(4));
    register_uninstaller(dir, live.len() as u64 + setup_len + MCP_SCRIPT.len() as u64)?;
    report(Event::Progress(0.97));

    report(Event::Task(5));
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let live_data = PathBuf::from(appdata).join("Live");
        fs::create_dir_all(&live_data).map_err(|e| format!("No se pudo crear {}: {e}", live_data.display()))?;
    }
    Ok(())
}

/// The DLL Live registers as a camera the first time it is turned on. Apps load a copy of it, so
/// this one can always be replaced.
fn write_camera(dir: &Path) -> std::io::Result<()> {
    match payload::live_vcam() {
        Some(mut dll) => write_atomic(&dir.join(live_vcam::DLL), &mut |_| {}, &mut dll),
        None => Ok(()),
    }
}

/// Count `written` bytes and report overall progress (the copies fill the range from 50% to 90% of the bar).
fn bump(report: Report, done: &mut u64, total: u64, written: usize) {
    *done += written as u64;
    report(Event::Progress(0.5 + 0.4 * (*done as f32 / total as f32).min(1.0)));
}

/// Stream `src` into `<path>.part` in chunks (calling `on_chunk` with each size), then rename over `path`.
fn write_atomic(path: &Path, on_chunk: &mut dyn FnMut(usize), src: &mut dyn Read) -> std::io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    let result = (|| {
        let mut out = fs::File::create(&part)?;
        let mut buf = vec![0u8; CHUNK];
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            on_chunk(n);
        }
        out.flush()?;
        out.sync_all()?;
        drop(out);
        fs::rename(&part, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Shortcuts

/// Initialises COM on this thread for its lifetime.
struct ComGuard(bool);

impl ComGuard {
    fn new() -> Self {
        // SAFETY: balanced with `CoUninitialize` in `drop` only when initialisation succeeded.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful `CoInitializeEx` in `new` on this same thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the returned buffer is copied and then released with `CoTaskMemFree`, as the API requires.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const c_void));
        s.map(PathBuf::from)
    }
}

fn start_menu_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_Programs).map(|p| p.join(START_MENU_FOLDER))
}

fn create_shortcuts(opts: &Options, live: &Path, uninstaller: &Path) -> Result<(), String> {
    let _com = ComGuard::new();
    let dir = &opts.dir;
    if opts.desktop_shortcut {
        let desktop = known_folder(&FOLDERID_Desktop).ok_or("No se encontró la carpeta del escritorio.")?;
        create_link(&desktop.join("Live.lnk"), live, None, dir, live, "Live, estudio de streaming")?;
    }
    if opts.start_menu || opts.mcp_shortcut {
        let menu = start_menu_dir().ok_or("No se encontró la carpeta del menú Inicio.")?;
        if opts.start_menu {
            create_link(&menu.join("Live.lnk"), live, None, dir, live, "Live, estudio de streaming")?;
            create_link(&menu.join("Desinstalar Live.lnk"), uninstaller, Some("--uninstall"), dir, live, "Desinstalar Live")?;
        }
        if opts.mcp_shortcut {
            let script = dir.join("mcp-connect.ps1");
            let args = format!("-NoExit -ExecutionPolicy Bypass -File \"{}\" -Apply", script.display());
            let powershell = std::env::var_os("SystemRoot")
                .map(|r| PathBuf::from(r).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
                .filter(|p| p.is_file())
                .unwrap_or_else(|| PathBuf::from("powershell.exe"));
            create_link(&menu.join("Conectar Live con Claude Code.lnk"), &powershell, Some(&args), dir, live, "Registra el servidor MCP de Live en Claude Code")?;
        }
    }
    Ok(())
}

/// Write a `.lnk` at `lnk` pointing at `target`.
fn create_link(lnk: &Path, target: &Path, args: Option<&str>, workdir: &Path, icon: &Path, description: &str) -> Result<(), String> {
    let fail = |what: &str, e: windows::core::Error| format!("No se pudo crear el acceso directo {}: {what}: {e}", lnk.display());
    if let Some(parent) = lnk.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("No se pudo crear {}: {e}", parent.display()))?;
    }
    let h = |p: &Path| HSTRING::from(p.to_string_lossy().as_ref());
    // SAFETY: COM is initialised on this thread by `ComGuard`; every argument is a valid NUL-terminated HSTRING.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| fail("crear", e))?;
        link.SetPath(&h(target)).map_err(|e| fail("destino", e))?;
        if let Some(args) = args {
            link.SetArguments(&HSTRING::from(args)).map_err(|e| fail("argumentos", e))?;
        }
        link.SetWorkingDirectory(&h(workdir)).map_err(|e| fail("carpeta de trabajo", e))?;
        link.SetIconLocation(&h(icon), 0).map_err(|e| fail("icono", e))?;
        link.SetDescription(&HSTRING::from(description)).map_err(|e| fail("descripción", e))?;
        let file: IPersistFile = link.cast().map_err(|e| fail("guardar", e))?;
        file.Save(&h(lnk), true).map_err(|e| fail("guardar", e))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Registry

/// An open HKCU key, closed on drop.
struct RegKey(HKEY);

impl RegKey {
    fn create(subkey: &str) -> Result<Self, String> {
        let mut key = HKEY::default();
        // SAFETY: `subkey` is a NUL-terminated HSTRING and `key` is a valid out pointer.
        let status = unsafe {
            RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(subkey), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None)
        };
        if status != ERROR_SUCCESS {
            return Err(format!("No se pudo abrir el registro ({}).", status.0));
        }
        Ok(Self(key))
    }

    fn set(&self, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<(), String> {
        // SAFETY: the key is open for writing and `data` is the raw value of the given type.
        let status = unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, kind, Some(data)) };
        if status != ERROR_SUCCESS {
            return Err(format!("No se pudo escribir {name} en el registro ({}).", status.0));
        }
        Ok(())
    }

    fn set_string(&self, name: &str, value: &str) -> Result<(), String> {
        let wide: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes: Vec<u8> = wide.iter().flat_map(|c| c.to_le_bytes()).collect();
        self.set(name, REG_SZ, &bytes)
    }

    fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        self.set(name, REG_DWORD, &value.to_le_bytes())
    }
}

impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: the handle came from `RegCreateKeyExW` and is closed exactly once.
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn register_uninstaller(dir: &Path, size_bytes: u64) -> Result<(), String> {
    let key = RegKey::create(UNINSTALL_KEY)?;
    key.set_string("DisplayName", "Live")?;
    key.set_string("DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    key.set_string("Publisher", "JvilleDev")?;
    key.set_string("InstallLocation", &dir.to_string_lossy())?;
    key.set_string("DisplayIcon", &dir.join("live.exe").to_string_lossy())?;
    key.set_string("UninstallString", &format!("\"{}\" --uninstall", dir.join("uninstall.exe").display()))?;
    key.set_string("URLInfoAbout", REPO_URL)?;
    key.set_dword("NoModify", 1)?;
    key.set_dword("NoRepair", 1)?;
    key.set_dword("EstimatedSize", (size_bytes / 1024).min(u32::MAX as u64) as u32)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Uninstall

fn run_uninstall(remove_user_data: bool, report: Report) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("No se pudo localizar el desinstalador: {e}"))?;
    let dir = system::installed_dir()
        .or_else(|| me.parent().map(Path::to_path_buf))
        .ok_or("No se encontró la carpeta de instalación.")?;
    if system::live_running_in(&dir) {
        return Err("Live se está ejecutando. Ciérralo e inténtalo de nuevo.".into());
    }

    report(Event::Task(0));
    {
        let _com = ComGuard::new();
        if let Some(desktop) = known_folder(&FOLDERID_Desktop) {
            let _ = fs::remove_file(desktop.join("Live.lnk"));
        }
        if let Some(menu) = start_menu_dir() {
            for name in ["Live.lnk", "Desinstalar Live.lnk", "Conectar Live con Claude Code.lnk"] {
                let _ = fs::remove_file(menu.join(name));
            }
            let _ = fs::remove_dir(&menu);
        }
    }
    report(Event::Progress(1.0 / 3.0));

    report(Event::Task(1));
    // SAFETY: `UNINSTALL_KEY` is a NUL-terminated HSTRING; a missing key just returns an error code.
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL_KEY)) };
    // An app may still hold the camera's copy open; that does not stop the uninstall.
    let _ = live_vcam::unregister();
    report(Event::Progress(2.0 / 3.0));

    report(Event::Task(2));
    remove_dir_contents(&dir, &me).map_err(|e| format!("No se pudieron borrar los archivos de {}: {e}", dir.display()))?;
    if remove_user_data {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let data = PathBuf::from(appdata).join("Live");
            if data.exists() {
                fs::remove_dir_all(&data).map_err(|e| format!("No se pudo borrar {}: {e}", data.display()))?;
            }
        }
    }
    Ok(())
}

/// Delete everything inside `dir` except `keep` (the running executable); remove `dir` itself when nothing is kept.
fn remove_dir_contents(dir: &Path, keep: &Path) -> std::io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut kept = false;
    for entry in entries {
        let path = entry?.path();
        if same_file(&path, keep) {
            kept = true;
        } else if path.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    if !kept {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}
