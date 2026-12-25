//! Editing commands.

use crate::app::{App, BIG_NUDGE, SMALL_NUDGE};
use crate::doc::{self, reassign_ids};
use crate::geom::Affine;
use eframe::egui::{pos2, Pos2, Rect};
use serde_json::{json, Value};

/// Selected ids ordered by their position in the document (top to bottom of the layer list).
fn ordered_selection(app: &App) -> Vec<String> {
    let mut v: Vec<(Vec<usize>, String)> = app.selection.iter().filter_map(|id| Some((app.doc.find_path(id)?, id.clone()))).collect();
    v.sort();
    v.into_iter().map(|x| x.1).collect()
}

pub fn delete(app: &mut App, now: f64) {
    if app.selection.is_empty() {
        return;
    }
    app.checkpoint("", now);
    let mut paths: Vec<Vec<usize>> = app.selection.iter().filter_map(|id| app.doc.find_path(id)).collect();
    paths.sort();
    for p in paths.iter().rev() {
        app.doc.remove(p);
    }
    app.selection.clear();
    app.touch();
}

/// Copies placed right after their originals, at the same spot; selects the copies.
pub fn duplicate_in_place(app: &mut App) -> Vec<String> {
    let ids = ordered_selection(app);
    let mut new_ids = Vec::new();
    let mut copies: Vec<Value> = ids.iter().filter_map(|id| app.doc.node_by_id(id).cloned()).collect();
    reassign_ids(&mut copies);
    for (id, copy) in ids.iter().zip(copies).rev() {
        let Some(path) = app.doc.find_path(id) else { continue };
        new_ids.push(doc::node_id(&copy).to_string());
        let (last, parent) = path.split_last().unwrap();
        app.doc.insert(parent, last + 1, copy);
    }
    new_ids.reverse();
    app.selection = new_ids.clone();
    app.touch();
    new_ids
}

pub fn duplicate(app: &mut App, now: f64) {
    if app.selection.is_empty() {
        return;
    }
    app.checkpoint("", now);
    let single_root_frame = app.selection.len() == 1
        && app.doc.parent_id(&app.selection[0]).is_none()
        && app.doc.node_by_id(&app.selection[0]).map(|n| doc::node_type(n) == "frame").unwrap_or(false);
    let orig = app.selection.first().cloned();
    let new_ids = duplicate_in_place(app);
    if single_root_frame {
        // Place it in empty canvas space to the right, 40 px from the original.
        if let (Some(o), Some(nid)) = (orig.and_then(|o| app.rnode(&o).cloned()), new_ids.first()) {
            let ob = o.xf.bounds_of(o.size.x, o.size.y);
            let mut x = ob.max.x + 40.0;
            let others: Vec<Rect> = app.tree.iter().map(|n| n.xf.bounds_of(n.size.x, n.size.y)).collect();
            loop {
                let cand = Rect::from_min_size(pos2(x, ob.min.y), ob.size());
                match others.iter().find(|r| r.intersects(cand)) {
                    Some(r) => x = r.max.x + 40.0,
                    None => break,
                }
            }
            let y = ob.min.y;
            app.edit_node(nid, |n| {
                n.insert("x".into(), json!(x.round()));
                n.insert("y".into(), json!(y.round()));
            });
        }
    }
}

pub fn select_all(app: &mut App) {
    let parent = app.selection.first().and_then(|id| app.doc.parent_id(id));
    let list: Vec<String> = match parent.as_deref().and_then(|p| app.doc.node_by_id(p)) {
        Some(p) => p.get("children").and_then(|c| c.as_array()).map(|a| a.iter().map(|c| doc::node_id(c).to_string()).collect()).unwrap_or_default(),
        None => app.doc.children().iter().map(|c| doc::node_id(c).to_string()).collect(),
    };
    app.selection = list;
}

pub fn select_parent(app: &mut App) {
    let parents: Vec<String> = app.selection.iter().filter_map(|id| app.doc.parent_id(id)).collect();
    if !parents.is_empty() {
        let mut p = parents;
        p.dedup();
        app.selection = p;
    }
}

pub fn select_children(app: &mut App) {
    let mut out = Vec::new();
    for id in &app.selection {
        if let Some(n) = app.doc.node_by_id(id) {
            if let Some(c) = n.get("children").and_then(|c| c.as_array()) {
                out.extend(c.iter().map(|c| doc::node_id(c).to_string()));
            }
        }
    }
    if !out.is_empty() {
        for id in &app.selection.clone() {
            app.expanded.insert(id.clone());
        }
        app.selection = out;
    }
}

pub fn nudge(app: &mut App, dx: f32, dy: f32, big: bool, now: f64) {
    if app.selection.is_empty() {
        return;
    }
    let step = if big { BIG_NUDGE } else { SMALL_NUDGE };
    let ids = app.selection.clone();
    // In a flex layout the arrows reorder instead.
    if ids.iter().all(|id| app.in_flex(id)) {
        app.checkpoint("reorder", now);
        for id in ids {
            let horizontal = app.rparent(&id).and_then(|p| p.layout) == Some(crate::model::Axis::Horizontal);
            let dir = if horizontal { dx } else { dy };
            if dir == 0.0 {
                continue;
            }
            move_in_list(app, &id, if dir > 0.0 { 1 } else { -1 });
        }
        return;
    }
    app.checkpoint("nudge", now);
    for id in ids {
        if app.in_flex(&id) {
            continue;
        }
        let inv = app.parent_xf(&id).inverse();
        let d = inv.apply_vec(eframe::egui::vec2(dx * step, dy * step));
        app.edit_node(&id, |n| {
            let x = n.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32 + d.x;
            let y = n.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32 + d.y;
            n.insert("x".into(), json!(round2(x)));
            n.insert("y".into(), json!(round2(y)));
        });
    }
}

fn round2(v: f32) -> f64 {
    ((v as f64) * 100.0).round() / 100.0
}

fn move_in_list(app: &mut App, id: &str, delta: i32) {
    let Some(path) = app.doc.find_path(id) else { return };
    let (last, parent) = path.split_last().unwrap();
    let len = app.doc.list_len(parent) as i32;
    let target = (*last as i32 + delta).clamp(0, len - 1) as usize;
    if target == *last {
        return;
    }
    let parent = parent.to_vec();
    if let Some(n) = app.doc.remove(&path) {
        app.doc.insert(&parent, target, n);
        app.touch();
    }
}

/// Layer order: in the document, later children draw on top.
pub fn reorder(app: &mut App, to_front: bool, all_the_way: bool, now: f64) {
    if app.selection.is_empty() {
        return;
    }
    app.checkpoint("", now);
    let ids = ordered_selection(app);
    let iter: Vec<String> = if to_front { ids.into_iter().rev().collect() } else { ids };
    for id in iter {
        let Some(path) = app.doc.find_path(&id) else { continue };
        let (last, parent) = path.split_last().unwrap();
        let len = app.doc.list_len(parent);
        let target = match (to_front, all_the_way) {
            (true, true) => len - 1,
            (true, false) => (*last + 1).min(len - 1),
            (false, true) => 0,
            (false, false) => last.saturating_sub(1),
        };
        let parent = parent.to_vec();
        if let Some(n) = app.doc.remove(&path) {
            app.doc.insert(&parent, target, n);
        }
    }
    app.touch();
}

/// Wrap the selection (same parent) in a group, or a frame with `as_frame`.
pub fn group(app: &mut App, as_frame: bool, now: f64) {
    let ids = ordered_selection(app);
    if ids.is_empty() {
        return;
    }
    let parent = app.doc.parent_id(&ids[0]);
    if ids.iter().any(|id| app.doc.parent_id(id) != parent) {
        return;
    }
    let parent_in_flex = parent.as_deref().and_then(|p| app.rnode(p)).map(|p| p.layout.is_some()).unwrap_or(false);
    // Local positions and bounds of each node inside the shared parent.
    let pinv = parent.as_deref().and_then(|p| app.rnode(p)).map(|p| p.xf.inverse()).unwrap_or(Affine::IDENTITY);
    let mut bounds = Rect::NOTHING;
    let mut locals = Vec::new();
    for id in &ids {
        let Some(n) = app.rnode(id) else { continue };
        let origin = pinv.apply(n.xf.apply(Pos2::ZERO));
        let b = pinv.mul(&n.xf).bounds_of(n.size.x, n.size.y);
        bounds = bounds.union(b);
        locals.push((id.clone(), origin));
    }
    if !bounds.is_finite() {
        return;
    }
    app.checkpoint("", now);
    let mut paths: Vec<Vec<usize>> = ids.iter().filter_map(|id| app.doc.find_path(id)).collect();
    paths.sort();
    let insert_at = *paths.last().unwrap().last().unwrap() + 1 - paths.len();
    let ppath = paths[0][..paths[0].len() - 1].to_vec();
    let mut children = Vec::new();
    for p in paths.iter().rev() {
        if let Some(mut n) = app.doc.remove(p) {
            let id = doc::node_id(&n).to_string();
            if let Some((_, o)) = locals.iter().find(|(i, _)| *i == id) {
                if let Some(obj) = n.as_object_mut() {
                    obj.insert("x".into(), json!(round2(o.x - bounds.min.x)));
                    obj.insert("y".into(), json!(round2(o.y - bounds.min.y)));
                }
            }
            children.push(n);
        }
    }
    children.reverse();
    let gid = doc::new_id();
    let mut g = if as_frame {
        json!({"type": "frame", "id": gid, "name": "Frame", "layout": "none", "width": bounds.width().round(), "height": bounds.height().round(), "children": children})
    } else {
        json!({"type": "group", "id": gid, "name": "Group", "children": children})
    };
    if !parent_in_flex {
        g["x"] = json!(round2(bounds.min.x));
        g["y"] = json!(round2(bounds.min.y));
    }
    app.doc.insert(&ppath, insert_at, g);
    app.selection = vec![gid.clone()];
    app.expanded.insert(gid);
    app.touch();
}

pub fn ungroup(app: &mut App, now: f64) {
    let ids = ordered_selection(app);
    let targets: Vec<String> = ids
        .into_iter()
        .filter(|id| app.doc.node_by_id(id).map(|n| matches!(doc::node_type(n), "group" | "frame")).unwrap_or(false))
        .collect();
    if targets.is_empty() {
        return;
    }
    app.checkpoint("", now);
    let mut new_sel = Vec::new();
    for id in targets.iter().rev() {
        // Children keep their place on screen: use their laid-out positions in the group's parent.
        let pinv = app.parent_xf(id).inverse();
        let child_pos: Vec<(String, Pos2)> = app
            .rnode(id)
            .map(|g| g.children.iter().filter_map(|c| Some((c.doc_id.clone()?, pinv.apply(c.xf.apply(Pos2::ZERO))))).collect())
            .unwrap_or_default();
        let parent_flex = app.rparent(id).map(|p| p.layout.is_some()).unwrap_or(false);
        let Some(path) = app.doc.find_path(id) else { continue };
        let Some(g) = app.doc.remove(&path) else { continue };
        let (last, parent) = path.split_last().unwrap();
        let parent = parent.to_vec();
        let kids = g.get("children").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        for (i, mut k) in kids.into_iter().enumerate() {
            let kid = doc::node_id(&k).to_string();
            if let (Some(obj), Some((_, p))) = (k.as_object_mut(), child_pos.iter().find(|(c, _)| *c == kid)) {
                if !parent_flex {
                    obj.insert("x".into(), json!(round2(p.x)));
                    obj.insert("y".into(), json!(round2(p.y)));
                }
            }
            new_sel.push(kid);
            app.doc.insert(&parent, last + i, k);
        }
    }
    app.selection = new_sel;
    app.touch();
}

pub fn add_layout(app: &mut App, now: f64) {
    let ids = app.selection.clone();
    if ids.is_empty() {
        return;
    }
    let single_frame = ids.len() == 1 && app.doc.node_by_id(&ids[0]).map(|n| doc::node_type(n) == "frame").unwrap_or(false);
    if !single_frame {
        group(app, true, now);
    } else {
        app.checkpoint("", now);
    }
    let Some(fid) = app.selection.first().cloned() else { return };
    app.ensure_layout_now();
    // Pick the direction the children are spread along, and keep their visual order.
    let (horizontal, order, gap) = match app.rnode(&fid) {
        Some(f) => {
            let mut kids: Vec<(String, Rect)> = f.children.iter().filter_map(|c| Some((c.doc_id.clone()?, c.xf.bounds_of(c.size.x, c.size.y)))).collect();
            let spread_x = kids.iter().map(|k| k.1.center().x).fold(f32::MIN, f32::max) - kids.iter().map(|k| k.1.center().x).fold(f32::MAX, f32::min);
            let spread_y = kids.iter().map(|k| k.1.center().y).fold(f32::MIN, f32::max) - kids.iter().map(|k| k.1.center().y).fold(f32::MAX, f32::min);
            let horizontal = spread_x >= spread_y;
            if horizontal {
                kids.sort_by(|a, b| a.1.min.x.partial_cmp(&b.1.min.x).unwrap());
            } else {
                kids.sort_by(|a, b| a.1.min.y.partial_cmp(&b.1.min.y).unwrap());
            }
            let mut gaps = Vec::new();
            for w in kids.windows(2) {
                let g = if horizontal { w[1].1.min.x - w[0].1.max.x } else { w[1].1.min.y - w[0].1.max.y };
                gaps.push(g.max(0.0) / app.zoom.max(1e-6) * app.zoom);
            }
            let gap = if gaps.is_empty() { 10.0 } else { (gaps.iter().sum::<f32>() / gaps.len() as f32).round() };
            (horizontal, kids.into_iter().map(|k| k.0).collect::<Vec<_>>(), gap)
        }
        None => (true, vec![], 10.0),
    };
    app.edit_node(&fid, |n| {
        n.insert("layout".into(), json!(if horizontal { "horizontal" } else { "vertical" }));
        n.insert("gap".into(), json!(gap));
        n.insert("width".into(), json!("fit_content"));
        n.insert("height".into(), json!("fit_content"));
        if let Some(Value::Array(c)) = n.get_mut("children") {
            c.sort_by_key(|k| order.iter().position(|o| o == doc::node_id(k)).unwrap_or(usize::MAX));
        }
    });
}

pub fn remove_layout(app: &mut App, now: f64) {
    let ids: Vec<String> = app
        .selection
        .iter()
        .filter(|id| app.rnode(id).map(|n| n.layout.is_some() && n.kind == crate::model::Kind::Frame).unwrap_or(false))
        .cloned()
        .collect();
    if ids.is_empty() {
        return;
    }
    app.checkpoint("", now);
    for id in ids {
        let Some(f) = app.rnode(&id).cloned() else { continue };
        let inv = f.xf.inverse();
        let pos: Vec<(String, Pos2, eframe::egui::Vec2)> = f.children.iter().filter_map(|c| Some((c.doc_id.clone()?, inv.apply(c.xf.apply(Pos2::ZERO)), c.size))).collect();
        let size = f.size;
        app.edit_node(&id, |n| {
            n.insert("layout".into(), json!("none"));
            n.insert("width".into(), json!(size.x.round()));
            n.insert("height".into(), json!(size.y.round()));
            if let Some(Value::Array(c)) = n.get_mut("children") {
                for k in c.iter_mut() {
                    let kid = doc::node_id(k).to_string();
                    if let (Some(o), Some((_, p, s))) = (k.as_object_mut(), pos.iter().find(|x| x.0 == kid)) {
                        o.insert("x".into(), json!(round2(p.x)));
                        o.insert("y".into(), json!(round2(p.y)));
                        for (key, v) in [("width", s.x), ("height", s.y)] {
                            if o.get(key).map(|w| w.is_string()).unwrap_or(false) && o.get("type").and_then(|t| t.as_str()) != Some("text") {
                                o.insert(key.into(), json!(v.round()));
                            }
                        }
                    }
                }
            }
        });
    }
}

#[derive(Clone, Copy)]
pub enum AlignKind {
    Left,
    HCenter,
    Right,
    Top,
    VMiddle,
    Bottom,
}

pub fn align(app: &mut App, kind: AlignKind, now: f64) {
    let ids: Vec<String> = app.selection.iter().filter(|id| !app.in_flex(id)).cloned().collect();
    if ids.is_empty() {
        return;
    }
    // Several layers line up with each other; one layer lines up inside its parent.
    let target = if ids.len() > 1 {
        app.selection_bounds()
    } else {
        app.rparent(&ids[0]).map(|p| p.xf.bounds_of(p.size.x, p.size.y))
    };
    let Some(t) = target else { return };
    app.checkpoint("", now);
    for id in ids {
        let Some(n) = app.rnode(&id) else { continue };
        let b = n.xf.bounds_of(n.size.x, n.size.y);
        let d = match kind {
            AlignKind::Left => eframe::egui::vec2(t.min.x - b.min.x, 0.0),
            AlignKind::HCenter => eframe::egui::vec2(t.center().x - b.center().x, 0.0),
            AlignKind::Right => eframe::egui::vec2(t.max.x - b.max.x, 0.0),
            AlignKind::Top => eframe::egui::vec2(0.0, t.min.y - b.min.y),
            AlignKind::VMiddle => eframe::egui::vec2(0.0, t.center().y - b.center().y),
            AlignKind::Bottom => eframe::egui::vec2(0.0, t.max.y - b.max.y),
        };
        let ld = app.parent_xf(&id).inverse().apply_vec(d);
        app.edit_node(&id, |o| {
            let x = o.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32 + ld.x;
            let y = o.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32 + ld.y;
            o.insert("x".into(), json!(round2(x)));
            o.insert("y".into(), json!(round2(y)));
        });
    }
}

pub fn flip(app: &mut App, horizontal: bool, now: f64) {
    if app.selection.is_empty() {
        return;
    }
    app.checkpoint("", now);
    let key = if horizontal { "flipX" } else { "flipY" };
    for id in app.selection.clone() {
        app.edit_node(&id, |o| {
            let cur = o.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
            if cur {
                o.remove(key);
            } else {
                o.insert(key.into(), json!(true));
            }
        });
    }
}

pub fn rotate90(app: &mut App, clockwise: bool, now: f64) {
    if app.selection.is_empty() {
        return;
    }
    app.checkpoint("", now);
    for id in app.selection.clone() {
        app.edit_node(&id, |o| {
            let r = o.get("rotation").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let nr = (r + if clockwise { -90.0 } else { 90.0 }).rem_euclid(360.0);
            o.insert("rotation".into(), json!(nr));
        });
    }
}

pub fn toggle_component(app: &mut App, now: f64) {
    let Some(id) = app.selection.first().cloned() else { return };
    let t = app.doc.node_by_id(&id).map(|n| doc::node_type(n).to_string()).unwrap_or_default();
    app.checkpoint("", now);
    if t == "ref" {
        detach_instance(app, &id);
        return;
    }
    app.edit_node(&id, |o| {
        let cur = o.get("reusable").and_then(|v| v.as_bool()).unwrap_or(false);
        if cur {
            o.remove("reusable");
        } else {
            o.insert("reusable".into(), json!(true));
        }
    });
}

/// Create an instance (`ref`) of the selected component next to it.
pub fn create_instance(app: &mut App, now: f64) {
    let Some(id) = app.selection.first().cloned() else { return };
    let Some(n) = app.rnode(&id).cloned() else { return };
    if !n.reusable {
        return;
    }
    app.checkpoint("", now);
    let b = n.xf.bounds_of(n.size.x, n.size.y);
    let parent = app.doc.parent_id(&id);
    let pinv = app.parent_xf(&id).inverse();
    let p = pinv.apply(pos2(b.max.x + 40.0, b.min.y));
    let rid = doc::new_id();
    let node = json!({"type": "ref", "id": rid, "ref": id, "x": p.x.round(), "y": p.y.round()});
    app.add_node(parent.as_deref(), node);
}

/// Replace an instance with a plain copy of what it shows.
pub fn detach_instance(app: &mut App, id: &str) {
    let Some(path) = app.doc.find_path(id) else { return };
    let Some(inst) = app.doc.node(&path).cloned() else { return };
    let Some(target) = doc::get_str(&inst, "ref").and_then(|r| app.doc.node_by_id(r)).cloned() else { return };
    let mut copy = target;
    if let (Some(c), Some(i)) = (copy.as_object_mut(), inst.as_object()) {
        c.remove("reusable");
        for (k, v) in i {
            if matches!(k.as_str(), "type" | "ref" | "descendants" | "id") {
                continue;
            }
            c.insert(k.clone(), v.clone());
        }
    }
    reassign_ids(std::slice::from_mut(&mut copy));
    if let Some(Value::String(new)) = copy.as_object_mut().and_then(|c| c.insert("id".into(), json!(id))) {
        crate::flow::retarget(&mut copy, &std::collections::HashMap::from([(new, id.to_string())]));
    }
    if let Some(n) = app.doc.node_mut(&path) {
        *n = copy;
    }
    app.touch();
}

/// Scale a node's numbers (size, position, fonts, radii, gaps, strokes) by `f`, for the Scale tool.
pub fn scale_json(v: &mut Value, f: f32, root: bool) {
    let Some(o) = v.as_object_mut() else { return };
    let f64f = f as f64;
    let scale_num = |x: &mut Value| {
        if let Some(n) = x.as_f64() {
            *x = json!(((n * f64f) * 100.0).round() / 100.0);
        }
    };
    for key in ["width", "height", "fontSize", "gap", "cornerRadius", "strokeWidth", "letterSpacing", "padding"] {
        if let Some(x) = o.get_mut(key) {
            match x {
                Value::Array(a) => a.iter_mut().for_each(scale_num),
                Value::Object(m) => m.values_mut().for_each(scale_num),
                other => scale_num(other),
            }
        }
    }
    if !root {
        for key in ["x", "y"] {
            if let Some(x) = o.get_mut(key) {
                scale_num(x);
            }
        }
    }
    if let Some(Value::Object(s)) = o.get_mut("stroke") {
        if let Some(t) = s.get_mut("thickness") {
            scale_num(t);
        }
    }
    if let Some(Value::Array(c)) = o.get_mut("children") {
        for ch in c {
            scale_json(ch, f, false);
        }
    }
}

// ---------------- clipboard ----------------

pub const CLIP_KEY: &str = "plume-clipboard";

pub fn copy_text(app: &App) -> Option<String> {
    let ids = ordered_selection(app);
    let nodes: Vec<Value> = ids.iter().filter_map(|id| app.doc.node_by_id(id).cloned()).collect();
    if nodes.is_empty() {
        return None;
    }
    serde_json::to_string(&json!({ CLIP_KEY: nodes })).ok()
}

pub fn paste_text(app: &mut App, text: &str, now: f64) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return false };
    let nodes: Vec<Value> = match &v {
        Value::Object(o) if o.contains_key(CLIP_KEY) => o[CLIP_KEY].as_array().cloned().unwrap_or_default(),
        Value::Object(o) if o.contains_key("type") => vec![v.clone()],
        Value::Object(o) if o.contains_key("children") => o["children"].as_array().cloned().unwrap_or_default(),
        Value::Array(a) => a.clone(),
        _ => return false,
    };
    if nodes.is_empty() {
        return false;
    }
    app.checkpoint("", now);
    // Paste into the selected frame, or next to the selection in its parent.
    let target = app.selection.first().cloned();
    let (parent_path, index) = match target {
        Some(id) => {
            let is_frame = app.doc.node_by_id(&id).map(|n| doc::node_type(n) == "frame").unwrap_or(false);
            let p = app.doc.find_path(&id).unwrap_or_default();
            if is_frame && !nodes.iter().any(|n| doc::node_id(n) == id) {
                let len = app.doc.list_len(&p);
                (p, len)
            } else {
                let (last, parent) = p.split_last().map(|(l, p)| (*l, p.to_vec())).unwrap_or((0, vec![]));
                (parent, last + 1)
            }
        }
        None => (vec![], app.doc.children().len()),
    };
    let mut ids = Vec::new();
    let mut nodes = nodes;
    reassign_ids(&mut nodes);
    for (i, n) in nodes.into_iter().enumerate() {
        ids.push(doc::node_id(&n).to_string());
        app.doc.insert(&parent_path, index + i, n);
    }
    app.selection = ids;
    app.touch();
    true
}

impl App {
    /// Lay out right away (used by commands that read positions after changing the tree).
    pub fn ensure_layout_now(&mut self) {
        if let Some(ctx) = self.egui_ctx.clone() {
            self.ensure_tree(&ctx);
        }
    }
}
