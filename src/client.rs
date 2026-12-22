//! Plume in a browser, as a client of the Plume open on the desktop.
//!
//! The browser runs this same program (built for it by `build-web.sh`), so the canvas is drawn
//! there, by the same code and with the same fonts: moving around it, zooming and hovering
//! never wait for the network. What the two share is the document: the desktop app sends it
//! whenever it changes (see `wire` for the addresses, `backend` for the desktop's side), and the
//! client lays it out and draws it again. The camera and what is hovered stay each side's own.
//!
//! The client edits too. It works on its own copy and sends the desktop app what it changed
//! (`sync`), not the document; the desktop app makes the same changes to its copy, which is
//! the one that counts, and the feed brings the result back. Until then the client keeps its
//! own changes on top of whatever arrives, so nothing it did flickers away. The history is the
//! desktop's: undo and redo are asked of it.
//!
//! Everything else is the desktop's too, and only shown here: its tabs, the open tab's chat and
//! its agents, the settings, the files of its disk. The feed's second kind of message ("desk",
//! see `backend`) says how they stand; what the person does about them here is asked of the
//! desktop app as a command, in the same numbered requests as the changes, and shows once the
//! desktop app has done it. The settings alone change here first (a picked model shows at once)
//! and are held against the desktop's until it has taken the change.

use crate::app::App;
use crate::doc::Document;
use eframe::egui;
use crate::sync::Doc;
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};

/// One message of the feed: the document the desktop has in front, and how it shows it.
#[derive(Debug, PartialEq, Default)]
pub struct Update {
    /// This run of the desktop app: another one knows nothing of what was sent to the last.
    pub epoch: String,
    /// Which of the desktop's tabs this is. Another id means another design: the view starts over.
    pub tab: String,
    pub name: String,
    /// The desktop's interface theme, which the canvas colour follows.
    pub dark: bool,
    /// The document theme picked on each axis (`Mode` → `Dark`).
    pub themes: Vec<(String, String)>,
    /// For each client (`Client::id`), the number of its last request this document includes.
    pub acks: Vec<(String, u64)>,
    /// Whether the desktop's history has a step back, and a step forward.
    pub undo: bool,
    pub redo: bool,
    pub doc: Doc,
}

/// The feed's message for a document (the desktop's side writes it, the client reads it back).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))] // only the desktop app writes it
pub fn update_json(u: &Update) -> String {
    let themes: Map<String, Value> = u.themes.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
    let acks: Map<String, Value> = u.acks.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
    let mut text = json!({"epoch": u.epoch, "tab": u.tab, "name": u.name, "dark": u.dark, "themes": themes, "acks": acks, "undo": u.undo, "redo": u.redo}).to_string();
    // The document last and written straight from where it is: no second copy of it is made.
    text.pop();
    text.push_str(",\"doc\":");
    text.push_str(&serde_json::to_string(&u.doc).unwrap_or_else(|_| "{}".into()));
    text.push('}');
    text
}

pub fn parse_update(text: &str) -> Option<Update> {
    let Value::Object(mut v) = serde_json::from_str::<Value>(text).ok()? else { return None };
    let Some(Value::Object(doc)) = v.remove("doc") else { return None };
    let mut themes: Vec<(String, String)> = match v.remove("themes") {
        Some(Value::Object(t)) => t.into_iter().filter_map(|(k, v)| Some((k, v.as_str()?.to_string()))).collect(),
        _ => vec![],
    };
    themes.sort();
    let acks = match v.remove("acks") {
        Some(Value::Object(a)) => a.into_iter().filter_map(|(k, v)| Some((k, v.as_u64()?))).collect(),
        _ => vec![],
    };
    let flag = |k: &str| v.get(k).and_then(|d| d.as_bool()).unwrap_or(false);
    Some(Update {
        epoch: v.get("epoch").and_then(|n| n.as_str()).unwrap_or("").to_string(),
        tab: v.get("tab")?.as_str()?.to_string(),
        name: v.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(),
        dark: flag("dark"),
        themes,
        acks,
        undo: flag("undo"),
        redo: flag("redo"),
        doc,
    })
}

/// One of the desktop app's tabs, as its tab strip shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct TabRow {
    pub id: String,
    pub label: String,
    pub modified: bool,
    /// Its agents are working.
    pub working: bool,
    pub path: Option<String>,
}

/// What the feed has brought since the last frame, and how the last request fared.
#[derive(Default)]
struct Inbox {
    /// The newest message; an older one that was never drawn is simply skipped.
    latest: Option<String>,
    /// The newest message about what surrounds the document (tabs, chat, settings).
    desk: Option<String>,
    live: bool,
    /// A request is on its way to the desktop app: the next one waits, so they arrive in order.
    busy: bool,
    /// The last request didn't get there.
    failed: bool,
}

/// Changes are sent at most this often (seconds): a drag is a stream of small ones.
const SEND_GAP: f64 = 0.04;

/// The client's link to the desktop app.
pub struct Client {
    inbox: Arc<Mutex<Inbox>>,
    /// The tab on screen, the run of the desktop app it belongs to, and its name.
    tab: Option<String>,
    epoch: String,
    pub name: String,
    /// The desktop's history has a step back, and a step forward.
    pub can_undo: bool,
    pub can_redo: bool,
    /// This page's name for the desktop app, and the number of its last request.
    id: String,
    seq: u64,
    /// The newest request the feed hasn't shown as made yet.
    unacked: Option<u64>,
    /// The last document the desktop app sent.
    synced: Doc,
    /// The document the desktop app will have once it has made everything sent so far.
    shadow: Doc,
    /// `App::revision` when the document here was last the same as `shadow`: at any other
    /// revision there may be something to send.
    settled: Option<u64>,
    /// Something new to undo began since the last request.
    step: bool,
    /// What was asked of the desktop app and not sent yet, in order: `{"cmd": "undo"}`...
    want: std::collections::VecDeque<Value>,
    /// The request on its way is one of those (and not changes to the document, which are
    /// said again by themselves when they don't arrive).
    asking: bool,
    /// The desktop app's tabs, which of them is open, and whether a closed one can come back.
    pub tabs: Vec<TabRow>,
    pub active: usize,
    pub reopen: bool,
    /// The open design's file name ("Untitled.plm" before it has one) and where it is kept.
    pub file: String,
    pub path: Option<String>,
    /// The settings as the desktop app last sent them, and as it is known or was asked to
    /// have them: what differs from the second here is a change to send.
    desk_choices: Value,
    choices_seen: Option<Value>,
    /// The request carrying the last change to the settings: until the desktop app has made
    /// it, the settings it sends are older than the ones here.
    choices_until: Option<u64>,
    /// The last of the desktop app's notices shown here, and the run it was from.
    notice_seen: Option<(String, u64)>,
    /// The document themes the desktop last said it shows; the client follows when it changes
    /// them, and is free to look at another meanwhile.
    themes_seen: Option<Vec<(String, String)>>,
    sent_at: f64,
    /// What was sent, kept where a test can read it.
    #[cfg(not(target_arch = "wasm32"))]
    pub outbox: Vec<Value>,
    #[cfg(target_arch = "wasm32")]
    _feed: Option<web::Feed>,
}

impl Client {
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))] // only a browser makes one
    fn new(inbox: Arc<Mutex<Inbox>>) -> Client {
        Client {
            inbox,
            tab: None,
            epoch: String::new(),
            name: String::new(),
            can_undo: false,
            can_redo: false,
            id: crate::doc::new_id() + &crate::doc::new_id(),
            seq: 0,
            unacked: None,
            synced: Doc::new(),
            shadow: Doc::new(),
            settled: None,
            step: false,
            want: Default::default(),
            asking: false,
            tabs: Vec::new(),
            active: 0,
            reopen: false,
            file: String::new(),
            path: None,
            desk_choices: Value::Null,
            choices_seen: None,
            choices_until: None,
            notice_seen: None,
            themes_seen: None,
            sent_at: -1.0,
            #[cfg(not(target_arch = "wasm32"))]
            outbox: Vec::new(),
            #[cfg(target_arch = "wasm32")]
            _feed: None,
        }
    }

    #[cfg(test)]
    pub fn for_test() -> Client {
        Client::new(Default::default())
    }

    /// (Tests) A feed message arrives.
    #[cfg(test)]
    pub fn receive_for_test(&mut self, message: &str) {
        self.inbox.lock().unwrap().latest = Some(message.to_string());
    }

    /// (Tests) A message about what surrounds the document arrives.
    #[cfg(test)]
    pub fn receive_desk_for_test(&mut self, message: &str) {
        self.inbox.lock().unwrap().desk = Some(message.to_string());
    }

    /// (Tests) Forget when the last request went, so the next one needn't wait.
    #[cfg(test)]
    pub fn rewind_for_test(&mut self) {
        self.sent_at = -1.0;
    }

    /// (Tests) What has been sent since the last look.
    #[cfg(test)]
    pub fn sent_for_test(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outbox)
    }

    /// Open the feed. The browser reconnects by itself when the desktop app goes away and
    /// comes back.
    #[cfg(target_arch = "wasm32")]
    pub fn connect(ctx: &egui::Context) -> Client {
        let mut c = Client::new(Arc::new(Mutex::new(Inbox::default())));
        c._feed = web::Feed::open(c.inbox.clone(), ctx.clone());
        c
    }

    /// The desktop app is sending.
    pub fn live(&self) -> bool {
        self.inbox.lock().map(|i| i.live).unwrap_or(false)
    }

    fn take(&mut self) -> Option<Update> {
        let text = self.inbox.lock().ok()?.latest.take()?;
        parse_update(&text)
    }

    /// A change that is something new to undo is about to be made (`App::checkpoint`).
    pub fn begin_step(&mut self) {
        self.step = true;
    }

    /// Ask the desktop app to do something: `{"cmd": "undo"}`, `{"cmd": "tab.open", "id": …}`
    /// (`backend` lists them). It goes after what is still to send, in order.
    pub fn ask(&mut self, cmd: Value) {
        self.want.push_back(cmd);
    }

    /// Send a request to the desktop app, one at a time.
    fn post(&mut self, body: Value, ctx: &egui::Context) {
        #[cfg(target_arch = "wasm32")]
        {
            let (inbox, ctx) = (self.inbox.clone(), ctx.clone());
            if let Ok(mut i) = inbox.lock() {
                i.busy = true;
            }
            ehttp::fetch(ehttp::Request::post(web::address("edit"), body.to_string().into_bytes()), move |r| {
                if let Ok(mut i) = inbox.lock() {
                    i.busy = false;
                    i.failed |= !r.is_ok_and(|r| r.ok);
                }
                ctx.request_repaint();
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = ctx;
            self.outbox.push(body);
        }
    }
}

impl App {
    /// Take in the document the desktop app sent, if it sent one since the last frame, keeping
    /// on top of it the changes made here that it doesn't show yet.
    pub fn pump_client(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.client.take() else { return };
        if let Some(u) = c.take() {
            self.take_update(&mut c, u, ctx);
        }
        let desk = c.inbox.lock().ok().and_then(|mut i| i.desk.take());
        if let Some(v) = desk.and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            self.take_desk(&mut c, &v, ctx);
        }
        self.client = Some(c);
    }

    /// Take in what the desktop app says surrounds the document: its tabs, the open tab's
    /// chat, the settings, what it has to design with, and the last thing it told the person.
    fn take_desk(&mut self, c: &mut Client, v: &Value, ctx: &egui::Context) {
        let text = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
        let flag = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
        c.tabs = v
            .get("tabs")
            .and_then(|t| t.as_array())
            .map(|a| a.iter().filter_map(|t| Some(TabRow { id: text(t, "id")?, label: text(t, "label").unwrap_or_default(), modified: flag(t, "modified"), working: flag(t, "working"), path: text(t, "path") })).collect())
            .unwrap_or_default();
        let active = text(v, "active").unwrap_or_default();
        c.active = c.tabs.iter().position(|t| t.id == active).unwrap_or(0);
        c.reopen = flag(v, "reopen");
        c.file = text(v, "file").unwrap_or_default();
        c.path = text(v, "path");
        self.recent = v.get("recent").and_then(|r| r.as_array()).map(|a| a.iter().filter_map(|p| p.as_str().map(std::path::PathBuf::from)).collect()).unwrap_or_default();
        // What the desktop app told the person since the last message: said here too (a file
        // saved, a design that wouldn't open). Not what it had said before this page came.
        let epoch = text(v, "epoch").unwrap_or_default();
        if let Some(n) = v.pointer("/notice/0").and_then(|n| n.as_u64()) {
            let said = v.pointer("/notice/1").and_then(|t| t.as_str()).unwrap_or("");
            if c.notice_seen.as_ref().is_some_and(|(e, seen)| *e == epoch && *seen != n) && !said.is_empty() {
                self.notify(ctx, said);
            }
            c.notice_seen = Some((epoch, n));
        }
        if let Some(h) = v.get("has") {
            self.ai.settings.desk = Some(crate::ai::DeskHas::from_json(h));
        }
        if let Some(list) = v.get("claude_models") {
            self.ai.claude_models.take_json(list);
        }
        if let Some(list) = v.get("skills").and_then(|s| s.as_array()) {
            self.ai.desk_skills = Some(list.iter().filter_map(|s| Some((text(s, "name")?, text(s, "description").unwrap_or_default()))).collect());
        }
        if let Some(chat) = v.get("chat") {
            self.ai.take_chat_wire(chat);
        }
        // The settings, unless a change made here is still on its way there.
        let acked = v.get("choices_acks").and_then(|a| a.get(&c.id)).and_then(|n| n.as_u64()).unwrap_or(0);
        if c.choices_until.is_some_and(|n| acked >= n) {
            c.choices_until = None;
        }
        c.desk_choices = v.get("settings").cloned().unwrap_or(Value::Null);
        if c.choices_seen.is_none() {
            // A client has no keys of its own: only one typed here is ever sent.
            let s = &mut self.ai.settings;
            (s.anthropic_key, s.openai_key, s.google_key) = Default::default();
        }
        let held = c.choices_until.is_some() || c.want.iter().any(|w| w["cmd"] == "settings");
        if !held && c.desk_choices.is_object() {
            self.ai.settings.apply_choices(&c.desk_choices);
            c.choices_seen = Some(self.ai.settings.choices());
        }
    }

    /// What changed in the settings here since the desktop app's were taken, as a request to
    /// it. A key typed here goes once and isn't kept: the desktop app holds the keys.
    fn settings_asked(&mut self, c: &mut Client) {
        let Some(seen) = c.choices_seen.as_ref() else { return };
        let mut now = self.ai.settings.choices();
        let s = &mut self.ai.settings;
        for (name, key) in [("anthropic_key", &mut s.anthropic_key), ("openai_key", &mut s.openai_key), ("google_key", &mut s.google_key)] {
            if !key.trim().is_empty() {
                now[name] = json!(key.trim());
                key.clear();
            }
        }
        let Value::Object(now) = now else { return };
        let set: Map<String, Value> = now.into_iter().filter(|(k, v)| seen.get(k) != Some(v)).collect();
        if !set.is_empty() {
            c.choices_seen = Some(self.ai.settings.choices());
            c.ask(json!({"cmd": "settings", "set": set}));
        }
    }

    fn take_update(&mut self, c: &mut Client, u: Update, ctx: &egui::Context) {
        let same = c.tab.as_deref() == Some(u.tab.as_str()) && c.epoch == u.epoch;
        c.tab = Some(u.tab);
        c.epoch = u.epoch;
        c.name = u.name;
        c.can_undo = u.undo;
        c.can_redo = u.redo;
        // Light or dark as the desktop app is (its own setting may be "as the system").
        let _ = ctx;
        if self.dark != u.dark {
            self.set_dark(u.dark);
        }
        if !same {
            // Another design, or the desktop app started again: nothing sent before counts.
            // (What was asked that isn't about one design, a tab to open, still goes.)
            c.unacked = None;
            c.step = false;
            c.want.retain(|w| !matches!(w["cmd"].as_str(), Some("undo" | "redo")));
            c.synced = u.doc.clone();
            c.shadow = u.doc.clone();
            forget_pictures();
            self.replace_document(Document { json: u.doc, path: None });
            c.settled = Some(self.revision);
        } else {
            let acked = u.acks.iter().find(|(id, _)| *id == c.id).map(|(_, n)| *n).unwrap_or(0);
            if c.unacked.is_some_and(|n| acked >= n) {
                c.unacked = None;
            }
            let dirty = c.settled != Some(self.revision);
            let (next, settled) = if c.unacked.is_none() {
                // The desktop app has made everything sent: its document is the truth, and only
                // what hasn't been sent yet goes on top of it.
                let mine = if dirty { crate::sync::diff(&c.shadow, &self.doc.json) } else { vec![] };
                let mut next = u.doc.clone();
                crate::sync::apply(&mut next, &mine);
                c.shadow = u.doc.clone();
                (next, mine.is_empty())
            } else {
                // Something sent isn't in this document yet: everything done here since the
                // last one goes on top, sent or not.
                let mine = crate::sync::diff(&c.synced, &self.doc.json);
                let sent = crate::sync::diff(&c.synced, &c.shadow);
                let mut next = u.doc.clone();
                crate::sync::apply(&mut next, &mine);
                let mut shadow = u.doc.clone();
                crate::sync::apply(&mut shadow, &sent);
                c.shadow = shadow;
                (next, !dirty)
            };
            c.synced = u.doc;
            if next != self.doc.json {
                // The same design, changed: the camera stays where the person left it.
                self.doc.json = next;
                self.touch();
            }
            c.settled = settled.then_some(self.revision);
        }
        if c.themes_seen.as_ref() != Some(&u.themes) {
            self.theme_sel = u.themes.iter().cloned().collect();
            c.themes_seen = Some(u.themes);
        }
    }

    /// At the end of a frame: send the desktop app what changed here since the last request,
    /// then any step of its history that was asked for.
    pub fn flush_client(&mut self, ctx: &egui::Context) {
        let Some(mut c) = self.client.take() else { return };
        self.send_changes(&mut c, ctx);
        self.client = Some(c);
    }

    fn send_changes(&mut self, c: &mut Client, ctx: &egui::Context) {
        // What the chat asked for, and what changed in the settings, join the queue.
        if let Some(q) = self.ai.asks.as_mut() {
            c.want.extend(q.drain(..));
        }
        self.settings_asked(c);
        let Some(tab) = c.tab.clone() else { return };
        let (busy, failed) = c.inbox.lock().map(|mut i| (i.busy, std::mem::take(&mut i.failed))).unwrap_or((true, false));
        if failed {
            // What was sent may never have arrived: everything since the desktop's last
            // document is said again (saying a change twice does no harm).
            c.shadow = c.synced.clone();
            c.settled = None;
            c.unacked = None;
            if std::mem::take(&mut c.asking) {
                // Something asked of the desktop app is not said again by itself: the person
                // is told, and the settings go back to what the desktop app has.
                c.choices_until = None;
                if c.desk_choices.is_object() {
                    self.ai.settings.apply_choices(&c.desk_choices);
                    c.choices_seen = Some(self.ai.settings.choices());
                }
                self.notify(ctx, "Plume on the desktop didn't answer. Try again.");
            }
        }
        if busy || (c.settled == Some(self.revision) && c.want.is_empty()) {
            return;
        }
        let now = Self::now(ctx);
        if now - c.sent_at < SEND_GAP {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(SEND_GAP));
            return;
        }
        if c.settled != Some(self.revision) {
            let ops = crate::sync::diff(&c.shadow, &self.doc.json);
            c.settled = Some(self.revision);
            if !ops.is_empty() {
                c.seq += 1;
                c.unacked = Some(c.seq);
                c.shadow = self.doc.json.clone();
                c.sent_at = now;
                c.asking = false;
                let step = std::mem::take(&mut c.step);
                c.post(json!({"client": c.id, "seq": c.seq, "tab": tab, "step": step, "ops": ops}), ctx);
                return;
            }
        }
        if let Some(mut cmd) = c.want.pop_front() {
            if cmd["cmd"] == "undo" && std::mem::take(&mut c.step) {
                // A step that began here and changed nothing: undoing it changes nothing, as
                // on the desktop, where it would be an empty entry of the history.
                return;
            }
            c.seq += 1;
            c.unacked = Some(c.seq);
            c.sent_at = now;
            c.asking = true;
            if cmd["cmd"] == "settings" {
                c.choices_until = Some(c.seq);
            }
            cmd["client"] = json!(c.id);
            cmd["seq"] = json!(c.seq);
            cmd["tab"] = json!(tab);
            c.post(cmd, ctx);
            if !c.want.is_empty() {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(SEND_GAP));
            }
        }
    }

    /// The client's corner of the canvas: whose document this is, or that the link is down.
    pub fn client_status(&self, ui: &mut egui::Ui) {
        let Some(c) = &self.client else { return };
        let pal = self.palette();
        let (dot, text) = match (c.live(), c.tab.is_some()) {
            (true, true) => (egui::Color32::from_rgb(0x22, 0xc5, 0x5e), if c.name.is_empty() { "Live".to_string() } else { format!("Live · {}", c.name) }),
            (true, false) => (pal.muted, "Waiting for the design…".to_string()),
            (false, _) => (egui::Color32::from_rgb(0xd9, 0x8a, 0x10), "Reconnecting to Plume…".to_string()),
        };
        let galley = ui.painter().layout_no_wrap(text, egui::FontId::proportional(12.0), pal.text);
        let size = egui::vec2(galley.size().x + 34.0, 26.0);
        let rect = egui::Rect::from_min_size(egui::pos2(self.canvas_rect.center().x - size.x / 2.0, self.canvas_rect.top() + 12.0), size);
        let p = ui.painter();
        p.rect_filled(rect, 13.0, pal.island);
        p.rect_stroke(rect, 13.0, egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
        p.circle_filled(egui::pos2(rect.left() + 14.0, rect.center().y), 4.0, dot);
        p.galley(egui::pos2(rect.left() + 24.0, rect.center().y - galley.size().y / 2.0), galley, pal.text);
    }
}

impl App {
    /// The tab on screen, counted among the tabs the tab strip shows (the desktop's, in a
    /// browser client).
    pub fn active_tab(&self) -> usize {
        self.client.as_ref().map_or(self.tabs.active, |c| c.active)
    }

    /// In a browser client: ask the desktop app to do `cmd` and answer true (the caller is
    /// done). False in the desktop app, which goes on and does it itself.
    pub fn asked(&mut self, cmd: impl FnOnce() -> Value) -> bool {
        match self.client.as_mut() {
            Some(c) => {
                c.ask(cmd());
                true
            }
            None => false,
        }
    }
}

/// A folder of the desktop's disk, as the file dialog lists it: where it is, the folder above
/// it, and its sub-folders and files (name, whether it is a folder, where it is).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub dir: String,
    pub parent: Option<String>,
    pub entries: Vec<(String, bool, String)>,
    /// Why there is nothing to list ("No such folder").
    pub error: Option<String>,
}

impl Folder {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))] // only the desktop app writes it
    pub fn json(&self) -> Value {
        let entries: Vec<Value> = self.entries.iter().map(|(name, dir, path)| json!({"name": name, "dir": dir, "path": path})).collect();
        json!({"dir": self.dir, "parent": self.parent, "entries": entries, "error": self.error})
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))] // only the browser client reads it
    pub fn from_json(v: &Value) -> Option<Folder> {
        let text = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
        Some(Folder {
            dir: text(v, "dir")?,
            parent: text(v, "parent"),
            entries: v.get("entries")?.as_array()?.iter().filter_map(|e| Some((text(e, "name")?, e.get("dir")?.as_bool()?, text(e, "path")?))).collect(),
            error: text(v, "error"),
        })
    }
}

/// A listing asked of the desktop app: when, what came (nothing yet the first time), and
/// whether a newer one is on its way.
#[cfg(target_arch = "wasm32")]
struct Listed {
    at: f64,
    folder: Option<Arc<Folder>>,
    asking: bool,
}

/// A folder shown in the dialog is read again this often (seconds), so a file saved there a
/// moment ago shows up.
#[cfg(target_arch = "wasm32")]
const FOLDER_FRESH: f64 = 2.0;

/// The desktop's folder `dir` (empty: where its own dialog would start) with the files ending
/// in one of `exts`. None until the desktop app has answered the first time.
#[cfg(target_arch = "wasm32")]
pub fn folder(ctx: &egui::Context, dir: &str, exts: &[&str]) -> Option<Arc<Folder>> {
    static LISTED: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Listed>>> = std::sync::OnceLock::new();
    let listed = LISTED.get_or_init(Default::default);
    let key = format!("{dir}\n{}", exts.join(","));
    let now = App::now(ctx);
    let mut map = listed.lock().unwrap_or_else(|e| e.into_inner());
    let l = map.entry(key.clone()).or_insert(Listed { at: f64::MIN, folder: None, asking: false });
    let have = l.folder.clone();
    if l.asking || now - l.at < FOLDER_FRESH {
        return have;
    }
    l.asking = true;
    drop(map);
    let ctx = ctx.clone();
    get(&format!("ls?dir={}&exts={}", crate::wire::pct_encode(dir), crate::wire::pct_encode(&exts.join(","))), move |r| {
        let folder = match r {
            Ok(f) if f.status == 200 => serde_json::from_slice::<Value>(&f.bytes).ok().and_then(|v| Folder::from_json(&v)),
            _ => None,
        };
        if let Ok(mut map) = listed.lock() {
            if let Some(l) = map.get_mut(&key) {
                l.asking = false;
                l.at = App::now(&ctx);
                // An answer that didn't come leaves the last listing on screen.
                l.folder = folder.map(Arc::new).or(l.folder.take()).or_else(|| Some(Arc::new(Folder { error: Some("Plume on the desktop didn't answer".into()), ..Default::default() })));
            }
        }
        ctx.request_repaint();
    });
    have
}

/// (The desktop app reads its own folders; only a browser client asks for them.)
#[cfg(not(target_arch = "wasm32"))]
pub fn folder(_: &egui::Context, _: &str, _: &[&str]) -> Option<Arc<Folder>> {
    None
}

/// A picture asked of the desktop app: on its way, here, or not to be had.
#[derive(Clone)]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))] // only the browser client asks
pub enum Picture {
    Waiting,
    Ready(Arc<egui::ColorImage>),
    Missing,
}

fn pictures() -> &'static Mutex<std::collections::HashMap<String, Picture>> {
    static P: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Picture>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}

/// Another design is on screen: its pictures are other files, even under the same names.
fn forget_pictures() {
    if let Ok(mut p) = pictures().lock() {
        p.clear();
    }
}

/// The picture a fill points at, asked of the desktop app the first time.
#[cfg(target_arch = "wasm32")]
pub fn picture(ctx: &egui::Context, url: &str) -> Picture {
    let mut map = pictures().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = map.get(url) {
        return p.clone();
    }
    map.insert(url.to_string(), Picture::Waiting);
    drop(map);
    let (key, ctx) = (url.to_string(), ctx.clone());
    get(&format!("image?url={}", crate::wire::pct_encode(url)), move |r| {
        let made = r.ok().filter(|f| f.status == 200).and_then(|f| image::load_from_memory(&f.bytes).ok()).map(|img| {
            let img = img.to_rgba8();
            let (w, h) = img.dimensions();
            Picture::Ready(Arc::new(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw())))
        });
        if let Ok(mut map) = pictures().lock() {
            // Only if the design that asked is still the one on screen.
            if map.contains_key(&key) {
                map.insert(key, made.unwrap_or(Picture::Missing));
            }
        }
        ctx.request_repaint();
    });
    Picture::Waiting
}

/// An answer from the desktop app.
#[cfg(target_arch = "wasm32")]
pub struct Fetched {
    pub status: u16,
    pub bytes: Vec<u8>,
    headers: ehttp::Headers,
}

#[cfg(target_arch = "wasm32")]
impl Fetched {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }
}

/// Ask the desktop app for `path` (an address from `wire`, with its query and without the key).
/// `done` gets the answer whatever its status; an Err means it couldn't be reached.
#[cfg(target_arch = "wasm32")]
pub fn get(path: &str, done: impl FnOnce(Result<Fetched, String>) + Send + 'static) {
    let url = web::address(path);
    ehttp::fetch(ehttp::Request::get(url), move |r| {
        done(r.map(|r| Fetched { status: r.status, bytes: r.bytes, headers: r.headers }));
    });
}

/// Ask the desktop app for the font file of a text style and hand it to the font registry.
#[cfg(target_arch = "wasm32")]
pub fn fetch_face(want: (String, u16, bool)) {
    use crate::wire::{pct_decode, pct_encode, FONT_INDEX, FONT_KEY, FONT_SLANT, FONT_WEIGHT};
    let path = format!("font?family={}&weight={}&italic={}", pct_encode(&want.0), want.1, want.2 as u8);
    get(&path, move |r| {
        let face = r.and_then(|f| match f.status {
            200 => {
                let key = f.header(FONT_KEY).map(pct_decode).ok_or("the desktop app sent a font without its key")?;
                let slant = f.header(FONT_SLANT) == Some("1");
                let index = f.header(FONT_INDEX).and_then(|v| v.parse().ok()).unwrap_or(0);
                let weight = f.header(FONT_WEIGHT).and_then(|v| v.parse().ok()).unwrap_or(want.1);
                Ok(Some((key, slant, index, weight, f.bytes)))
            }
            // No source has the family: the built-in font stands in, as on the desktop.
            404 => Ok(None),
            s => Err(format!("the desktop app answered {s}")),
        });
        crate::fonts::remote_face_done(want, face);
    });
}

#[cfg(target_arch = "wasm32")]
mod web {
    use super::Inbox;
    use eframe::egui;
    use std::sync::{Arc, Mutex};
    use wasm_bindgen::prelude::*;

    /// Where the page came from and the key in its address: the desktop app, and its password.
    fn origin_and_key() -> (String, String) {
        let loc = web_sys::window().map(|w| w.location());
        let origin = loc.as_ref().and_then(|l| l.origin().ok()).unwrap_or_default();
        let search = loc.and_then(|l| l.search().ok()).unwrap_or_default();
        let key = search.trim_start_matches('?').split('&').find_map(|p| p.strip_prefix("k=")).unwrap_or("").to_string();
        (origin, key)
    }

    /// The full address of one of the desktop app's paths, key included.
    pub fn address(path: &str) -> String {
        let (origin, key) = origin_and_key();
        let sep = if path.contains('?') { '&' } else { '?' };
        format!("{origin}/{path}{sep}k={key}")
    }

    /// The open stream of documents, and the handlers the browser calls for it.
    pub struct Feed {
        source: web_sys::EventSource,
        _on_message: Closure<dyn FnMut(web_sys::MessageEvent)>,
        _on_desk: Closure<dyn FnMut(web_sys::MessageEvent)>,
        _on_open: Closure<dyn FnMut(web_sys::Event)>,
        _on_error: Closure<dyn FnMut(web_sys::Event)>,
    }

    impl Feed {
        pub fn open(inbox: Arc<Mutex<Inbox>>, ctx: egui::Context) -> Option<Feed> {
            let source = web_sys::EventSource::new(&address("feed")).ok()?;
            let (i, c) = (inbox.clone(), ctx.clone());
            let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
                if let (Some(text), Ok(mut inbox)) = (e.data().as_string(), i.lock()) {
                    inbox.latest = Some(text);
                    inbox.live = true;
                }
                c.request_repaint();
            });
            let (i, c) = (inbox.clone(), ctx.clone());
            let on_desk = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
                if let (Some(text), Ok(mut inbox)) = (e.data().as_string(), i.lock()) {
                    inbox.desk = Some(text);
                    inbox.live = true;
                }
                c.request_repaint();
            });
            let (i, c) = (inbox.clone(), ctx.clone());
            let on_open = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
                if let Ok(mut inbox) = i.lock() {
                    inbox.live = true;
                }
                c.request_repaint();
            });
            let on_error = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
                if let Ok(mut inbox) = inbox.lock() {
                    inbox.live = false;
                }
                ctx.request_repaint();
            });
            let _ = source.add_event_listener_with_callback("desk", on_desk.as_ref().unchecked_ref());
            source.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            source.set_onopen(Some(on_open.as_ref().unchecked_ref()));
            source.set_onerror(Some(on_error.as_ref().unchecked_ref()));
            Some(Feed { source, _on_message: on_message, _on_desk: on_desk, _on_open: on_open, _on_error: on_error })
        }
    }

    impl Drop for Feed {
        fn drop(&mut self) {
            self.source.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(v: Value) -> Doc {
        let Value::Object(d) = v else { unreachable!() };
        d
    }

    fn design(x: i64, text: &str) -> Doc {
        doc(json!({"version": "2.22", "children": [{"type": "rectangle", "id": "r", "x": x, "y": 0}, {"type": "text", "id": "t", "content": text}]}))
    }

    /// A client app, and a way to hand it a feed message as the desktop app would send it.
    fn client() -> (App, egui::Context) {
        let mut app = App::for_test(Document::empty());
        app.client = Some(Client::new(Default::default()));
        (app, egui::Context::default())
    }

    fn feed(app: &mut App, ctx: &egui::Context, tab: &str, acked: u64, d: &Doc) {
        let c = app.client.as_mut().unwrap();
        let u = Update { epoch: "e".into(), tab: tab.into(), name: "A".into(), acks: vec![(c.id.clone(), acked)], doc: d.clone(), ..Default::default() };
        c.inbox.lock().unwrap().latest = Some(update_json(&u));
        app.pump_client(ctx);
    }

    /// Run the end of a frame at a time far enough from the last request, and take what it sent.
    fn flush(app: &mut App, ctx: &egui::Context) -> Vec<Value> {
        app.client.as_mut().unwrap().sent_at = -1.0;
        app.flush_client(ctx);
        std::mem::take(&mut app.client.as_mut().unwrap().outbox)
    }

    #[test]
    fn a_feed_message_reads_back_as_it_was_written() {
        let u = Update {
            epoch: "e1".into(),
            tab: "7".into(),
            name: "Pricing.plm".into(),
            dark: true,
            themes: vec![("Mode".to_string(), "Dark".to_string())],
            acks: vec![("abc".to_string(), 12)],
            undo: true,
            redo: false,
            doc: doc(json!({"version": "2.22", "children": [{"type": "text", "id": "t", "content": "Olá"}]})),
        };
        let text = update_json(&u);
        // One line, as a server-sent event's `data:` field needs.
        assert!(!text.contains('\n'));
        assert_eq!(parse_update(&text).unwrap(), u);
        assert!(parse_update("{\"tab\": \"7\"}").is_none());
        assert!(parse_update("not json").is_none());
    }

    #[test]
    fn the_same_tab_keeps_the_view_and_another_tab_starts_over() {
        let (mut app, ctx) = client();
        feed(&mut app, &ctx, "1", 0, &design(0, "one"));
        assert!(app.fit_pending);
        app.fit_pending = false;
        app.zoom = 3.0;
        let rev = app.revision;
        feed(&mut app, &ctx, "1", 0, &design(0, "two"));
        assert!(app.revision > rev && !app.fit_pending && app.zoom == 3.0);
        assert_eq!(app.doc.children()[1]["content"], "two");
        feed(&mut app, &ctx, "2", 0, &design(0, "three"));
        assert!(app.fit_pending);
        // Nothing new: nothing changes, and nothing is sent.
        let rev = app.revision;
        app.pump_client(&ctx);
        assert_eq!(app.revision, rev);
        assert!(flush(&mut app, &ctx).is_empty());
    }

    #[test]
    fn a_change_made_here_is_sent_once_as_what_changed() {
        let (mut app, ctx) = client();
        feed(&mut app, &ctx, "1", 0, &design(0, "one"));
        app.checkpoint("", 0.0);
        app.doc.children_mut()[0]["x"] = json!(40);
        let sent = flush(&mut app, &ctx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["seq"], 1);
        assert_eq!(sent[0]["tab"], "1");
        assert_eq!(sent[0]["step"], true);
        assert_eq!(sent[0]["ops"], json!([{"op": "set", "id": "r", "path": ["x"], "value": 40}]));
        // The drag goes on: its next change joins the same step.
        app.touch();
        app.doc.children_mut()[0]["x"] = json!(55);
        let sent = flush(&mut app, &ctx);
        assert_eq!(sent[0]["step"], false);
        assert_eq!(sent[0]["ops"], json!([{"op": "set", "id": "r", "path": ["x"], "value": 55}]));
        assert!(flush(&mut app, &ctx).is_empty());
        // Nothing is kept here to undo with: the history is the desktop's.
        assert!(app.undo.is_empty());
    }

    #[test]
    fn what_was_done_here_stays_on_top_of_a_document_that_does_not_show_it_yet() {
        let (mut app, ctx) = client();
        feed(&mut app, &ctx, "1", 0, &design(0, "one"));
        app.touch();
        app.doc.children_mut()[0]["x"] = json!(40);
        assert_eq!(flush(&mut app, &ctx).len(), 1);
        // More, not sent yet.
        app.touch();
        app.doc.children_mut()[0]["y"] = json!(9);
        // The desktop's next document was made before the request got there: an agent wrote.
        feed(&mut app, &ctx, "1", 0, &design(0, "agent"));
        assert_eq!(app.doc.children()[0]["x"], 40);
        assert_eq!(app.doc.children()[0]["y"], 9);
        assert_eq!(app.doc.children()[1]["content"], "agent");
        // Only what was never sent goes out.
        let sent = flush(&mut app, &ctx);
        assert_eq!(sent[0]["ops"], json!([{"op": "set", "id": "r", "path": ["y"], "value": 9}]));
        // Once the desktop shows both requests, its document is taken as it is: here it had
        // rounded the number, and that is not sent back.
        let mut d = design(40, "agent");
        d["children"][0]["y"] = json!(10);
        feed(&mut app, &ctx, "1", 2, &d);
        assert_eq!(app.doc.children()[0]["y"], 10);
        assert!(flush(&mut app, &ctx).is_empty());
    }

    #[test]
    fn a_request_that_did_not_arrive_is_said_again() {
        let (mut app, ctx) = client();
        feed(&mut app, &ctx, "1", 0, &design(0, "one"));
        app.touch();
        app.doc.children_mut()[0]["x"] = json!(40);
        assert_eq!(flush(&mut app, &ctx).len(), 1);
        app.client.as_mut().unwrap().inbox.lock().unwrap().failed = true;
        let sent = flush(&mut app, &ctx);
        assert_eq!(sent[0]["seq"], 2);
        assert_eq!(sent[0]["ops"], json!([{"op": "set", "id": "r", "path": ["x"], "value": 40}]));
    }

    #[test]
    fn undo_is_asked_of_the_desktop_after_what_is_still_to_send() {
        let (mut app, ctx) = client();
        feed(&mut app, &ctx, "1", 0, &design(0, "one"));
        app.checkpoint("", 0.0);
        app.doc.children_mut()[0]["x"] = json!(40);
        app.undo();
        assert_eq!(app.doc.children()[0]["x"], 40);
        assert!(flush(&mut app, &ctx)[0].get("ops").is_some());
        let sent = flush(&mut app, &ctx);
        assert_eq!(sent[0]["cmd"], "undo");
        assert_eq!(sent[0]["seq"], 2);
        // The desktop stepped back: its document comes and is taken.
        feed(&mut app, &ctx, "1", 2, &design(0, "one"));
        assert_eq!(app.doc.children()[0]["x"], 0);
        app.redo();
        assert_eq!(flush(&mut app, &ctx)[0]["cmd"], "redo");
    }
}
