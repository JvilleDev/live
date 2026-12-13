//! Local MCP server (Streamable HTTP, JSON responses) so an agent can drive the running app.
//!
//! Security: listens on 127.0.0.1, requires a per-user bearer token, rejects browser `Origin`s and
//! foreign `Host`s (DNS rebinding), and never returns the stream key. Access from the local network
//! is a separate, optional HTTPS listener with its own tokens (see [`Lan`]).

mod http;
mod lan;
mod pairing;
mod tools;

pub use lan::{Lan, Status};
pub use pairing::Pending;

use live_engine::Engine;
use serde_json::{Value, json};
use std::{
    net::{TcpListener, TcpStream},
    sync::Arc,
    time::Duration,
};

pub const DEFAULT_PORT: u16 = 47800;

#[derive(Debug, Clone)]
pub struct ServerInfo {
    pub url: String,
    pub token: String,
    /// Access from the local network; `None` if it could not be prepared.
    pub lan: Option<Arc<Lan>>,
}

/// Token persisted in `mcp.json` next to the studio file, created on first run.
fn token() -> Result<String, String> {
    let dir = live_engine::config_dir().ok_or("no configuration directory")?;
    let path = dir.join("mcp.json");
    if let Some(t) = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["token"].as_str().map(String::from))
        .filter(|t| t.len() >= 32)
    {
        return Ok(t);
    }
    // Two v4 UUIDs: 244 random bits from the OS generator.
    Ok(format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()))
}

/// Start serving on a background thread. Returns where to connect.
pub fn start(engine: Arc<Engine>) -> Result<ServerInfo, String> {
    let port = std::env::var("LIVE_MCP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("MCP port {port}: {e}"))?;
    let token = token()?;
    let dir = live_engine::config_dir().ok_or("no configuration directory")?;
    let shared = engine.clone();
    let lan = Lan::open(&dir, (lan::PORT, lan::DISCOVERY_PORT), Box::new(move |msg| handle(&shared, msg)))
        .inspect_err(|e| tracing::warn!("network access unavailable: {e}"))
        .ok();
    let info = ServerInfo { url: format!("http://127.0.0.1:{port}/mcp"), token: token.clone(), lan };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("mcp.json"), serde_json::to_vec_pretty(&json!({ "url": info.url, "token": info.token })).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("live-mcp".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let (engine, token) = (engine.clone(), token.clone());
                std::thread::spawn(move || serve(stream, &engine, &token));
            }
        })
        .map_err(|e| e.to_string())?;
    tracing::info!(url = %info.url, "MCP server listening");
    Ok(info)
}

fn serve(mut stream: TcpStream, engine: &Engine, token: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let (status, reply) = answer(&mut stream, engine, token);
    let _ = http::respond(&mut stream, status, reply.as_ref());
}

fn answer(stream: &mut TcpStream, engine: &Engine, token: &str) -> (u16, Option<Value>) {
    let req = match http::read(stream) {
        Ok(r) => r,
        Err(status) => return (status, None),
    };
    if let Err(status) = http::check(&req, token) {
        return (status, None);
    }
    if req.path != "/mcp" {
        return (404, None);
    }
    if req.method != "POST" {
        return (405, None);
    }
    let Ok(msg) = serde_json::from_slice::<Value>(&req.body) else {
        return (400, Some(rpc_error(Value::Null, -32700, "parse error")));
    };
    match handle(engine, &msg) {
        Some(reply) => (200, Some(reply)),
        None => (202, None),
    }
}

fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Handle one JSON-RPC message. `None` for notifications.
fn handle(engine: &Engine, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg["method"].as_str().unwrap_or("");
    let params = &msg["params"];
    let result = match method {
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "live", "version": env!("CARGO_PKG_VERSION") },
            "instructions": "Controls the running Live streaming studio. Start with get_state. Coordinates are canvas pixels (see video.canvas_*). Use screenshot to verify visual changes."
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools::list() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match tools::call(engine, name, args) {
                Ok(content) => json!({ "content": content, "isError": false }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
            }
        }
        _ => return Some(rpc_error(id, -32601, "method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}
