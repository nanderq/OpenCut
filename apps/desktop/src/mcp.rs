//! A Model Context Protocol server inside the running app, so Claude Code
//! can drive the editor: read the project, import media, edit the timeline,
//! render frames to look at, and export.
//!
//! It speaks MCP's streamable HTTP transport (JSON responses) on
//! `127.0.0.1`. Every request must carry the bearer token kept in the app's
//! settings, and requests with an `Origin` header (browsers) are refused, so
//! web pages and other users can't reach it. "Connect to Claude Code" in
//! Settings registers it with `claude mcp add`.

use std::path::PathBuf;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const SERVER_NAME: &str = "opencut";
pub(crate) const DEFAULT_PORT: u16 = 47823;
const PROTOCOL_VERSION: &str = "2025-06-18";

/// Persisted connection settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct McpSettings {
    pub enabled: bool,
    pub port: u16,
    pub token: String,
}

fn settings_path() -> PathBuf {
    crate::storage::data_dir().join("mcp.json")
}

impl McpSettings {
    pub(crate) fn load() -> Self {
        std::fs::read_to_string(settings_path())
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_else(|| Self { enabled: false, port: DEFAULT_PORT, token: new_token() })
    }

    pub(crate) fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let path = settings_path();
            let _ = std::fs::write(&path, json);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }

    pub(crate) fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }
}

fn new_token() -> String {
    uuid_like() + &uuid_like()
}

fn uuid_like() -> String {
    editor::new_id().replace('-', "")
}

/// A tool call for the UI thread to run.
pub(crate) struct ToolCall {
    pub name: String,
    pub args: Value,
    pub reply: std::sync::mpsc::Sender<Result<Vec<Value>, String>>,
}

static RUNNING: OnceLock<u16> = OnceLock::new();

pub(crate) fn running_port() -> Option<u16> {
    RUNNING.get().copied()
}

/// Starts the server (once per process). Tool calls are sent to `calls`.
pub(crate) fn start(settings: &McpSettings, calls: async_channel::Sender<ToolCall>) -> Result<u16, String> {
    if let Some(port) = running_port() {
        return Ok(port);
    }
    let server = tiny_http::Server::http(("127.0.0.1", settings.port)).map_err(|e| format!("can't listen on port {}: {e}", settings.port))?;
    let token = settings.token.clone();
    let port = settings.port;
    std::thread::Builder::new()
        .name("mcp-server".into())
        .spawn(move || {
            for request in server.incoming_requests() {
                handle_http(request, &token, &calls);
            }
        })
        .map_err(|e| e.to_string())?;
    let _ = RUNNING.set(port);
    log::info!("MCP server listening on http://127.0.0.1:{port}/mcp");
    Ok(port)
}

fn respond(request: tiny_http::Request, status: u16, body: Option<Value>) {
    let mut response = match body {
        Some(body) => tiny_http::Response::from_string(body.to_string()).with_status_code(status).boxed(),
        None => tiny_http::Response::empty(status).boxed(),
    };
    response.add_header(tiny_http::Header::from_bytes("Content-Type", "application/json").expect("header"));
    let _ = request.respond(response);
}

fn header<'a>(request: &'a tiny_http::Request, name: &'static str) -> Option<&'a str> {
    request.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

fn handle_http(mut request: tiny_http::Request, token: &str, calls: &async_channel::Sender<ToolCall>) {
    if request.url() != "/mcp" {
        return respond(request, 404, None);
    }
    // Browsers send Origin; this server is for local tools only.
    if header(&request, "Origin").is_some() {
        return respond(request, 403, Some(json!({"error": "browser requests are not allowed"})));
    }
    if header(&request, "Authorization") != Some(&format!("Bearer {token}")) {
        return respond(request, 401, Some(json!({"error": "missing or wrong bearer token"})));
    }
    match request.method() {
        tiny_http::Method::Post => {}
        tiny_http::Method::Delete => return respond(request, 200, None),
        _ => return respond(request, 405, None),
    }
    let mut body = String::new();
    if request.as_reader().read_to_string(&mut body).is_err() {
        return respond(request, 400, None);
    }
    let Ok(message) = serde_json::from_str::<Value>(&body) else {
        return respond(request, 400, Some(error(Value::Null, -32700, "parse error")));
    };
    let reply = match message {
        Value::Array(batch) => {
            let replies: Vec<Value> = batch.iter().filter_map(|m| handle_message(m, calls)).collect();
            (!replies.is_empty()).then(|| Value::Array(replies))
        }
        single => handle_message(&single, calls),
    };
    match reply {
        Some(reply) => respond(request, 200, Some(reply)),
        // Notifications and responses get 202 with no body.
        None => respond(request, 202, None),
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn handle_message(message: &Value, calls: &async_channel::Sender<ToolCall>) -> Option<Value> {
    let id = message.get("id").cloned();
    let method = message.get("method").and_then(Value::as_str).unwrap_or_default();
    let id = id?; // notifications need no reply
    let result = match method {
        "initialize" => json!({
            "protocolVersion": message.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSION),
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": SERVER_NAME, "title": "OpenCut", "version": env!("CARGO_PKG_VERSION")},
            "instructions": "Controls the OpenCut video editor that is open on this computer. Start with get_project. Times are in seconds. Element and media ids come from get_project. Use render_frame to look at the result.",
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let name = message.pointer("/params/name").and_then(Value::as_str).unwrap_or_default().to_string();
            let args = message.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            let (reply, receiver) = std::sync::mpsc::channel();
            if calls.send_blocking(ToolCall { name, args, reply }).is_err() {
                return Some(error(id, -32603, "the editor is closed"));
            }
            match receiver.recv_timeout(std::time::Duration::from_secs(600)) {
                Ok(Ok(content)) => json!({"content": content, "isError": false}),
                Ok(Err(message)) => json!({"content": [{"type": "text", "text": message}], "isError": true}),
                Err(_) => json!({"content": [{"type": "text", "text": "the editor didn't answer"}], "isError": true}),
            }
        }
        _ => return Some(error(id, -32601, "method not found")),
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required},
    })
}

/// The tools Claude can call.
pub(crate) fn tools() -> Vec<Value> {
    let time = json!({"type": "number", "description": "Seconds on the timeline"});
    let id = json!({"type": "string"});
    vec![
        tool("get_project", "The open project: settings, media library, tracks and elements (ids, times in seconds, properties), playhead and selection.", json!({}), &[]),
        tool("import_media", "Imports video, audio, image or GIF files or whole folders (absolute paths) into the media library, or .srt/.ass subtitles as captions. Folders are searched recursively for media. Files already in the library are reported with their existing id. Returns the media ids.", json!({"paths": {"type": "array", "items": {"type": "string"}}}), &["paths"]),
        tool("add_media_to_timeline", "Adds a media library item to the timeline. A video with sound becomes a linked pair: picture on a video track (V1 first), sound on an audio track (A1 first). Returns every clip created.", json!({"media_id": id, "start": time, "track_index": {"type": "integer", "description": "Ordered track index (0 = top video track; audio tracks follow V1); omit to pick automatically"}}), &["media_id"]),
        tool("add_text", "Adds a text element.", json!({"content": {"type": "string"}, "start": time, "duration": {"type": "number"}, "font_size": {"type": "number"}, "color": {"type": "string"}}), &["content"]),
        tool("update_element", "Changes an element. Animated properties get a keyframe at the playhead. Any of: name, start, position_x, position_y (canvas pixels from centre), scale (1 = fit), rotation (degrees), opacity (0-1), volume (dB), blend_mode, content, font_size, color, speed, hidden, muted.", json!({
            "element_id": id, "name": {"type": "string"}, "start": time, "position_x": {"type": "number"}, "position_y": {"type": "number"},
            "scale": {"type": "number"}, "rotation": {"type": "number"}, "opacity": {"type": "number"}, "volume": {"type": "number"},
            "blend_mode": {"type": "string"}, "content": {"type": "string"}, "font_size": {"type": "number"}, "color": {"type": "string"},
            "speed": {"type": "number"}, "hidden": {"type": "boolean"}, "muted": {"type": "boolean"}
        }), &["element_id"]),
        tool("add_keyframe", "Sets a keyframe on an element property at a timeline time. property is one of transform.positionX, transform.positionY, transform.scaleX, transform.scaleY, transform.rotate, opacity, volume, color.", json!({"element_id": id, "property": {"type": "string"}, "time": time, "value": {}}), &["element_id", "property", "time", "value"]),
        tool("trim_element", "Moves an element's start or end edge to a timeline time.", json!({"element_id": id, "edge": {"type": "string", "enum": ["start", "end"]}, "time": time}), &["element_id", "edge", "time"]),
        tool("split", "Splits elements at a time (the given ids and their linked clips, or everything under that time on unlocked tracks).", json!({"time": time, "element_ids": {"type": "array", "items": {"type": "string"}}}), &["time"]),
        tool("delete_elements", "Deletes elements and the clips linked to them.", json!({"element_ids": {"type": "array", "items": {"type": "string"}}}), &["element_ids"]),
        tool("add_transition", "Adds a transition at the cut between two adjacent clips on the same track. kind: fade (cross-dissolve), dip_to_black, wipe_left, wipe_right, slide_left, slide_right.", json!({"element_id": {"type": "string", "description": "The clip on the left of the cut"}, "kind": {"type": "string"}, "duration": {"type": "number"}}), &["element_id", "kind"]),
        tool("set_project_settings", "Changes canvas size, fps, background colour/gradient or blur.", json!({"width": {"type": "integer"}, "height": {"type": "integer"}, "fps": {"type": "integer"}, "background_color": {"type": "string"}, "background_blur": {"type": "number"}, "name": {"type": "string"}}), &[]),
        tool("seek", "Moves the playhead.", json!({"time": time}), &["time"]),
        tool("play", "Starts playback.", json!({}), &[]),
        tool("pause", "Pauses playback.", json!({}), &[]),
        tool("undo", "Undoes the last edit.", json!({}), &[]),
        tool("redo", "Redoes the last undone edit.", json!({}), &[]),
        tool("save", "Saves the project.", json!({}), &[]),
        tool("render_frame", "Renders the frame at a time and returns it as an image (at most 960 px wide).", json!({"time": time}), &[]),
        tool("export", "Exports the video. format mp4 (H.264+AAC) or webm (AV1+Opus); quality low|medium|high|very_high. With wait=true returns when done.", json!({"path": {"type": "string"}, "format": {"type": "string"}, "quality": {"type": "string"}, "include_audio": {"type": "boolean"}, "wait": {"type": "boolean"}}), &["path"]),
        tool("get_export_status", "Progress or result of the last export.", json!({}), &[]),
    ]
}

/// Registers the server with Claude Code (`claude mcp add`).
pub(crate) fn connect_claude_code(settings: &McpSettings) -> Result<String, String> {
    let claude = which_claude().ok_or_else(|| {
        format!(
            "Claude Code's `claude` command wasn't found. Run this in a terminal:\nclaude mcp add --scope user --transport http {SERVER_NAME} {} --header \"Authorization: Bearer {}\"",
            settings.url(),
            settings.token
        )
    })?;
    // Replace any older registration (e.g. a different port or token).
    let _ = std::process::Command::new(&claude).args(["mcp", "remove", "--scope", "user", SERVER_NAME]).output();
    let output = std::process::Command::new(&claude)
        .args(["mcp", "add", "--scope", "user", "--transport", "http", SERVER_NAME, &settings.url(), "--header"])
        .arg(format!("Authorization: Bearer {}", settings.token))
        .output()
        .map_err(|e| format!("couldn't run {}: {e}", claude.display()))?;
    if output.status.success() {
        Ok(format!("Connected. Claude Code can now use OpenCut (MCP server \"{SERVER_NAME}\" at {}).", settings.url()))
    } else {
        Err(format!("`claude mcp add` failed: {}", String::from_utf8_lossy(&output.stderr).trim()))
    }
}

pub(crate) fn disconnect_claude_code() -> Result<(), String> {
    let claude = which_claude().ok_or("Claude Code's `claude` command wasn't found")?;
    let output = std::process::Command::new(claude).args(["mcp", "remove", "--scope", "user", SERVER_NAME]).output().map_err(|e| e.to_string())?;
    if output.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_string()) }
}

fn which_claude() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    // Apps started from a desktop launcher may not have the shell's PATH.
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".claude/local"));
        dirs.push(home.join(".npm-global/bin"));
    }
    dirs.push(PathBuf::from("/usr/local/bin"));
    dirs.push(PathBuf::from("/opt/homebrew/bin"));
    dirs.into_iter().flat_map(|dir| names.iter().map(move |name| dir.join(name))).find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn call(port: u16, token: &str, body: Value, origin: bool) -> (u16, Option<Value>) {
        use std::io::Write;
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let body = body.to_string();
        let origin = if origin { "Origin: http://evil.example\r\n" } else { "" };
        write!(
            stream,
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\n{origin}Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        let status = response[9..12].parse().unwrap();
        let body = response.split("\r\n\r\n").nth(1).and_then(|b| serde_json::from_str(b).ok());
        (status, body)
    }

    #[test]
    fn speaks_mcp_and_guards_access() {
        let settings = McpSettings { enabled: true, port: 47999, token: "secret".into() };
        let (calls, receiver) = async_channel::unbounded::<ToolCall>();
        start(&settings, calls).unwrap();
        // A fake UI thread answering tool calls.
        std::thread::spawn(move || {
            while let Ok(call) = receiver.recv_blocking() {
                let _ = call.reply.send(Ok(vec![json!({"type": "text", "text": format!("ran {}", call.name)})]));
            }
        });
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}});
        let (status, body) = call(47999, "secret", init.clone(), false);
        assert_eq!(status, 200);
        assert_eq!(body.unwrap()["result"]["serverInfo"]["name"], "opencut");
        assert_eq!(call(47999, "wrong", init.clone(), false).0, 401);
        assert_eq!(call(47999, "secret", init, true).0, 403);
        let (status, _) = call(47999, "secret", json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), false);
        assert_eq!(status, 202);
        let (_, body) = call(47999, "secret", json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}), false);
        let tools = body.unwrap()["result"]["tools"].as_array().unwrap().len();
        assert!(tools > 15);
        let (_, body) = call(47999, "secret", json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "get_project", "arguments": {}}}), false);
        assert_eq!(body.unwrap()["result"]["content"][0]["text"], "ran get_project");
    }
}
