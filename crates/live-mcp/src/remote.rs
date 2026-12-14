//! What `/ws` shows, taken from the running engine.

use crate::ws::{self, Session, Source};
use live_engine::{ChatMessage, Engine, PcSampler, PreviewFrame, ProgramWatch};
use serde_json::Value;
use std::sync::Arc;

pub struct EngineSource(pub Arc<Engine>);

impl Source for EngineSource {
    fn session(&self) -> Box<dyn Session> {
        Box::new(EngineSession { engine: self.0.clone(), watch: self.0.watch_program(), seen: 0, seen_edit: 0, pc: PcSampler::default() })
    }
}

struct EngineSession {
    engine: Arc<Engine>,
    watch: ProgramWatch,
    seen: u64,
    seen_edit: u64,
    pc: PcSampler,
}

impl Session for EngineSession {
    fn preview(&mut self, fps: u32, edit: bool) {
        self.watch.set(fps, edit);
    }

    fn frame(&mut self) -> Option<Arc<PreviewFrame>> {
        let frame = self.watch.newer(self.seen)?;
        self.seen = frame.seq;
        Some(frame)
    }

    fn edit_frame(&mut self) -> Option<Arc<PreviewFrame>> {
        let frame = self.watch.newer_edit(self.seen_edit)?;
        self.seen_edit = frame.seq;
        Some(frame)
    }

    fn stats(&mut self) -> Value {
        let snapshot = self.engine.snapshot();
        let viewers = self.engine.twitch().state().channel.as_ref().and_then(|c| c.viewers);
        ws::stats_message(&self.pc.sample(), &snapshot.metrics, viewers)
    }

    fn audio(&mut self) -> Value {
        ws::audio_message(&self.engine.snapshot().audio)
    }

    fn chat(&mut self) -> (bool, Arc<Vec<ChatMessage>>) {
        let snapshot = self.engine.snapshot();
        (snapshot.chat_connected, snapshot.chat)
    }
}
