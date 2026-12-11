//! Connectivity probe: TCP + TLS (Schannel) + RTMP handshake only. Sends no stream key.
//!   cargo run -p live-stream --example rtmps_probe -- ingest.global-contribute.live-video.net 443
use live_stream::rtmp::{Rtmp, RtmpUrl, connect_io};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let host = a.first().cloned().unwrap_or_else(|| "ingest.global-contribute.live-video.net".into());
    let port = a.get(1).cloned().unwrap_or_else(|| "443".into());
    let url = RtmpUrl::parse(&format!("rtmps://{host}:{port}/app/probe")).unwrap();
    let t = std::time::Instant::now();
    let io = connect_io(&url).expect("TCP+TLS connect");
    println!("TLS connected in {:?}", t.elapsed());
    let mut r = Rtmp::new(io);
    r.handshake().expect("RTMP handshake");
    println!("RTMP handshake OK over TLS in {:?}", t.elapsed());
}
