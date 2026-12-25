//! What a prototype does: the `interactions` a layer carries (a click that opens another screen,
//! a panel that shows on hover, a splash that moves on by itself) and the flows they add up to.
//!
//! They live in the document as plain JSON on the layer, beside `context`, so everything that
//! reads a layer reads its behaviour too. `play` runs them; the MCP tools describe them.

use crate::app::App;
use crate::doc::{self, Document};
use crate::model::{Kind, RNode};
use eframe::egui::Key;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Clone, Debug, PartialEq)]
pub enum Trigger {
    Click,
    /// While the pointer is over the layer: what it shows or hides goes back when it leaves.
    Hover,
    Key(Key),
    /// This many milliseconds after the layer comes on screen.
    Delay(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Navigate,
    Overlay,
    Close,
    Back,
    Show,
    Hide,
    Toggle,
    Url,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    Instant,
    Dissolve,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
}

/// Where an overlay sits over the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Center,
    Top,
    Bottom,
    Left,
    Right,
}

/// The names the document uses, with the ones the sidebar shows.
pub const TRIGGERS: [(&str, &str); 4] = [("click", "Click"), ("hover", "Hover"), ("key", "Key press"), ("delay", "After a delay")];
pub const ACTIONS: [(Action, &str, &str); 8] = [
    (Action::Navigate, "navigate", "Go to screen"),
    (Action::Overlay, "overlay", "Open overlay"),
    (Action::Close, "close", "Close overlay"),
    (Action::Back, "back", "Go back"),
    (Action::Show, "show", "Show layer"),
    (Action::Hide, "hide", "Hide layer"),
    (Action::Toggle, "toggle", "Show / hide layer"),
    (Action::Url, "url", "Open link"),
];
pub const TRANSITIONS: [(Transition, &str, &str); 6] = [
    (Transition::Instant, "instant", "Instant"),
    (Transition::Dissolve, "dissolve", "Dissolve"),
    (Transition::SlideLeft, "slide_left", "Slide left"),
    (Transition::SlideRight, "slide_right", "Slide right"),
    (Transition::SlideUp, "slide_up", "Slide up"),
    (Transition::SlideDown, "slide_down", "Slide down"),
];
pub const PLACES: [(Place, &str, &str); 5] = [
    (Place::Center, "center", "Center"),
    (Place::Top, "top", "Top"),
    (Place::Bottom, "bottom", "Bottom"),
    (Place::Left, "left", "Left"),
    (Place::Right, "right", "Right"),
];

pub const DEFAULT_MS: u32 = 300;
/// A delay left out of a `delay` trigger.
pub const DEFAULT_DELAY: u32 = 1000;

fn named<T: Copy>(table: &[(T, &'static str, &str)], name: &str) -> Option<T> {
    table.iter().find(|r| r.1 == name).map(|r| r.0)
}

fn names<T>(table: &[(T, &'static str, &str)]) -> String {
    table.iter().map(|r| r.1).collect::<Vec<_>>().join(", ")
}

impl Action {
    pub fn name(self) -> &'static str {
        ACTIONS.iter().find(|r| r.0 == self).map(|r| r.1).unwrap_or("")
    }

    /// The target is a screen of its own (a frame), not a layer inside the current one.
    pub fn to_screen(self) -> bool {
        matches!(self, Action::Navigate | Action::Overlay)
    }

    pub fn to_layer(self) -> bool {
        matches!(self, Action::Show | Action::Hide | Action::Toggle)
    }
}

impl Transition {
    pub fn name(self) -> &'static str {
        TRANSITIONS.iter().find(|r| r.0 == self).map(|r| r.1).unwrap_or("")
    }

    /// The way back from a screen this transition opened.
    pub fn reversed(self) -> Transition {
        match self {
            Transition::SlideLeft => Transition::SlideRight,
            Transition::SlideRight => Transition::SlideLeft,
            Transition::SlideUp => Transition::SlideDown,
            Transition::SlideDown => Transition::SlideUp,
            t => t,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interaction {
    pub trigger: Trigger,
    pub action: Action,
    /// A layer's id: a screen for `navigate` and `overlay`, any layer for `show`/`hide`/`toggle`.
    pub target: Option<String>,
    pub url: Option<String>,
    pub transition: Transition,
    pub ms: u32,
    pub place: Place,
    /// What the canvas can't act out: a condition, the data sent, what the real product checks.
    pub note: Option<String>,
}

/// One entry of `interactions`, or what is wrong with it.
pub fn parse(v: &Value) -> Result<Interaction, String> {
    let o = v.as_object().ok_or("each interaction is an object")?;
    let text = |k: &str| o.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let ms = |k: &str, or: u32| o.get(k).and_then(|v| v.as_f64()).map(|v| v.clamp(0.0, 600_000.0) as u32).unwrap_or(or);
    let trigger = match text("trigger").unwrap_or("click") {
        "click" => Trigger::Click,
        "hover" => Trigger::Hover,
        "delay" => Trigger::Delay(ms("delay", DEFAULT_DELAY)),
        "key" => {
            let k = text("key").ok_or("a `key` trigger needs `key`, e.g. \"Enter\"")?;
            Trigger::Key(key_named(k).ok_or_else(|| format!("unknown key \"{k}\"; use a name such as Enter, Escape, ArrowRight, Space or A"))?)
        }
        t => return Err(format!("unknown trigger \"{t}\"; use {}", TRIGGERS.map(|t| t.0).join(", "))),
    };
    let a = text("action").unwrap_or("navigate");
    let action = named(&ACTIONS, a).ok_or_else(|| format!("unknown action \"{a}\"; use {}", names(&ACTIONS)))?;
    let transition = match text("transition") {
        None => Transition::Instant,
        Some(t) => named(&TRANSITIONS, t).ok_or_else(|| format!("unknown transition \"{t}\"; use {}", names(&TRANSITIONS)))?,
    };
    let place = match text("position") {
        None => Place::Center,
        Some(p) => named(&PLACES, p).ok_or_else(|| format!("unknown position \"{p}\"; use {}", names(&PLACES)))?,
    };
    Ok(Interaction {
        trigger,
        action,
        target: text("target").map(String::from),
        url: text("url").map(String::from),
        transition,
        ms: ms("duration", DEFAULT_MS),
        place,
        note: text("note").map(String::from),
    })
}

/// A key by the name the document gives it ("Enter", "ArrowRight", "a").
pub fn key_named(name: &str) -> Option<Key> {
    let name = name.trim();
    Key::from_name(name).or_else(|| Key::from_name(&name.to_uppercase()))
}

/// The interactions of a layer that can run; what can't be read is skipped (see [`warnings`]).
pub fn of(layer: &Map<String, Value>) -> Vec<Interaction> {
    layer.get("interactions").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| parse(v).ok()).collect()).unwrap_or_default()
}

/// The path id `target` stands for in an interaction on the layer `from`. A component names its
/// own layers by their ids, and each instance has its own copies of them, so the nearest wins:
/// from `card/button`, `menu` is `card/menu` when that instance has one, else the document's,
/// and the component's own id is the instance itself (a banner whose × hides the banner).
/// `has` says whether a path id exists; `component` gives the component an instance shows.
pub fn resolve<'a>(from: &str, target: &str, has: impl Fn(&str) -> bool, component: impl Fn(&str) -> Option<&'a str>) -> Option<String> {
    let mut at = Some(from);
    while let Some(p) = at {
        let inside = format!("{p}/{target}");
        if has(&inside) {
            return Some(inside);
        }
        if component(p) == Some(target) {
            return Some(p.to_string());
        }
        at = p.rsplit_once('/').map(|(outer, _)| outer);
    }
    has(target).then(|| target.to_string())
}

/// Links between nodes that were copied together follow the copies: duplicating two screens
/// that open each other gives a second pair that does too. Links to anything that wasn't copied
/// stay as they are. `ids` maps each copied node's old id to its new one.
pub fn retarget(v: &mut Value, ids: &HashMap<String, String>) {
    let Value::Object(o) = v else { return };
    if let Some(Value::Array(list)) = o.get_mut("interactions") {
        for i in list {
            let new = i.get("target").and_then(|t| t.as_str()).and_then(|t| match t.split_once('/') {
                Some((first, rest)) => ids.get(first).map(|n| format!("{n}/{rest}")),
                None => ids.get(t).cloned(),
            });
            if let Some(new) = new {
                i["target"] = json!(new);
            }
        }
    }
    if let Some(Value::Array(ch)) = o.get_mut("children") {
        ch.iter_mut().for_each(|c| retarget(c, ids));
    }
    if let Some(Value::Object(d)) = o.get_mut("descendants") {
        d.values_mut().for_each(|c| retarget(c, ids));
    }
}

/// What is wrong with the interactions of a layer and everything inside it.
pub fn warnings(doc: &Document, node: &Value) -> Vec<String> {
    fn walk(app_doc: &Document, ids: &HashSet<&str>, v: &Value, out: &mut Vec<String>) {
        let id = doc::node_id(v);
        match v.get("interactions") {
            None => {}
            Some(Value::Array(list)) => {
                for (n, raw) in list.iter().enumerate() {
                    let mut say = |m: String| out.push(format!("{id}: interactions[{n}]: {m}"));
                    let it = match parse(raw) {
                        Ok(it) => it,
                        Err(e) => {
                            say(e);
                            continue;
                        }
                    };
                    match (&it.target, it.action) {
                        (None, a) if a.to_screen() || a.to_layer() => say(format!("`{}` needs a `target` (a layer id)", a.name())),
                        // A target inside an instance is only known once it is expanded: its
                        // first step has to exist.
                        (Some(t), a) if a.to_screen() || a.to_layer() => {
                            let first = t.split('/').next().unwrap_or(t);
                            if !ids.contains(first) && !first.contains(':') {
                                say(format!("target \"{t}\" is no layer in the document"));
                            } else if a.to_screen() && app_doc.node_by_id(t).is_some_and(|n| !matches!(doc::node_type(n), "frame" | "ref")) {
                                say(format!("`{}` needs a frame as its target; \"{t}\" is a {}", a.name(), app_doc.node_by_id(t).map(doc::node_type).unwrap_or("")));
                            }
                        }
                        _ => {}
                    }
                    if it.action == Action::Url && !it.url.as_deref().is_some_and(safe_url) {
                        say("`url` needs a `url` that starts with https://, http://, mailto: or tel:".into());
                    }
                }
            }
            Some(_) => out.push(format!("{id}: `interactions` is a list")),
        }
        for c in v.get("children").and_then(|c| c.as_array()).into_iter().flatten() {
            walk(app_doc, ids, c, out);
        }
    }
    if !has_any(node) {
        return vec![];
    }
    let ids = doc.all_ids();
    let ids: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
    let mut out = vec![];
    walk(doc, &ids, node, &mut out);
    out.truncate(20);
    out
}

/// Whether a layer or anything inside it has interactions written on it.
fn has_any(v: &Value) -> bool {
    v.get("interactions").is_some() || v.get("children").and_then(|c| c.as_array()).is_some_and(|c| c.iter().any(has_any))
}

/// A design may come from anyone: playing it opens web pages, mail and phone links, and never a
/// file or another program's address.
pub fn safe_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    ["https://", "http://", "mailto:", "tel:"].iter().any(|p| u.starts_with(p) && u.len() > p.len())
}

/// The name a top-level frame gives the flow that starts on it.
pub fn flow_name(node: &Value) -> Option<&str> {
    doc::get_str(node, "flow").map(str::trim).filter(|s| !s.is_empty())
}

/// A frame narrower or lower than this isn't a screen by its looks: row titles, bars, badges.
/// The smallest real screens, on watches, are larger.
const SCREEN_MIN: f32 = 120.0;

/// Screens with no links in or out are named together from this many on, in one problem.
const GROUP_FROM: usize = 4;

/// Whether a component's main copy is somewhere inside `n`: a board of parts.
fn holds_components(n: &RNode) -> bool {
    n.children.iter().any(|c| (c.reusable && c.doc_id.is_some()) || holds_components(c))
}

/// Every layer with interactions under `list`, instances' own included.
pub fn linked<'a>(list: &'a [RNode], out: &mut Vec<&'a RNode>) {
    for n in list {
        if !n.interactions.is_empty() {
            out.push(n);
        }
        linked(&n.children, out);
    }
}

/// The most characters get_flows answers with unasked. MCP clients cut a tool's answer off, or set
/// it aside in a file, at around 25,000 tokens; ids and JSON run at about three characters a token.
const FULL_LIMIT: usize = 60_000;

/// What a screen or a component does, for get_flows.
#[derive(Default)]
struct Behaviour {
    interactions: Vec<Value>,
    /// The instances that do just what their component does.
    uses: Vec<Value>,
}

impl Behaviour {
    fn write(self, o: &mut Value) {
        o["interactions"] = json!(self.interactions);
        if !self.uses.is_empty() {
            o["uses"] = json!(self.uses);
        }
    }
}

/// A path id as seen from inside `root`: `help1/q` is `q` in `help1`, and `None` is `root` itself.
/// An id from elsewhere stays as it is.
fn inside<'a>(root: &RNode, id: &'a str) -> Option<&'a str> {
    match id.strip_prefix(root.path_id.as_str()) {
        Some("") => None,
        Some(rest) => Some(rest.strip_prefix('/').unwrap_or(id)),
        None => Some(id),
    }
}

impl App {
    /// The path ids of every layer a link opens as a screen or an overlay.
    fn opened(&self) -> HashSet<&str> {
        let mut links = vec![];
        linked(&self.tree, &mut links);
        links
            .iter()
            .flat_map(|n| n.interactions.iter().map(move |i| (*n, i)))
            .filter(|(_, i)| i.action.to_screen())
            .filter_map(|(n, i)| Some(self.link_target(&n.path_id, i.target.as_deref()?)?.path_id.as_str()))
            .collect()
    }

    /// Whether a top-level layer is a screen of the prototype. Components are parts, not screens,
    /// and so are the boards that hold them and small frames that do nothing (titles, bars),
    /// unless a link opens them or a flow starts there. `opened` is `self.opened()`.
    fn is_screen(&self, n: &RNode, opened: &HashSet<&str>) -> bool {
        let Some(id) = n.doc_id.as_deref().filter(|_| n.kind == Kind::Frame && !n.reusable) else { return false };
        if opened.contains(n.path_id.as_str()) || self.doc.node_by_id(id).and_then(flow_name).is_some() {
            return true;
        }
        let small = n.size.x.min(n.size.y) < SCREEN_MIN;
        !holds_components(n) && !(small && {
            let mut links = vec![];
            linked(std::slice::from_ref(n), &mut links);
            links.is_empty()
        })
    }

    /// The layer an interaction on `from` (a path id) points at.
    pub fn link_target(&self, from: &str, target: &str) -> Option<&RNode> {
        let node = |id: &str| self.rnode_path(id).map(|(n, _)| n);
        let id = resolve(from, target, |id| node(id).is_some(), |id| node(id)?.component.as_deref())?;
        node(&id)
    }

    /// The screens to step through like slides: the top-level frames in reading order (rows,
    /// then left to right), without the ones that only ever open over another.
    pub fn screens(&self) -> Vec<String> {
        let mut links = vec![];
        linked(&self.tree, &mut links);
        let targets = |a: Action| -> HashSet<&str> {
            links
                .iter()
                .flat_map(|n| n.interactions.iter().map(move |i| (*n, i)))
                .filter(|(_, i)| i.action == a)
                .filter_map(|(n, i)| self.link_target(&n.path_id, i.target.as_deref()?)?.doc_id.as_deref())
                .collect()
        };
        let (overlays, screens) = (targets(Action::Overlay), targets(Action::Navigate));
        let opened = self.opened();
        let mut list: Vec<&RNode> = self
            .tree
            .iter()
            .filter(|n| self.is_screen(n, &opened) && n.visible && n.bounds.is_finite())
            .filter(|n| n.doc_id.as_deref().is_some_and(|id| !overlays.contains(id) || screens.contains(id)))
            .collect();
        list.sort_by(|a, b| a.bounds.min.y.total_cmp(&b.bounds.min.y));
        let mut out = vec![];
        while !list.is_empty() {
            // A row is every frame that starts above the middle of its highest one.
            let middle = list[0].bounds.center().y;
            let (mut row, rest): (Vec<&RNode>, Vec<&RNode>) = list.into_iter().partition(|n| n.bounds.min.y <= middle);
            row.sort_by(|a, b| a.bounds.min.x.total_cmp(&b.bounds.min.x));
            out.extend(row.iter().filter_map(|n| n.doc_id.clone()));
            list = rest;
        }
        out
    }

    /// Where Play starts: the screen holding the selection, else the first flow, else the
    /// first screen.
    pub fn play_from(&self) -> Option<String> {
        let opened = self.opened();
        let selected = self.selection.first().and_then(|id| self.index.get(id)).and_then(|p| self.tree.get(*p.first()?)).filter(|n| self.is_screen(n, &opened));
        if let Some(id) = selected.and_then(|n| n.doc_id.clone()) {
            return Some(id);
        }
        let screens = self.screens();
        screens.iter().find(|id| self.doc.node_by_id(id).and_then(flow_name).is_some()).or(screens.first()).cloned()
    }

    /// The get_flows tool: every screen with what happens on it, the flows from their starting
    /// screens, and what doesn't add up (links to nowhere, screens nothing leads to).
    ///
    /// What instances do is written once, under `components`. `flow` or `ids` narrow the answer to
    /// some screens; `detail` picks `full` or `summary`, and without it an answer over
    /// `FULL_LIMIT` comes as its summary, saying so.
    pub fn flows(&self, args: &Value) -> Result<Value, String> {
        // Screens are the top-level frames, and any nested frame a link opens as one.
        let opened = self.opened();
        let mut screens: Vec<&RNode> = self.tree.iter().filter(|n| self.is_screen(n, &opened)).collect();
        let mut all = vec![];
        linked(&self.tree, &mut all);
        for n in &all {
            for i in n.interactions.iter().filter(|i| i.action.to_screen()) {
                if let Some(t) = i.target.as_deref().and_then(|t| self.link_target(&n.path_id, t)) {
                    if !screens.iter().any(|s| s.path_id == t.path_id) {
                        screens.push(t);
                    }
                }
            }
        }
        let mut reached: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut leads: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for s in &screens {
            let mut links = vec![];
            linked(std::slice::from_ref(*s), &mut links);
            for n in links {
                for i in &n.interactions {
                    *counts.entry(&s.path_id).or_default() += 1;
                    let target = i.target.as_deref().and_then(|t| self.link_target(&n.path_id, t));
                    if let (true, Some(t)) = (i.action.to_screen(), target) {
                        let from = reached.entry(&t.path_id).or_default();
                        if !from.contains(&s.path_id.as_str()) {
                            from.push(&s.path_id);
                        }
                        let to = leads.entry(&s.path_id).or_default();
                        if !to.contains(&t.path_id.as_str()) {
                            to.push(&t.path_id);
                        }
                    }
                }
            }
        }
        let flow_of = |n: &RNode| n.doc_id.as_deref().and_then(|id| self.doc.node_by_id(id)).and_then(flow_name);
        let mut in_flow: HashSet<&str> = HashSet::new();
        // Each flow's name and its screens in the order they are reached, the starting one first.
        let mut flows: Vec<(&str, Vec<&str>)> = vec![];
        for s in &screens {
            let Some(name) = flow_of(s) else { continue };
            let mut seen: Vec<&str> = vec![&s.path_id];
            let mut queue: VecDeque<&str> = VecDeque::from([s.path_id.as_str()]);
            while let Some(at) = queue.pop_front() {
                for t in leads.get(at).into_iter().flatten() {
                    if !seen.contains(t) {
                        seen.push(t);
                        queue.push_back(t);
                    }
                }
            }
            in_flow.extend(seen.iter().copied());
            flows.push((name, seen));
        }
        // Each problem with the top-level node it is in.
        let mut problems: Vec<(&str, String)> = self.doc.children().iter().flat_map(|n| warnings(&self.doc, n).into_iter().map(move |w| (doc::node_id(n), w))).collect();

        // What was asked for.
        let flow = args.get("flow").and_then(|v| v.as_str()).map(str::trim).filter(|f| !f.is_empty());
        let ids: Vec<&str> = args.get("ids").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str()).collect();
        let detail = args.get("detail").and_then(|v| v.as_str());
        if let Some(d) = detail.filter(|d| !["full", "summary"].contains(d)) {
            return Err(format!("no detail called {d}: use full or summary"));
        }
        let narrowed = flow.is_some() || !ids.is_empty();
        match flow {
            Some(_) if !ids.is_empty() => return Err("give `flow` or `ids`, not both".into()),
            Some(f) => {
                let Some(found) = flows.iter().find(|(name, seen)| seen[0] == f || name.to_lowercase() == f.to_lowercase()).cloned() else {
                    let names: Vec<String> = flows.iter().map(|(name, seen)| format!("\"{name}\" ({})", seen[0])).collect();
                    return Err(format!("no flow called {f}. {}", if names.is_empty() { "This document has no named flows.".into() } else { format!("The flows are: {}", names.join(", ")) }));
                };
                screens.retain(|s| found.1.contains(&s.path_id.as_str()));
                flows = vec![found];
            }
            None if !ids.is_empty() => {
                if let Some(id) = ids.iter().find(|id| !screens.iter().any(|s| s.path_id == **id)) {
                    return Err(format!("{id} is not a screen; call get_flows with detail \"summary\" for the list"));
                }
                screens.retain(|s| ids.contains(&s.path_id.as_str()));
                flows.retain(|(_, seen)| seen.iter().any(|s| ids.contains(s)));
            }
            None => {}
        }

        let count: usize = screens.iter().filter_map(|s| counts.get(s.path_id.as_str())).sum();
        let flows: Vec<Value> = flows.iter().map(|(name, seen)| json!({"name": name, "starts_on": seen[0], "screens": seen})).collect();
        let mut rows = vec![];
        let mut used: Vec<&RNode> = vec![];
        for s in &screens {
            let mut o = json!({"id": s.path_id, "name": s.name});
            if let Some(c) = &s.context {
                o["context"] = json!(c);
            }
            if let Some(f) = flow_of(s) {
                o["flow"] = json!(f);
            }
            if let Some(from) = reached.get(s.path_id.as_str()) {
                o["reached_from"] = json!(from);
            }
            self.behaviour(s, None, &mut used).write(&mut o);
            rows.push(o);
        }
        // Components can show others: the list grows while it is read.
        let mut components = Map::new();
        let mut at = 0;
        while at < used.len() {
            let c = used[at];
            let mut o = json!({"name": c.name});
            self.behaviour(c, Some(c), &mut used).write(&mut o);
            components.insert(c.path_id.clone(), o);
            at += 1;
        }
        if narrowed {
            // A component's own problem counts too, where the screens asked for show it.
            let mut roots: HashSet<&str> = screens.iter().map(|s| s.path_id.as_str()).collect();
            let tops = screens.iter().chain(&used).filter_map(|n| self.index.get(&n.path_id)).filter_map(|p| self.tree.get(*p.first()?)?.doc_id.as_deref());
            roots.extend(tops);
            problems.retain(|(root, _)| roots.contains(root));
        }
        let mut problems: Vec<String> = problems.into_iter().map(|(_, p)| p).collect();
        if !counts.is_empty() {
            let lost = screens.iter().filter(|s| s.visible && !reached.contains_key(s.path_id.as_str()) && !in_flow.contains(s.path_id.as_str()));
            // Screens nobody linked yet are one thing to know, however many they are.
            let (alone, half): (Vec<&RNode>, Vec<&RNode>) = lost.copied().partition(|s| !counts.contains_key(s.path_id.as_str()));
            let name = |s: &RNode| format!("{} (\"{}\")", s.path_id, s.name);
            let (alone, one_by_one) = if alone.len() >= GROUP_FROM { (alone, vec![]) } else { (vec![], alone) };
            problems.extend(half.into_iter().chain(one_by_one).map(|s| format!("{}: nothing leads to this screen and no flow starts on it", name(s))));
            if !alone.is_empty() {
                problems.push(format!("{} screens have no links in or out and no flow starts on them: {}", alone.len(), alone.iter().map(|s| name(s)).collect::<Vec<_>>().join(", ")));
            }
        }
        let full = json!({"flows": flows, "screens": rows, "components": components, "interaction_count": count, "problems": problems});
        let size = || serde_json::to_string_pretty(&full).map(|t| t.chars().count()).unwrap_or(0);
        if detail == Some("full") || (detail.is_none() && size() <= FULL_LIMIT) {
            return Ok(full);
        }
        let rows: Vec<Value> = screens
            .iter()
            .map(|s| {
                let mut o = json!({"id": s.path_id, "name": s.name});
                if let Some(n) = counts.get(s.path_id.as_str()) {
                    o["interactions"] = json!(n);
                }
                if let Some(to) = leads.get(s.path_id.as_str()) {
                    // One line: a list of ids takes a line each in what agents read.
                    o["leads_to"] = json!(to.join(", "));
                }
                o
            })
            .collect();
        let mut out = json!({"detail": "summary", "flows": flows, "screens": rows, "interaction_count": count, "problems": problems});
        if detail.is_none() {
            out["note"] = json!(format!(
                "The full answer is {} characters, too long for one read, so this is the summary: no triggers, notes or context. Read the screens you need in full with `ids` (a few at a time){}; `detail`: \"full\" gives everything asked for at any length.",
                size(),
                if flow.is_none() && !flows.is_empty() { " or `flow`" } else { "" }
            ));
        }
        Ok(out)
    }

    /// What `n` and the layers inside it do. An instance that behaves as its component does is
    /// only named, and its component added to `used`. Inside a component (`within`), ids are
    /// written as they come after an instance's own: `q` for `help1/q`.
    fn behaviour<'a>(&'a self, n: &'a RNode, within: Option<&'a RNode>, used: &mut Vec<&'a RNode>) -> Behaviour {
        let mut out = Behaviour::default();
        self.add_behaviour(n, within, used, &mut out);
        out
    }

    fn add_behaviour<'a>(&'a self, n: &'a RNode, within: Option<&'a RNode>, used: &mut Vec<&'a RNode>, out: &mut Behaviour) {
        let id_in = |id: &str| within.map_or(id.to_string(), |c| inside(c, id).unwrap_or(&c.path_id).to_string());
        if within.is_none_or(|c| c.path_id != n.path_id) {
            let main = match &n.component {
                Some(c) => self.rnode_path(c).map(|(m, _)| m),
                None => Some(n).filter(|n| n.reusable),
            };
            if let Some(main) = main {
                let does = self.does(n);
                if does.is_empty() {
                    return;
                }
                if does == self.does(main) {
                    if !used.iter().any(|u| u.path_id == main.path_id) {
                        used.push(main);
                    }
                    out.uses.push(json!({"layer": id_in(&n.path_id), "layer_name": n.name, "component": main.path_id}));
                    return;
                }
            }
        }
        for i in &n.interactions {
            let mut o = json!({"layer": id_in(&n.path_id), "layer_name": n.name});
            if let (Some(o), Value::Object(d)) = (o.as_object_mut(), describe(i)) {
                o.extend(d);
            }
            if let Some(t) = i.target.as_deref().and_then(|t| self.link_target(&n.path_id, t)) {
                o["target"] = json!(id_in(&t.path_id));
                o["target_name"] = json!(t.name);
            }
            out.interactions.push(o);
        }
        for c in &n.children {
            self.add_behaviour(c, within, used, out);
        }
    }

    /// Every interaction in `root`, by ids that read the same in a component and its instances.
    fn does(&self, root: &RNode) -> Vec<(Option<String>, Value)> {
        let mut links = vec![];
        linked(std::slice::from_ref(root), &mut links);
        let mut out = vec![];
        for n in links {
            for i in &n.interactions {
                let mut d = describe(i);
                if let Some(t) = i.target.as_deref().and_then(|t| self.link_target(&n.path_id, t)) {
                    d["target"] = json!(inside(root, &t.path_id));
                }
                out.push((inside(root, &n.path_id).map(String::from), d));
            }
        }
        out
    }

    /// What get_app_state says about flows: enough to know there is something to read.
    pub fn flows_summary(&self) -> Value {
        let mut links = vec![];
        linked(&self.tree, &mut links);
        let flows: Vec<Value> = self.doc.children().iter().filter_map(|n| Some(json!({"name": flow_name(n)?, "starts_on": doc::node_id(n)}))).collect();
        json!({
            "interactions": links.iter().map(|n| n.interactions.len()).sum::<usize>(),
            "flows": flows,
            "read_with": "get_flows (each screen, what every trigger on it does and where it leads; `flow` or `ids` for part of it)"
        })
    }
}

/// An interaction as the tools and the HTML export give it: only what applies to its action.
pub fn describe(i: &Interaction) -> Value {
    let mut o = Map::new();
    match &i.trigger {
        Trigger::Click => drop(o.insert("trigger".into(), json!("click"))),
        Trigger::Hover => drop(o.insert("trigger".into(), json!("hover"))),
        Trigger::Key(k) => {
            o.insert("trigger".into(), json!("key"));
            o.insert("key".into(), json!(k.name()));
        }
        Trigger::Delay(ms) => {
            o.insert("trigger".into(), json!("delay"));
            o.insert("delay".into(), json!(ms));
        }
    }
    o.insert("action".into(), json!(i.action.name()));
    if i.action.to_screen() || i.action.to_layer() {
        o.insert("target".into(), json!(i.target));
    }
    if i.action == Action::Url {
        o.insert("url".into(), json!(i.url));
    }
    if i.action == Action::Overlay {
        o.insert("position".into(), json!(PLACES.iter().find(|p| p.0 == i.place).map(|p| p.1)));
    }
    if i.action.to_screen() && i.transition != Transition::Instant {
        o.insert("transition".into(), json!(i.transition.name()));
        o.insert("duration".into(), json!(i.ms));
    }
    if let Some(n) = &i.note {
        o.insert("note".into(), json!(n));
    }
    Value::Object(o)
}

/// One interaction for get_nodes' outline: `click:navigate>checkout`.
pub fn outline(v: &Value) -> Option<String> {
    let i = parse(v).ok()?;
    let trigger = match &i.trigger {
        Trigger::Click => "click".to_string(),
        Trigger::Hover => "hover".to_string(),
        Trigger::Key(k) => format!("key({})", k.name()),
        Trigger::Delay(ms) => format!("delay({ms})"),
    };
    let to = i.target.filter(|_| i.action.to_screen() || i.action.to_layer()).or(i.url.filter(|_| i.action == Action::Url));
    Some(format!("{trigger}:{}{}", i.action.name(), to.map(|t| format!(">{t}")).unwrap_or_default()))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Two screens and a dialog, a component whose button shows its own tip, and a stray frame.
    pub const SHOP: &str = r##"{"version": "2.22", "children": [
      {"type": "frame", "id": "cart", "name": "Cart", "flow": "Checkout", "x": 0, "y": 0, "width": 400, "height": 300, "layout": "none", "fill": "#FFFFFF", "children": [
        {"type": "rectangle", "id": "pay", "name": "Pay", "x": 20, "y": 20, "width": 100, "height": 40, "fill": "#000000",
         "interactions": [{"trigger": "click", "action": "navigate", "target": "done", "transition": "slide_left", "note": "Only when the card is valid"}]},
        {"type": "rectangle", "id": "del", "name": "Delete", "x": 20, "y": 100, "width": 100, "height": 40, "fill": "#FF0000",
         "interactions": [{"action": "overlay", "target": "sure", "position": "bottom"}]},
        {"type": "ref", "id": "help1", "ref": "help", "x": 200, "y": 20}
      ]},
      {"type": "frame", "id": "done", "name": "Done", "x": 500, "y": 10, "width": 400, "height": 300, "layout": "none", "fill": "#FFFFFF", "children": [
        {"type": "rectangle", "id": "again", "name": "Again", "x": 0, "y": 0, "width": 50, "height": 50, "interactions": [{"action": "back"}]}
      ]},
      {"type": "frame", "id": "sure", "name": "Are you sure?", "x": 1000, "y": 0, "width": 200, "height": 100, "layout": "none", "fill": "#EEEEEE", "children": [
        {"type": "rectangle", "id": "no", "name": "No", "x": 0, "y": 0, "width": 50, "height": 50, "interactions": [{"action": "close"}]}
      ]},
      {"type": "frame", "id": "help", "name": "Help", "reusable": true, "x": 0, "y": 900, "width": 100, "height": 60, "layout": "none", "children": [
        {"type": "rectangle", "id": "q", "name": "Question mark", "x": 0, "y": 0, "width": 30, "height": 30, "fill": "#0000FF", "interactions": [{"action": "toggle", "target": "tip"}]},
        {"type": "rectangle", "id": "tip", "name": "Tip", "x": 40, "y": 0, "width": 60, "height": 60, "fill": "#00FF00", "enabled": false}
      ]},
      {"type": "frame", "id": "lost", "name": "Lost", "x": 0, "y": 500, "width": 400, "height": 300}
    ]}"##;

    fn shop() -> App {
        App::for_test(Document::from_str(SHOP).unwrap())
    }

    #[test]
    fn an_interaction_reads_with_its_defaults_and_says_what_is_wrong() {
        let i = parse(&json!({"target": "a"})).unwrap();
        assert_eq!((i.trigger, i.action, i.transition, i.ms), (Trigger::Click, Action::Navigate, Transition::Instant, DEFAULT_MS));
        assert_eq!(parse(&json!({"trigger": "key", "key": "a", "action": "back"})).unwrap().trigger, Trigger::Key(Key::A));
        assert!(parse(&json!({"trigger": "swipe"})).unwrap_err().contains("click, hover, key, delay"));
        assert!(parse(&json!({"action": "explode"})).unwrap_err().contains("navigate"));
        assert!(parse(&json!({"trigger": "key"})).is_err());
    }

    #[test]
    fn warnings_name_the_layer_and_the_missing_target() {
        let d = Document::from_str(SHOP).unwrap();
        for n in d.children() {
            assert_eq!(warnings(&d, n), Vec::<String>::new());
        }
        let bad = json!({"type": "frame", "id": "x", "children": [{"type": "text", "id": "y", "interactions": [
            {"target": "gone"}, {"action": "overlay"}, {"target": "pay"}, {"action": "url", "url": "file:///etc/passwd"}, {"trigger": "swipe"}]}]});
        let w = warnings(&d, &bad);
        assert_eq!(w.len(), 5, "{w:?}");
        assert!(w[0].starts_with("y: interactions[0]") && w[0].contains("gone"));
        assert!(w[2].contains("rectangle"));
    }

    #[test]
    fn screens_read_like_a_page_without_components_and_overlays() {
        assert_eq!(shop().screens(), ["cart", "done", "lost"]);
    }

    #[test]
    fn play_starts_on_the_selected_screen_or_the_flow() {
        let mut a = shop();
        assert_eq!(a.play_from().as_deref(), Some("cart"));
        a.selection = vec!["again".into()];
        assert_eq!(a.play_from().as_deref(), Some("done"));
        // A component isn't a screen.
        a.selection = vec!["q".into()];
        assert_eq!(a.play_from().as_deref(), Some("cart"));
    }

    #[test]
    fn flows_say_where_everything_leads_and_what_is_left_out() {
        let f = shop().flows(&json!({})).unwrap();
        assert_eq!(f["flows"][0]["name"], "Checkout");
        let ids: Vec<&str> = f["flows"][0]["screens"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
        assert_eq!(ids, ["cart", "done", "sure"]);
        let cart = &f["screens"][0];
        let pay = &cart["interactions"][0];
        assert_eq!((pay["layer"].as_str(), pay["target_name"].as_str(), pay["note"].as_str()), (Some("pay"), Some("Done"), Some("Only when the card is valid")));
        // An instance's behaviour is its component's, written once with the component's own ids.
        assert_eq!(cart["interactions"].as_array().unwrap().len(), 2);
        assert_eq!(cart["uses"], json!([{"layer": "help1", "layer_name": "Help", "component": "help"}]));
        let help = &f["components"]["help"]["interactions"];
        assert_eq!((help[0]["layer"].as_str(), help[0]["target"].as_str()), (Some("q"), Some("tip")));
        assert_eq!(f["interaction_count"], json!(5), "an instance's interactions still count");
        assert_eq!(f["screens"][1]["reached_from"], json!(["cart"]));
        let problems = f["problems"].as_array().unwrap();
        assert!(problems.len() == 1 && problems[0].as_str().unwrap().contains("Lost"), "{problems:?}");
    }

    #[test]
    fn an_instance_that_does_something_else_is_written_out() {
        let mut a = shop();
        a.run_tool("update_nodes", &json!({"updates": [{"id": "help1/q", "properties": {"interactions": [{"target": "done"}]}}]}), 0.0).unwrap();
        let f = a.flows(&json!({"ids": ["cart"]})).unwrap();
        let cart = &f["screens"][0];
        assert!(cart.get("uses").is_none() && f["components"].as_object().unwrap().is_empty(), "{f}");
        assert_eq!((cart["interactions"][2]["layer"].as_str(), cart["interactions"][2]["target"].as_str()), (Some("help1/q"), Some("done")));
    }

    #[test]
    fn components_that_show_others_are_followed() {
        let doc = json!({"version": "2.22", "children": [
            {"type": "frame", "id": "s1", "name": "One", "flow": "Main", "width": 100, "height": 100, "children": [{"type": "ref", "id": "b1", "ref": "bar"}]},
            {"type": "frame", "id": "s2", "name": "Two", "width": 100, "height": 100, "children": [{"type": "ref", "id": "b2", "ref": "bar"}]},
            {"type": "frame", "id": "bar", "name": "Bar", "reusable": true, "width": 50, "height": 20, "children": [{"type": "ref", "id": "t", "ref": "tab"}]},
            {"type": "frame", "id": "tab", "name": "Tab", "reusable": true, "width": 20, "height": 20, "interactions": [{"target": "s2"}]}
        ]});
        let f = App::for_test(Document::from_str(&doc.to_string()).unwrap()).flows(&json!({})).unwrap();
        assert_eq!(f["screens"][1]["uses"][0], json!({"layer": "b2", "layer_name": "Bar", "component": "bar"}));
        assert_eq!(f["components"]["bar"]["uses"][0], json!({"layer": "t", "layer_name": "Tab", "component": "tab"}));
        let tab = &f["components"]["tab"]["interactions"][0];
        assert_eq!((tab["layer"].as_str(), tab["target"].as_str()), (Some("tab"), Some("s2")));
        assert_eq!(f["flows"][0]["screens"], json!(["s1", "s2"]), "links inside components still join the screens");
    }

    #[test]
    fn flows_can_be_read_in_part() {
        let a = shop();
        let names = |f: &Value| f["screens"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let f = a.flows(&json!({"flow": "checkout"})).unwrap();
        assert_eq!(names(&f), ["cart", "done", "sure"]);
        assert_eq!(f["problems"], json!([]), "the stray screen isn't in this flow");
        let f = a.flows(&json!({"ids": ["lost"]})).unwrap();
        assert_eq!((names(&f), f["problems"].as_array().unwrap().len(), f["flows"].as_array().unwrap().len()), (vec!["lost".to_string()], 1, 0));
        assert!(a.flows(&json!({"flow": "Signup"})).unwrap_err().contains("\"Checkout\" (cart)"));
        assert!(a.flows(&json!({"ids": ["pay"]})).unwrap_err().contains("pay is not a screen"));
        assert!(a.flows(&json!({"ids": ["cart"], "flow": "Checkout"})).is_err());
        assert!(a.flows(&json!({"detail": "all"})).is_err());
        let s = a.flows(&json!({"detail": "summary"})).unwrap();
        assert_eq!(s["screens"][0], json!({"id": "cart", "name": "Cart", "interactions": 3, "leads_to": "done, sure"}));
        assert!(s.get("note").is_none() && s.get("components").is_none(), "asked for, it needs no explaining");
    }

    /// A document with a two-screen flow, and `more` beside it.
    fn beside_a_flow(more: Value) -> App {
        let mut children = vec![
            json!({"type": "frame", "id": "s1", "name": "One", "flow": "Main", "width": 400, "height": 300, "children": [
                {"type": "rectangle", "id": "go", "width": 10, "height": 10, "interactions": [{"target": "s2"}]}]}),
            json!({"type": "frame", "id": "s2", "name": "Two", "x": 500, "width": 400, "height": 300}),
        ];
        children.extend(more.as_array().unwrap().iter().cloned());
        App::for_test(Document::from_str(&json!({"version": "2.22", "children": children}).to_string()).unwrap())
    }

    #[test]
    fn titles_bars_and_component_boards_are_not_screens() {
        let mut a = beside_a_flow(json!([
            {"type": "frame", "id": "title", "name": "Row title", "y": 500, "children": [{"type": "text", "id": "t", "content": "Access"}]},
            {"type": "frame", "id": "bar", "name": "Status bar", "y": 600, "width": 1920, "height": 28},
            {"type": "frame", "id": "board", "name": "Components", "y": 700, "width": 900, "height": 900, "children": [
                {"type": "frame", "id": "part", "name": "Part", "reusable": true, "width": 200, "height": 200,
                 "interactions": [{"target": "s1"}]}]}
        ]));
        let f = a.flows(&json!({})).unwrap();
        assert_eq!((f["screens"].as_array().unwrap().len(), &f["problems"]), (2, &json!([])), "{f}");
        assert_eq!(a.screens(), ["s1", "s2"], "Play doesn't stop on them either");
        a.selection = vec!["t".into()];
        assert_eq!(a.play_from().as_deref(), Some("s1"));
        // A link to one, or something it does, makes it a screen again.
        a.run_tool("update_nodes", &json!({"updates": [
            {"id": "s2", "properties": {"interactions": [{"target": "bar"}]}},
            {"id": "title", "properties": {"interactions": [{"target": "s1"}]}}]}), 0.0).unwrap();
        let f = a.flows(&json!({})).unwrap();
        let ids: Vec<&str> = f["screens"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["s1", "s2", "title", "bar"]);
        assert!(f["problems"].as_array().unwrap().len() == 1 && f["problems"][0].as_str().unwrap().starts_with("title "), "{}", f["problems"]);
    }

    #[test]
    fn screens_nobody_linked_are_one_problem() {
        let lone = |n: usize| (0..n).map(|i| json!({"type": "frame", "id": format!("l{i}"), "name": format!("Lone {i}"), "y": 500 * (i + 1), "width": 400, "height": 300})).collect::<Vec<_>>();
        let problems = |more: Vec<Value>| beside_a_flow(json!(more)).flows(&json!({})).unwrap()["problems"].as_array().unwrap().clone();
        assert_eq!(problems(lone(3)).len(), 3);
        let mut more = lone(4);
        more.push(json!({"type": "frame", "id": "half", "name": "Half", "y": 5000, "width": 400, "height": 300, "interactions": [{"target": "s1"}]}));
        let p = problems(more);
        assert_eq!(p.len(), 2, "a screen that leads somewhere is still named on its own: {p:?}");
        assert!(p[0].as_str().unwrap().starts_with("half "));
        assert!(p[1].as_str().unwrap().starts_with("4 screens") && p[1].as_str().unwrap().contains("l3 (\"Lone 3\")"));
    }

    #[test]
    fn an_answer_too_long_to_read_comes_as_its_summary() {
        let mut a = shop();
        let long = "x".repeat(FULL_LIMIT);
        a.run_tool("update_nodes", &json!({"updates": [{"id": "done", "properties": {"context": long}}]}), 0.0).unwrap();
        let f = a.flows(&json!({})).unwrap();
        assert_eq!(f["detail"], "summary");
        assert!(f["note"].as_str().unwrap().contains("`flow`"), "{}", f["note"]);
        assert_eq!(f["problems"].as_array().unwrap().len(), 1, "problems are never left out");
        assert!(a.flows(&json!({"ids": ["cart"]})).unwrap().get("detail").is_none(), "the rest still reads in full");
        assert_eq!(a.flows(&json!({"detail": "full"})).unwrap()["screens"][1]["context"].as_str().unwrap().len(), FULL_LIMIT);
    }

    #[test]
    fn a_target_is_the_nearest_layer_with_that_id() {
        let has = |id: &str| ["card/menu", "menu", "card/row/menu", "page"].contains(&id);
        let component = |id: &str| (id == "card").then_some("banner");
        let to = |from, target| resolve(from, target, has, component);
        assert_eq!(to("card/button", "menu").as_deref(), Some("card/menu"));
        assert_eq!(to("card/row/button", "menu").as_deref(), Some("card/row/menu"));
        assert_eq!(to("button", "menu").as_deref(), Some("menu"));
        assert_eq!(to("card/button", "page").as_deref(), Some("page"));
        assert_eq!(to("card/close", "banner").as_deref(), Some("card"), "the component's id is this instance");
        assert_eq!(to("card/close", "gone"), None);
    }

    #[test]
    fn copies_link_to_each_other_and_not_to_the_originals() {
        let mut a = shop();
        a.selection = vec!["cart".into(), "done".into()];
        let made = crate::actions::duplicate_in_place(&mut a);
        let copy = a.doc.node_by_id(&made[0]).unwrap();
        assert_eq!(copy["children"][0]["interactions"][0]["target"], json!(made[1]), "the copied screen opens the copied one");
        assert_eq!(copy["children"][1]["interactions"][0]["target"], json!("sure"), "what wasn't copied stays linked");
    }
}
