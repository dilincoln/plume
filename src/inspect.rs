//! Exact structure for the read tools. Every computed box is `bounds`, relative to the node's
//! parent (the same space as its `x`/`y`), so it can't collide with the `layout` property of the
//! document format. Instances can be expanded into what they really show, with path ids
//! (`inst/layer`, `inst/inner/layer`) that the editing tools accept. `clipped` says when a
//! clipping ancestor hides part or all of a node.

use crate::app::App;
use crate::doc;
use crate::model::{BuildCtx, Dim, Kind, RNode};
use eframe::egui::Rect;
use serde_json::{json, Map, Value};

/// A box as JSON, rounded to hundredths of a pixel.
pub fn rect_json(r: Rect) -> Value {
    // `+ 0.0` turns -0.0 into 0.0.
    let q = |v: f32| ((v as f64) * 100.0).round() / 100.0 + 0.0;
    json!({"x": q(r.min.x), "y": q(r.min.y), "width": q(r.width()), "height": q(r.height())})
}

/// A render node's box on the canvas.
pub fn world_rect(n: &RNode) -> Rect {
    n.xf.bounds_of(n.size.x, n.size.y)
}

/// A render node's box in its parent's space (the canvas at root level).
pub fn local_rect(n: &RNode, parent: Option<&RNode>) -> Rect {
    match parent {
        Some(p) => p.xf.inverse().mul(&n.xf).bounds_of(n.size.x, n.size.y),
        None => world_rect(n),
    }
}

/// How much of a box (on the canvas) a clip region hides: None when it is all inside.
pub fn clipped(r: Rect, clip: Option<Rect>) -> Option<&'static str> {
    let c = clip?;
    // Half a pixel of slack, so a child flush with its parent's edge isn't reported.
    const E: f32 = 0.5;
    if r.min.x >= c.max.x - E || r.max.x <= c.min.x + E || r.min.y >= c.max.y - E || r.max.y <= c.min.y + E {
        return Some("full");
    }
    if c.expand(E).contains_rect(r) {
        None
    } else {
        Some("partial")
    }
}

/// The region the clipping frames of `ancestors` leave visible (None: nothing clips).
fn clip_of(ancestors: &[&RNode]) -> Option<Rect> {
    ancestors.iter().filter(|a| a.clip).map(|a| world_rect(a)).reduce(|a, b| a.intersect(b))
}

fn narrow(clip: Option<Rect>, n: &RNode) -> Option<Rect> {
    if !n.clip {
        return clip;
    }
    let r = world_rect(n);
    Some(clip.map_or(r, |c| c.intersect(r)))
}

/// Find a node by its (path) id in a document node, expanding instances on the way. Returns the
/// node as its instance shows it (overrides applied) and the path id of the instance it is in.
fn find_expanded(bc: &BuildCtx, v: &Value, prefix: Option<&str>, target: &str, depth: usize) -> Option<(Value, Option<String>)> {
    if depth > 48 {
        return None;
    }
    let id = doc::node_id(v);
    let me = match prefix {
        Some(p) => format!("{p}/{id}"),
        None => id.to_string(),
    };
    if me == target {
        return Some((v.clone(), prefix.map(String::from)));
    }
    if doc::node_type(v) == "ref" {
        // Only a path that runs through this instance can be inside it.
        if !target.starts_with(&format!("{me}/")) {
            return None;
        }
        let base = bc.expand_ref(v)?;
        let kids = base.get("children")?.as_array()?;
        return kids.iter().find_map(|c| find_expanded(bc, c, Some(&me), target, depth + 1));
    }
    let kids = v.get("children")?.as_array()?;
    kids.iter().find_map(|c| find_expanded(bc, c, prefix, target, depth + 1))
}

/// A node with every instance in it (itself included) expanded into its component's contents,
/// down to `max` levels: ids become path ids, `ref` stays, `descendants` is applied and dropped,
/// and the component's own type is given as `component_type`.
fn resolve(bc: &BuildCtx, v: &Value, prefix: Option<&str>, level: usize, max: usize) -> Value {
    let id = doc::node_id(v).to_string();
    let me = match prefix {
        Some(p) => format!("{p}/{id}"),
        None => id.clone(),
    };
    if doc::node_type(v) == "ref" && level <= max && level < 48 {
        if let Some(base) = bc.expand_ref(v) {
            let mut out = Map::new();
            out.insert("id".into(), json!(me));
            out.insert("type".into(), json!("ref"));
            if let Some(r) = v.get("ref") {
                out.insert("ref".into(), r.clone());
            }
            out.insert("component_type".into(), json!(doc::node_type(&base)));
            if let Value::Object(bo) = base {
                for (k, val) in bo {
                    match k.as_str() {
                        "id" | "type" | "ref" | "descendants" | "reusable" => {}
                        "children" => {
                            let kids = val.as_array().map(|a| a.iter().map(|c| resolve(bc, c, Some(&me), level + 1, max)).collect()).unwrap_or_default();
                            out.insert(k, Value::Array(kids));
                        }
                        _ => {
                            out.insert(k, val);
                        }
                    }
                }
            }
            return Value::Object(out);
        }
    }
    let mut v = v.clone();
    if let Value::Object(o) = &mut v {
        o.insert("id".into(), json!(me));
        // One level past `max` still gets path ids, for the outline of truncated children.
        if level <= max {
            if let Some(Value::Array(ch)) = o.get_mut("children") {
                for c in ch.iter_mut() {
                    *c = resolve(bc, c, prefix, level + 1, max);
                }
            }
        }
    }
    v
}

/// What a get_nodes call asks for.
pub struct ReadOpts {
    pub depth: usize,
    pub resolve_instances: bool,
    pub include_bounds: bool,
}

impl App {
    /// The render nodes from the root down to `id` (a document id or a path id into instances).
    pub fn rnode_chain(&self, id: &str) -> Option<Vec<&RNode>> {
        if let Some(path) = self.index.get(id) {
            let mut list = &self.tree;
            let mut out = Vec::new();
            for &i in path {
                let n = list.get(i)?;
                out.push(n);
                list = &n.children;
            }
            return Some(out);
        }
        let (first, _) = id.split_once('/')?;
        let mut chain = self.rnode_chain(first)?;
        fn find<'a>(n: &'a RNode, id: &str, out: &mut Vec<&'a RNode>) -> bool {
            for c in &n.children {
                out.push(c);
                if c.path_id == id || find(c, id, out) {
                    return true;
                }
                out.pop();
            }
            false
        }
        let root = *chain.last()?;
        let mut tail = Vec::new();
        if !find(root, id, &mut tail) {
            return None;
        }
        chain.extend(tail);
        Some(chain)
    }

    /// `bounds` (relative to the parent) and, for a nested node, `world_bounds` (on the canvas).
    pub fn bounds_entry(&self, id: &str) -> Map<String, Value> {
        let mut o = Map::new();
        let Some(chain) = self.rnode_chain(id) else {
            o.insert("bounds".into(), Value::Null);
            return o;
        };
        let n = chain[chain.len() - 1];
        let parent = chain.len().checked_sub(2).map(|i| chain[i]);
        o.insert("bounds".into(), rect_json(local_rect(n, parent)));
        if parent.is_some() {
            o.insert("world_bounds".into(), rect_json(world_rect(n)));
        }
        o
    }

    /// `{"id": id, "bounds": ..., "world_bounds": ...}` for the editing tools' answers.
    pub fn id_with_bounds(&self, id: &str) -> Value {
        let mut o = Map::new();
        o.insert("id".into(), json!(id));
        o.extend(self.bounds_entry(id));
        Value::Object(o)
    }

    /// One node for get_nodes: its JSON (instances expanded when asked), children past `depth`
    /// summarised, and `bounds` / `clipped` on it and on every node returned inside it.
    pub fn read_node(&self, id: &str, opts: &ReadOpts) -> Result<Value, String> {
        let bc = BuildCtx::new(&self.doc);
        let (raw, prefix) = match self.doc.node_by_id(id) {
            Some(n) => (n.clone(), None),
            None => {
                let first = id.split_once('/').map(|(a, _)| a).ok_or("no node with this id")?;
                let root = self.doc.node_by_id(first).ok_or("no node with this id")?;
                find_expanded(&bc, root, None, id, 0).ok_or("no node with this path id (each step after the first must be inside an instance)")?
            }
        };
        let mut v = if opts.resolve_instances {
            resolve(&bc, &raw, prefix.as_deref(), 0, opts.depth)
        } else {
            let mut v = raw;
            if prefix.is_some() {
                v["id"] = json!(id);
            }
            v
        };
        v = crate::tools::truncate_depth(&v, opts.depth);
        let chain = self.rnode_chain(id);
        if let Value::Object(o) = &mut v {
            let parent = match (&chain, self.doc.node_by_id(id)) {
                (_, Some(_)) => self.doc.parent_id(id),
                (Some(c), None) if c.len() >= 2 => Some(c[c.len() - 2].path_id.clone()),
                _ => None,
            };
            if let Some(p) = parent {
                o.insert("parent_id".into(), json!(p));
            }
        }
        match &chain {
            Some(chain) => {
                let n = chain[chain.len() - 1];
                let ancestors = &chain[..chain.len() - 1];
                let parent = ancestors.last().copied();
                // A turned-off ancestor hides this node and everything inside it.
                let hidden_by = ancestors.iter().find(|a| !a.visible).map(|a| a.path_id.as_str());
                if opts.include_bounds && parent.is_some() && hidden_by.is_none() && n.visible {
                    v["world_bounds"] = rect_json(world_rect(n));
                }
                attach(&mut v, n, parent, clip_of(ancestors), hidden_by, opts.include_bounds);
            }
            None => {
                if opts.include_bounds {
                    v["bounds"] = Value::Null;
                }
            }
        }
        Ok(v)
    }

    /// find_nodes: layers whose name contains `name_contains` (any case) and whose type is `kind`,
    /// in the document or inside `within`, with or without the contents of instances. Layers that
    /// aren't drawn (turned off, or inside a turned-off layer) come without a box, marked
    /// `enabled: false` or `hidden_by`.
    pub fn find_nodes(&self, name_contains: &str, kind: Option<&str>, within: Option<&str>, include_instances: bool, limit: usize) -> Result<Value, String> {
        struct Search<'q> {
            q: String,
            kind: Option<&'q str>,
            inst: bool,
            limit: usize,
            found: Vec<Value>,
            total: usize,
        }
        fn walk(n: &RNode, parent: Option<&RNode>, hidden_by: Option<&str>, s: &mut Search) {
            let type_ok = match s.kind {
                None => true,
                Some(k) => n.type_name == k || (k == "icon" && n.type_name == "icon_font") || (k == "note" && n.type_name == "sticky_note") || (k == "instance" && n.is_instance),
            };
            if type_ok && (s.q.is_empty() || n.name.to_lowercase().contains(&s.q)) {
                s.total += 1;
                if s.found.len() < s.limit {
                    let mut row = json!({"id": n.path_id, "name": n.name, "type": n.type_name});
                    if let Some(p) = parent {
                        row["parent_id"] = json!(p.path_id);
                    }
                    if let Some(c) = &n.component {
                        row["ref"] = json!(c);
                    }
                    if n.visible && hidden_by.is_none() {
                        row["bounds"] = rect_json(local_rect(n, parent));
                        if parent.is_some() {
                            row["world_bounds"] = rect_json(world_rect(n));
                        }
                    }
                    if !n.visible {
                        row["enabled"] = json!(false);
                    }
                    if let Some(h) = hidden_by {
                        row["hidden_by"] = json!(h);
                    }
                    s.found.push(row);
                }
            }
            if n.is_instance && !s.inst {
                return;
            }
            let inner = hidden_by.map(String::from).or_else(|| (!n.visible).then(|| n.path_id.clone()));
            for c in &n.children {
                walk(c, Some(n), inner.as_deref(), s);
            }
        }
        let mut s = Search { q: name_contains.to_lowercase(), kind, inst: include_instances, limit, found: Vec::new(), total: 0 };
        match within {
            Some(w) => {
                let chain = self.rnode_chain(w).ok_or_else(|| format!("no node with id {w}"))?;
                let root = chain[chain.len() - 1];
                // Searching inside an instance means searching its contents.
                s.inst = include_instances || root.is_instance;
                let hidden_by = chain.iter().find(|a| !a.visible).map(|a| a.path_id.clone());
                for c in &root.children {
                    walk(c, Some(root), hidden_by.as_deref(), &mut s);
                }
            }
            None => {
                for n in &self.tree {
                    walk(n, None, None, &mut s);
                }
            }
        }
        Ok(json!({"matches": s.total, "nodes": s.found, "truncated": s.total > s.found.len()}))
    }
}

/// Put `bounds` and `clipped` on a returned node and on every child (and child outline row) it
/// carries, matching them to the render tree by (path) id. A node that isn't drawn because it is
/// turned off gets `enabled: false` and no box; the nodes inside it get `hidden_by` (the id of the
/// outermost turned-off ancestor) and no box either. `clipped` is only for a clipping ancestor.
fn attach(v: &mut Value, n: &RNode, parent: Option<&RNode>, clip: Option<Rect>, hidden_by: Option<&str>, bounds: bool) {
    let Value::Object(o) = v else { return };
    let off = !n.visible;
    if hidden_by.is_none() && !off {
        if bounds {
            o.insert("bounds".into(), rect_json(local_rect(n, parent)));
        }
        if let Some(c) = clipped(world_rect(n), clip) {
            o.insert("clipped".into(), json!(c));
        }
    } else {
        for k in ["bounds", "world_bounds", "clipped"] {
            o.remove(k);
        }
        if off {
            o.entry("enabled").or_insert(json!(false));
        }
        if let Some(h) = hidden_by {
            o.insert("hidden_by".into(), json!(h));
        }
    }
    let inner = narrow(clip, n);
    let kids_hidden: Option<String> = hidden_by.map(String::from).or_else(|| off.then(|| n.path_id.clone()));
    for key in ["children", "child_outline"] {
        if let Some(Value::Array(ch)) = o.get_mut(key) {
            for c in ch.iter_mut() {
                let cid = c.get("id").and_then(|i| i.as_str()).unwrap_or("");
                if let Some(rc) = n.children.iter().find(|k| k.path_id == cid) {
                    attach(c, rc, Some(n), inner, kids_hidden.as_deref(), bounds);
                }
            }
        }
    }
}

/// get_nodes' outline: one line per node, indented two spaces a level:
/// `<id> <type> "<name>" [layout] [ref:<component>] x,y wxh [enabled:false] [hidden_by:<id>]
/// [clipped:<kind>] ["<text, first 60 characters>"] [<trigger>:<action>><target>]`, and `(+N children)` where `depth` stops.
/// After the size come how each side is sized (`w:<mode> h:<mode>`, a side left out when it is
/// its type's default) and `clip` for a frame that clips its children, read from the render node
/// `n` (matched to the JSON by path id) so they say what the layout really did.
pub fn outline(v: &Value, n: Option<&RNode>, level: usize, out: &mut String) {
    use std::fmt::Write;
    let q = |v: f64| {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let t = doc::node_type(v);
    let _ = write!(out, "{}{} {} \"{}\"", "  ".repeat(level), doc::node_id(v), t, doc::display_name(v).replace('"', "\\\""));
    let shape = v.get("component_type").and_then(|c| c.as_str()).unwrap_or(t);
    if shape == "frame" && (t != "ref" || v.get("component_type").is_some()) {
        let _ = write!(out, " {}", v.get("layout").and_then(|l| l.as_str()).unwrap_or("horizontal"));
    }
    if let Some(r) = v.get("ref").and_then(|r| r.as_str()) {
        let _ = write!(out, " ref:{r}");
    }
    if let Some(b) = v.get("bounds").filter(|b| b.is_object()) {
        let g = |k: &str| b.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
        let _ = write!(out, " {},{} {}x{}", q(g("x")), q(g("y")), q(g("width")), q(g("height")));
    }
    if let Some(n) = n {
        for (side, d) in [("w", n.w), ("h", n.h)] {
            let mode = sizing_mode(n, d);
            if mode != default_mode(n) {
                let _ = write!(out, " {side}:{mode}");
            }
        }
        if n.clip {
            out.push_str(" clip");
        }
    }
    if v.get("enabled").and_then(|e| e.as_bool()) == Some(false) {
        out.push_str(" enabled:false");
    }
    if let Some(h) = v.get("hidden_by").and_then(|h| h.as_str()) {
        let _ = write!(out, " hidden_by:{h}");
    }
    if let Some(c) = v.get("clipped").and_then(|c| c.as_str()) {
        let _ = write!(out, " clipped:{c}");
    }
    if t == "text" || t == "note" {
        if let Some(c) = v.get("content").and_then(|c| c.as_str()) {
            let short: String = c.chars().take(60).collect();
            let more = if c.chars().count() > 60 { "…" } else { "" };
            let _ = write!(out, " \"{}{more}\"", short.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"));
        }
    }
    for i in v.get("interactions").and_then(|i| i.as_array()).into_iter().flatten().filter_map(crate::flow::outline) {
        let _ = write!(out, " {i}");
    }
    match (v.get("children"), v.get("child_outline").and_then(|c| c.as_array())) {
        (_, Some(rows)) => {
            let _ = writeln!(out, " (+{} children)", rows.len());
        }
        (Some(Value::Array(ch)), _) => {
            out.push('\n');
            for c in ch {
                let cid = c.get("id").and_then(|i| i.as_str()).unwrap_or("");
                let rc = n.and_then(|n| n.children.iter().find(|k| k.path_id == cid));
                outline(c, rc, level + 1, out);
            }
        }
        _ => out.push('\n'),
    }
}

/// How one side of a node is sized: `fixed`, `fill` (fill_container), `hug` (fit_content) or
/// `text` (a text layer sized by its text growth).
fn sizing_mode(n: &RNode, d: Dim) -> &'static str {
    match d {
        Dim::Fixed(_) => "fixed",
        Dim::Fill(_) => "fill",
        Dim::Fit(_) if n.kind == Kind::Text => "text",
        Dim::Fit(_) => "hug",
    }
}

/// The sizing a type gets when the file says nothing: frames and groups hug their content, text
/// follows its text, everything else has a fixed size.
fn default_mode(n: &RNode) -> &'static str {
    match n.kind {
        Kind::Frame | Kind::Group => "hug",
        Kind::Text => "text",
        _ => "fixed",
    }
}
