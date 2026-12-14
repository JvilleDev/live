//! What can be captured: audio devices, and applications that are playing sound.

use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::CloseHandle,
        Media::Audio::*,
        System::{
            Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, STGM_READ},
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS},
        },
    },
    core::{Interface, PWSTR},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct Process {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

/// Run `f` with COM initialised on this thread.
fn with_com<T>(f: impl FnOnce() -> T) -> T {
    // SAFETY: balanced with CoUninitialize on the same thread, only when initialisation succeeded.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let out = f();
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    out
}

/// SAFETY: `p` must be a NUL-terminated string allocated with the COM task allocator.
unsafe fn take_string(p: PWSTR) -> String {
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    // SAFETY: plain COM activation.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

/// Active microphones (`input`) or speakers.
pub fn devices(input: bool) -> Vec<AudioDevice> {
    with_com(|| {
        let list = || -> windows::core::Result<Vec<AudioDevice>> {
            // SAFETY: COM calls on interfaces owned here; returned strings are freed by `take_string`.
            unsafe {
                let all = enumerator()?.EnumAudioEndpoints(if input { eCapture } else { eRender }, DEVICE_STATE_ACTIVE)?;
                let mut out = Vec::new();
                for i in 0..all.GetCount()? {
                    let d = all.Item(i)?;
                    let id = take_string(d.GetId()?);
                    let name = d.OpenPropertyStore(STGM_READ).and_then(|s| s.GetValue(&PKEY_Device_FriendlyName)).map(|v| v.to_string()).unwrap_or_default();
                    out.push(AudioDevice { name: if name.is_empty() { id.clone() } else { name }, id });
                }
                Ok(out)
            }
        };
        list().unwrap_or_default()
    })
}

/// Id of the Windows default microphone (`input`) or speakers.
pub fn default_device(input: bool) -> Option<String> {
    with_com(|| {
        // SAFETY: as above.
        unsafe {
            let d = enumerator().ok()?.GetDefaultAudioEndpoint(if input { eCapture } else { eRender }, eConsole).ok()?;
            Some(take_string(d.GetId().ok()?))
        }
    })
}

/// Every running process.
pub fn processes() -> Vec<Process> {
    let mut out = Vec::new();
    // SAFETY: the snapshot handle is closed below; `entry` carries its own size as required.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            out.push(Process { pid: entry.th32ProcessID, parent: entry.th32ParentProcessID, exe: String::from_utf16_lossy(&entry.szExeFile[..len]) });
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

/// The process to capture for an application with several processes: one whose parent is not the
/// same program, preferring the one with the most children of that name.
pub fn root_process(all: &[Process], exe: &str) -> Option<u32> {
    let same: Vec<&Process> = all.iter().filter(|p| p.exe.eq_ignore_ascii_case(exe)).collect();
    same.iter()
        .filter(|p| !same.iter().any(|q| q.pid == p.parent))
        .max_by_key(|p| same.iter().filter(|q| q.parent == p.pid).count())
        .map(|p| p.pid)
}

/// Whether `pid` is `ancestor` or one of its descendants.
fn within(all: &[Process], mut pid: u32, ancestor: u32) -> bool {
    // Bounded: Windows reuses ids, so parents can form a loop.
    for _ in 0..32 {
        if pid == ancestor {
            return true;
        }
        match all.iter().find(|p| p.pid == pid) {
            Some(p) if p.parent != pid => pid = p.parent,
            _ => return false,
        }
    }
    false
}

/// The process trees to capture to hear `playing` without hearing anything of `apart`, and
/// nothing twice.
pub fn rest_of_system(all: &[Process], playing: &[u32], apart: &[u32]) -> Vec<u32> {
    let mut roots: Vec<u32> = playing.iter().copied().filter(|&r| !apart.iter().any(|&a| within(all, a, r) || within(all, r, a))).collect();
    roots.sort_unstable();
    roots.dedup();
    roots.iter().copied().filter(|&r| !roots.iter().any(|&other| other != r && within(all, r, other))).collect()
}

/// `playing` without `hidden` or anything that started it, whose tree would include it. What
/// `hidden` started stays.
pub fn without_process(all: &[Process], playing: &[u32], hidden: u32) -> Vec<u32> {
    playing.iter().copied().filter(|&p| !within(all, hidden, p)).collect()
}

/// The direct children of `parent`, except the programs named in `but`.
pub fn child_processes(all: &[Process], parent: u32, but: &[&str]) -> Vec<u32> {
    all.iter()
        .filter(|c| c.parent == parent && c.pid != parent && !but.iter().any(|b| b.eq_ignore_ascii_case(&c.exe)))
        .map(|c| c.pid)
        .collect()
}

/// Ids of the processes that have an audio session on any output.
pub fn playing_processes() -> Vec<u32> {
    let mut pids = with_com(|| {
        let list = || -> windows::core::Result<Vec<u32>> {
            let mut pids = Vec::new();
            // SAFETY: COM calls on interfaces owned here.
            unsafe {
                let all = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
                for i in 0..all.GetCount()? {
                    let manager: IAudioSessionManager2 = all.Item(i)?.Activate(CLSCTX_ALL, None)?;
                    let sessions = manager.GetSessionEnumerator()?;
                    for j in 0..sessions.GetCount()? {
                        let session: IAudioSessionControl2 = sessions.GetSession(j)?.cast()?;
                        pids.push(session.GetProcessId().unwrap_or(0));
                    }
                }
            }
            Ok(pids)
        };
        list().unwrap_or_default()
    });
    // Zero is the system sounds session.
    pids.retain(|p| *p != 0);
    pids
}

/// Executable names of the applications that have an audio session on any output.
pub fn playing_applications() -> Vec<String> {
    let pids = playing_processes();
    let all = processes();
    let own = std::process::id();
    let mut names: Vec<String> = pids.into_iter().filter(|p| *p != own).filter_map(|pid| all.iter().find(|p| p.pid == pid)).map(|p| p.exe.clone()).collect();
    names.sort_by_key(|n| n.to_ascii_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_root_of_a_process_tree() {
        let p = |pid, parent, exe: &str| Process { pid, parent, exe: exe.into() };
        let all = [p(10, 1, "explorer.exe"), p(20, 10, "App.exe"), p(21, 20, "app.exe"), p(22, 20, "app.exe"), p(30, 10, "app.exe")];
        assert_eq!(root_process(&all, "app.exe"), Some(20));
        assert_eq!(root_process(&all, "missing.exe"), None);
    }

    #[test]
    fn one_process_can_be_left_out_while_its_children_stay() {
        let p = |pid, parent| Process { pid, parent, exe: String::new() };
        // A shell (10) started the studio (20), which started a browser (30) that plays from 31.
        let all = [p(10, 1), p(20, 10), p(30, 20), p(31, 30), p(32, 20), p(40, 1)];
        let playing = without_process(&all, &[10, 20, 31, 40], 20);
        assert_eq!(playing, [31, 40]);
        assert_eq!(rest_of_system(&all, &playing, &[]), [31, 40]);
        assert_eq!(child_processes(&all, 20, &[]), [30, 32]);
    }

    #[test]
    fn the_rest_of_the_system_leaves_the_separate_apps_out() {
        let p = |pid, parent| Process { pid, parent, exe: String::new() };
        // 10 started 20 (kept apart) and 30, which started 31.
        let all = [p(10, 1), p(20, 10), p(30, 10), p(31, 30), p(40, 1)];
        assert_eq!(rest_of_system(&all, &[10, 31, 30, 40], &[20]), [30, 40]);
        assert_eq!(rest_of_system(&all, &[40, 40], &[]), [40]);
    }
}
