//! Plume's MCP server. `plume --mcp` speaks the Model Context Protocol on stdin/stdout (JSON-RPC,
//! one message per line) for Claude Code, Codex, Cursor and other agents, and forwards each tool
//! call to the running Plume window.
//!
//! The transport between the server and the window:
//! - the window listens on a Unix socket named after the app it serves, in a `socket` folder of
//!   Plume's folder in the home directory: `~/.plume/socket/plume-<app>.sock`, app `desktop`;
//! - messages are JSON objects separated by a form feed, 0x0C;
//! - every request carries a fresh UUID `request_id`; the answer has `request_id`, `success`,
//!   `payload` or `error`, and a request gives up after 62 s;
//! - right after connecting, an optional agent name (the `--agent` flag) is announced once.
//! On Windows, which has no Unix sockets here, a loopback TCP port guarded by a random token (in
//! `bridge.json`, owner-only) stands in.

#[cfg(not(unix))]
use crate::ai::write_private;
use crate::ai::ToolCall;
use eframe::egui;
use serde_json::{json, Value};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
const PROTOCOL_VERSION: &str = "2025-06-18";
/// Message separator on the bridge (byte 12).
const FORM_FEED: u8 = 0x0c;
/// How long one tool call may wait for the window.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(62);
/// The app a window serves unless `--app` names another.
pub const DEFAULT_APP: &str = "desktop";

/// Where a running window can be reached.
#[derive(Clone)]
pub struct Bridge {
    /// Unix socket path, or `host:port` on Windows.
    pub endpoint: String,
    /// Only for the TCP stand-in.
    pub token: Option<String>,
}

/// `~/.plume/socket/plume-<app>.sock`; fails with "failed to get home directory" without a home.
#[cfg(not(target_arch = "wasm32"))]
pub fn socket_path(app: &str) -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).ok_or("failed to get home directory")?;
    Ok(PathBuf::from(home).join(".plume").join("socket").join(format!("plume-{app}.sock")))
}

#[cfg(not(unix))]
fn bridge_file() -> Option<PathBuf> {
    crate::files::config_dir().map(|d| d.join("bridge.json"))
}

pub(crate) fn random_hex(words: u64) -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..words {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// A version-4 UUID for `request_id` (SendRequest calls uuid.NewRandom).
#[cfg(not(target_arch = "wasm32"))]
fn new_request_id() -> String {
    let h = random_hex(2);
    let b = h.as_bytes();
    let s = |r: std::ops::Range<usize>| String::from_utf8_lossy(&b[r]).to_string();
    let variant = ["8", "9", "a", "b"][(b[16] % 4) as usize];
    format!("{}-{}-4{}-{}{}-{}", s(0..8), s(8..12), s(13..16), variant, s(17..20), s(20..32))
}

/// Read one form-feed-terminated message.
fn read_message(r: &mut impl BufRead) -> Option<Value> {
    loop {
        let mut buf = Vec::new();
        let n = r.read_until(FORM_FEED, &mut buf).ok()?;
        if n == 0 {
            return None;
        }
        if buf.last() == Some(&FORM_FEED) {
            buf.pop();
        }
        let text = String::from_utf8_lossy(&buf);
        if text.trim().is_empty() {
            continue;
        }
        return serde_json::from_str(text.trim()).ok();
    }
}

fn write_message(w: &mut impl Write, v: &Value) -> std::io::Result<()> {
    w.write_all(v.to_string().as_bytes())?;
    w.write_all(&[FORM_FEED])?;
    w.flush()
}

/// Listen for `plume --mcp` processes and hand their tool calls to the interface thread. `app`
/// names the socket; a screenshot run uses its own name so it never takes over from a Plume the
/// person has open.
pub fn start_bridge(tool_tx: Sender<ToolCall>, ctx: egui::Context, app: &str) -> Option<Bridge> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::{UnixListener, UnixStream};
        let path = socket_path(app).ok()?;
        let dir = path.parent()?;
        std::fs::create_dir_all(dir).ok()?;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        // A socket left by a Plume that crashed refuses connections; one that answers belongs to
        // a window that is still open, and stays.
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                return None;
            }
            let _ = std::fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path).ok()?;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        if std::env::var_os("PLUME_DEBUG_BRIDGE").is_some() {
            eprintln!("PLUME_SOCKET={}", path.display());
        }
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let tool_tx = tool_tx.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    if let Ok(out) = stream.try_clone() {
                        serve_connection(BufReader::new(stream), out, &tool_tx, &ctx, None);
                    }
                });
            }
        });
        Some(Bridge { endpoint: path.display().to_string(), token: None })
    }
    #[cfg(not(unix))]
    {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let endpoint = listener.local_addr().ok()?.to_string();
        let token = random_hex(4);
        if app == DEFAULT_APP {
            if let Some(p) = bridge_file() {
                if let Some(d) = p.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = write_private(&p, &json!({"addr": endpoint, "token": token}).to_string());
            }
        }
        let t = token.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let tool_tx = tool_tx.clone();
                let ctx = ctx.clone();
                let t = t.clone();
                std::thread::spawn(move || {
                    if let Ok(out) = stream.try_clone() {
                        serve_connection(BufReader::new(stream), out, &tool_tx, &ctx, Some(&t));
                    }
                });
            }
        });
        Some(Bridge { endpoint, token: Some(token) })
    }
}

/// Remove this window's socket when it closes.
#[cfg(not(target_arch = "wasm32"))]
pub fn stop_bridge(b: &Bridge) {
    if b.token.is_none() {
        let _ = std::fs::remove_file(&b.endpoint);
    }
}

fn serve_connection(mut input: impl BufRead, mut out: impl Write, tool_tx: &Sender<ToolCall>, ctx: &egui::Context, token: Option<&str>) {
    let mut agent: Option<String> = None;
    let mut route: Option<u64> = None;
    while let Some(req) = read_message(&mut input) {
        if let Some(t) = token {
            if req.get("token").and_then(|x| x.as_str()) != Some(t) {
                let _ = write_message(&mut out, &json!({"request_id": req.get("request_id"), "success": false, "error": "wrong bridge token"}));
                break;
            }
        }
        // The agent introduces itself once (maySendAgentName); remember it for every call.
        if req.get("type").and_then(|t| t.as_str()) == Some("agent-name") {
            agent = req.get("agent").and_then(|a| a.as_str()).map(String::from).filter(|a| !a.is_empty());
            route = req.get("route").and_then(|r| r.as_u64());
            continue;
        }
        let id = req.get("request_id").cloned().unwrap_or(Value::Null);
        let name = req.get("type").and_then(|n| n.as_str()).unwrap_or("").to_string();
        let input = req.get("payload").cloned().unwrap_or(json!({}));
        let (tx, rx) = mpsc::channel();
        if tool_tx.send(ToolCall { name, input, reply: tx, agent: agent.clone(), preview: None, route }).is_err() {
            break;
        }
        ctx.request_repaint();
        let reply = match rx.recv_timeout(REQUEST_TIMEOUT) {
            Ok(Ok(v)) => json!({"request_id": id, "success": true, "payload": v}),
            Ok(Err(e)) => json!({"request_id": id, "success": false, "error": e}),
            Err(_) => json!({"request_id": id, "success": false, "error": "Plume didn't answer in time"}),
        };
        if write_message(&mut out, &reply).is_err() {
            break;
        }
    }
}

/// Options of `plume --mcp`: `app`, `agent`, `route`, `enable_spawn_agents`, `disable_save_tool`.
#[derive(Default, Clone)]
#[cfg(not(target_arch = "wasm32"))]
pub struct ServerOptions {
    pub app: String,
    pub agent: Option<String>,
    /// The Plume tab whose agent this server serves (Claude Code runs started by a tab).
    pub route: Option<u64>,
    pub disable_save_tool: bool,
    pub enable_spawn_agents: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl ServerOptions {
    pub fn parse(args: &[String]) -> Self {
        let mut o = ServerOptions { app: DEFAULT_APP.into(), ..Default::default() };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let a = a.trim_start_matches('-').replace('-', "_");
            let (key, inline) = match a.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => (a.clone(), None),
            };
            match key.as_str() {
                "app" => o.app = inline.or_else(|| it.next().cloned()).unwrap_or_else(|| DEFAULT_APP.into()),
                "agent" => o.agent = inline.or_else(|| it.next().cloned()).filter(|s| !s.is_empty()),
                "route" => o.route = inline.or_else(|| it.next().cloned()).and_then(|s| s.parse().ok()),
                "disable_save_tool" => o.disable_save_tool = inline.map(|v| v != "false").unwrap_or(true),
                "enable_spawn_agents" => o.enable_spawn_agents = inline.map(|v| v != "false").unwrap_or(true),
                _ => {}
            }
        }
        o
    }
}

/// One connection to the window, opened on the first tool call and kept for the session.
#[cfg(not(target_arch = "wasm32"))]
struct Client {
    opts: ServerOptions,
    conn: Option<(Box<dyn BufRead>, Box<dyn Write>, Option<String>)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Client {
    fn connect(&mut self) -> Result<(), String> {
        if self.conn.is_some() {
            return Ok(());
        }
        let not_open = || "Plume isn't open. Open Plume, then try again.".to_string();
        #[cfg(unix)]
        let (r, w, token): (Box<dyn BufRead>, Box<dyn Write>, Option<String>) = {
            let path = std::env::var("PLUME_SOCKET").map(PathBuf::from).or_else(|_| socket_path(&self.opts.app))?;
            let s = std::os::unix::net::UnixStream::connect(&path).map_err(|_| not_open())?;
            let _ = s.set_read_timeout(Some(REQUEST_TIMEOUT + Duration::from_secs(3)));
            let w = s.try_clone().map_err(|e| e.to_string())?;
            (Box::new(BufReader::new(s)), Box::new(w), None)
        };
        #[cfg(not(unix))]
        let (r, w, token): (Box<dyn BufRead>, Box<dyn Write>, Option<String>) = {
            let (addr, token) = match (std::env::var("PLUME_BRIDGE"), std::env::var("PLUME_TOKEN")) {
                (Ok(a), Ok(t)) => (a, t),
                _ => {
                    let text = bridge_file().and_then(|p| std::fs::read_to_string(p).ok()).ok_or_else(not_open)?;
                    let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                    (v["addr"].as_str().unwrap_or("").to_string(), v["token"].as_str().unwrap_or("").to_string())
                }
            };
            let s = std::net::TcpStream::connect(&addr).map_err(|_| not_open())?;
            let _ = s.set_read_timeout(Some(REQUEST_TIMEOUT + Duration::from_secs(3)));
            let w = s.try_clone().map_err(|e| e.to_string())?;
            (Box::new(BufReader::new(s)), Box::new(w), Some(token))
        };
        let mut conn = (r, w, token);
        if self.opts.agent.is_some() || self.opts.route.is_some() {
            let mut m = json!({"type": "agent-name", "agent": self.opts.agent.clone().unwrap_or_default()});
            if let Some(r) = self.opts.route {
                m["route"] = json!(r);
            }
            if let Some(t) = &conn.2 {
                m["token"] = json!(t);
            }
            write_message(&mut conn.1, &m).map_err(|e| e.to_string())?;
        }
        self.conn = Some(conn);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn call(&mut self, name: &str, arguments: &Value) -> Result<Value, String> {
        self.connect()?;
        let request_id = new_request_id();
        let result = (|| {
            let (r, w, token) = self.conn.as_mut().ok_or("not connected")?;
            let mut m = json!({"request_id": request_id, "type": name, "payload": arguments});
            if let Some(t) = token {
                m["token"] = json!(t);
            }
            write_message(w, &m).map_err(|_| "Plume closed the connection".to_string())?;
            loop {
                let v = read_message(r).ok_or("Plume didn't answer (closed, or no answer within 62 s)")?;
                // An answer for another (timed-out) request is dropped.
                if v.get("request_id").and_then(|i| i.as_str()) != Some(request_id.as_str()) {
                    continue;
                }
                return if v.get("success").and_then(|s| s.as_bool()).unwrap_or(false) {
                    Ok(v.get("payload").cloned().unwrap_or(Value::Null))
                } else {
                    Err(v.get("error").and_then(|e| e.as_str()).unwrap_or("unknown error").to_string())
                };
            }
        })();
        if result.is_err() {
            self.conn = None;
        }
        result
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn handle(client: &mut Client, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    // Notifications (no id) get no answer.
    let id = id?;
    let result = match method {
        "initialize" => {
            let asked = msg.pointer("/params/protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSION);
            Ok(json!({
                "protocolVersion": asked,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "plume", "version": env!("CARGO_PKG_VERSION")},
                "instructions": match crate::ai::AiSettings::load().images_off_reason() {
                    None => crate::guide::INSTRUCTIONS.to_string(),
                    Some(why) => crate::guide::instructions_no_images(why),
                },
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": crate::tools::mcp_tools(client.opts.disable_save_tool, client.opts.enable_spawn_agents, images_ready(), client.opts.route.is_none())})),
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(|n| n.as_str()).unwrap_or("");
            let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            let r = if (client.opts.disable_save_tool && name == "save_document") || (!client.opts.enable_spawn_agents && name == "spawn_agents")
                || (client.opts.route.is_some() && crate::tools::OUTSIDE_ONLY.contains(&name))
            {
                Err("tool not found".to_string())
            } else {
                client.call(name, &args)
            };
            match r.as_ref().ok().and_then(crate::tools::content_blocks) {
                // A picture (view_nodes): image and text blocks as they are.
                Some(blocks) => Ok(json!({"content": blocks, "isError": false})),
                None => {
                    let (text, is_error) = match r {
                        Ok(Value::String(s)) => (s, false),
                        Ok(v) => (serde_json::to_string_pretty(&v).unwrap_or_default(), false),
                        Err(e) => (crate::tools::failure_text(name, &e), true),
                    };
                    Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
                }
            }
        }
        "resources/list" => Ok(json!({"resources": []})),
        "prompts/list" => Ok(json!({"prompts": []})),
        other => Err(json!({"code": -32601, "message": format!("Method not found: {other}")})),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
    })
}

/// `plume --mcp [--app NAME] [--agent NAME] [--disable_save_tool]`: serve MCP on stdin/stdout
/// until stdin closes.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_stdio_server(args: &[String]) {
    let mut client = Client { opts: ServerOptions::parse(args), conn: None };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut line = String::new();
    let mut lock = stdin.lock();
    loop {
        line.clear();
        match lock.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let out: Vec<Value> = batch.iter().filter_map(|m| handle(&mut client, m)).collect();
                if out.is_empty() { None } else { Some(Value::Array(out)) }
            }
            Ok(msg) => handle(&mut client, &msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("Parse error: {e}")}})),
        };
        if let Some(r) = reply {
            if writeln!(stdout, "{r}").is_err() {
                break;
            }
            let _ = stdout.flush();
        }
    }
    let _ = std::io::empty().read(&mut [0u8; 0]);
}

/// Whether Plume can make pictures now (an image provider is connected in its settings, read
/// fresh each time so connecting one in the open window counts at the next tools/list).
#[cfg(not(target_arch = "wasm32"))]
fn images_ready() -> bool {
    crate::ai::AiSettings::load().images_on()
}

/// The command another agent app runs to reach Plume.
pub fn server_command(agent: &str) -> (String, Vec<String>) {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "plume".into());
    (exe, vec!["--mcp".into(), "--app".into(), DEFAULT_APP.into(), "--agent".into(), agent.into()])
}

/// The JSON block most MCP clients (Claude Desktop, Cursor...) accept in their config.
pub fn client_config_json() -> String {
    let (cmd, args) = server_command("mcp-client");
    serde_json::to_string_pretty(&json!({"mcpServers": {"plume": {"command": cmd, "args": args}}})).unwrap_or_default()
}

/// Register Plume's MCP server in Claude Code for every project (`claude mcp add --scope user`).
pub fn register_in_claude_code() -> Result<String, String> {
    let claude = crate::ai::find_claude().ok_or("Claude Code isn't installed on this computer")?;
    let (cmd, args) = server_command("claude-code");
    let out = crate::ai::no_window(&mut std::process::Command::new(claude))
        .args(["mcp", "add", "--scope", "user", "plume", "--"])
        .arg(&cmd)
        .args(&args)
        .output()
        .map_err(|e| format!("Couldn't run Claude Code: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        Ok("Plume is now available in Claude Code as the `plume` MCP server.".into())
    } else if text.contains("already exists") {
        Ok("Claude Code already has Plume's MCP server.".into())
    } else {
        Err(format!("Claude Code couldn't add it: {}", text.trim()))
    }
}

// ------------------------------------------------------------------ installing into agent apps

/// An agent app Plume's MCP server can be installed into.
pub struct AgentApp {
    pub id: &'static str,
    pub name: &'static str,
    /// The app seems to be on this computer.
    pub found: bool,
    /// Plume is already in its MCP settings.
    pub installed: bool,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file() || d.join(format!("{exe}.exe")).is_file() || d.join(format!("{exe}.cmd")).is_file())).unwrap_or(false)
}

/// The JSON settings file an app keeps its MCP servers in (`mcpServers`).
fn json_config(id: &str) -> Option<PathBuf> {
    let h = home()?;
    Some(match id {
        "cursor" => h.join(".cursor/mcp.json"),
        "windsurf" => h.join(".codeium/windsurf/mcp_config.json"),
        "claude_desktop" => {
            if cfg!(target_os = "macos") {
                h.join("Library/Application Support/Claude/claude_desktop_config.json")
            } else if cfg!(windows) {
                PathBuf::from(std::env::var_os("APPDATA")?).join("Claude/claude_desktop_config.json")
            } else {
                h.join(".config/Claude/claude_desktop_config.json")
            }
        }
        _ => return None,
    })
}

fn codex_config() -> Option<PathBuf> {
    Some(std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| home().map(|h| h.join(".codex")))?.join("config.toml"))
}

fn read_json_file(p: &std::path::Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// The agent apps Plume knows how to install into, with whether each is here and set up.
pub fn agent_apps() -> Vec<AgentApp> {
    let h = home();
    let claude_json = h.as_ref().and_then(|h| read_json_file(&h.join(".claude.json")));
    let codex = codex_config();
    let json_installed = |id: &str| json_config(id).and_then(|p| read_json_file(&p)).map(|v| v.pointer("/mcpServers/plume").is_some()).unwrap_or(false);
    let json_found = |id: &str| json_config(id).and_then(|p| p.parent().map(|d| d.is_dir())).unwrap_or(false);
    vec![
        AgentApp {
            id: "claude_code",
            name: "Claude Code",
            found: crate::ai::find_claude().is_some(),
            installed: claude_json.map(|v| v.pointer("/mcpServers/plume").is_some()).unwrap_or(false),
        },
        AgentApp {
            id: "codex",
            name: "Codex",
            found: on_path("codex") || codex.as_ref().and_then(|p| p.parent().map(|d| d.is_dir())).unwrap_or(false),
            installed: codex.and_then(|p| std::fs::read_to_string(p).ok()).map(|t| t.contains("[mcp_servers.plume]")).unwrap_or(false),
        },
        AgentApp { id: "cursor", name: "Cursor", found: json_found("cursor") || on_path("cursor"), installed: json_installed("cursor") },
        AgentApp { id: "windsurf", name: "Windsurf", found: json_found("windsurf") || on_path("windsurf"), installed: json_installed("windsurf") },
        AgentApp { id: "claude_desktop", name: "Claude Desktop", found: json_found("claude_desktop"), installed: json_installed("claude_desktop") },
    ]
}

/// Keep the file as it was before Plume first changed it, beside it.
fn back_up(p: &std::path::Path) -> Result<(), String> {
    let b = p.with_file_name(format!("{}.plume-backup", p.file_name().and_then(|n| n.to_str()).unwrap_or("config")));
    if p.is_file() && !b.exists() {
        std::fs::copy(p, &b).map_err(|e| format!("Couldn't back up {}: {e}", p.display()))?;
    }
    Ok(())
}

/// Add Plume's MCP server to one agent app's settings. Other servers and settings are kept, and
/// the file as it was is saved beside it the first time.
pub fn install_into(id: &str) -> Result<String, String> {
    match id {
        "claude_code" => register_in_claude_code(),
        "codex" => {
            let p = codex_config().ok_or("no home folder")?;
            let old = std::fs::read_to_string(&p).unwrap_or_default();
            if old.contains("[mcp_servers.plume]") {
                return Ok("Codex already has Plume's MCP server.".into());
            }
            let (cmd, args) = server_command("codex");
            // TOML basic strings take the same escapes as JSON strings.
            let q = |s: &str| serde_json::to_string(s).unwrap_or_default();
            let block = format!("\n[mcp_servers.plume]\ncommand = {}\nargs = [{}]\n", q(&cmd), args.iter().map(|a| q(a)).collect::<Vec<_>>().join(", "));
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            back_up(&p)?;
            std::fs::write(&p, format!("{}{block}", old.trim_end_matches('\n').to_string() + if old.is_empty() { "" } else { "\n" })).map_err(|e| format!("Couldn't write {}: {e}", p.display()))?;
            Ok("Plume is now in Codex's MCP servers.".into())
        }
        "cursor" | "windsurf" | "claude_desktop" => {
            let p = json_config(id).ok_or("no settings folder")?;
            let mut v = if p.is_file() {
                read_json_file(&p).ok_or_else(|| format!("{} isn't valid JSON, so it was left alone", p.display()))?
            } else {
                json!({})
            };
            if !v.is_object() {
                return Err(format!("{} isn't a JSON object, so it was left alone", p.display()));
            }
            let (cmd, args) = server_command(id);
            if !v.get("mcpServers").map(|m| m.is_object()).unwrap_or(false) {
                v["mcpServers"] = json!({});
            }
            v["mcpServers"]["plume"] = json!({"command": cmd, "args": args});
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            back_up(&p)?;
            std::fs::write(&p, serde_json::to_string_pretty(&v).unwrap_or_default()).map_err(|e| format!("Couldn't write {}: {e}", p.display()))?;
            Ok("Added. Restart the app to see Plume's tools.".into())
        }
        other => Err(format!("Plume doesn't know how to set up {other}")),
    }
}

#[cfg(test)]
mod install_tests {
    use super::*;

    /// Run alone: `cargo test install_keeps_other_settings -- --ignored` (it points HOME at a scratch folder).
    #[test]
    #[ignore]
    fn install_keeps_other_settings() {
        let home = std::env::temp_dir().join("plume-install-test-scratch");
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join("plume-install-test-scratch"));
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".cursor/mcp.json"), r#"{"mcpServers":{"other":{"command":"x"}},"keep":1}"#).unwrap();
        std::fs::write(home.join(".codex/config.toml"), "model = \"gpt-5\"\n").unwrap();
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::remove_var("CODEX_HOME");
        }
        install_into("cursor").unwrap();
        let v = read_json_file(&home.join(".cursor/mcp.json")).unwrap();
        assert!(v.pointer("/mcpServers/other").is_some() && v.pointer("/mcpServers/plume/args").is_some() && v["keep"] == 1);
        assert!(home.join(".cursor/mcp.json.plume-backup").is_file());
        install_into("codex").unwrap();
        let t = std::fs::read_to_string(home.join(".codex/config.toml")).unwrap();
        assert!(t.starts_with("model = \"gpt-5\"\n") && t.contains("[mcp_servers.plume]"), "{t}");
        assert!(install_into("codex").unwrap().contains("already"));
        let apps = agent_apps();
        assert!(apps.iter().filter(|a| a.id == "cursor" || a.id == "codex").all(|a| a.installed));
        print!("{t}");
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join("plume-install-test-scratch"));
    }
}

#[cfg(test)]
mod route_tests {
    use super::ServerOptions;

    #[test]
    fn route_is_read_from_the_arguments() {
        let args: Vec<String> = ["--mcp", "--agent", "main", "--route", "1234"].iter().map(|s| s.to_string()).collect();
        let o = ServerOptions::parse(&args);
        assert_eq!(o.agent.as_deref(), Some("main"));
        assert_eq!(o.route, Some(1234));
        assert_eq!(ServerOptions::parse(&["--route=7".to_string()]).route, Some(7));
        assert_eq!(ServerOptions::parse(&[]).route, None);
    }
}
