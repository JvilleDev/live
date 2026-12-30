//! The streaming engine: the single owner of capture, composition, encoding, audio and publishing.
//!
//! Callers (UI, MCP server) edit the `Studio` document, send `Command`s and read `Snapshot`s.
//! Closing, hiding or resizing UI panels cannot interrupt a stream because nothing here depends on
//! the UI.

mod audio;
mod speech;
mod speech_model;
pub use speech_model::{SpeechModel, download_speech_model, download_voice_model, speech_model, voice_model};
mod avatar;
mod layered;
mod mascot;
mod stinger;
mod transitions;
pub use transitions::{Custom, Direction, Effect, Shape};
mod countdown;
mod chat_commands;
mod chat_send;
mod tts;
pub use tts::{Tts, TtsSettings, TtsState};
mod destinations;
pub mod platforms;
pub use chat_commands::ChatCommand;
pub use destinations::{Destination, Service};
mod engine;
mod feed;
pub use feed::{MAX_FPS as REMOTE_MAX_FPS, ProgramWatch};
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
mod social_chat;
mod tiktok;
mod stream_log;
pub use stream_log::{StreamReport, stream_history};
pub use chat_send::ChatTarget;
pub use social_chat::{ChatSource, RestreamOutputs};
pub use tiktok::{TikTok, TikTokLink, TikTokState};
pub use engine::audience;
mod sources;
mod studio;
mod sysmetrics;

pub use engine::{Engine, TRANSITION_RUNNING};
pub use live_core::{EncoderChoice, Metric};
pub use gesture::{Grip, Modifiers as GripKeys, drag, item_rect, pick};
pub use import::ImportReport;
pub use obs::{ObsEntry, ObsLibrary, discover_obs};
pub use live_stream::ChatMessage;
pub use text::font_families;
pub use video::cameras;
pub use live_cam::{Control as CameraControl, link as external_cam_link, preview as external_cam_preview};
pub use live_scene as scene;
pub use live_twitch as twitch;
pub use live_discord as discord;
pub use snapshot::{AudioMeter, Command, Metrics, CountdownAction, CountdownStatus, PlayerStatus, PreviewFrame, Recording, Screenshot, Snapshot, SourceStatus, StreamState, Target, TargetStatus, VirtualCamera, WindowEntry};
mod virtual_camera;
pub use media::{MediaAction, PlayState, Progress};
pub use studio::{ALERTS, AudioSettings, DEVICE_OFF, STINGER, ItemPatch, Level, MicFilters, Program, Studio, TTS, Transition, VideoPatch, WEB_AUDIO, channel_name, config_dir};
pub use live_audio::{AudioDevice, devices as audio_devices, playing_applications};
