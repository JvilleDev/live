//! RTMP/RTMPS publishing: AMF0, RTMP chunk stream, FLV tag muxing and a publisher thread with a
//! bounded queue, drop accounting and automatic reconnection.
//!
//! No credentials are ever logged: the stream key is only ever written to the wire.

pub mod amf0;
mod chat;
pub mod flv;
mod publisher;
mod record;
pub mod rtmp;

pub use chat::{ChatClient, ChatMessage, next_message_id};
pub use publisher::{Publisher, PublisherConfig, PublisherStats};
pub use record::{Recorder, RecorderStats};

#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    #[error("invalid RTMP URL (expected rtmp[s]://host[:port]/app/key)")]
    BadUrl,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("TLS error: {0}")]
    Tls(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("server rejected publish: {0}")]
    Rejected(String),
}
