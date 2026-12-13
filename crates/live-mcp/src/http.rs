//! Just enough HTTP/1.1 for a local JSON-RPC endpoint: one request per connection.

use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::SocketAddr,
};

const MAX_BODY: usize = 1 << 20;
const MAX_HEAD: u64 = 16 * 1024;

pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

/// The caller bounds how long reading may take.
pub fn read(stream: &mut impl Read) -> Result<Request, u16> {
    let mut r = BufReader::new(stream);
    let mut head = (&mut r).take(MAX_HEAD);
    let mut line = String::new();
    head.read_line(&mut line).map_err(|_| 400u16)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().ok_or(400u16)?.to_string(), parts.next().ok_or(400u16)?.to_string());
    let mut headers = Vec::new();
    loop {
        line.clear();
        if head.read_line(&mut line).map_err(|_| 400u16)? == 0 {
            return Err(400);
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((n, v)) = l.split_once(':') {
            headers.push((n.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let mut req = Request { method, path, headers, body: vec![] };
    let len: usize = req.header("content-length").map(|v| v.parse().map_err(|_| 400u16)).transpose()?.unwrap_or(0);
    if len > MAX_BODY {
        return Err(413);
    }
    req.body = vec![0; len];
    r.read_exact(&mut req.body).map_err(|_| 400u16)?;
    Ok(req)
}

fn local_host(h: &str) -> bool {
    let name = h.rsplit_once(':').map_or(h, |(n, _)| n);
    name == "127.0.0.1" || name == "localhost"
}

/// Host and Origin checks (DNS rebinding, browser pages) and the bearer token.
pub fn check(req: &Request, token: &str) -> Result<(), u16> {
    if !req.header("host").is_some_and(local_host) {
        return Err(403);
    }
    if let Some(origin) = req.header("origin") {
        let host = origin.split_once("://").map_or(origin, |(_, h)| h);
        if !local_host(host) {
            return Err(403);
        }
    }
    let given = bearer(req).unwrap_or("");
    // Constant-time comparison.
    let same = given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0;
    if same { Ok(()) } else { Err(401) }
}

pub fn bearer(req: &Request) -> Option<&str> {
    req.header("authorization").and_then(|v| v.strip_prefix("Bearer "))
}

/// The DNS rebinding check of the network listener: `Host` must be the very IP address and port the
/// connection arrived at, never a name. Browser pages (`Origin`) have no business here.
pub fn addressed_to(req: &Request, local: SocketAddr) -> bool {
    req.header("host") == Some(local.to_string().as_str()) && req.header("origin").is_none()
}

pub fn respond(stream: &mut impl Write, status: u16, body: Option<&Value>) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        429 => "Too Many Requests",
        413 => "Payload Too Large",
        _ => "Error",
    };
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    let head = format!("HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(headers: &[(&str, &str)]) -> Request {
        Request { method: "POST".into(), path: "/mcp".into(), headers: headers.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), body: vec![] }
    }

    #[test]
    fn network_host_is_the_literal_address() {
        let local: SocketAddr = "192.168.1.10:47802".parse().unwrap();
        assert!(addressed_to(&req(&[("host", "192.168.1.10:47802")]), local));
        for host in ["192.168.1.10", "192.168.1.11:47802", "192.168.1.10:47800", "mypc.local:47802", "evil.example:47802", "127.0.0.1:47802"] {
            assert!(!addressed_to(&req(&[("host", host)]), local), "{host}");
        }
        assert!(!addressed_to(&req(&[]), local));
        assert!(!addressed_to(&req(&[("host", "192.168.1.10:47802"), ("origin", "https://192.168.1.10:47802")]), local));
    }

    #[test]
    fn auth_host_origin() {
        let ok = [("host", "127.0.0.1:47800"), ("authorization", "Bearer secret")];
        assert_eq!(check(&req(&ok), "secret"), Ok(()));
        assert_eq!(check(&req(&ok), "other!"), Err(401));
        assert_eq!(check(&req(&[("host", "evil.example"), ("authorization", "Bearer secret")]), "secret"), Err(403));
        assert_eq!(check(&req(&[ok[0], ok[1], ("origin", "https://evil.example")]), "secret"), Err(403));
    }
}
