//! The newest picture in a named section of memory: Live writes it, each app showing the camera
//! reads it. A counter that is odd while writing keeps a reader from taking half a picture.

use crate::frame::{NV12_LEN, bgra_to_nv12, black_nv12};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        System::{
            Memory::{CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile},
            SystemInformation::GetTickCount64,
        },
    },
    core::w,
};

#[repr(C)]
struct Header {
    seq: AtomicU32,
    /// `GetTickCount64` of the last picture; an old one means Live is gone.
    beat: AtomicU64,
}

const HEADER: usize = size_of::<Header>();
const SIZE: usize = HEADER + NV12_LEN;
const STALE_MS: u64 = 1000;

struct Mapping {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// SAFETY: the section is plain shared memory, reached through atomics and raw copies.
unsafe impl Send for Mapping {}

impl Mapping {
    /// Create it, or open it if the other side already has.
    fn open() -> Option<Self> {
        // SAFETY: a page-file backed section of a fixed size; handle and view are released in drop.
        unsafe {
            let handle = CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, SIZE as u32, w!("Local\\LiveVirtualCamera.1")).ok()?;
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, SIZE);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return None;
            }
            Some(Self { handle, view })
        }
    }

    fn header(&self) -> &Header {
        // SAFETY: the view is at least `SIZE` bytes, page aligned and zeroed when created.
        unsafe { &*(self.view.Value as *const Header) }
    }

    fn pixels(&self) -> *mut u8 {
        // SAFETY: within the view.
        unsafe { (self.view.Value as *mut u8).add(HEADER) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: both came from `open` and are released once.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Live's end.
pub struct Sink {
    mapping: Mapping,
    nv12: Vec<u8>,
}

impl Sink {
    pub fn open() -> Result<Self, String> {
        let mapping = Mapping::open().ok_or("could not create the camera's shared memory")?;
        Ok(Self { mapping, nv12: black_nv12() })
    }

    /// Show a BGRA picture of at most the camera's size, centred.
    pub fn publish(&mut self, bgra: &[u8], width: u32, height: u32) {
        bgra_to_nv12(bgra, width, height, &mut self.nv12);
        let header = self.mapping.header();
        // Odd while writing, whatever a Live that was killed halfway left behind.
        let writing = header.seq.load(Ordering::Relaxed) | 1;
        header.seq.store(writing, Ordering::Relaxed);
        fence(Ordering::Release);
        // SAFETY: the section holds `NV12_LEN` bytes after the header.
        unsafe { std::ptr::copy_nonoverlapping(self.nv12.as_ptr(), self.mapping.pixels(), NV12_LEN) };
        header.seq.store(writing.wrapping_add(1), Ordering::Release);
        // SAFETY: no preconditions.
        header.beat.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        // Apps still showing the camera go black at once.
        self.mapping.header().beat.store(0, Ordering::Relaxed);
    }
}

/// The filter's end.
pub(crate) struct Reader {
    mapping: Option<Mapping>,
}

impl Reader {
    pub fn new() -> Self {
        Self { mapping: Mapping::open() }
    }

    /// Put the newest picture in `out`, or black while Live is not sending one. `out` keeps the
    /// previous picture if it is being replaced right now.
    pub fn read(&self, out: &mut [u8], black: &[u8]) {
        let Some(mapping) = &self.mapping else { return out.copy_from_slice(black) };
        let header = mapping.header();
        let beat = header.beat.load(Ordering::Relaxed);
        // SAFETY: no preconditions.
        if beat == 0 || unsafe { GetTickCount64() }.saturating_sub(beat) > STALE_MS {
            return out.copy_from_slice(black);
        }
        let mut copy = vec![0u8; NV12_LEN];
        for _ in 0..3 {
            let before = header.seq.load(Ordering::Acquire);
            if before % 2 == 0 {
                // SAFETY: the section holds `NV12_LEN` bytes after the header.
                unsafe { std::ptr::copy_nonoverlapping(mapping.pixels(), copy.as_mut_ptr(), NV12_LEN) };
                fence(Ordering::Acquire);
                if header.seq.load(Ordering::Relaxed) == before {
                    return out.copy_from_slice(&copy);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_published_picture_is_read_and_goes_black_with_live() {
        let mut sink = Sink::open().unwrap();
        let reader = Reader::new();
        let black = black_nv12();
        let mut out = vec![0; NV12_LEN];
        sink.publish(&vec![255; (crate::WIDTH * crate::HEIGHT * 4) as usize], crate::WIDTH, crate::HEIGHT);
        reader.read(&mut out, &black);
        assert_eq!(out[0], 235);
        drop(sink);
        reader.read(&mut out, &black);
        assert_eq!(out[0], 16);
    }
}
