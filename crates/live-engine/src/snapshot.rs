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

#[derive(Debug, Clone)]
pub struct WindowEntry {
    pub hwnd: isize,
    pub title: String,
    pub exe: String,
}

#[derive(Debug, Clone)]
pub struct AudioMeter {
    pub name: String,
    /// dBFS of the last mixed chunk; `Unavailable` if the source never produced audio.
    pub peak_db: Metric<f32>,
    pub rms_db: Metric<f32>,
    pub clipped: bool,
    pub muted: bool,
    pub gain: f32,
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
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub stream: StreamState,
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
    pub metrics: Metrics,
    pub preview: Option<Arc<PreviewFrame>>,
    pub encoder_codecs: Vec<String>,
    /// The video encoder of the running stream or recording.
    pub encoder_name: Option<String>,
    pub recording: Option<Recording>,
    pub record_error: Option<String>,
    /// Countdowns currently on screen.
    pub countdowns: Vec<CountdownStatus>,
    /// Channel being read, if any, and whether the connection is up.
    pub chat_channel: Option<String>,
    pub chat_connected: bool,
    pub chat: Arc<Vec<live_stream::ChatMessage>>,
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

#[derive(Debug, Clone)]
pub struct Recording {
    pub path: String,
    pub secs: u64,
    pub bytes: u64,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            stream: StreamState::Idle,
            uptime_secs: None,
            gpu_name: None,
            engine_error: None,
            windows: vec![],
            sources: vec![],
            audio: vec![],
            mic_db: None,
            metrics: Metrics::default(),
            preview: None,
            encoder_codecs: vec![],
            encoder_name: None,
            recording: None,
            record_error: None,
            countdowns: vec![],
            chat_channel: None,
            chat_connected: false,
            chat: Arc::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Command {
    RefreshWindows,
    /// Render the program output once and return its pixels.
    Screenshot { max_width: u32, reply: std::sync::mpsc::SyncSender<Result<Screenshot, String>> },
    /// Full RTMP(S) URL including the stream key. Never logged.
    StartStream { url: String },
    StopStream,
    StartRecording,
    Countdown { source: live_scene::SourceId, action: CountdownAction },
    StopRecording,
    Shutdown,
}

#[derive(Debug, Clone)]
pub struct SourceStatus {
    pub microphone_db: Option<f32>,
    pub source: live_scene::SourceId,
    /// Native size once the source is producing pixels.
    pub size: Option<(u32, u32)>,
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
