//! The streaming engine: the single owner of capture, composition, encoding, audio and publishing.
//!
//! Callers (UI, MCP server) edit the `Studio` document, send `Command`s and read `Snapshot`s.
//! Closing, hiding or resizing UI panels cannot interrupt a stream because nothing here depends on
//! the UI.

mod audio;
mod speech;
mod avatar;
mod stinger;
mod transitions;
pub use transitions::{Custom, Direction, Effect, Shape};
mod countdown;
mod destinations;
pub mod platforms;
pub use destinations::{Destination, Service};
mod engine;
mod feed;
pub use feed::{MAX_FPS as REMOTE_MAX_FPS, MAX_WIDTH as REMOTE_MAX_WIDTH, ProgramWatch};
mod pcmetrics;
pub use pcmetrics::{PcSampler, PcStats};
pub mod fonts;
mod gesture;
pub mod hotkeys;
mod import;
mod layout;
mod library;
mod media;
mod obs;
mod output;
mod stage;
mod text;
mod video;
mod voice;
mod visibility;
mod chatbox;
mod widgets;
pub mod secrets;
mod snapshot;
mod sources;
mod studio;
mod sysmetrics;

pub use engine::Engine;
pub use live_core::{EncoderChoice, Metric};
pub use gesture::{Grip, Modifiers as GripKeys, drag, item_rect};
pub use import::ImportReport;
pub use obs::{ObsEntry, ObsLibrary, discover_obs};
pub use live_stream::ChatMessage;
pub use text::font_families;
pub use video::cameras;
pub use live_cam::{Control as CameraControl, link as external_cam_link, preview as external_cam_preview};
pub use live_scene as scene;
pub use live_twitch as twitch;
pub use live_discord as discord;
pub use snapshot::{AudioMeter, Command, Metrics, CountdownAction, CountdownStatus, PreviewFrame, Recording, Screenshot, Snapshot, SourceStatus, StreamState, Target, TargetStatus, WindowEntry};
pub use studio::{AudioSettings, DEVICE_OFF, ItemPatch, Level, MicFilters, Program, Studio, Transition, VideoPatch, WEB_AUDIO, channel_name, config_dir};
pub use live_audio::{AudioDevice, devices as audio_devices, playing_applications};
