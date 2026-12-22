//! The desktop app as the browser client's back end (see `client` for the other side and `wire`
//! for the addresses). It rides on the mirror's server: same port, same key.
//!
//! - the client itself: one page, its script and the program (this same Plume built for the
//!   browser by `build-web.sh` and kept inside the desktop program);
//! - the feed: the open document, sent again whenever it changes;
//! - the client's changes, made to the open document as an agent's are: the desktop app keeps
//!   the document and its history, and the feed carries the result back;
//! - what surrounds the document, as a second kind of feed message: the tabs, the open tab's
//!   chat, the settings (never the keys), the last thing the person was told;
//! - what the client asks to be done about those (`run_command` lists it): the desktop app does
//!   it, as if it had been done in its own window;
//! - the folders of this computer's disk, for the client's file dialog;
//! - font files, icon fonts and pictures, read by the desktop app as it reads them for itself.

use crate::app::App;
use crate::mirror::{respond, Request, Shared};
use crate::wire::{pct_decode, pct_encode, FONT_INDEX, FONT_KEY, FONT_SLANT, FONT_WEIGHT};
use eframe::egui;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("client.html");
/// The client's script and program (gzip), when `build-web.sh` had made them before this
/// Plume was built (`build.rs` says so).
#[cfg(web_client)]
const SCRIPT: Option<&[u8]> = Some(include_bytes!(env!("PLUME_WEB_JS")));
#[cfg(web_client)]
const PROGRAM_GZ: Option<&[u8]> = Some(include_bytes!(env!("PLUME_WEB_WASM_GZ")));
#[cfg(not(web_client))]
const SCRIPT: Option<&[u8]> = None;
#[cfg(not(web_client))]
const PROGRAM_GZ: Option<&[u8]> = None;

/// A document that keeps changing (a drag, an agent writing) is sent at most this often.
const FEED_GAP: Duration = Duration::from_millis(40);
/// The same for what surrounds it (an answer streaming into the chat).
const DESK_GAP: Duration = Duration::from_millis(60);
/// What this computer has to design with (keys, Claude Code) and its skills are looked up
/// again this often while a client listens.
const HAS_FRESH: Duration = Duration::from_secs(2);
/// A quiet feed says so this often, which is also how a client that left is noticed.
const FEED_BEAT: Duration = Duration::from_secs(5);
/// While a client listens, the window is asked to run this often even when it is hidden or
/// minimized (where it otherwise sleeps), so agents and edits keep reaching the browser.
const AWAKE_GAP: Duration = Duration::from_millis(100);
const MAX_PICTURE: u64 = 64 * 1024 * 1024;

/// This Plume carries the browser client.
pub fn has_client() -> bool {
    SCRIPT.is_some() && PROGRAM_GZ.is_some()
}

const NO_CLIENT: &[u8] = b"This Plume was built without its browser client. Run ./build-web.sh, then build Plume again.";

pub(crate) fn page(out: &mut impl Write) -> std::io::Result<()> {
    if !has_client() {
        return respond(out, "503 Service Unavailable", "text/plain; charset=utf-8", "", NO_CLIENT);
    }
    respond(out, "200 OK", "text/html; charset=utf-8", "Referrer-Policy: no-referrer\r\n", PAGE.as_bytes())
}

pub(crate) fn script(out: &mut impl Write) -> std::io::Result<()> {
    match SCRIPT {
        Some(js) => respond(out, "200 OK", "text/javascript; charset=utf-8", "", js),
        None => respond(out, "503 Service Unavailable", "text/plain; charset=utf-8", "", NO_CLIENT),
    }
}

pub(crate) fn program(out: &mut impl Write) -> std::io::Result<()> {
    match PROGRAM_GZ {
        Some(gz) => respond(out, "200 OK", "application/wasm", "Content-Encoding: gzip\r\n", gz),
        None => respond(out, "503 Service Unavailable", "text/plain; charset=utf-8", "", NO_CLIENT),
    }
}

/// The document feed: server-sent events, one `data:` line per document, until the client goes.
/// Always ends in an error so the connection is closed (the stream has no length).
pub(crate) fn feed(out: &mut impl Write, s: &Arc<Shared>) -> std::io::Result<()> {
    out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nX-Accel-Buffering: no\r\nConnection: close\r\n\r\n")?;
    out.flush()?;
    s.lock().feed_clients += 1;
    let stream = (|| -> std::io::Result<()> {
        let (mut sent, mut sent_desk) = (0u64, 0u64);
        let mut beat = Instant::now();
        loop {
            // The interface thread makes the messages (see `publish_to_clients`): keep it running.
            s.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden);
            let st = s.lock();
            let nothing = |st: &crate::mirror::State| (st.feed.is_none() || st.feed_seq == sent) && (st.desk.is_none() || st.desk_seq == sent_desk);
            let (st, _) = s.changed.wait_timeout_while(st, AWAKE_GAP, |st| !s.stopped() && nothing(st)).unwrap_or_else(|e| e.into_inner());
            if s.stopped() {
                return Err(std::io::ErrorKind::ConnectionAborted.into());
            }
            let message = st.feed.clone().filter(|_| st.feed_seq != sent).map(|m| (m, st.feed_seq));
            let desk = st.desk.clone().filter(|_| st.desk_seq != sent_desk).map(|m| (m, st.desk_seq));
            drop(st);
            if let Some((message, seq)) = &message {
                sent = *seq;
                out.write_all(b"data: ")?;
                out.write_all(message.as_bytes())?;
                out.write_all(b"\n\n")?;
            }
            if let Some((desk, seq)) = &desk {
                // A named event: the client tells it from a document by the name.
                sent_desk = *seq;
                out.write_all(b"event: desk\ndata: ")?;
                out.write_all(desk.as_bytes())?;
                out.write_all(b"\n\n")?;
            }
            if message.is_some() || desk.is_some() {
                out.flush()?;
                beat = Instant::now();
            } else if beat.elapsed() >= FEED_BEAT {
                out.write_all(b": still here\n\n")?;
                out.flush()?;
                beat = Instant::now();
            }
        }
    })();
    let mut st = s.lock();
    st.feed_clients -= 1;
    if st.feed_clients == 0 {
        // Nobody is listening: the next client gets a freshly made message.
        st.feed = None;
        st.feed_sig = None;
        st.desk = None;
        st.desk_sig = None;
    }
    stream.and(Err(std::io::ErrorKind::ConnectionAborted.into()))
}

/// One request of a browser client: changes to the document it is showing, or something for
/// the desktop app to do (`cmd`: a step of the history, a tab to open, a message for the chat).
pub(crate) struct Edit {
    pub client: String,
    /// The client numbers its requests; the feed says which is the last one made.
    pub seq: u64,
    /// The tab the client was showing: a change meant for another design is dropped.
    pub tab: String,
    /// The first change of something new to undo (a drag's later changes join it).
    pub step: bool,
    pub ops: Vec<serde_json::Value>,
    pub cmd: Option<String>,
    /// The whole request: a command reads what it needs from it.
    pub body: serde_json::Value,
}

fn parse_edit(body: &[u8]) -> Option<Edit> {
    let v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let client = v.get("client")?.as_str().filter(|c| !c.is_empty() && c.len() <= 64)?.to_string();
    Some(Edit {
        client,
        seq: v.get("seq")?.as_u64()?,
        tab: v.get("tab")?.as_str()?.to_string(),
        step: v.get("step").and_then(|s| s.as_bool()).unwrap_or(false),
        ops: v.get("ops").and_then(|o| o.as_array()).cloned().unwrap_or_default(),
        cmd: v.get("cmd").and_then(|c| c.as_str()).map(String::from),
        body: v,
    })
}

/// Take a client's changes in; the interface thread makes them on its next frame.
pub(crate) fn edit(req: &Request, out: &mut impl Write, s: &Arc<Shared>) -> std::io::Result<()> {
    let Some(e) = parse_edit(&req.body) else {
        return respond(out, "400 Bad Request", "text/plain; charset=utf-8", "", b"Not a change this Plume understands");
    };
    s.lock().edits.push(e);
    s.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden);
    s.ctx.request_repaint();
    respond(out, "204 No Content", "text/plain", "", b"")
}

/// Told to every client so it can tell this run of the desktop app from the one before.
fn epoch() -> &'static str {
    static E: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    E.get_or_init(|| crate::mcp::random_hex(1))
}

pub(crate) fn font(req: &Request, out: &mut impl Write) -> std::io::Result<()> {
    let family = pct_decode(req.arg("family").unwrap_or(""));
    let weight = req.arg("weight").and_then(|w| w.parse::<u32>().ok()).unwrap_or(400);
    match crate::fonts::face_file(&family, weight, req.arg("italic") == Some("1")) {
        Ok(Some(f)) => {
            let head = format!("{FONT_KEY}: {}\r\n{FONT_INDEX}: {}\r\n{FONT_WEIGHT}: {}\r\n{FONT_SLANT}: {}\r\n", pct_encode(&f.key), f.index, f.weight, f.fake_italic as u8);
            respond(out, "200 OK", "font/sfnt", &head, &f.bytes)
        }
        Ok(None) => respond(out, "404 Not Found", "text/plain; charset=utf-8", "", b"No font by that name"),
        Err(e) => respond(out, "502 Bad Gateway", "text/plain; charset=utf-8", "", e.as_bytes()),
    }
}

/// One of the three weights of the interface font, when this computer has it; a client told
/// there is none uses the built-in font, as the desktop app does.
pub(crate) fn interface_font(req: &Request, out: &mut impl Write) -> std::io::Result<()> {
    match req.arg("weight").and_then(|w| w.parse().ok()).and_then(crate::theme::ui_font_file) {
        Some(bytes) => respond(out, "200 OK", "font/sfnt", "", &bytes),
        None => respond(out, "404 Not Found", "text/plain; charset=utf-8", "", b"No interface font of that weight here"),
    }
}

pub(crate) fn icon_font(req: &Request, out: &mut impl Write) -> std::io::Result<()> {
    match crate::icons::font_file(&pct_decode(req.arg("family").unwrap_or(""))) {
        Some(bytes) => respond(out, "200 OK", "font/sfnt", "", &bytes),
        None => respond(out, "404 Not Found", "text/plain; charset=utf-8", "", b"No icon font by that name"),
    }
}

/// A picture a fill points at, found the way the canvas finds it: beside the design file, or at
/// its own full path. Only files that start like a PNG or a JPEG are sent.
pub(crate) fn image(req: &Request, out: &mut impl Write, s: &Arc<Shared>) -> std::io::Result<()> {
    let url = pct_decode(req.arg("url").unwrap_or(""));
    let dir = s.lock().feed_dir.clone();
    match read_picture(&url, dir.as_deref()) {
        Some(bytes) => respond(out, "200 OK", "application/octet-stream", "", &bytes),
        None => respond(out, "404 Not Found", "text/plain; charset=utf-8", "", b"No such picture"),
    }
}

fn read_picture(url: &str, dir: Option<&std::path::Path>) -> Option<Vec<u8>> {
    if url.is_empty() || url.starts_with("http:") || url.starts_with("https:") || url.starts_with("data:") {
        return None;
    }
    let p = std::path::PathBuf::from(url.strip_prefix("file://").unwrap_or(url));
    let p = if p.is_absolute() { p } else { dir?.join(p) };
    if std::fs::metadata(&p).ok()?.len() > MAX_PICTURE {
        return None;
    }
    let bytes = std::fs::read(&p).ok()?;
    (bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xff, 0xd8, 0xff])).then_some(bytes)
}

/// A folder of this computer for the client's file dialog: its sub-folders and the files
/// ending in one of `exts`, as the desktop's own dialog lists them. With no folder named, the
/// one that dialog would start in: the open design's, or where Plume was started.
pub(crate) fn folder(req: &Request, out: &mut impl Write, s: &Arc<Shared>) -> std::io::Result<()> {
    let dir = pct_decode(req.arg("dir").unwrap_or(""));
    let exts = pct_decode(req.arg("exts").unwrap_or(""));
    let exts: Vec<&str> = exts.split(',').filter(|e| !e.is_empty()).collect();
    let dir = if dir.trim().is_empty() {
        let design = s.lock().feed_dir.clone();
        design.or_else(|| std::env::current_dir().ok()).or_else(|| std::env::var("HOME").ok().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."))
    } else {
        PathBuf::from(dir)
    };
    respond(out, "200 OK", "application/json; charset=utf-8", "", list_folder(&dir, &exts).json().to_string().as_bytes())
}

fn list_folder(dir: &Path, exts: &[&str]) -> crate::client::Folder {
    let there = dir.is_dir();
    let entries = if there { crate::files::list_dir(dir, exts).into_iter().map(|(name, is_dir)| (dir.join(&name).display().to_string(), name, is_dir)).map(|(path, name, is_dir)| (name, is_dir, path)).collect() } else { vec![] };
    crate::client::Folder {
        dir: dir.display().to_string(),
        parent: dir.parent().filter(|p| !p.as_os_str().is_empty()).map(|p| p.display().to_string()),
        entries,
        error: (!there).then(|| "No such folder".to_string()),
    }
}

/// Where Claude Code is on this computer and which skills there are: read from the disk, so
/// looked up at most every `HAS_FRESH` while a client listens.
fn slow_facts() -> (Option<String>, Value) {
    static FACTS: std::sync::Mutex<Option<(Instant, Option<String>, Value)>> = std::sync::Mutex::new(None);
    let mut f = FACTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, claude, skills)) = f.as_ref() {
        if at.elapsed() < HAS_FRESH {
            return (claude.clone(), skills.clone());
        }
    }
    let claude = crate::ai::find_claude().map(|p| p.display().to_string());
    let skills: Vec<Value> = crate::skills::all().iter().map(|s| json!({"name": s.name, "description": s.description})).collect();
    *f = Some((Instant::now(), claude.clone(), json!(skills)));
    (claude, json!(skills))
}

/// The newest number for a client in a list of acknowledgements (the newest few clients are kept:
/// pages that were closed leave theirs behind).
fn acknowledge(acks: &mut Vec<(String, u64)>, client: &str, seq: u64) {
    match acks.iter_mut().find(|(c, _)| c == client) {
        Some(a) => a.1 = a.1.max(seq),
        None => acks.push((client.to_string(), seq)),
    }
    let extra = acks.len().saturating_sub(32);
    acks.drain(..extra);
}

impl App {
    /// Once a frame, before anything else touches the document: make what the browser clients
    /// asked for. Their changes go into the history like anybody's, a drag as one step.
    pub fn apply_client_edits(&mut self, ctx: &egui::Context) {
        let Some(server) = &self.mirror.server else { return };
        let shared = server.shared.clone();
        let edits = std::mem::take(&mut shared.lock().edits);
        if edits.is_empty() {
            return;
        }
        let now = Self::now(ctx);
        for e in &edits {
            // The client was showing the tab that is open now (an earlier request of the same
            // batch may have opened another): what it says about "this design" is about it.
            let here = e.tab == self.tabs.slots.get(self.tabs.active).map(|s| s.id).unwrap_or(0).to_string();
            match e.cmd.as_deref() {
                Some(cmd) => self.run_command(ctx, cmd, &e.body, here),
                None if !here || e.ops.is_empty() => {}
                None => {
                    if e.step {
                        self.checkpoint("", now);
                    } else {
                        self.touch();
                    }
                    crate::sync::apply(&mut self.doc.json, &e.ops);
                }
            }
        }
        let mut st = shared.lock();
        for e in edits {
            acknowledge(&mut st.acks, &e.client, e.seq);
            if e.cmd.as_deref() == Some("settings") {
                acknowledge(&mut st.choice_acks, &e.client, e.seq);
            }
        }
    }

    /// Do what a browser client asked for, as if it had been done in this window:
    ///
    /// - `undo`, `redo`: a step of the open design's history;
    /// - `tab.new`, `tab.open {id}`, `tab.close {id}`, `tab.reopen`;
    /// - `open {path | dir, name}`, `open.sample`, `recent.clear`;
    /// - `save`, `save_as {dir, name}`;
    /// - `export.text {dir, name, ext, text}` (SVG or HTML the client wrote),
    ///   `export.picture {dir, name, kind, ids, scale}` (PNG or JPEG, drawn here);
    /// - `chat.send {text, skills, files, ids}`, `chat.stop`, `chat.new`, `chat.open {id}`,
    ///   `chat.delete {id}`;
    /// - `settings {set}`: the choices `AiSettings::apply_choices` reads.
    ///
    /// `here` says the client was showing the tab that is open now. What is about one design
    /// (its history, its file, its chat) is dropped otherwise, as the client's changes are.
    fn run_command(&mut self, ctx: &egui::Context, cmd: &str, a: &Value, here: bool) {
        let text = |k: &str| a.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let list = |k: &str| -> Vec<String> { a.get(k).and_then(|v| v.as_array()).map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default() };
        // A file by its whole path, or by its folder and name as the client's dialog has them.
        let file = || -> Option<PathBuf> {
            let (path, dir, name) = (text("path"), text("dir"), text("name"));
            if !path.is_empty() {
                Some(PathBuf::from(path))
            } else if !name.is_empty() {
                Some(PathBuf::from(dir).join(name))
            } else {
                None
            }
        };
        let tab_at = |app: &App| app.tabs.slots.iter().position(|s| s.id.to_string() == text("id"));
        let known = |app: &App, ids: Vec<String>| -> Vec<String> { ids.into_iter().filter(|i| app.doc.node_by_id(i).is_some() || app.rnode_path(i).is_some()).collect() };
        match cmd {
            "undo" if here => self.undo(),
            "redo" if here => self.redo(),
            "tab.new" => crate::files::new_document(self),
            "tab.open" => {
                if let Some(i) = tab_at(self) {
                    self.switch_tab(ctx, i);
                }
            }
            "tab.close" => {
                if let Some(i) = tab_at(self) {
                    self.close_tab(ctx, i);
                }
            }
            "tab.reopen" => self.reopen_closed_tab(ctx),
            "open" => {
                if let Some(p) = file() {
                    crate::files::open_path(self, ctx, &p);
                }
            }
            "open.sample" => {
                if let Ok(d) = crate::doc::Document::from_str(crate::sample::WELCOME) {
                    self.open_in_tab(ctx, d);
                }
            }
            "recent.clear" => crate::files::clear_recent(self),
            "save" if here => {
                if let Some(p) = self.doc.path.clone() {
                    crate::files::save_to(self, ctx, &p);
                }
            }
            "save_as" if here => {
                if let Some(p) = file() {
                    crate::files::save_to(self, ctx, &p);
                }
            }
            "export.text" if here => {
                if let Some(p) = file() {
                    let p = if p.extension().is_none() { p.with_extension(text("ext")) } else { p };
                    match std::fs::write(&p, text("text")) {
                        Ok(()) => self.notify(ctx, format!("Exported {}", p.display())),
                        Err(e) => self.notify(ctx, format!("Could not write {}: {e}", p.display())),
                    }
                }
            }
            "export.picture" if here => {
                if let Some(p) = file() {
                    // What the client had selected (nothing: the whole canvas), at its scale.
                    self.selection = known(self, list("ids"));
                    self.shot_scale = a.get("scale").and_then(|s| s.as_f64()).unwrap_or(0.0) as f32;
                    let kind = if text("kind") == "jpeg" { crate::app::ExportKind::Jpeg } else { crate::app::ExportKind::Png };
                    if let Err(e) = crate::files::export_to(self, ctx, kind, &p) {
                        self.notify(ctx, e);
                    }
                }
            }
            "chat.send" if here && !self.ai.running() => {
                // The agent works on what the sender had selected, as when an outside agent
                // hands Plume's agent a request with its layers (send_prompt).
                self.selection = known(self, list("ids"));
                let mut files = vec![];
                for f in list("files") {
                    match crate::ai::Attachment::load(Path::new(&f)) {
                        Ok(a) => files.push(a),
                        Err(e) => self.notify(ctx, e),
                    }
                }
                // The message goes with the client's skills and files, not with the ones waiting
                // in this window's own message box, which stay there.
                let mine = (std::mem::replace(&mut self.ai.skills, list("skills")), std::mem::replace(&mut self.ai.attachments, files));
                self.send_chat(ctx, text("text"));
                (self.ai.skills, self.ai.attachments) = mine;
            }
            "chat.stop" if here => self.ai.stop(),
            "chat.new" if here => self.ai.new_chat(),
            "chat.open" if here => {
                if let Ok(id) = text("id").parse() {
                    self.ai.open_chat(id);
                }
            }
            "chat.delete" if here => {
                if let Ok(id) = text("id").parse() {
                    self.ai.delete_chat(id);
                }
            }
            "settings" => {
                let Some(set) = a.get("set") else { return };
                let s = &self.ai.settings;
                let provider = |s: &crate::ai::AiSettings| (s.claude_via, s.anthropic_key.clone(), s.openai_key.clone(), s.google_key.clone());
                let before = provider(s);
                self.ai.settings.apply_choices(set);
                if let Err(e) = self.ai.settings.save() {
                    self.notify(ctx, format!("Couldn't save the settings: {e}"));
                }
                if provider(&self.ai.settings) != before {
                    // A Claude conversation can't move between Claude Code and the API.
                    self.ai.history.clear();
                    self.ai.session = None;
                }
            }
            _ => {}
        }
    }

    /// Once a frame while a browser client listens: when what surrounds the document changed
    /// since the last message about it, make the next one.
    fn publish_desk(&mut self, shared: &Arc<Shared>) {
        use std::hash::{Hash, Hasher};
        // What the person is being told (the toast), numbered so a client says each one once.
        let (notice, choice_acks) = {
            let mut st = shared.lock();
            if let Some((said, _)) = &self.toast {
                if !st.notice_showing || st.notice.1 != *said {
                    st.notice = (st.notice.0 + 1, said.clone());
                }
            }
            st.notice_showing = self.toast.is_some();
            (st.notice.clone(), st.choice_acks.clone())
        };
        let tabs: Vec<Value> = self
            .tab_rows()
            .into_iter()
            .enumerate()
            .map(|(i, (label, modified, path))| json!({"id": self.tabs.slots[i].id.to_string(), "label": label, "modified": modified, "working": self.tab_working(i), "path": path.map(|p| p.display().to_string())}))
            .collect();
        let (claude, skills) = slow_facts();
        let mut has = self.ai.settings.has_keys();
        has.claude = claude;
        let acks: serde_json::Map<String, Value> = choice_acks.into_iter().map(|(c, n)| (c, json!(n))).collect();
        let mut message = json!({
            "epoch": epoch(),
            "choices_acks": acks,
            "tabs": tabs,
            "active": self.tabs.slots.get(self.tabs.active).map(|s| s.id).unwrap_or(0).to_string(),
            "reopen": self.can_reopen_tab(),
            "recent": self.recent.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
            "file": self.doc.file_name(),
            "path": self.doc.path.as_ref().map(|p| p.display().to_string()),
            "notice": [notice.0, notice.1],
            "settings": self.ai.settings.choices(),
            "has": has.json(),
            "claude_models": self.ai.claude_models.json(),
            "skills": skills,
        });
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (message.to_string(), self.ai.chat_stamp()).hash(&mut h);
        let sig = h.finish();
        {
            let st = shared.lock();
            if st.desk_sig == Some(sig) {
                return;
            }
            if st.desk.is_some() && st.desk_at.elapsed() < DESK_GAP {
                shared.ctx.request_repaint_after(DESK_GAP);
                return;
            }
        }
        message["chat"] = self.ai.chat_wire();
        let mut st = shared.lock();
        st.desk = Some(Arc::new(message.to_string()));
        st.desk_seq += 1;
        st.desk_sig = Some(sig);
        st.desk_at = Instant::now();
        drop(st);
        shared.changed.notify_all();
    }

    /// Once a frame: when a browser client is listening and the document on screen (or how it
    /// is shown) has changed since the last message, make the next one.
    pub fn publish_to_clients(&mut self) {
        use std::hash::{Hash, Hasher};
        let Some(server) = &self.mirror.server else { return };
        let shared = server.shared.clone();
        if shared.lock().feed_clients == 0 {
            return;
        }
        self.publish_desk(&shared);
        let tab = self.tabs.slots.get(self.tabs.active).map(|s| s.id).unwrap_or(0);
        let mut themes: Vec<(String, String)> = self.theme_sel.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        themes.sort();
        let (undo, redo) = (!self.undo.is_empty(), !self.redo.is_empty());
        let acks = shared.lock().acks.clone();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (tab, self.revision, self.dark, &themes, &acks, undo, redo).hash(&mut h);
        let sig = h.finish();
        {
            let st = shared.lock();
            if st.feed_sig == Some(sig) {
                return;
            }
            if st.feed.is_some() && st.feed_at.elapsed() < FEED_GAP {
                // Too soon after the last one: this frame's changes go with the next.
                shared.ctx.request_repaint_after(FEED_GAP);
                return;
            }
        }
        let update = crate::client::Update {
            epoch: epoch().to_string(),
            tab: tab.to_string(),
            name: self.active_label(),
            dark: self.dark,
            themes,
            acks,
            undo,
            redo,
            // Lent for the writing, not copied.
            doc: std::mem::take(&mut self.doc.json),
        };
        let message = crate::client::update_json(&update);
        self.doc.json = update.doc;
        let mut st = shared.lock();
        st.feed = Some(Arc::new(message));
        st.feed_seq += 1;
        st.feed_sig = Some(sig);
        st.feed_at = Instant::now();
        st.feed_dir = self.doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
        drop(st);
        shared.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Document;
    use serde_json::json;

    /// A desktop app with its server on and a client listening, and a browser client app.
    fn pair(design: serde_json::Value) -> (App, App, egui::Context) {
        let ctx = egui::Context::default();
        let mut desk = App::for_test(Document::from_str(&design.to_string()).unwrap());
        desk.mirror.apply(&ctx, true, true, 0, "secret");
        desk.mirror.server.as_ref().unwrap().shared.lock().feed_clients = 1;
        desk.tabs_for_test();
        let mut web = App::for_test(Document::empty());
        web.client = Some(crate::client::Client::for_test());
        web.ai.asks = Some(Vec::new());
        (desk, web, ctx)
    }

    /// One round: what the client has to say reaches the desktop app, which makes it and
    /// answers with its document.
    fn round(desk: &mut App, web: &mut App, ctx: &egui::Context) {
        web_flush(web, ctx);
        for body in web.client.as_mut().unwrap().sent_for_test() {
            let e = parse_edit(body.to_string().as_bytes()).unwrap();
            desk.mirror.server.as_ref().unwrap().shared.lock().edits.push(e);
        }
        desk.apply_client_edits(ctx);
        let shared = desk.mirror.server.as_ref().unwrap().shared.clone();
        {
            let mut st = shared.lock();
            (st.feed_sig, st.feed, st.desk_sig, st.desk) = (None, None, None, None);
        }
        desk.publish_to_clients();
        let message = shared.lock().feed.clone().unwrap();
        let around = shared.lock().desk.clone().unwrap();
        // One line each, as a server-sent event's `data:` field needs.
        assert!(!around.contains('\n'));
        let c = web.client.as_mut().unwrap();
        c.receive_for_test(&message);
        c.receive_desk_for_test(&around);
        web.pump_client(ctx);
    }

    fn web_flush(web: &mut App, ctx: &egui::Context) {
        web.client.as_mut().unwrap().rewind_for_test();
        web.flush_client(ctx);
    }

    #[test]
    fn a_client_and_the_desktop_app_edit_the_same_design() {
        let (mut desk, mut web, ctx) = pair(json!({"version": "2.22", "children": [{"type": "rectangle", "id": "r", "x": 0, "y": 0, "width": 10, "height": 10}]}));
        round(&mut desk, &mut web, &ctx);
        assert_eq!(web.doc.children().len(), 1);
        // The client moves the rectangle, as one step with two changes; meanwhile an agent
        // adds a layer on the desktop.
        web.checkpoint("", 0.0);
        web.doc.children_mut()[0]["x"] = json!(40);
        web_flush(&mut web, &ctx);
        web.touch();
        web.doc.children_mut()[0]["x"] = json!(60);
        desk.checkpoint("", 0.0);
        desk.doc.children_mut().push(json!({"type": "ellipse", "id": "agent", "x": 5, "y": 5, "width": 4, "height": 4}));
        let pending = std::mem::take(&mut web.client.as_mut().unwrap().outbox);
        for body in pending {
            desk.mirror.server.as_ref().unwrap().shared.lock().edits.push(parse_edit(body.to_string().as_bytes()).unwrap());
        }
        round(&mut desk, &mut web, &ctx);
        round(&mut desk, &mut web, &ctx);
        for app in [&desk, &web] {
            assert_eq!(app.doc.children()[0]["x"], 60);
            assert_eq!(app.doc.children()[1]["id"], "agent");
        }
        // The client's move is one step of the desktop's history, on top of the agent's.
        assert_eq!(desk.undo.len(), 2);
        assert!(web.can_undo() && !web.can_redo());
        web.undo();
        round(&mut desk, &mut web, &ctx);
        for app in [&desk, &web] {
            assert_eq!(app.doc.children()[0]["x"], 0);
            assert_eq!(app.doc.children().len(), 2);
        }
        assert!(web.can_redo());
        // A change meant for a tab the desktop no longer shows is dropped.
        let e = parse_edit(br#"{"client": "x", "seq": 1, "tab": "999", "ops": [{"op": "del", "id": "r"}]}"#).unwrap();
        desk.mirror.server.as_ref().unwrap().shared.lock().edits.push(e);
        desk.apply_client_edits(&ctx);
        assert_eq!(desk.doc.children().len(), 2);
        assert!(parse_edit(b"{}").is_none() && parse_edit(b"nonsense").is_none());
        desk.mirror.stop();
    }

    #[test]
    fn a_client_works_the_desktops_tabs() {
        let (mut desk, mut web, ctx) = pair(json!({"version": "2.22", "children": [{"type": "rectangle", "id": "r", "x": 0, "y": 0, "width": 10, "height": 10}]}));
        round(&mut desk, &mut web, &ctx);
        assert_eq!(web.tab_rows().len(), 1);
        assert_eq!(web.active_label(), "Untitled");
        // A new tab asked for from the browser is made by the desktop app, and its design comes.
        crate::files::new_document(&mut web);
        assert_eq!(desk.tabs.slots.len(), 1);
        round(&mut desk, &mut web, &ctx);
        assert_eq!((desk.tabs.slots.len(), desk.tabs.active), (2, 1));
        assert_eq!((web.tab_rows().len(), web.active_tab()), (2, 1));
        assert!(web.doc.node_by_id("r").is_none() && !web.doc.children().is_empty() && web.fit_pending);
        // The desktop's side of the second tab is edited: the strip in the browser says so.
        desk.checkpoint("", 0.0);
        round(&mut desk, &mut web, &ctx);
        assert!(web.tab_rows()[1].1 && !web.tab_rows()[0].1);
        // Back to the first tab, from the browser.
        web.switch_tab(&ctx, 0);
        round(&mut desk, &mut web, &ctx);
        assert_eq!((desk.tabs.active, web.active_tab()), (0, 0));
        assert!(web.doc.node_by_id("r").is_some());
        web.checkpoint("", 0.0);
        web.doc.children_mut()[0]["x"] = json!(40);
        round(&mut desk, &mut web, &ctx);
        assert_eq!(desk.doc.node_by_id("r").unwrap()["x"], 40);
        // A change made here for the first tab, sent after the desktop app moved to the second,
        // is dropped; one that isn't about a design (closing a tab) is still done.
        web.checkpoint("", 0.0);
        web.doc.children_mut()[0]["x"] = json!(70);
        desk.switch_tab(&ctx, 1);
        web.close_tab(&ctx, 0);
        round(&mut desk, &mut web, &ctx);
        round(&mut desk, &mut web, &ctx);
        assert_eq!(desk.tabs.slots.len(), 1);
        assert_eq!(web.tab_rows().len(), 1);
        assert!(web.can_reopen_tab());
        web.reopen_closed_tab(&ctx);
        round(&mut desk, &mut web, &ctx);
        assert_eq!(web.tab_rows().len(), 2);
        assert_eq!(desk.doc.node_by_id("r").unwrap()["x"], 40);
        assert_eq!(web.doc.node_by_id("r").unwrap()["x"], 40);
        desk.mirror.stop();
    }

    #[test]
    fn a_client_shows_the_desktops_chat_and_asks_it_for_what_it_does() {
        use crate::ai::{ChatItem, Entry, ToolState};
        let (mut desk, mut web, ctx) = pair(json!({"version": "2.22", "children": []}));
        // An agent is at work on the desktop: its lines show in the browser as they stand.
        desk.ai.push(None, ChatItem::User("Make it blue".into()));
        desk.ai.items.push(Entry { who: Some("Designer 2".into()), key: Some("t1".into()), item: ChatItem::Tool { text: "Reading the canvas".into(), state: ToolState::Running } });
        desk.ai.running = 1;
        round(&mut desk, &mut web, &ctx);
        assert_eq!(web.ai.items.len(), 2);
        assert!(web.ai.running());
        assert!(matches!(&web.ai.items[1], Entry { who: Some(w), key: Some(k), item: ChatItem::Tool { state: ToolState::Running, .. } } if w == "Designer 2" && k == "t1"));
        assert_eq!(web.ai.current_title(), "Make it blue");
        // Stop, from the browser: nothing changes here until the desktop app has stopped it.
        web.ai.stop();
        assert!(web.ai.running() && !desk.ai.cancel.load(std::sync::atomic::Ordering::SeqCst));
        round(&mut desk, &mut web, &ctx);
        assert!(desk.ai.cancel.load(std::sync::atomic::Ordering::SeqCst));
        desk.ai.running = 0;
        // A new conversation, the old one from the list again, and deleting it.
        web.ai.new_chat();
        round(&mut desk, &mut web, &ctx);
        assert!(desk.ai.items.is_empty() && web.ai.items.is_empty());
        assert_eq!(web.ai.chats.len(), 1);
        assert_eq!(web.ai.chats[0].title, "Make it blue");
        let id = web.ai.chats[0].id;
        web.ai.open_chat(id);
        round(&mut desk, &mut web, &ctx);
        assert_eq!((desk.ai.items.len(), web.ai.items.len(), web.ai.chats.len()), (2, 2, 0));
        web.ai.delete_chat(id);
        round(&mut desk, &mut web, &ctx);
        assert!(desk.ai.no_chats() && web.ai.no_chats());
        // A message from the browser goes with the layers selected there and the skill picked
        // there; what waits in the desktop's own message box stays in it. (Sent only where no
        // key is to be found, so that no agent really starts.)
        desk.ai.settings.claude_via = crate::ai::ClaudeVia::ApiKey;
        desk.ai.settings.model = crate::ai::DEFAULT_CLAUDE.into();
        desk.ai.settings.anthropic_key.clear();
        if desk.ai.settings.not_ready().is_some() {
            desk.ai.skills = vec!["slides".into()];
            web.ai.skills = vec!["landing-page".into()];
            web.send_chat(&ctx, "  A pricing page  ".into());
            assert!(web.ai.items.is_empty() && web.ai.skills.is_empty());
            round(&mut desk, &mut web, &ctx);
            assert!(matches!(&web.ai.items[0].item, ChatItem::User(t) if t == "A pricing page\n/landing-page"), "{:?}", web.ai.items.len());
            assert!(matches!(&web.ai.items[1].item, ChatItem::Error(_)));
            assert_eq!(desk.ai.skills, vec!["slides".to_string()]);
        }
        desk.mirror.stop();
    }

    #[test]
    fn a_client_changes_the_desktops_settings_and_never_sees_its_keys() {
        let (mut desk, mut web, ctx) = pair(json!({"version": "2.22", "children": []}));
        desk.ai.settings.parallel = 1;
        desk.ai.settings.openai_key = "sk-desk".into();
        desk.ai.settings.google_key.clear();
        desk.ai.settings.theme = crate::ai::ThemeMode::Light;
        round(&mut desk, &mut web, &ctx);
        // It offers the models the desktop app was told of.
        desk.ai.claude_models.take_json(&json!([{"id": "claude-opus-9", "name": "Claude Opus 9"}]));
        round(&mut desk, &mut web, &ctx);
        assert_eq!(web.ai.claude_models.list, desk.ai.claude_models.list);
        assert_eq!(web.ai.claude_models.list[0].id, "claude-opus-9");
        // The client knows a key is there, not what it is.
        assert!(web.ai.settings.openai_key.is_empty() && web.ai.settings.openai_key().is_some());
        let around = desk.mirror.server.as_ref().unwrap().shared.lock().desk.clone().unwrap();
        assert!(!around.contains("sk-desk"));
        // Picked in the browser's chat: it shows there at once and reaches the desktop app.
        web.ai.settings.parallel = 3;
        web.ai.settings.theme = crate::ai::ThemeMode::Dark;
        web_flush(&mut web, &ctx);
        // A message made before the change got there doesn't put the old choice back.
        let shared = desk.mirror.server.as_ref().unwrap().shared.clone();
        web.client.as_mut().unwrap().receive_desk_for_test(&around);
        web.pump_client(&ctx);
        assert_eq!(web.ai.settings.parallel, 3);
        for body in web.client.as_mut().unwrap().sent_for_test() {
            shared.lock().edits.push(parse_edit(body.to_string().as_bytes()).unwrap());
        }
        round(&mut desk, &mut web, &ctx);
        assert_eq!((desk.ai.settings.parallel, web.ai.settings.parallel), (3, 3));
        assert!(desk.ai.settings.theme == crate::ai::ThemeMode::Dark);
        // Changed on the desktop: the browser follows.
        desk.ai.settings.parallel = 2;
        round(&mut desk, &mut web, &ctx);
        assert_eq!(web.ai.settings.parallel, 2);
        // A key typed in the browser's Settings goes to the desktop app once and isn't kept.
        if !web.ai.settings.desk.as_ref().unwrap().google {
            web.ai.settings.google_key = " AIza-new ".into();
            round(&mut desk, &mut web, &ctx);
            assert_eq!(desk.ai.settings.google_key, "AIza-new");
            assert!(web.ai.settings.google_key.is_empty() && web.ai.settings.google_key().is_some());
        }
        // What a client can't set: the web link's own settings.
        let e = parse_edit(br#"{"client": "x", "seq": 1, "tab": "0", "cmd": "settings", "set": {"mirror": false, "mirror_key": "mine", "onboarded": false, "model": "gpt-x"}}"#).unwrap();
        let (mirror, key) = (desk.ai.settings.mirror, desk.ai.settings.mirror_key.clone());
        shared.lock().edits.push(e);
        desk.apply_client_edits(&ctx);
        assert_eq!((desk.ai.settings.mirror, desk.ai.settings.mirror_key.clone(), desk.ai.settings.model.as_str()), (mirror, key, "gpt-x"));
        desk.mirror.stop();
    }

    #[test]
    fn a_folder_is_listed_as_the_desktops_dialog_lists_it() {
        let dir = std::env::temp_dir().join(format!("plume-folder-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("designs")).unwrap();
        std::fs::write(dir.join("a.pen"), "{}").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let f = list_folder(&dir, &[".pen", ".json"]);
        assert_eq!(f.entries, vec![("designs".to_string(), true, dir.join("designs").display().to_string()), ("a.pen".to_string(), false, dir.join("a.pen").display().to_string())]);
        assert_eq!(f.parent, dir.parent().map(|p| p.display().to_string()));
        assert_eq!(crate::client::Folder::from_json(&f.json()), Some(f));
        let missing = list_folder(&dir.join("nowhere"), &[".pen"]);
        assert!(missing.entries.is_empty() && missing.error.is_some());
        std::fs::remove_file(dir.join("a.pen")).unwrap();
        std::fs::remove_file(dir.join("notes.txt")).unwrap();
        std::fs::remove_dir(dir.join("designs")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn only_pictures_are_read_and_only_where_the_canvas_would_look() {
        let dir = std::env::temp_dir().join(format!("plume-backend-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = [b"\x89PNG\r\n\x1a\n".as_slice(), b"rest"].concat();
        std::fs::write(dir.join("a.png"), &png).unwrap();
        std::fs::write(dir.join("b.jpg"), [0xff, 0xd8, 0xff, 0xe0, 1, 2]).unwrap();
        std::fs::write(dir.join("notes.txt"), b"secret").unwrap();
        assert_eq!(read_picture("a.png", Some(&dir)), Some(png.clone()));
        assert_eq!(read_picture(&format!("file://{}", dir.join("a.png").display()), None), Some(png));
        assert!(read_picture("b.jpg", Some(&dir)).is_some());
        // Not a picture, not there, no folder to look in, not a file at all.
        assert_eq!(read_picture("notes.txt", Some(&dir)), None);
        assert_eq!(read_picture("missing.png", Some(&dir)), None);
        assert_eq!(read_picture("a.png", None), None);
        assert_eq!(read_picture("https://example.com/a.png", Some(&dir)), None);
        assert_eq!(read_picture("", Some(&dir)), None);
        for f in ["a.png", "b.jpg", "notes.txt"] {
            std::fs::remove_file(dir.join(f)).unwrap();
        }
        std::fs::remove_dir(&dir).unwrap();
    }
}
