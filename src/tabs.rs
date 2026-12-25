//! Several designs open at once, one tab each, and a session that survives closing Plume.
//!
//! The open tab's state lives in the `App` fields everything else already uses (`doc`, `undo`,
//! `selection`, `zoom`...). The others wait "parked" in their slot; switching swaps them.
//!
//! Tabs share nothing: each has its own chat, composer, agents (with their channels), agent
//! cursors and sidebar. An agent keeps working on its own tab's design while another tab is
//! open: its tool calls carry the tab's id (`route`), `route_mcp_calls` hands them to that tab,
//! and `pump_background` runs them there.
//!
//! The session (which tabs are open, the active one, each tab's camera) is written to
//! `<config>/session/session.json` about once a second after a change, and when the window is
//! closed. A tab with unsaved changes, or one never saved to a file, also gets its document
//! written beside it as `draft-<id>.plm`, so closing Plume never loses work: the next start opens
//! the same tabs, unsaved ones still marked unsaved. That's why there is no "Save changes?"
//! question on quit.

use crate::agentfx::AgentFx;
use crate::ai::Convo;
use crate::app::{App, Drag, Snapshot};
use crate::doc::Document;
use crate::model::RNode;
use crate::render::ImageCache;
use eframe::egui::{self, vec2, Vec2};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// A tab's document and editing state while another tab is open.
pub struct Parked {
    doc: Document,
    revision: u64,
    saved_revision: u64,
    built: Option<(u64, String)>,
    tree: Vec<RNode>,
    index: HashMap<String, Vec<usize>>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    selection: Vec<String>,
    offset: Vec2,
    zoom: f32,
    expanded: HashSet<String>,
    theme_sel: HashMap<String, String>,
    images: ImageCache,
    fit_pending: bool,
    /// Never opened yet: its theme selection is picked when it opens.
    fresh: bool,
    /// Its chat and agents.
    convo: Convo,
    /// Its agents' cursors and flashes on the canvas.
    fx: AgentFx,
    show_layers: bool,
    /// Its open Variables / Theme panel and the theme axis the Variables table shows.
    floating: Option<crate::varpanel::Floating>,
    var_axis: Option<String>,
}

impl Parked {
    fn convo_open(&mut self, open: bool) {
        self.convo.set_open(open);
    }
}

pub struct Slot {
    /// Stable id: names the tab's draft file.
    pub id: u64,
    /// "Untitled 2"... for tabs never saved, so they can be told apart.
    pub untitled_no: u32,
    /// None for the open tab (its state is in `App`).
    parked: Option<Parked>,
}

#[derive(Default)]
pub struct Tabs {
    pub slots: Vec<Slot>,
    pub active: usize,
    /// Recently closed tabs, newest last, for Ctrl+Shift+T.
    closed: Vec<(Slot, Parked)>,
    /// Off for screenshot runs: they neither read nor write the session.
    pub persist: bool,
    /// What was last written: the session signature and each draft's revision.
    written: Option<String>,
    drafts_written: HashMap<u64, u64>,
    last_write: f64,
    /// Each conversation store last written: its key and a fingerprint of what was written.
    chats_written: HashMap<String, u64>,
    last_chats_write: f64,
}

/// How long after a change the session is written (seconds).
const WRITE_DELAY: f64 = 1.0;
const MAX_CLOSED: usize = 10;

fn session_dir() -> Option<PathBuf> {
    crate::files::config_dir().map(|d| d.join("session"))
}

/// Where tab `id`'s unsaved document is written in the session folder.
fn draft_file(dir: &std::path::Path, id: u64) -> PathBuf {
    dir.join(format!("draft-{id}.{}", crate::doc::EXT))
}

/// Where tab `id`'s draft is read from: `draft_file`, or the `.pen` one a version of Plume from
/// before it had its own extension left there.
#[cfg(not(target_arch = "wasm32"))]
fn draft_to_read(dir: &std::path::Path, id: u64) -> PathBuf {
    let own = draft_file(dir, id);
    let old = dir.join(format!("draft-{id}.pen"));
    if !own.exists() && old.exists() { old } else { own }
}

/// The tab a file of the session folder is the draft of ("draft-12.plm", "draft-12.pen").
fn draft_id(name: &str) -> Option<u64> {
    let rest = name.strip_prefix("draft-")?;
    crate::doc::EXTS.iter().find_map(|e| rest.strip_suffix(e))?.parse().ok()
}

/// Where each project's conversations are kept: `<config>/chats/<key>.json`.
fn chats_dir() -> Option<PathBuf> {
    crate::files::config_dir().map(|d| d.join("chats"))
}

/// FNV-1a: a stable name for a file path (the same in every run and every build).
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// A project's conversation-store key: its file (so reopening the file brings its
/// conversations back), or its tab while it has never been saved.
fn chat_key(slot_id: u64, path: Option<&PathBuf>) -> String {
    match path {
        Some(p) => {
            let p = p.canonicalize().unwrap_or_else(|_| p.clone());
            format!("file-{:016x}", fnv(&p.to_string_lossy()))
        }
        None => format!("tab-{slot_id}"),
    }
}

fn read_chats(key: &str) -> Option<Value> {
    let text = std::fs::read_to_string(chats_dir()?.join(format!("{key}.json"))).ok()?;
    serde_json::from_str(&text).ok()
}

fn new_id() -> u64 {
    let t = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0);
    // Two tabs made in the same microsecond still differ.
    static BUMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    t + BUMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl App {
    /// Take the open tab's state out of the `App` fields.
    fn park(&mut self) -> Parked {
        self.drag = Drag::None;
        self.hover = None;
        self.editing_text = None;
        self.renaming = None;
        self.pen_points.clear();
        self.last_checkpoint = (String::new(), -10.0);
        Parked {
            doc: std::mem::replace(&mut self.doc, Document::empty()),
            revision: self.revision,
            saved_revision: self.saved_revision,
            built: self.built.take(),
            tree: std::mem::take(&mut self.tree),
            index: std::mem::take(&mut self.index),
            undo: std::mem::take(&mut self.undo),
            redo: std::mem::take(&mut self.redo),
            selection: std::mem::take(&mut self.selection),
            offset: self.offset,
            zoom: self.zoom,
            expanded: std::mem::take(&mut self.expanded),
            theme_sel: std::mem::take(&mut self.theme_sel),
            images: std::mem::replace(&mut self.images, ImageCache { base_dir: None, textures: HashMap::new() }),
            fit_pending: self.fit_pending,
            fresh: false,
            convo: {
                let mut c = Convo::new(0);
                self.ai.swap_convo(&mut c);
                c
            },
            fx: std::mem::take(&mut self.fx),
            show_layers: self.show_layers,
            floating: self.floating.take(),
            var_axis: self.var_axis.take(),
        }
    }

    fn unpark(&mut self, mut p: Parked) {
        self.font_gate = Some((-1.0, 0, false));
        self.font_fade = None;
        self.ai.swap_convo(&mut p.convo);
        self.fx = p.fx;
        self.show_layers = p.show_layers;
        self.floating = p.floating;
        self.var_axis = p.var_axis;
        self.doc = p.doc;
        self.revision = p.revision;
        self.saved_revision = p.saved_revision;
        self.built = p.built;
        self.tree = p.tree;
        self.index = p.index;
        self.undo = p.undo;
        self.redo = p.redo;
        self.selection = p.selection;
        self.offset = p.offset;
        self.zoom = p.zoom;
        self.expanded = p.expanded;
        self.theme_sel = p.theme_sel;
        self.images = p.images;
        self.fit_pending = p.fit_pending;
        if p.fresh {
            self.reset_theme_selection();
        }
    }

    /// A fresh tab `id`'s state around `doc` (camera fitted at its first frame), with an empty
    /// chat.
    fn parked_for(id: u64, doc: Document, modified: bool) -> Parked {
        let mut p = Parked {
            images: ImageCache { base_dir: doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())), textures: HashMap::new() },
            doc,
            revision: 1,
            saved_revision: if modified { 0 } else { 1 },
            built: None,
            tree: vec![],
            index: HashMap::new(),
            undo: vec![],
            redo: vec![],
            selection: vec![],
            offset: vec2(0.0, 0.0),
            zoom: 1.0,
            expanded: HashSet::new(),
            theme_sel: HashMap::new(),
            fit_pending: true,
            fresh: true,
            convo: Convo::new(id),
            fx: Default::default(),
            show_layers: false,
            floating: None,
            var_axis: None,
        };
        p.theme_sel.clear();
        p
    }

    fn next_untitled_no(&self) -> u32 {
        let used: HashSet<u32> = self.tabs.slots.iter().map(|s| s.untitled_no).collect();
        (1..).find(|n| !used.contains(n)).unwrap_or(1)
    }

    /// Open tab `i`.
    pub fn switch_tab(&mut self, ctx: &egui::Context, i: usize) {
        if let Some(c) = self.client.as_mut() {
            // In a browser client the tabs are the desktop's: it opens the tab, and its
            // design arrives.
            if let Some(id) = c.tabs.get(i).filter(|_| i != c.active).map(|t| t.id.clone()) {
                c.ask(json!({"cmd": "tab.open", "id": id}));
            }
            return;
        }
        if i == self.tabs.active || i >= self.tabs.slots.len() {
            return;
        }
        let cur = self.park();
        let a = self.tabs.active;
        self.tabs.slots[a].parked = Some(cur);
        let next = self.tabs.slots[i].parked.take().expect("a tab that isn't open is parked");
        self.unpark(next);
        self.tabs.active = i;
        ctx.request_repaint();
    }

    /// The next (or previous) tab, wrapping around.
    pub fn cycle_tab(&mut self, ctx: &egui::Context, forward: bool) {
        let n = self.client.as_ref().map_or(self.tabs.slots.len(), |c| c.tabs.len());
        if n > 1 {
            let at = self.active_tab();
            let i = if forward { (at + 1) % n } else { (at + n - 1) % n };
            self.switch_tab(ctx, i);
        }
    }

    /// Add a tab holding `doc` after the open one and open it.
    pub fn add_tab(&mut self, ctx: &egui::Context, doc: Document, modified: bool) {
        let untitled_no = if doc.path.is_none() { self.next_untitled_no() } else { 0 };
        let id = new_id();
        let mut p = Self::parked_for(id, doc, modified);
        // The chat panel stays as the person left it; a file's own conversations come back.
        p.convo_open(self.ai.open);
        if self.tabs.persist {
            if let Some(v) = read_chats(&chat_key(id, p.doc.path.as_ref())) {
                p.convo.load_chats(&v);
            }
        }
        let at = (self.tabs.active + 1).min(self.tabs.slots.len());
        self.tabs.slots.insert(at, Slot { id, untitled_no, parked: Some(p) });
        if at <= self.tabs.active && !self.tabs.slots.is_empty() {
            self.tabs.active += 1;
        }
        let cur = self.park();
        let a = self.tabs.active;
        self.tabs.slots[a].parked = Some(cur);
        let p = self.tabs.slots[at].parked.take().expect("just parked");
        self.unpark(p);
        self.tabs.active = at;
        ctx.request_repaint();
    }

    /// The open tab is a new tab nobody has touched: no file, no edits, no chat (opening a file
    /// can reuse it).
    fn active_is_blank(&self) -> bool {
        self.doc.path.is_none() && !self.is_modified() && self.undo.is_empty() && self.redo.is_empty() && self.ai.no_chats() && !self.ai.running()
    }

    /// Bring back the conversations kept for the open tab's project (when there are any).
    fn load_active_chats(&mut self) {
        if !self.tabs.persist || !self.ai.no_chats() {
            return;
        }
        let key = chat_key(self.ai.route, self.doc.path.as_ref());
        if let Some(v) = read_chats(&key) {
            self.ai.load_chats(&v);
        }
    }

    /// A new tab's design: the welcome sample, so a new tab never opens empty.
    pub fn new_tab_document() -> Document {
        Document::from_str(crate::sample::WELCOME).unwrap_or_else(|_| Document::empty())
    }

    /// Open a document: in its tab when it's already open, in the blank tab, or in a new tab.
    pub fn open_in_tab(&mut self, ctx: &egui::Context, doc: Document) {
        if let Some(p) = doc.path.as_ref() {
            let same = |q: &Option<PathBuf>| q.as_ref().is_some_and(|q| q.canonicalize().ok() == p.canonicalize().ok());
            if same(&self.doc.path) {
                return;
            }
            if let Some(i) = self.tabs.slots.iter().position(|s| s.parked.as_ref().is_some_and(|pk| same(&pk.doc.path))) {
                self.switch_tab(ctx, i);
                return;
            }
        }
        if self.active_is_blank() {
            if doc.path.is_some() {
                self.tabs.slots[self.tabs.active].untitled_no = 0;
            }
            self.replace_document(doc);
            self.load_active_chats();
        } else {
            self.add_tab(ctx, doc, false);
        }
    }

    /// Close tab `i`. Its work is kept in memory: Ctrl+Shift+T (File → Reopen closed tab) brings
    /// it back. The last tab is replaced by a blank one.
    pub fn close_tab(&mut self, ctx: &egui::Context, i: usize) {
        if let Some(c) = self.client.as_mut() {
            if let Some(id) = c.tabs.get(i).map(|t| t.id.clone()) {
                c.ask(json!({"cmd": "tab.close", "id": id}));
            }
            return;
        }
        if i >= self.tabs.slots.len() {
            return;
        }
        if self.tabs.slots.len() == 1 {
            let state = self.park();
            let mut slot = self.tabs.slots.remove(0);
            slot.parked = None;
            self.remember_closed(ctx, slot, state);
            let id = new_id();
            let p = Self::parked_for(id, Self::new_tab_document(), false);
            self.tabs.slots.push(Slot { id, untitled_no: 1, parked: None });
            self.unpark(p);
            self.tabs.active = 0;
            return;
        }
        if i == self.tabs.active {
            let state = self.park();
            let slot = self.tabs.slots.remove(i);
            self.remember_closed(ctx, slot, state);
            let j = i.min(self.tabs.slots.len() - 1);
            let next = self.tabs.slots[j].parked.take().expect("parked");
            self.unpark(next);
            self.tabs.active = j;
        } else {
            let mut slot = self.tabs.slots.remove(i);
            let state = slot.parked.take().expect("parked");
            self.remember_closed(ctx, slot, state);
            if i < self.tabs.active {
                self.tabs.active -= 1;
            }
        }
    }

    fn remember_closed(&mut self, ctx: &egui::Context, slot: Slot, mut state: Parked) {
        let unsaved = state.revision != state.saved_revision;
        let name = self.label_of(&slot, &state.doc);
        if state.convo.busy() {
            // Its agents worked on this tab only: they stop with it.
            state.convo.stop();
            self.notify(ctx, format!("Stopped the AI working in {name}."));
        }
        let blank = state.doc.path.is_none() && !unsaved && (state.doc.children().is_empty() || (state.undo.is_empty() && state.redo.is_empty() && state.convo.is_empty()));
        if !blank {
            self.tabs.closed.push((slot, state));
            if self.tabs.closed.len() > MAX_CLOSED {
                self.tabs.closed.remove(0);
            }
            let msg = if unsaved { format!("Closed {name} (not saved). Ctrl+Shift+T reopens it.") } else { format!("Closed {name}. Ctrl+Shift+T reopens it.") };
            self.notify(ctx, msg);
        }
    }

    pub fn can_reopen_tab(&self) -> bool {
        self.client.as_ref().map_or(!self.tabs.closed.is_empty(), |c| c.reopen)
    }

    /// Bring back the tab closed last.
    pub fn reopen_closed_tab(&mut self, ctx: &egui::Context) {
        if self.asked(|| json!({"cmd": "tab.reopen"})) {
            return;
        }
        let Some((mut slot, state)) = self.tabs.closed.pop() else { return };
        if self.active_is_blank() && self.tabs.slots.len() == 1 {
            // Replace the blank tab the last close left behind.
            self.tabs.slots[0] = Slot { id: slot.id, untitled_no: slot.untitled_no, parked: None };
            let _ = self.park();
            self.unpark(state);
            ctx.request_repaint();
            return;
        }
        slot.parked = Some(state);
        let at = (self.tabs.active + 1).min(self.tabs.slots.len());
        self.tabs.slots.insert(at, slot);
        let cur = self.park();
        let a = self.tabs.active;
        self.tabs.slots[a].parked = Some(cur);
        let p = self.tabs.slots[at].parked.take().expect("parked");
        self.unpark(p);
        self.tabs.active = at;
    }

    fn label_of(&self, slot: &Slot, doc: &Document) -> String {
        match &doc.path {
            Some(_) => crate::doc::stem(&doc.file_name()).to_string(),
            None if slot.untitled_no <= 1 => "Untitled".into(),
            None => format!("Untitled {}", slot.untitled_no),
        }
    }

    /// Each tab's label, whether it has unsaved changes, and its file (for a tooltip).
    pub fn tab_rows(&self) -> Vec<(String, bool, Option<PathBuf>)> {
        if let Some(c) = &self.client {
            return c.tabs.iter().map(|t| (t.label.clone(), t.modified, t.path.as_ref().map(PathBuf::from))).collect();
        }
        self.tabs
            .slots
            .iter()
            .enumerate()
            .map(|(i, s)| {
                if i == self.tabs.active {
                    (self.label_of(s, &self.doc), self.is_modified(), self.doc.path.clone())
                } else {
                    let p = s.parked.as_ref().expect("parked");
                    (self.label_of(s, &p.doc), p.revision != p.saved_revision, p.doc.path.clone())
                }
            })
            .collect()
    }

    /// The open tab's label ("Untitled 2", "landing").
    pub fn active_label(&self) -> String {
        if let Some(c) = &self.client {
            return c.name.clone();
        }
        self.tabs.slots.get(self.tabs.active).map(|s| self.label_of(s, &self.doc)).unwrap_or_else(|| self.doc.file_name())
    }

    /// (Tests) One tab holding the document the app was made around, and nothing kept on disk.
    #[cfg(test)]
    pub fn tabs_for_test(&mut self) {
        let id = new_id();
        self.tabs.slots = vec![Slot { id, untitled_no: 1, parked: None }];
        self.tabs.active = 0;
        self.tabs.persist = false;
        self.ai.route = id;
    }

    /// Set up the tabs at start: restore the last session (unless this is a screenshot run), then
    /// open `file` (given on the command line) in its tab. With no session and no file, the
    /// document `App::new` made stays as the only tab.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_tabs(&mut self, file: Option<&std::path::Path>, ctx: &egui::Context) {
        // Screenshot runs leave the session alone, unless a test asks (PLUME_SHOT_SESSION=1).
        self.tabs.persist = self.screenshot_path.is_none() || std::env::var("PLUME_SHOT_SESSION").as_deref() == Ok("1");
        let untitled_no = if self.doc.path.is_none() { 1 } else { 0 };
        let id = new_id();
        self.tabs.slots = vec![Slot { id, untitled_no, parked: None }];
        self.tabs.active = 0;
        self.ai.route = id;
        if !self.tabs.persist {
            return;
        }
        let restored = self.restore_session();
        if !restored {
            self.load_active_chats();
        }
        if restored {
            if let Some(f) = file {
                match Document::load(f) {
                    Ok(d) => self.open_in_tab(ctx, d),
                    Err(e) => self.notify(ctx, e),
                }
            }
        }
        // Whatever is open now counts as written, so the first write happens after a change.
        self.tabs.written = Some(self.session_signature());
    }

    /// Read the session written last time. Returns false when there is none (or nothing in it
    /// could be opened), leaving the start-up document as it is.
    #[cfg(not(target_arch = "wasm32"))]
    fn restore_session(&mut self) -> bool {
        let Some(dir) = session_dir() else { return false };
        let Ok(text) = std::fs::read_to_string(dir.join("session.json")) else { return false };
        let Ok(v) = serde_json::from_str::<Value>(&text) else { return false };
        let mut slots = vec![];
        let mut problems = vec![];
        for t in v.get("tabs").and_then(|t| t.as_array()).cloned().unwrap_or_default() {
            let id = t.get("id").and_then(|i| i.as_u64()).unwrap_or_else(new_id);
            let path = t.get("path").and_then(|p| p.as_str()).map(PathBuf::from);
            let modified = t.get("modified").and_then(|m| m.as_bool()).unwrap_or(false);
            let draft = draft_to_read(&dir, id);
            let doc = if t.get("draft").and_then(|d| d.as_bool()).unwrap_or(false) {
                std::fs::read_to_string(&draft).map_err(|e| e.to_string()).and_then(|s| Document::from_str(&s)).map(|mut d| {
                    d.path = path.clone();
                    d
                })
            } else if let Some(p) = &path {
                Document::load(p)
            } else {
                Ok(Self::new_tab_document())
            };
            match doc {
                Ok(d) => {
                    let mut p = Self::parked_for(id, d, modified);
                    if let (Some(z), Some([x, y])) = (t.get("zoom").and_then(|z| z.as_f64()), t.get("offset").and_then(|o| serde_json::from_value::<[f32; 2]>(o.clone()).ok())) {
                        p.zoom = z as f32;
                        p.offset = vec2(x, y);
                        p.fit_pending = false;
                    }
                    if let Some(v) = read_chats(&chat_key(id, p.doc.path.as_ref())) {
                        p.convo.load_chats(&v);
                    }
                    let untitled_no = t.get("untitled_no").and_then(|n| n.as_u64()).unwrap_or(0) as u32;
                    slots.push(Slot { id, untitled_no, parked: Some(p) });
                    if modified {
                        self.tabs.drafts_written.insert(id, 1);
                    }
                }
                Err(e) => problems.push(e),
            }
        }
        if slots.is_empty() {
            return false;
        }
        let active = v.get("active").and_then(|a| a.as_u64()).unwrap_or(0) as usize;
        let active = active.min(slots.len() - 1);
        let open = slots[active].parked.take().expect("parked");
        let _ = self.park();
        self.unpark(open);
        self.tabs.slots = slots;
        self.tabs.active = active;
        if !problems.is_empty() {
            self.toast = Some((format!("Some tabs couldn't be reopened: {}", problems.join("; ")), 0.0));
        }
        true
    }

    /// What decides whether the session file needs writing again.
    fn session_signature(&self) -> String {
        let rows = self.tab_rows();
        let mut s = format!("{}|", self.tabs.active);
        for (i, slot) in self.tabs.slots.iter().enumerate() {
            let rev = if i == self.tabs.active { self.revision } else { slot.parked.as_ref().map(|p| p.revision).unwrap_or(0) };
            // A tab's conversations are kept by its id, so a tab that has some is worth a session.
            let chats = if i == self.tabs.active { self.ai.chat_count() } else { slot.parked.as_ref().map(|p| p.convo.chat_count()).unwrap_or(0) };
            s.push_str(&format!("{}:{}:{}:{:?}:{};", slot.id, rev, rows[i].1, rows[i].2, chats));
        }
        s
    }

    /// Write the session when something changed (at most once per `WRITE_DELAY`), or right away
    /// with `now_or_never` (the window is closing).
    pub fn persist_session(&mut self, now: f64, now_or_never: bool) {
        if !self.tabs.persist {
            return;
        }
        // Writing a big design takes several milliseconds: not in the middle of a drag, where it
        // would show as a stutter once a second. It goes out as soon as the pointer lets go.
        if !now_or_never && self.dragging() {
            return;
        }
        let sig = self.session_signature();
        if self.tabs.written.as_deref() == Some(sig.as_str()) || (!now_or_never && now - self.tabs.last_write < WRITE_DELAY) {
            return;
        }
        let Some(dir) = session_dir() else { return };
        if std::fs::create_dir_all(&dir).is_err() {
            return;
        }
        let mut tabs = vec![];
        let mut keep: HashSet<u64> = HashSet::new();
        for i in 0..self.tabs.slots.len() {
            let slot = &self.tabs.slots[i];
            let (doc, rev, saved, zoom, offset, fit) = if i == self.tabs.active {
                (&self.doc, self.revision, self.saved_revision, self.zoom, self.offset, self.fit_pending)
            } else {
                let p = slot.parked.as_ref().expect("parked");
                (&p.doc, p.revision, p.saved_revision, p.zoom, p.offset, p.fit_pending)
            };
            // A tab never shown yet has no camera of its own: it fits its design when opened.
            let (zoom, offset) = if fit { (Value::Null, Value::Null) } else { (json!(zoom), json!([offset.x, offset.y])) };
            let modified = rev != saved;
            // A draft for unsaved work, and for designs that have never had a file.
            let draft = modified || (doc.path.is_none() && !doc.children().is_empty());
            if draft {
                keep.insert(slot.id);
                if self.tabs.drafts_written.get(&slot.id) != Some(&rev) {
                    let file = draft_file(&dir, slot.id);
                    let tmp = file.with_extension(format!("{}.tmp", crate::doc::EXT));
                    if std::fs::write(&tmp, doc.to_string_pretty()).and_then(|_| std::fs::rename(&tmp, &file)).is_ok() {
                        self.tabs.drafts_written.insert(slot.id, rev);
                    }
                }
            }
            tabs.push(json!({
                "id": slot.id,
                "path": doc.path.as_ref().map(|p| p.to_string_lossy().to_string()),
                "untitled_no": slot.untitled_no,
                "draft": draft,
                "modified": modified,
                "zoom": zoom,
                "offset": offset,
            }));
        }
        let session = json!({ "version": 1, "active": self.tabs.active, "tabs": tabs });
        let tmp = dir.join("session.json.tmp");
        if std::fs::write(&tmp, serde_json::to_string_pretty(&session).unwrap_or_default()).and_then(|_| std::fs::rename(&tmp, dir.join("session.json"))).is_ok() {
            self.tabs.written = Some(sig);
            self.tabs.last_write = now;
        }
        // Drafts of tabs that were saved or closed are no longer needed.
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if let Some(id) = draft_id(&name) {
                    // An old .pen draft also goes once its tab has one under Plume's extension.
                    let replaced = name.ends_with(".pen") && draft_file(&dir, id).exists();
                    if !keep.contains(&id) {
                        let _ = std::fs::remove_file(e.path());
                        self.tabs.drafts_written.remove(&id);
                    } else if replaced {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
        }
    }

    /// Whether tab `i`'s agents are working (shown on its tab).
    pub fn tab_working(&self, i: usize) -> bool {
        if let Some(c) = &self.client {
            return c.tabs.get(i).is_some_and(|t| t.working);
        }
        if i == self.tabs.active {
            self.ai.running()
        } else {
            self.tabs.slots.get(i).and_then(|s| s.parked.as_ref()).is_some_and(|p| p.convo.running > 0)
        }
    }

    /// Whether a tab with this route (id) is still open.
    pub fn route_open(&self, route: u64) -> bool {
        self.ai.route == route || self.tabs.slots.iter().filter_map(|s| s.parked.as_ref()).any(|p| p.convo.route == route)
    }

    /// Hand each tool call that came through the MCP bridge to its tab: the tab whose agent sent
    /// it, or the open tab for agents from outside Plume.
    pub fn route_mcp_calls(&mut self) {
        while let Ok(call) = self.ai.mcp_rx.try_recv() {
            match call.route {
                None => self.ai.deliver(call),
                Some(r) if r == self.ai.route => self.ai.deliver(call),
                Some(r) => match self.tabs.slots.iter_mut().filter_map(|s| s.parked.as_mut()).find(|p| p.convo.route == r) {
                    Some(p) => {
                        p.convo.deliver(call);
                        p.convo.wake = true;
                    }
                    None => {
                        let _ = call.reply.send(Err("The Plume tab this agent worked in was closed.".into()));
                    }
                },
            }
        }
    }

    /// Let agents in tabs that aren't open carry on: each such tab is swapped in for a moment,
    /// its messages and tool calls run against its own design, and it's swapped out again. The
    /// open tab's pointer and editing state is put aside meanwhile and comes back untouched.
    pub fn pump_background(&mut self, ctx: &egui::Context) {
        let due: Vec<usize> = (0..self.tabs.slots.len())
            .filter(|&i| i != self.tabs.active && self.tabs.slots[i].parked.as_ref().is_some_and(|p| p.convo.busy() || p.convo.wake))
            .collect();
        if due.is_empty() {
            return;
        }
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        let hover = self.hover.take();
        let editing = self.editing_text.take();
        let renaming = self.renaming.take();
        let pen = std::mem::take(&mut self.pen_points);
        let checkpoint = self.last_checkpoint.clone();
        let toast = self.toast.take();
        let fg = self.tabs.active;
        let cur = self.park();
        for i in due {
            let Some(mut p) = self.tabs.slots[i].parked.take() else { continue };
            p.convo.wake = false;
            self.unpark(p);
            self.tabs.active = i;
            self.ensure_tree(ctx);
            self.in_background = true;
            self.pump_ai(ctx);
            self.in_background = false;
            self.ensure_tree(ctx);
            let back = self.park();
            self.tabs.slots[i].parked = Some(back);
        }
        self.tabs.active = fg;
        self.unpark(cur);
        self.drag = drag;
        self.hover = hover;
        self.editing_text = editing;
        self.renaming = renaming;
        self.pen_points = pen;
        self.last_checkpoint = checkpoint;
        // A background tab's notices would read as if about this one.
        self.toast = toast;
    }

    /// Write each open project's conversations to `<config>/chats/` when they changed (at most
    /// once per `WRITE_DELAY`, or right away when the window closes). A tab saved to a file for
    /// the first time moves its conversations from its tab key to its file key.
    pub fn persist_chats(&mut self, now: f64, now_or_never: bool) {
        if !self.tabs.persist || (!now_or_never && now - self.tabs.last_chats_write < WRITE_DELAY) {
            return;
        }
        let Some(dir) = chats_dir() else { return };
        let mut stores: Vec<(String, Value)> = vec![];
        for i in 0..self.tabs.slots.len() {
            let slot = &self.tabs.slots[i];
            if i == self.tabs.active {
                stores.push((chat_key(slot.id, self.doc.path.as_ref()), self.ai.chats_json()));
            } else if let Some(p) = slot.parked.as_ref() {
                stores.push((chat_key(slot.id, p.doc.path.as_ref()), p.convo.chats_json()));
            }
        }
        let open_keys: HashSet<String> = stores.iter().map(|(k, _)| k.clone()).collect();
        let mut wrote = false;
        for (key, v) in stores {
            let empty = v.get("chats").and_then(|c| c.as_array()).is_none_or(|a| a.is_empty());
            let text = serde_json::to_string(&v).unwrap_or_default();
            let fp = if empty { 0 } else { fnv(&text) };
            if self.tabs.chats_written.get(&key) == Some(&fp) {
                continue;
            }
            let file = dir.join(format!("{key}.json"));
            if empty {
                // Nothing to keep: forget only what this run wrote (a file's store from an
                // earlier run stays until this tab says something).
                if self.tabs.chats_written.contains_key(&key) {
                    let _ = std::fs::remove_file(&file);
                }
                self.tabs.chats_written.insert(key, 0);
                continue;
            }
            if std::fs::create_dir_all(&dir).is_err() {
                return;
            }
            let tmp = dir.join(format!("{key}.json.tmp"));
            if std::fs::write(&tmp, &text).and_then(|_| std::fs::rename(&tmp, &file)).is_ok() {
                self.tabs.chats_written.insert(key, fp);
                wrote = true;
            }
        }
        // Stores of never-saved tabs that are no longer open (closed, or saved to a file since).
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if let Some(key) = name.strip_suffix(".json").filter(|k| k.starts_with("tab-")) {
                    if !open_keys.contains(key) {
                        let _ = std::fs::remove_file(e.path());
                        self.tabs.chats_written.remove(key);
                    }
                }
            }
        }
        if wrote || now_or_never {
            self.tabs.last_chats_write = now;
        }
    }
}

#[cfg(test)]
mod draft_tests {
    use super::*;

    #[test]
    fn drafts_are_written_as_plm_and_an_old_pen_draft_is_still_read() {
        let dir = std::env::temp_dir().join(format!("plume-draft-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(draft_file(&dir, 7), dir.join("draft-7.plm"));
        // Nothing written yet: the new name.
        assert_eq!(draft_to_read(&dir, 7), dir.join("draft-7.plm"));
        // Only the draft an older Plume left: that one.
        std::fs::write(dir.join("draft-7.pen"), "{}").unwrap();
        assert_eq!(draft_to_read(&dir, 7), dir.join("draft-7.pen"));
        // Both: the new one wins.
        std::fs::write(dir.join("draft-7.plm"), "{}").unwrap();
        assert_eq!(draft_to_read(&dir, 7), dir.join("draft-7.plm"));
        std::fs::remove_file(dir.join("draft-7.pen")).unwrap();
        std::fs::remove_file(dir.join("draft-7.plm")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn only_draft_files_name_a_tab() {
        assert_eq!(draft_id("draft-12.plm"), Some(12));
        assert_eq!(draft_id("draft-12.pen"), Some(12));
        assert_eq!(draft_id("draft-12.plm.tmp"), None);
        assert_eq!(draft_id("draft-12"), None);
        assert_eq!(draft_id("session.json"), None);
    }
}
