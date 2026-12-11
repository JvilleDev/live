//! RTMP client: handshake, chunk stream, connect/createStream/publish.

use crate::{StreamError, amf0::{self, Value}};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};

pub const MSG_SET_CHUNK_SIZE: u8 = 1;
pub const MSG_ACK: u8 = 3;
pub const MSG_USER_CONTROL: u8 = 4;
pub const MSG_WINDOW_ACK_SIZE: u8 = 5;
pub const MSG_SET_PEER_BW: u8 = 6;
pub const MSG_AUDIO: u8 = 8;
pub const MSG_VIDEO: u8 = 9;
pub const MSG_DATA_AMF0: u8 = 18;
pub const MSG_COMMAND_AMF0: u8 = 20;

pub const CSID_CONTROL: u32 = 2;
pub const CSID_COMMAND: u32 = 3;
pub const CSID_AUDIO: u32 = 4;
pub const CSID_DATA: u32 = 5;
pub const CSID_VIDEO: u32 = 6;

pub trait Io: Read + Write + Send {}
impl<T: Read + Write + Send> Io for T {}

#[derive(Debug, Clone, PartialEq)]
pub struct RtmpUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
    /// Stream key (secret). Never log this.
    pub key: String,
}

impl RtmpUrl {
    pub fn parse(url: &str) -> Result<Self, StreamError> {
        let (tls, rest) = if let Some(r) = url.strip_prefix("rtmps://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("rtmp://") {
            (false, r)
        } else {
            return Err(StreamError::BadUrl);
        };
        let (hostport, path) = rest.split_once('/').ok_or(StreamError::BadUrl)?;
        let (app, key) = path.split_once('/').ok_or(StreamError::BadUrl)?;
        if hostport.is_empty() || app.is_empty() || key.is_empty() {
            return Err(StreamError::BadUrl);
        }
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().map_err(|_| StreamError::BadUrl)?),
            None => (hostport.to_string(), if tls { 443 } else { 1935 }),
        };
        Ok(Self { tls, host, port, app: app.to_string(), key: key.to_string() })
    }

    /// URL safe for logs: host and app only.
    pub fn redacted(&self) -> String {
        format!("{}://{}:{}/{}/<key>", if self.tls { "rtmps" } else { "rtmp" }, self.host, self.port, self.app)
    }
}

#[derive(Debug)]
pub struct Message {
    pub typ: u8,
    pub msid: u32,
    pub ts: u32,
    pub payload: Vec<u8>,
}

#[derive(Default, Clone)]
struct ChunkState {
    ts: u32,
    ts_delta: u32,
    len: usize,
    typ: u8,
    msid: u32,
    buf: Vec<u8>,
    ext: bool,
}

pub struct Rtmp {
    io: Box<dyn Io>,
    in_chunk: usize,
    out_chunk: usize,
    rx: HashMap<u32, ChunkState>,
    pub bytes_sent: u64,
}

pub fn connect_io(url: &RtmpUrl) -> Result<Box<dyn Io>, StreamError> {
    use std::net::ToSocketAddrs;
    let addr = (url.host.as_str(), url.port).to_socket_addrs()?.next().ok_or(StreamError::BadUrl)?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(10)))?;
    if url.tls {
        let connector = native_tls::TlsConnector::new().map_err(|e| StreamError::Tls(e.to_string()))?;
        let tls = connector.connect(&url.host, tcp).map_err(|e| StreamError::Tls(e.to_string()))?;
        Ok(Box::new(tls))
    } else {
        Ok(Box::new(tcp))
    }
}

impl Rtmp {
    pub fn new(io: Box<dyn Io>) -> Self {
        Self { io, in_chunk: 128, out_chunk: 128, rx: HashMap::new(), bytes_sent: 0 }
    }

    pub fn handshake(&mut self) -> Result<(), StreamError> {
        let mut c1 = [0u8; 1536];
        // time = 0, zero = 0, 1528 pseudo-random bytes (the simple handshake does not validate them)
        let mut x: u32 = 0x9E37_79B9 ^ (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1));
        for b in c1[8..].iter_mut() {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            *b = x as u8;
        }
        self.io.write_all(&[3])?;
        self.io.write_all(&c1)?;
        self.io.flush()?;
        let mut s0 = [0u8; 1];
        self.io.read_exact(&mut s0)?;
        if s0[0] != 3 {
            return Err(StreamError::Protocol(format!("unsupported RTMP version {}", s0[0])));
        }
        let mut s1 = [0u8; 1536];
        self.io.read_exact(&mut s1)?;
        self.io.write_all(&s1)?; // C2 echoes S1
        self.io.flush()?;
        let mut s2 = [0u8; 1536];
        self.io.read_exact(&mut s2)?;
        Ok(())
    }

    /// Serialise one message into chunks (`out_chunk` payload bytes each).
    pub fn encode_message(out_chunk: usize, csid: u32, ts: u32, typ: u8, msid: u32, payload: &[u8]) -> Vec<u8> {
        let ext = ts >= 0x00FF_FFFF;
        let mut out = Vec::with_capacity(payload.len() + 16 + payload.len() / out_chunk * 5);
        let basic = |fmt: u8, out: &mut Vec<u8>| out.push((fmt << 6) | (csid as u8 & 0x3f));
        basic(0, &mut out);
        out.extend_from_slice(&(if ext { 0x00FF_FFFF } else { ts }).to_be_bytes()[1..4]);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..4]);
        out.push(typ);
        out.extend_from_slice(&msid.to_le_bytes());
        if ext {
            out.extend_from_slice(&ts.to_be_bytes());
        }
        let mut chunks = payload.chunks(out_chunk.max(1));
        if payload.is_empty() {
            return out;
        }
        out.extend_from_slice(chunks.next().unwrap());
        for c in chunks {
            basic(3, &mut out);
            if ext {
                out.extend_from_slice(&ts.to_be_bytes());
            }
            out.extend_from_slice(c);
        }
        out
    }

    pub fn send(&mut self, csid: u32, ts: u32, typ: u8, msid: u32, payload: &[u8]) -> Result<(), StreamError> {
        let wire = Self::encode_message(self.out_chunk, csid, ts, typ, msid, payload);
        self.io.write_all(&wire)?;
        self.bytes_sent += wire.len() as u64;
        Ok(())
    }

    pub fn flush(&mut self) -> Result<(), StreamError> {
        self.io.flush()?;
        Ok(())
    }

    pub fn set_out_chunk_size(&mut self, size: usize) -> Result<(), StreamError> {
        self.send(CSID_CONTROL, 0, MSG_SET_CHUNK_SIZE, 0, &(size as u32).to_be_bytes())?;
        self.out_chunk = size;
        Ok(())
    }

    pub fn read_message(&mut self) -> Result<Message, StreamError> {
        loop {
            let mut b = [0u8; 1];
            self.io.read_exact(&mut b)?;
            let fmt = b[0] >> 6;
            let mut csid = (b[0] & 0x3f) as u32;
            if csid == 0 {
                self.io.read_exact(&mut b)?;
                csid = b[0] as u32 + 64;
            } else if csid == 1 {
                let mut d = [0u8; 2];
                self.io.read_exact(&mut d)?;
                csid = d[1] as u32 * 256 + d[0] as u32 + 64;
            }
            let mut st = self.rx.remove(&csid).unwrap_or_default();
            if fmt <= 2 {
                let mut h = [0u8; 3];
                self.io.read_exact(&mut h)?;
                let t = u32::from_be_bytes([0, h[0], h[1], h[2]]);
                if fmt <= 1 {
                    let mut m = [0u8; 4];
                    self.io.read_exact(&mut m)?;
                    st.len = u32::from_be_bytes([0, m[0], m[1], m[2]]) as usize;
                    st.typ = m[3];
                    if fmt == 0 {
                        let mut id = [0u8; 4];
                        self.io.read_exact(&mut id)?;
                        st.msid = u32::from_le_bytes(id);
                    }
                }
                st.ext = t == 0x00FF_FFFF;
                let mut val = t;
                if st.ext {
                    let mut e = [0u8; 4];
                    self.io.read_exact(&mut e)?;
                    val = u32::from_be_bytes(e);
                }
                if fmt == 0 {
                    st.ts = val;
                    st.ts_delta = 0;
                } else {
                    st.ts_delta = val;
                    st.ts = st.ts.wrapping_add(val);
                }
            } else if st.ext {
                let mut e = [0u8; 4];
                self.io.read_exact(&mut e)?;
            }
            let want = (st.len - st.buf.len()).min(self.in_chunk);
            let start = st.buf.len();
            st.buf.resize(start + want, 0);
            self.io.read_exact(&mut st.buf[start..])?;
            if st.buf.len() == st.len {
                let msg = Message { typ: st.typ, msid: st.msid, ts: st.ts, payload: std::mem::take(&mut st.buf) };
                self.rx.insert(csid, st);
                if msg.typ == MSG_SET_CHUNK_SIZE && msg.payload.len() >= 4 {
                    self.in_chunk = u32::from_be_bytes(msg.payload[..4].try_into().unwrap()) as usize & 0x7FFF_FFFF;
                }
                return Ok(msg);
            }
            self.rx.insert(csid, st);
        }
    }

    fn command(&mut self, csid: u32, msid: u32, values: &[Value]) -> Result<(), StreamError> {
        self.send(csid, 0, MSG_COMMAND_AMF0, msid, &amf0::encode_all(values))?;
        self.flush()
    }

    /// Read messages until an AMF0 command satisfies `pred`; returns its decoded values.
    fn wait_command(&mut self, mut pred: impl FnMut(&[Value]) -> Option<bool>) -> Result<Vec<Value>, StreamError> {
        for _ in 0..64 {
            let m = self.read_message()?;
            if m.typ != MSG_COMMAND_AMF0 {
                continue;
            }
            let v = amf0::decode_all(&m.payload);
            match pred(&v) {
                Some(true) => return Ok(v),
                Some(false) => return Err(StreamError::Rejected(describe_status(&v))),
                None => {}
            }
        }
        Err(StreamError::Protocol("no expected reply from server".into()))
    }

    /// connect -> createStream -> publish. Returns the message stream id to publish on.
    pub fn publish(&mut self, url: &RtmpUrl) -> Result<u32, StreamError> {
        self.set_out_chunk_size(4096)?;
        let tc_url = format!("{}://{}:{}/{}", if url.tls { "rtmps" } else { "rtmp" }, url.host, url.port, url.app);
        self.command(
            CSID_COMMAND,
            0,
            &[
                Value::String("connect".into()),
                Value::Number(1.0),
                Value::Object(vec![
                    ("app".into(), Value::String(url.app.clone())),
                    ("type".into(), Value::String("nonprivate".into())),
                    ("flashVer".into(), Value::String("FMLE/3.0 (compatible; Live)".into())),
                    ("tcUrl".into(), Value::String(tc_url)),
                ]),
            ],
        )?;
        self.wait_command(|v| match v.first()?.as_str()? {
            "_result" if v.get(1)?.as_f64()? == 1.0 => Some(true),
            "_error" => Some(false),
            _ => None,
        })?;
        self.command(CSID_COMMAND, 0, &[Value::String("releaseStream".into()), Value::Number(2.0), Value::Null, Value::String(url.key.clone())])?;
        self.command(CSID_COMMAND, 0, &[Value::String("FCPublish".into()), Value::Number(3.0), Value::Null, Value::String(url.key.clone())])?;
        self.command(CSID_COMMAND, 0, &[Value::String("createStream".into()), Value::Number(4.0), Value::Null])?;
        let r = self.wait_command(|v| match v.first()?.as_str()? {
            "_result" if v.get(1)?.as_f64()? == 4.0 => Some(true),
            "_error" => Some(false),
            _ => None,
        })?;
        let stream_id = r.get(3).and_then(Value::as_f64).ok_or_else(|| StreamError::Protocol("createStream reply without stream id".into()))? as u32;
        self.command(CSID_COMMAND + 5, stream_id, &[Value::String("publish".into()), Value::Number(5.0), Value::Null, Value::String(url.key.clone()), Value::String("live".into())])?;
        self.wait_command(|v| {
            if v.first()?.as_str()? != "onStatus" {
                return None;
            }
            let code = v.get(3)?.get("code")?.as_str()?;
            if code == "NetStream.Publish.Start" {
                Some(true)
            } else if code.contains("Failed") || code.contains("BadName") || code.contains("Unauthorized") || code.contains("Rejected") {
                Some(false)
            } else {
                None
            }
        })?;
        Ok(stream_id)
    }
}

fn describe_status(v: &[Value]) -> String {
    v.iter().filter_map(|x| x.get("code").or_else(|| x.get("description"))).filter_map(Value::as_str).collect::<Vec<_>>().join(" / ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Loop(Cursor<Vec<u8>>);
    impl Read for Loop {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(b)
        }
    }
    impl Write for Loop {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn parses_urls() {
        let u = RtmpUrl::parse("rtmps://ingest.example.net/app/live_123?x=1").unwrap();
        assert!(u.tls && u.port == 443 && u.app == "app" && u.key == "live_123?x=1");
        let u = RtmpUrl::parse("rtmp://127.0.0.1:19350/live/test").unwrap();
        assert!(!u.tls && u.port == 19350);
        assert!(!u.redacted().contains("test"));
        assert!(RtmpUrl::parse("http://x/a/b").is_err());
        assert!(RtmpUrl::parse("rtmp://host/app").is_err());
    }

    #[test]
    fn chunk_encode_decode_roundtrip_with_extended_timestamp() {
        for (ts, len, chunk) in [(1000u32, 300usize, 128usize), (0x0100_0000, 5000, 4096), (7, 0, 128)] {
            let payload: Vec<u8> = (0..len).map(|i| i as u8).collect();
            let wire = Rtmp::encode_message(chunk, CSID_VIDEO, ts, MSG_VIDEO, 1, &payload);
            let mut r = Rtmp::new(Box::new(Loop(Cursor::new(wire))));
            r.in_chunk = chunk;
            let m = r.read_message().unwrap();
            assert_eq!((m.typ, m.msid, m.ts), (MSG_VIDEO, 1, ts));
            assert_eq!(m.payload, payload);
        }
    }
}

impl Rtmp {
    /// Politely end the publish (FCUnpublish + deleteStream); errors are ignored by callers.
    pub fn unpublish(&mut self, key: &str, stream_id: u32) -> Result<(), StreamError> {
        self.command(CSID_COMMAND, 0, &[Value::String("FCUnpublish".into()), Value::Number(6.0), Value::Null, Value::String(key.to_string())])?;
        self.command(CSID_COMMAND, 0, &[Value::String("deleteStream".into()), Value::Number(7.0), Value::Null, Value::Number(stream_id as f64)])
    }
}
