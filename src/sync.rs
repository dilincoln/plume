//! A document's changes as a short list, so two copies of a design can be edited at once.
//!
//! The browser client edits its own copy and sends the desktop app what it changed rather than
//! the document (`diff`); the desktop app makes the same changes to its copy (`apply`), which
//! may have moved on meanwhile: an agent adding layers, somebody at the desktop.
//!
//! So a change names layers by id, never by position, and says as little as it can:
//!
//! - `{"op":"set","id":…,"path":[…],"value":…}` / `{"op":"unset","id":…,"path":[…]}`: one
//!   property of a layer (`""` is the document itself). Objects are followed inwards, so two
//!   sides changing different properties of a stroke both keep theirs; anything else (a number,
//!   a list of fills) is replaced whole.
//! - `{"op":"add","parent":…,"node":…}`: a new layer, with the new layers inside it.
//! - `{"op":"move","id":…,"parent":…}`: a layer goes into another one.
//! - `{"op":"order","parent":…,"ids":[…]}`: the order of a layer's children.
//! - `{"op":"del","id":…}`: a layer goes, with all inside it.
//! - `{"op":"doc","value":…}`: the whole document, for one whose layers can't be told apart
//!   (missing or repeated ids).
//!
//! Every change can be made twice, or to a document where its layer is gone, without harm: it
//! then does nothing. That is what lets a client make its unsent changes again on top of
//! whatever the desktop app sends.

use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub type Doc = Map<String, Value>;

const ROOT: &str = "";

fn id_of(v: &Value) -> Option<&str> {
    v.get("id").and_then(|i| i.as_str()).filter(|i| !i.is_empty())
}

fn kids(node: &Doc) -> &[Value] {
    node.get("children").and_then(|c| c.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

fn kid_ids(node: &Doc) -> Vec<&str> {
    kids(node).iter().filter_map(id_of).collect()
}

/// Every layer by id, with its parent's id, in the order the document lists them (parents
/// first). None when a layer has no id or two share one.
fn index(doc: &Doc) -> Option<(HashMap<&str, (&str, &Doc)>, Vec<&str>)> {
    fn walk<'a>(parent: &'a str, node: &'a Doc, map: &mut HashMap<&'a str, (&'a str, &'a Doc)>, order: &mut Vec<&'a str>) -> bool {
        for k in kids(node) {
            let (Some(id), Some(obj)) = (id_of(k), k.as_object()) else { return false };
            if map.insert(id, (parent, obj)).is_some() {
                return false;
            }
            order.push(id);
            if !walk(id, obj, map, order) {
                return false;
            }
        }
        true
    }
    let (mut map, mut order) = (HashMap::new(), Vec::new());
    walk(ROOT, doc, &mut map, &mut order).then_some((map, order))
}

/// What changed between two values of a property, objects followed inwards.
fn diff_props(id: &str, path: &mut Vec<String>, old: &Doc, new: &Doc, top: bool, out: &mut Vec<Value>) {
    for (k, v) in new {
        if top && (k == "children" || k == "id") {
            continue;
        }
        path.push(k.clone());
        match (old.get(k), v) {
            (Some(o), v) if o == v => {}
            (Some(Value::Object(o)), Value::Object(n)) => diff_props(id, path, o, n, false, out),
            _ => out.push(json!({"op": "set", "id": id, "path": path, "value": v})),
        }
        path.pop();
    }
    for k in old.keys() {
        if top && (k == "children" || k == "id") {
            continue;
        }
        if !new.contains_key(k) {
            path.push(k.clone());
            out.push(json!({"op": "unset", "id": id, "path": path}));
            path.pop();
        }
    }
}

/// A new layer as it is sent: itself and the new layers inside it. Layers that were already in
/// the document and now sit inside it are moved there separately.
fn pruned(node: &Doc, old: &HashMap<&str, (&str, &Doc)>) -> Value {
    let mut out = node.clone();
    if node.contains_key("children") {
        let list: Vec<Value> = kids(node).iter().filter(|k| id_of(k).is_some_and(|i| !old.contains_key(i))).filter_map(|k| k.as_object().map(|o| pruned(o, old))).collect();
        out.insert("children".into(), Value::Array(list));
    }
    Value::Object(out)
}

/// The changes that turn `base` into `new`.
pub fn diff(base: &Doc, new: &Doc) -> Vec<Value> {
    if base == new {
        return vec![];
    }
    let (Some((old, _)), Some((now, order))) = (index(base), index(new)) else {
        return vec![json!({"op": "doc", "value": new})];
    };
    let mut out = Vec::new();
    // New layers, parents before the layers inside them.
    for id in &order {
        let (parent, node) = now[id];
        if !old.contains_key(id) && (parent == ROOT || old.contains_key(parent)) {
            out.push(json!({"op": "add", "parent": parent, "node": pruned(node, &old)}));
        }
    }
    // Layers that changed parent, in the new document's order: by the time a layer moves, the
    // layer it moves into is where it belongs.
    for id in &order {
        if let Some((was, _)) = old.get(id) {
            if *was != now[id].0 {
                out.push(json!({"op": "move", "id": id, "parent": now[id].0}));
            }
        }
    }
    let mut path = Vec::new();
    diff_props(ROOT, &mut path, base, new, true, &mut out);
    for id in &order {
        if let Some((_, was)) = old.get(id) {
            diff_props(id, &mut path, was, now[id].1, true, &mut out);
        }
    }
    // The order of children, only where the changes above don't already give it: layers that
    // stayed keep their order, then come the new ones, then the ones moved in, each group in
    // the order it is listed.
    let parents = std::iter::once((ROOT, new)).chain(order.iter().map(|id| (*id, now[id].1)));
    for (parent, node) in parents {
        let want = kid_ids(node);
        let had: Vec<&str> = match parent {
            ROOT => kid_ids(base),
            p => old.get(p).map(|(_, n)| kid_ids(n)).unwrap_or_default(),
        };
        let here: HashSet<&str> = want.iter().copied().collect();
        let mut expect: Vec<&str> = had.iter().copied().filter(|i| here.contains(i)).collect();
        let stayed: HashSet<&str> = expect.iter().copied().collect();
        expect.extend(want.iter().copied().filter(|i| !old.contains_key(i)));
        expect.extend(want.iter().copied().filter(|i| old.contains_key(i) && !stayed.contains(i)));
        if want != expect {
            out.push(json!({"op": "order", "parent": parent, "ids": want}));
        }
    }
    for (id, (parent, _)) in &old {
        if !now.contains_key(id) && (*parent == ROOT || now.contains_key(parent)) {
            out.push(json!({"op": "del", "id": id}));
        }
    }
    out
}

fn find_mut<'a>(node: &'a mut Doc, id: &str) -> Option<&'a mut Doc> {
    if id == ROOT {
        return Some(node);
    }
    let list = node.get_mut("children")?.as_array_mut()?;
    // Two passes keep the borrow checker content: where it is, then the way in.
    let at = list.iter().position(|k| id_of(k) == Some(id) || k.as_object().is_some_and(|o| holds(o, id)))?;
    let child = list[at].as_object_mut()?;
    if child.get("id").and_then(|i| i.as_str()) == Some(id) {
        Some(child)
    } else {
        find_mut(child, id)
    }
}

/// Whether a layer with this id is somewhere inside `node`.
fn holds(node: &Doc, id: &str) -> bool {
    kids(node).iter().any(|k| id_of(k) == Some(id) || k.as_object().is_some_and(|o| holds(o, id)))
}

fn take(node: &mut Doc, id: &str) -> Option<Value> {
    let list = node.get_mut("children")?.as_array_mut()?;
    if let Some(at) = list.iter().position(|k| id_of(k) == Some(id)) {
        return Some(list.remove(at));
    }
    list.iter_mut().filter_map(|k| k.as_object_mut()).find_map(|o| take(o, id))
}

fn list_mut(node: &mut Doc) -> &mut Vec<Value> {
    let c = node.entry("children").or_insert_with(|| json!([]));
    if !c.is_array() {
        *c = json!([]);
    }
    c.as_array_mut().unwrap()
}

/// Every id in a layer and inside it.
fn ids_in<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    out.extend(id_of(v));
    if let Some(o) = v.as_object() {
        for k in kids(o) {
            ids_in(k, out);
        }
    }
}

/// The children named in `ids` in that order; one the list doesn't name (it arrived from
/// somebody else meanwhile) stays right behind the sibling it followed.
fn reorder(list: &mut Vec<Value>, ids: &[&str]) {
    let before: Vec<Value> = std::mem::take(list);
    let mut slots: Vec<Option<Value>> = before.into_iter().map(Some).collect();
    let names: Vec<Option<String>> = slots.iter().map(|v| v.as_ref().and_then(id_of).map(String::from)).collect();
    for id in ids {
        if let Some(at) = names.iter().position(|n| n.as_deref() == Some(*id)) {
            list.extend(slots[at].take());
        }
    }
    for at in 0..slots.len() {
        let Some(v) = slots[at].take() else { continue };
        // Behind the sibling that came before it, wherever that one is now.
        let anchor = at.checked_sub(1).and_then(|p| names[p].as_deref());
        let to = match (at, anchor) {
            (0, _) => 0,
            (_, Some(a)) => list.iter().position(|k| id_of(k) == Some(a)).map(|i| i + 1).unwrap_or(list.len()),
            (_, None) => list.len(),
        };
        list.insert(to.min(list.len()), v);
    }
}

fn path_of(op: &Value) -> Option<Vec<&str>> {
    let p: Vec<&str> = op.get("path")?.as_array()?.iter().filter_map(|k| k.as_str()).collect();
    // The layers inside a layer and its id are changed by their own operations only.
    (!p.is_empty() && p[0] != "children" && p[0] != "id").then_some(p)
}

/// Make the changes to `doc`. One that no longer fits (its layer is gone, it was made already)
/// is skipped.
pub fn apply(doc: &mut Doc, ops: &[Value]) {
    for op in ops {
        let text = |k: &str| op.get(k).and_then(|v| v.as_str());
        match text("op").unwrap_or("") {
            "doc" => {
                if let Some(Value::Object(d)) = op.get("value") {
                    *doc = d.clone();
                }
            }
            "set" | "unset" => {
                let (Some(id), Some(path)) = (text("id"), path_of(op)) else { continue };
                let Some(mut at) = find_mut(doc, id) else { continue };
                let (last, way) = path.split_last().unwrap();
                if text("op") == Some("set") {
                    let Some(value) = op.get("value") else { continue };
                    for k in way {
                        let e = at.entry(*k).or_insert_with(|| json!({}));
                        if !e.is_object() {
                            *e = json!({});
                        }
                        at = e.as_object_mut().unwrap();
                    }
                    at.insert(last.to_string(), value.clone());
                } else {
                    let mut found = Some(at);
                    for k in way {
                        found = found.and_then(|o| o.get_mut(*k)).and_then(|v| v.as_object_mut());
                    }
                    if let Some(o) = found {
                        // `shift_remove` keeps the other keys in their order.
                        o.shift_remove(*last);
                    }
                }
            }
            "add" => {
                let (Some(parent), Some(node)) = (text("parent"), op.get("node")) else { continue };
                let mut new = Vec::new();
                ids_in(node, &mut new);
                if id_of(node).is_none() || new.iter().any(|i| holds(doc, i)) {
                    continue;
                }
                if let Some(p) = find_mut(doc, parent) {
                    list_mut(p).push(node.clone());
                }
            }
            "move" => {
                let (Some(id), Some(parent)) = (text("id"), text("parent")) else { continue };
                if id == parent || !holds(doc, id) {
                    continue;
                }
                // Not into itself, and not to where it already is.
                let inside_itself = find_mut(doc, id).is_some_and(|n| holds(n, parent));
                let there = find_mut(doc, parent).is_some_and(|p| kids(p).iter().any(|k| id_of(k) == Some(id)));
                if inside_itself || there || find_mut(doc, parent).is_none() {
                    continue;
                }
                if let Some(node) = take(doc, id) {
                    if let Some(p) = find_mut(doc, parent) {
                        list_mut(p).push(node);
                    }
                }
            }
            "order" => {
                let Some(parent) = text("parent") else { continue };
                let ids: Vec<&str> = op.get("ids").and_then(|i| i.as_array()).map(|a| a.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
                if let Some(list) = find_mut(doc, parent).and_then(|p| p.get_mut("children")).and_then(|c| c.as_array_mut()) {
                    reorder(list, &ids);
                }
            }
            "del" => {
                if let Some(id) = text("id") {
                    take(doc, id);
                }
            }
            _ => {}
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

    fn base() -> Doc {
        doc(json!({"version": "2.22", "variables": {"--ink": {"type": "color", "value": "#000"}}, "children": [
            {"type": "frame", "id": "f", "x": 0, "y": 0, "stroke": {"thickness": 1, "fill": "#fff"}, "children": [
                {"type": "rectangle", "id": "a", "x": 1, "fill": "#f00"},
                {"type": "rectangle", "id": "b", "x": 2},
                {"type": "text", "id": "c", "content": "hi"}
            ]},
            {"type": "ellipse", "id": "e", "x": 50}
        ]}))
    }

    /// The changes from `base` to `new` do turn one into the other, and making them twice is
    /// the same as once.
    fn round(new: Value) -> Vec<Value> {
        let new = doc(new);
        let ops = diff(&base(), &new);
        let mut got = base();
        apply(&mut got, &ops);
        assert_eq!(Value::Object(got.clone()), Value::Object(new.clone()), "ops: {ops:?}");
        apply(&mut got, &ops);
        assert_eq!(Value::Object(got), Value::Object(new), "twice, ops: {ops:?}");
        ops
    }

    fn child_ids(d: &Doc, parent: &str) -> Vec<String> {
        let mut d = d.clone();
        kid_ids(find_mut(&mut d, parent).unwrap()).into_iter().map(String::from).collect()
    }

    #[test]
    fn nothing_changed_is_no_changes() {
        assert!(diff(&base(), &base()).is_empty());
    }

    #[test]
    fn a_property_travels_alone() {
        let mut new = Value::Object(base());
        new["children"][0]["children"][0]["x"] = json!(40);
        let ops = round(new);
        assert_eq!(ops, vec![json!({"op": "set", "id": "a", "path": ["x"], "value": 40})]);
    }

    #[test]
    fn objects_are_followed_inwards_and_lists_replaced_whole() {
        let mut new = Value::Object(base());
        new["children"][0]["stroke"]["thickness"] = json!(3);
        new["children"][0]["children"][0]["fill"] = json!(["#f00", "#00f"]);
        new["children"][0]["children"][0].as_object_mut().unwrap().remove("x");
        new["variables"]["--ink"]["value"] = json!("#111");
        new["variables"]["--paper"] = json!({"type": "color", "value": "#fff"});
        let ops = round(new);
        assert!(ops.contains(&json!({"op": "set", "id": "f", "path": ["stroke", "thickness"], "value": 3})));
        assert!(ops.contains(&json!({"op": "set", "id": "a", "path": ["fill"], "value": ["#f00", "#00f"]})));
        assert!(ops.contains(&json!({"op": "unset", "id": "a", "path": ["x"]})));
        assert!(ops.contains(&json!({"op": "set", "id": "", "path": ["variables", "--ink", "value"], "value": "#111"})));
        assert_eq!(ops.len(), 5);
    }

    #[test]
    fn layers_come_go_and_change_place() {
        // A new layer at the end needs no order; one in the middle does.
        let mut new = Value::Object(base());
        new["children"].as_array_mut().unwrap().push(json!({"type": "rectangle", "id": "n1"}));
        assert_eq!(round(new).len(), 1);
        let mut new = Value::Object(base());
        new["children"][0]["children"].as_array_mut().unwrap().insert(1, json!({"type": "frame", "id": "n2", "children": [{"type": "text", "id": "n3"}]}));
        let ops = round(new);
        assert_eq!(ops.len(), 2, "{ops:?}");
        // Gone, with what was inside it: one change.
        let mut new = Value::Object(base());
        new["children"].as_array_mut().unwrap().remove(0);
        assert_eq!(round(new), vec![json!({"op": "del", "id": "f"})]);
        // To the front.
        let mut new = Value::Object(base());
        new["children"][0]["children"].as_array_mut().unwrap().rotate_right(1);
        assert_eq!(round(new), vec![json!({"op": "order", "parent": "f", "ids": ["c", "a", "b"]})]);
    }

    #[test]
    fn grouping_moves_layers_into_a_new_one_and_ungrouping_brings_them_out() {
        let grouped = json!({"version": "2.22", "variables": {"--ink": {"type": "color", "value": "#000"}}, "children": [
            {"type": "frame", "id": "f", "x": 0, "y": 0, "stroke": {"thickness": 1, "fill": "#fff"}, "children": [
                {"type": "group", "id": "g", "children": [
                    {"type": "rectangle", "id": "b", "x": 0},
                    {"type": "rectangle", "id": "a", "x": 1, "fill": "#f00"},
                    {"type": "ellipse", "id": "e", "x": 50},
                    {"type": "text", "id": "new", "content": "made inside"}
                ]},
                {"type": "text", "id": "c", "content": "hi"}
            ]}
        ]});
        let ops = round(grouped.clone());
        assert_eq!(ops.iter().filter(|o| o["op"] == "add").count(), 1);
        assert_eq!(ops.iter().filter(|o| o["op"] == "move").count(), 3);
        // And back again.
        let ops = diff(&doc(grouped.clone()), &base());
        let mut got = doc(grouped);
        apply(&mut got, &ops);
        assert_eq!(Value::Object(got), Value::Object(base()));
    }

    #[test]
    fn a_layer_and_the_one_holding_it_can_swap() {
        let new = json!({"version": "2.22", "variables": {"--ink": {"type": "color", "value": "#000"}}, "children": [
            {"type": "frame", "id": "a", "x": 1, "fill": "#f00", "children": [
                {"type": "frame", "id": "f", "x": 0, "y": 0, "stroke": {"thickness": 1, "fill": "#fff"}, "children": [
                    {"type": "rectangle", "id": "b", "x": 2},
                    {"type": "text", "id": "c", "content": "hi"}
                ]}
            ]},
            {"type": "ellipse", "id": "e", "x": 50}
        ]});
        round(new);
    }

    #[test]
    fn two_sides_changing_different_things_both_keep_theirs() {
        // The desktop moved on while the client was working on the first document.
        let mut theirs = Value::Object(base());
        theirs["children"][0]["children"][1]["x"] = json!(99);
        theirs["children"][0]["children"].as_array_mut().unwrap().push(json!({"type": "rectangle", "id": "agent"}));
        theirs["children"][0]["stroke"]["fill"] = json!("#0f0");
        let mut mine = Value::Object(base());
        mine["children"][0]["children"][0]["x"] = json!(7);
        mine["children"][0]["stroke"]["thickness"] = json!(4);
        mine["children"][0]["children"].as_array_mut().unwrap().rotate_right(1);
        mine["children"].as_array_mut().unwrap().push(json!({"type": "text", "id": "mine"}));
        let ops = diff(&base(), &doc(mine));
        let mut got = doc(theirs);
        apply(&mut got, &ops);
        let v = Value::Object(got.clone());
        assert_eq!(v["children"][0]["stroke"], json!({"thickness": 4, "fill": "#0f0"}));
        // The client's order, with the layer it never saw behind the one it followed.
        assert_eq!(child_ids(&got, "f"), ["c", "agent", "a", "b"]);
        assert_eq!(find_mut(&mut got, "a").unwrap()["x"], 7);
        assert_eq!(find_mut(&mut got, "b").unwrap()["x"], 99);
        assert_eq!(child_ids(&got, ""), ["f", "e", "mine"]);
    }

    #[test]
    fn a_change_to_a_layer_that_is_gone_does_nothing() {
        let mut mine = Value::Object(base());
        mine["children"][0]["children"][0]["x"] = json!(7);
        mine["children"][0]["children"].as_array_mut().unwrap().push(json!({"type": "text", "id": "mine"}));
        let moved = {
            let e = mine["children"].as_array_mut().unwrap().remove(1);
            mine["children"][0]["children"].as_array_mut().unwrap().push(e);
            doc(mine)
        };
        let ops = diff(&base(), &moved);
        // Meanwhile the frame all of it happens in was deleted.
        let mut theirs = base();
        take(&mut theirs, "f");
        let before = theirs.clone();
        apply(&mut theirs, &ops);
        assert_eq!(Value::Object(theirs), Value::Object(before));
        // Nor can a change reach into a layer's children or rename it.
        let mut d = base();
        apply(&mut d, &[json!({"op": "set", "id": "f", "path": ["children"], "value": []}), json!({"op": "set", "id": "f", "path": ["id"], "value": "x"}), json!({"op": "move", "id": "f", "parent": "a"})]);
        assert_eq!(Value::Object(d), Value::Object(base()));
    }

    #[test]
    fn a_document_without_ids_travels_whole() {
        let new = doc(json!({"version": "2.22", "children": [{"type": "text"}, {"type": "text"}]}));
        let ops = diff(&base(), &new);
        assert_eq!(ops.len(), 1);
        let mut got = base();
        apply(&mut got, &ops);
        assert_eq!(Value::Object(got), Value::Object(new));
    }
}
