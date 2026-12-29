//! A browser process: the headless one shared by all pages, or one visiting a signed-in site.

use std::{
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    },
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY: u32 = 0x0000_4000;

/// Ends the browser (and its helper processes) when Live exits, however it exits.
struct Job(HANDLE);

// SAFETY: a job handle may be used and closed from any thread.
unsafe impl Send for Job {}

impl Job {
    fn holding(child: &Child) -> windows::core::Result<Self> {
        // SAFETY: plain Win32 calls on a handle we create and a child we own; the struct passed
        // matches the information class and size.
        unsafe {
            let job = Job(CreateJobObjectW(None, None)?);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const info).cast(), size_of_val(&info) as u32)?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle()))?;
            Ok(job)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is owned by this value.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Running {
    child: Child,
    _job: Option<Job>,
    /// DevTools WebSocket address on 127.0.0.1.
    endpoint: String,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub struct Host {
    profile: PathBuf,
    /// With a window the user can see and type in.
    visible: bool,
    running: Mutex<Option<Running>>,
}

fn executable() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LIVE_BROWSER") {
        return Some(p.into());
    }
    ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|root| PathBuf::from(root).join(r"Microsoft\Edge\Application\msedge.exe"))
        .find(|p| p.is_file())
}

impl Host {
    /// `profile` is the browser's own data folder, separate from the user's everyday browser.
    pub fn new(profile: PathBuf) -> Self {
        Self { profile, visible: false, running: Mutex::new(None) }
    }

    /// Like `new`, but showing a window.
    pub(crate) fn windowed(profile: PathBuf) -> Self {
        Self { visible: true, ..Self::new(profile) }
    }

    /// Give the browser this long to end by itself; dropping the host ends it anyway.
    pub(crate) fn wait(&self, time: Duration) {
        let mut running = self.running.lock().unwrap();
        let Some(r) = running.as_mut() else { return };
        let until = Instant::now() + time;
        while Instant::now() < until && matches!(r.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The DevTools address, starting the browser if it is not running.
    pub(crate) fn endpoint(&self) -> Result<String, String> {
        let mut running = self.running.lock().unwrap();
        if let Some(r) = running.as_mut() {
            if matches!(r.child.try_wait(), Ok(None)) {
                return Ok(r.endpoint.clone());
            }
        }
        *running = None;
        let r = self.launch()?;
        let endpoint = r.endpoint.clone();
        *running = Some(r);
        Ok(endpoint)
    }

    fn launch(&self) -> Result<Running, String> {
        let exe = executable().ok_or("Microsoft Edge was not found (set LIVE_BROWSER)")?;
        std::fs::create_dir_all(&self.profile).map_err(|e| e.to_string())?;
        let port_file = self.profile.join("DevToolsActivePort");
        let _ = std::fs::remove_file(&port_file);
        let mut user_data = std::ffi::OsString::from("--user-data-dir=");
        user_data.push(&self.profile);
        let mut command = Command::new(exe);
        // For automated checks: render without making a sound.
        if std::env::var_os("LIVE_BROWSER_MUTE").is_some() {
            command.arg("--mute-audio");
        }
        if self.visible {
            command.args(["--app=about:blank", "--window-size=520,780"]);
        } else {
            command.args(["--headless=new", "--hide-scrollbars", "about:blank"]);
        }
        let child = command
            .arg("--remote-debugging-port=0")
            .arg(user_data)
            .args([
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                // Alert sounds must play without a click, and idle pages must keep running.
                "--autoplay-policy=no-user-gesture-required",
                "--disable-background-timer-throttling",
                "--disable-renderer-backgrounding",
                "--disable-backgrounding-occluded-windows",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY)
            .spawn()
            .map_err(|e| format!("could not start the browser: {e}"))?;
        let job = Job::holding(&child).map_err(|e| tracing::warn!("browser not tied to Live's lifetime: {e}")).ok();
        let mut running = Running { child, _job: job, endpoint: String::new() };
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            // Two lines: the port, then the browser's WebSocket path.
            if let Ok(text) = std::fs::read_to_string(&port_file) {
                let mut lines = text.lines();
                if let (Some(port), Some(path)) = (lines.next().and_then(|p| p.trim().parse::<u16>().ok()), lines.next()) {
                    running.endpoint = format!("ws://127.0.0.1:{port}{}", path.trim());
                    return Ok(running);
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("the browser did not start".into())
    }
}
