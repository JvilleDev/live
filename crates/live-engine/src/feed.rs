//! The program's picture for remote viewers. The engine renders it only while somebody asks, apart
//! from the window's own preview, which stops while the window cannot be seen.

use crate::PreviewFrame;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub const MAX_WIDTH: u32 = 960;
pub const MAX_FPS: u32 = 15;
const MIN_WIDTH: u32 = 160;

#[derive(Default)]
struct State {
    last_id: u64,
    /// `(width, fps)` each watcher asked for.
    wanted: BTreeMap<u64, (u32, u32)>,
    frame: Option<Arc<PreviewFrame>>,
}

#[derive(Default)]
pub(crate) struct Feed(Mutex<State>);

impl Feed {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The widest and the fastest anyone asked for; `None` while nobody does.
    pub(crate) fn wanted(&self) -> Option<(u32, u32)> {
        self.state().wanted.values().copied().reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
    }

    pub(crate) fn publish(&self, frame: PreviewFrame) {
        let mut state = self.state();
        if !state.wanted.is_empty() {
            state.frame = Some(Arc::new(frame));
        }
    }

    pub(crate) fn watch(self: &Arc<Self>) -> ProgramWatch {
        let mut state = self.state();
        state.last_id += 1;
        ProgramWatch { id: state.last_id, feed: self.clone() }
    }
}

/// One viewer of the program; dropping it stops asking.
pub struct ProgramWatch {
    id: u64,
    feed: Arc<Feed>,
}

impl ProgramWatch {
    /// Ask for pictures, within the limits; `fps` 0 stops them.
    pub fn set(&self, max_width: u32, fps: u32) {
        let mut state = self.feed.state();
        if fps == 0 {
            state.wanted.remove(&self.id);
        } else {
            state.wanted.insert(self.id, (max_width.clamp(MIN_WIDTH, MAX_WIDTH), fps.min(MAX_FPS)));
        }
        if state.wanted.is_empty() {
            state.frame = None;
        }
    }

    /// The newest picture, if it is newer than number `seen`.
    pub fn newer(&self, seen: u64) -> Option<Arc<PreviewFrame>> {
        let state = self.feed.state();
        state.wanted.contains_key(&self.id).then(|| state.frame.clone()).flatten().filter(|f| f.seq > seen)
    }
}

impl Drop for ProgramWatch {
    fn drop(&mut self) {
        self.set(0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u64) -> PreviewFrame {
        PreviewFrame { width: 2, height: 2, bgra: vec![0; 16], seq, items: Vec::new() }
    }

    #[test]
    fn renders_only_while_asked_and_within_limits() {
        let feed = Arc::new(Feed::default());
        let (a, b) = (feed.watch(), feed.watch());
        assert_eq!(feed.wanted(), None);
        a.set(4000, 60);
        assert_eq!(feed.wanted(), Some((MAX_WIDTH, MAX_FPS)));
        a.set(320, 5);
        b.set(640, 2);
        assert_eq!(feed.wanted(), Some((640, 5)));
        feed.publish(frame(1));
        assert!(a.newer(0).is_some());
        assert!(a.newer(1).is_none());
        a.set(320, 0);
        assert!(a.newer(0).is_none(), "no pictures for who stopped asking");
        drop(b);
        assert_eq!(feed.wanted(), None);
        feed.publish(frame(2));
        assert!(feed.state().frame.is_none());
    }
}
