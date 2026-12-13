//! Pictures for remote viewers: the program and, in studio mode, the scene being edited. The engine
//! renders them only while somebody asks, apart from the window's own preview, which stops while the
//! window cannot be seen.

use crate::PreviewFrame;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub const MAX_WIDTH: u32 = 960;
pub const MAX_FPS: u32 = 30;
const MIN_WIDTH: u32 = 160;

#[derive(Default)]
struct State {
    last_id: u64,
    /// What each watcher asked for.
    wanted: BTreeMap<u64, Wanted>,
    program: Option<Arc<PreviewFrame>>,
    edit: Option<Arc<PreviewFrame>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Wanted {
    pub width: u32,
    pub fps: u32,
    /// The edited scene too.
    pub edit: bool,
}

impl State {
    /// Forget the pictures nobody asks for, so that none is handed out late.
    fn drop_unwanted(&mut self) {
        if self.wanted.is_empty() {
            self.program = None;
        }
        if !self.wanted.values().any(|w| w.edit) {
            self.edit = None;
        }
    }
}

#[derive(Default)]
pub(crate) struct Feed(Mutex<State>);

impl Feed {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The widest and the fastest anyone asked for, and whether anyone wants the edited scene;
    /// `None` while nobody watches.
    pub(crate) fn wanted(&self) -> Option<Wanted> {
        self.state().wanted.values().copied().reduce(|a, b| Wanted { width: a.width.max(b.width), fps: a.fps.max(b.fps), edit: a.edit || b.edit })
    }

    pub(crate) fn publish(&self, frame: PreviewFrame) {
        let mut state = self.state();
        if !state.wanted.is_empty() {
            state.program = Some(Arc::new(frame));
        }
    }

    pub(crate) fn publish_edit(&self, frame: PreviewFrame) {
        let mut state = self.state();
        if state.wanted.values().any(|w| w.edit) {
            state.edit = Some(Arc::new(frame));
        }
    }

    /// Studio mode is off: there is no edited scene apart from the program.
    pub(crate) fn clear_edit(&self) {
        self.state().edit = None;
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
    /// Ask for pictures, within the limits; `fps` 0 stops them. With `edit`, also of the scene
    /// being edited while studio mode is on.
    pub fn set(&self, max_width: u32, fps: u32, edit: bool) {
        let mut state = self.feed.state();
        if fps == 0 {
            state.wanted.remove(&self.id);
        } else {
            state.wanted.insert(self.id, Wanted { width: max_width.clamp(MIN_WIDTH, MAX_WIDTH), fps: fps.min(MAX_FPS), edit });
        }
        state.drop_unwanted();
    }

    /// The newest picture of the program, if it is newer than number `seen`.
    pub fn newer(&self, seen: u64) -> Option<Arc<PreviewFrame>> {
        let state = self.feed.state();
        state.wanted.contains_key(&self.id).then(|| state.program.clone()).flatten().filter(|f| f.seq > seen)
    }

    /// The same for the edited scene; none unless this watcher asked for it.
    pub fn newer_edit(&self, seen: u64) -> Option<Arc<PreviewFrame>> {
        let state = self.feed.state();
        state.wanted.get(&self.id).filter(|w| w.edit).and(state.edit.clone()).filter(|f| f.seq > seen)
    }
}

impl Drop for ProgramWatch {
    fn drop(&mut self) {
        self.set(0, 0, false);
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
        a.set(4000, 60, false);
        assert_eq!(feed.wanted(), Some(Wanted { width: MAX_WIDTH, fps: MAX_FPS, edit: false }));
        a.set(320, 5, false);
        b.set(640, 2, true);
        assert_eq!(feed.wanted(), Some(Wanted { width: 640, fps: 5, edit: true }));
        feed.publish_edit(frame(1));
        assert!(b.newer_edit(0).is_some());
        assert!(a.newer_edit(0).is_none(), "only for who asked");
        feed.clear_edit();
        assert!(b.newer_edit(0).is_none());
        feed.publish_edit(frame(1));
        b.set(640, 2, false);
        assert!(feed.state().edit.is_none());
        feed.publish_edit(frame(2));
        assert!(feed.state().edit.is_none(), "not kept while nobody wants it");
        feed.publish(frame(1));
        assert!(a.newer(0).is_some());
        assert!(a.newer(1).is_none());
        a.set(320, 0, false);
        assert!(a.newer(0).is_none(), "no pictures for who stopped asking");
        drop(b);
        assert_eq!(feed.wanted(), None);
        feed.publish(frame(2));
        assert!(feed.state().program.is_none());
    }
}
