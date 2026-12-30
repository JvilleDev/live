//! Local MCP server (Streamable HTTP, JSON responses) so an agent can drive the running app.
//!
//! Security: listens on 127.0.0.1, requires a per-user bearer token, rejects browser `Origin`s and
//! foreign `Host`s (DNS rebinding), and never returns the stream key. Access from the local network
//! is a separate, optional HTTPS listener with its own tokens (see [`Lan`]).

mod http;
mod lan;
mod pairing;
mod remote;
mod tools;
mod ws;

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

/// What came up, or why it did not. Each one starts even if the other fails.
#[derive(Debug, Clone)]
pub struct ServerInfo {
    /// Address of the loopback MCP endpoint.
    pub url: Result<String, String>,
    /// Access from the local network.
    pub lan: Result<Arc<Lan>, String>,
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

/// Start serving on background threads.
pub fn start(engine: Arc<Engine>) -> ServerInfo {
    let source: Arc<dyn ws::Source> = Arc::new(remote::EngineSource(engine.clone()));
    let url = start_local(engine.clone(), source.clone()).inspect_err(|e| tracing::warn!("MCP server not started: {e}"));
    let lan = open_lan(engine, source).inspect_err(|e| tracing::warn!("network access unavailable: {e}"));
    ServerInfo { url, lan }
}

fn open_lan(engine: Arc<Engine>, source: Arc<dyn ws::Source>) -> Result<Arc<Lan>, String> {
    let dir = live_engine::config_dir().ok_or("no configuration directory")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Lan::open(&dir, (lan::PORT, lan::DISCOVERY_PORT), Box::new(move |msg| handle(&engine, msg)), source)
}

/// The loopback server. Returns where to connect.
fn start_local(engine: Arc<Engine>, source: Arc<dyn ws::Source>) -> Result<String, String> {
    let port = std::env::var("LIVE_MCP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("port {port} is not available ({e})"))?;
    let token = token()?;
    let dir = live_engine::config_dir().ok_or("no configuration directory")?;
    let url = format!("http://127.0.0.1:{port}/mcp");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("mcp.json"), serde_json::to_vec_pretty(&json!({ "url": url, "token": token })).unwrap_or_default())
        .map_err(|e| format!("could not write mcp.json ({e})"))?;
    std::thread::Builder::new()
        .name("live-mcp".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let (engine, token, source) = (engine.clone(), token.clone(), source.clone());
                std::thread::spawn(move || serve(stream, &engine, &token, source.as_ref()));
            }
        })
        .map_err(|e| e.to_string())?;
    tracing::info!(%url, "MCP server listening");
    Ok(url)
}

fn serve(mut stream: TcpStream, engine: &Engine, token: &str, source: &dyn ws::Source) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let (status, reply) = match http::read(&mut stream) {
        // The same live view as on the network, for the phone on the USB cable.
        Ok(req) if req.path == "/ws" => match http::check(&req, token).and_then(|_| ws::upgrade_key(&req).ok_or(400)) {
            Ok(key) => {
                let ready = stream
                    .set_read_timeout(Some(ws::POLL))
                    .and_then(|_| stream.set_write_timeout(Some(Duration::from_secs(10))))
                    .and_then(|_| stream.set_nodelay(true));
                if let Err(e) = ready.and_then(|_| ws::run(stream, key, source.session(), || true)) {
                    tracing::debug!(error = %e, "live view ended");
                }
                return;
            }
            Err(status) => (status, None),
        },
        Ok(req) => answer(&req, engine, token),
        Err(status) => (status, None),
    };
    let _ = http::respond(&mut stream, status, reply.as_ref());
}

fn answer(req: &http::Request, engine: &Engine, token: &str) -> (u16, Option<Value>) {
    if let Err(status) = http::check(req, token) {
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
