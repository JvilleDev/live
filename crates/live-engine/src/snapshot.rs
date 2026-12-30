use live_core::Metric;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub enum StreamState {
    Idle,
    Connecting,
    Live,
    Reconnecting,
    Error(String),
}

/// One place to publish to.
#[derive(Clone)]
pub struct Target {
    pub name: String,
    /// Full RTMP(S) URL including the stream key. Never logged.
    pub url: String,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target").field("name", &self.name).finish_non_exhaustive()
    }
}

/// How one destination of the running stream is doing.
#[derive(Debug, Clone)]
pub struct TargetStatus {
    pub name: String,
    pub state: StreamState,
}

#[derive(Debug, Clone)]
pub struct WindowEntry {
    pub hwnd: isize,
    pub title: String,
    pub exe: String,
}

#[derive(Debug, Clone)]
pub struct AudioMeter {
    pub name: String,
    /// The source it belongs to; alerts and the stinger have none.
    pub source: Option<live_scene::SourceId>,
    /// dBFS of the last mixed chunk; `Unavailable` if the source never produced audio.
    pub peak_db: Metric<f32>,
    pub rms_db: Metric<f32>,
    pub clipped: bool,
    pub muted: bool,
    pub gain: f32,
    /// The streamer hears this channel on their own output.
    pub monitor: bool,
    /// Why it cannot be heard there although `monitor` is on.
    pub monitor_error: Option<String>,
    pub underruns: u32,
    /// Why the channel is not capturing (device missing, application closed).
    pub error: Option<String>,
}

/// Every runtime metric. `Unavailable` means "not measurable", never zero.
#[derive(Debug, Clone)]
pub struct Metrics {
    pub capture_fps: Metric<f32>,
    /// Pictures composed per second, whether or not they are being sent anywhere.
    pub render_fps: Metric<f32>,
    pub output_fps: Metric<f32>,
    pub preview_fps: Metric<f32>,
    pub composition_gpu_ms: Metric<f32>,
    pub encode_cpu_ms: Metric<f32>,
    pub output_kbps: Metric<f32>,
    /// Configured video plus audio bitrate of the current stream.
    pub output_target_kbps: Option<u32>,
    pub cpu_pct: Metric<f32>,
    pub ram_mb: Metric<f32>,
    pub gpu_3d_pct: Metric<f32>,
    pub gpu_encode_pct: Metric<f32>,
    pub vram_mb: Metric<f32>,
    pub av_drift_ms: Metric<f32>,
    pub dropped_encoder: u64,
    pub dropped_network_video: u64,
    pub dropped_network_audio: u64,
    pub queue_depth: u64,
    pub reconnects: u64,
}

impl Default for Metrics {
    fn default() -> Self {
        use Metric::Unavailable as U;
        Self {
            capture_fps: U,
            render_fps: U,
            output_fps: U,
            preview_fps: U,
            composition_gpu_ms: U,
            encode_cpu_ms: U,
            output_kbps: U,
            output_target_kbps: None,
            cpu_pct: U,
            ram_mb: U,
            gpu_3d_pct: U,
            gpu_encode_pct: U,
            vram_mb: U,
            av_drift_ms: U,
            dropped_encoder: 0,
            dropped_network_video: 0,
            dropped_network_audio: 0,
            queue_depth: 0,
            reconnects: 0,
        }
    }
}

/// Small BGRA preview of the program output.
#[derive(Debug)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    pub seq: u64,
    /// Where the edited scene's items were in this picture: it arrives a little after the document
    /// changes, and outlines must follow what is seen.
    pub items: Vec<(live_scene::ItemId, live_scene::Transform)>,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Monotonic heartbeat, independent of preview visibility or frame contents.
    pub updated_at: std::time::Instant,
    pub loading_scene: bool,
    pub scene_save_error: Option<String>,
    /// All destinations together: live while any of them is.
    pub stream: StreamState,
    pub destinations: Vec<TargetStatus>,
    pub uptime_secs: Option<u64>,
    pub gpu_name: Option<String>,
    pub engine_error: Option<String>,
    pub windows: Vec<WindowEntry>,
    /// State of every source in the active scene.
    pub sources: Vec<SourceStatus>,
    /// The channels on air.
    pub audio: Vec<AudioMeter>,
    /// The microphone's level, even while it is not on screen.
    pub mic_db: Option<f32>,
    /// Somebody is talking into a muted microphone.
    pub talking_muted: bool,
    pub metrics: Metrics,
    /// The scenes being edited; the stream's picture too while studio mode is off.
    pub preview: Option<Arc<PreviewFrame>>,
    /// The stream's picture, only while studio mode is on.
    pub program: Option<Arc<PreviewFrame>>,
    pub encoder_codecs: Vec<String>,
    /// The video encoder of the running stream or recording.
    pub encoder_name: Option<String>,
    pub recording: Option<Recording>,
    /// The virtual camera, while it is on.
    pub virtual_camera: Option<VirtualCamera>,
    /// Why it could not be turned on.
    pub virtual_camera_error: Option<String>,
    /// The last stream that ended, since the application started.
    pub last_stream: Option<crate::stream_log::StreamReport>,
    pub record_error: Option<String>,
    /// Countdowns currently on screen.
    pub countdowns: Vec<CountdownStatus>,
    /// The playlists that are playing, paused or stopped.
    pub players: Vec<PlayerStatus>,
    /// Channel being read, if any, and whether the connection is up.
    pub chat_channel: Option<String>,
    pub chat_connected: bool,
    /// Chats read through connected accounts.
    pub chat_sources: Vec<crate::ChatSource>,
    /// Where Restream is sending, while the stream goes through it.
    pub restream_outputs: Option<crate::RestreamOutputs>,
    pub tiktok_viewers: Option<u32>,
    /// The latest follows, gifts and the like from every platform, oldest first.
    pub alerts: Vec<(u64, crate::twitch::Alert)>,
    /// The messages of every chat.
    pub chat: Arc<Vec<live_stream::ChatMessage>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualCamera {
    /// What to pick as the microphone in the meeting app, or why there is none.
    pub microphone: Result<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CountdownAction {
    /// Pause or resume.
    Toggle,
    Reset,
    /// Add (or, negative, remove) seconds.
    Add(i64),
}

#[derive(Debug, Clone)]
pub struct CountdownStatus {
    pub source: live_scene::SourceId,
    pub seconds_left: u64,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerStatus {
    pub source: live_scene::SourceId,
    pub progress: crate::media::Progress,
}

#[derive(Debug, Clone)]
pub struct Recording {
    pub path: String,
    pub secs: u64,
    pub bytes: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            updated_at: std::time::Instant::now(),
            loading_scene: false,
            scene_save_error: None,
            stream: StreamState::Idle,
            destinations: vec![],
            uptime_secs: None,
            gpu_name: None,
            engine_error: None,
            windows: vec![],
            sources: vec![],
            audio: vec![],
            mic_db: None,
            talking_muted: false,
            metrics: Metrics::default(),
            preview: None,
            program: None,
            encoder_codecs: vec![],
            encoder_name: None,
            recording: None,
            last_stream: None,
            record_error: None,
            virtual_camera: None,
            virtual_camera_error: None,
            countdowns: vec![],
            players: vec![],
            chat_channel: None,
            chat_connected: false,
            chat_sources: vec![],
            restream_outputs: None,
            tiktok_viewers: None,
            alerts: vec![],
            chat: Arc::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    RefreshWindows,
    /// Render the program output once and return its pixels.
    Screenshot { max_width: u32, reply: std::sync::mpsc::SyncSender<Result<Screenshot, String>> },
    /// Publish the same encoded stream to each of these.
    StartStream { targets: Vec<Target> },
    StopStream,
    StartRecording,
    Countdown { source: live_scene::SourceId, action: CountdownAction },
    /// Play, pause, stop or move in a playlist.
    Media { source: live_scene::SourceId, action: crate::media::MediaAction },
    StopRecording,
    /// Show the program as a camera, and play its sound on a virtual cable, for meeting apps.
    StartVirtualCamera,
    StopVirtualCamera,
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct SourceStatus {
    pub microphone_db: Option<f32>,
    pub source: live_scene::SourceId,
    /// Native size once the source is producing pixels.
    pub size: Option<(u32, u32)>,
    /// It has a place on the canvas but no picture there now (captions while nobody speaks).
    pub idle: bool,
    pub error: Option<String>,
    /// What a connected phone camera lets us change.
    pub camera: Option<std::sync::Arc<Vec<live_cam::Control>>>,
}

#[derive(Debug)]
pub struct Screenshot {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}
