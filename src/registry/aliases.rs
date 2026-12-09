//! Dictionaries from another tool's library to ours: which of our components stands for each
//! of theirs, layer by layer. They hold ids and names only.

use serde_json::{Map, Value as J};
use std::collections::{HashMap, HashSet};

/// Pencil's bundled shadcn library (`"imports": { "L": "pencil:shadcn.lib.pen" }`) against the
/// library `plume --library @shadcn` builds.
const PENCIL_SHADCN: &str = include_str!("aliases/pencil-shadcn.json");

/// One of their components in terms of ours.
pub struct Alias {
    /// The id of our component, when one stands for theirs as it is.
    pub to: Option<String>,
    /// A component put together from ours, where the two libraries cut things differently.
    /// `{"layer": id}` in it is a copy of that layer of our library.
    pub compose: Option<J>,
    /// Their layer id → where it is on our side (None where ours has no such layer).
    pub layers: HashMap<String, Option<String>>,
}

pub struct Aliases {
    /// The library these are for, as a document's `imports` names it.
    pub from: String,
    /// The registry our side is built from.
    pub to: String,
    pub components: HashMap<String, Alias>,
    /// Variables theirs has and ours does not, with a value to give them.
    pub variables: Map<String, J>,
    /// Their layer id → ours, whichever component the layer is in: what a library that is a
    /// copy of theirs layer for layer needs, in place of `layers` on each component.
    pub layers: HashMap<String, String>,
}

fn id_of(n: &J) -> Option<&str> {
    n.get("id").and_then(|i| i.as_str())
}

fn kids(n: &J) -> impl Iterator<Item = &J> {
    n.get("children").and_then(|c| c.as_array()).into_iter().flatten()
}

fn find<'d>(list: &'d [J], id: &str) -> Option<&'d J> {
    list.iter().find_map(|n| if id_of(n) == Some(id) { Some(n) } else { n.get("children").and_then(|c| c.as_array()).and_then(|c| find(c, id)) })
}

impl Aliases {
    pub fn read(text: &str) -> Option<Aliases> {
        let v: J = serde_json::from_str(text).ok()?;
        let text_of = |n: &J, key: &str| n.get(key).and_then(|x| x.as_str()).map(String::from);
        let components = v.get("components")?.as_object()?.iter().map(|(id, c)| {
            let layers = c.get("layers").and_then(|l| l.as_object()).map(|l| l.iter().map(|(k, v)| (k.clone(), v.as_str().map(String::from))).collect()).unwrap_or_default();
            (id.clone(), Alias { to: text_of(c, "to"), compose: c.get("compose").filter(|c| c.is_object()).cloned(), layers })
        });
        Some(Aliases { from: text_of(&v, "from")?, to: text_of(&v, "to")?, components: components.collect(), variables: v.get("variables").and_then(|v| v.as_object()).cloned().unwrap_or_default(), layers: v.get("layers").and_then(|l| l.as_object()).map(|l| l.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default() })
    }

    /// The dictionaries Plume ships that speak of the registry `spec` (`@shadcn`).
    pub fn for_registry(spec: &str) -> Vec<Aliases> {
        [PENCIL_SHADCN].iter().filter_map(|t| Aliases::read(t)).filter(|a| a.to == spec).collect()
    }

    /// How many of their components ours stand for.
    pub fn mapped(&self) -> usize {
        self.components.values().filter(|a| a.to.is_some() || a.compose.is_some()).count()
    }

    /// The ids this dictionary points at that `library` (a built library document's top layers)
    /// does not have: what a change in the registry left behind.
    pub fn stale(&self, library: &[J]) -> Vec<String> {
        /// Every layer under `n`, the ones an instance puts in place of its component's too.
        fn ids<'d>(n: &'d J, out: &mut HashSet<&'d str>) {
            match n {
                J::Array(list) => list.iter().for_each(|c| ids(c, out)),
                J::Object(o) => {
                    out.extend(id_of(n));
                    o.values().for_each(|c| ids(c, out));
                }
                _ => {}
            }
        }
        /// The library ids a composition is made of.
        fn named<'d>(n: &'d J, out: &mut Vec<&'d str>) {
            out.extend(["layer", "ref"].iter().filter_map(|k| n.get(*k).and_then(|v| v.as_str())));
            kids(n).for_each(|c| named(c, out));
        }
        let mut have = HashSet::new();
        library.iter().for_each(|n| ids(n, &mut have));
        let mut gone: Vec<String> = vec![];
        for a in self.components.values() {
            let mut own = HashSet::new();
            let mut wanted: Vec<&str> = a.to.as_deref().into_iter().collect();
            if let Some(c) = &a.compose {
                ids(c, &mut own);
                named(c, &mut wanted);
            }
            // A layer is given as an id or as a path through instances: each step is a layer.
            wanted.extend(a.layers.values().flatten().flat_map(|path| path.split('/')));
            gone.extend(wanted.into_iter().filter(|id| !have.contains(id) && !own.contains(id)).map(String::from));
        }
        gone.extend(self.layers.values().filter(|id| !have.contains(id.as_str())).cloned());
        gone.sort();
        gone.dedup();
        gone
    }

    /// The component a composition describes, built from `library`'s layers. None when their
    /// component has no composition, or the library lacks a layer it is made of.
    pub fn composed(&self, their: &str, library: &[J]) -> Option<J> {
        fn build(n: &J, library: &[J]) -> Option<J> {
            let o = n.as_object()?;
            let mut out = match o.get("layer").and_then(|l| l.as_str()) {
                Some(id) => find(library, id)?.as_object()?.clone(),
                None => Map::new(),
            };
            for (k, v) in o {
                match k.as_str() {
                    "layer" => {}
                    "children" => {
                        let made: Option<Vec<J>> = v.as_array()?.iter().map(|c| build(c, library)).collect();
                        out.insert(k.clone(), J::Array(made?));
                    }
                    _ if v.is_null() => drop(out.remove(k)),
                    _ => drop(out.insert(k.clone(), v.clone())),
                }
            }
            // A copied layer no longer sits where it did in its component.
            if o.contains_key("layer") {
                ["x", "y", "layoutPosition", "reusable", "context"].iter().for_each(|k| drop(out.remove(*k)));
            }
            Some(J::Object(out))
        }
        build(self.components.get(their)?.compose.as_ref()?, library)
    }

    /// Makes `doc`, a document that imports their library, stand on `library` (ours) instead:
    /// its instances point at our components, their overrides at our layers, its variables at
    /// ours, and the components it uses come along. Returns what it could not carry over.
    pub fn adopt(&self, doc: &mut Map<String, J>, library: &Map<String, J>) -> Vec<String> {
        let Some(prefix) = doc.get("imports").and_then(|i| i.as_object()).and_then(|i| i.iter().find(|(_, v)| v.as_str() == Some(self.from.as_str())).map(|(k, _)| format!("{k}:"))) else {
            return vec![format!("the document does not import {}", self.from)];
        };
        let ours: &[J] = library.get("children").and_then(|c| c.as_array()).map(|c| c.as_slice()).unwrap_or(&[]);
        let mut lost: Vec<String> = vec![];
        let mut needed: Vec<String> = vec![];
        let mut made: Vec<J> = vec![];

        fn walk(n: &mut J, a: &Aliases, prefix: &str, ours: &[J], lost: &mut Vec<String>, needed: &mut Vec<String>, made: &mut Vec<J>) {
            match n {
                J::String(s) => {
                    // `$L:--border` is their variable; ours has the same name.
                    if let Some(name) = s.strip_prefix('$').and_then(|r| r.strip_prefix(prefix)) {
                        *s = format!("${name}");
                    }
                }
                J::Array(list) => list.iter_mut().for_each(|c| walk(c, a, prefix, ours, lost, needed, made)),
                J::Object(o) => {
                    let their = o.get("ref").and_then(|r| r.as_str()).and_then(|r| r.strip_prefix(prefix)).map(String::from);
                    if let (Some(their), true) = (&their, o.get("type").and_then(|t| t.as_str()) == Some("ref")) {
                        let alias = a.components.get(their);
                        let target = match alias {
                            Some(Alias { to: Some(to), .. }) => {
                                needed.push(to.clone());
                                Some(to.clone())
                            }
                            Some(Alias { compose: Some(_), .. }) => {
                                let id = format!("{prefix}{their}");
                                if !made.iter().any(|m| id_of(m) == Some(id.as_str())) {
                                    match a.composed(their, ours) {
                                        Some(mut c) => {
                                            c["id"] = J::String(id.clone());
                                            c["reusable"] = J::Bool(true);
                                            made.push(c);
                                        }
                                        None => lost.push(format!("{their}: the library lacks a layer its composition is made of")),
                                    }
                                }
                                Some(id)
                            }
                            _ => None,
                        };
                        match (target, alias) {
                            (Some(target), Some(alias)) => {
                                o.insert("ref".into(), J::String(target));
                                if let Some(J::Object(desc)) = o.remove("descendants") {
                                    let mut kept = Map::new();
                                    for (path, ov) in desc {
                                        let layer = path.strip_prefix(prefix).unwrap_or(&path);
                                        // A path through instances is one of their layers a step.
                                        let anywhere: Option<Vec<&str>> = layer.split('/').map(|step| a.layers.get(step).map(|s| s.as_str())).collect();
                                        match alias.layers.get(layer) {
                                            Some(Some(to)) => drop(kept.insert(to.clone(), ov)),
                                            None if anywhere.is_some() => drop(kept.insert(anywhere.unwrap_or_default().join("/"), ov)),
                                            // In a composition, a layer not listed keeps its id.
                                            None if alias.compose.is_some() => drop(kept.insert(layer.to_string(), ov)),
                                            _ => lost.push(format!("{their}: no layer of ours for {layer}")),
                                        }
                                    }
                                    if !kept.is_empty() {
                                        o.insert("descendants".into(), J::Object(kept));
                                    }
                                }
                            }
                            _ => lost.push(format!("{their}: no component of ours stands for it")),
                        }
                    }
                    o.values_mut().for_each(|v| walk(v, a, prefix, ours, lost, needed, made));
                }
                _ => {}
            }
        }
        if let Some(children) = doc.get_mut("children") {
            walk(children, self, &prefix, ours, &mut lost, &mut needed, &mut made);
        }

        // The components used come along, with the ones those are made of.
        fn refs(n: &J, out: &mut Vec<String>) {
            match n {
                J::Array(list) => list.iter().for_each(|c| refs(c, out)),
                J::Object(o) => {
                    out.extend(o.get("ref").and_then(|r| r.as_str()).filter(|_| o.get("type").and_then(|t| t.as_str()) == Some("ref")).map(String::from));
                    o.values().for_each(|c| refs(c, out));
                }
                _ => {}
            }
        }
        made.iter().for_each(|m| refs(m, &mut needed));
        let mut brought: Vec<J> = vec![];
        let mut i = 0;
        while i < needed.len() {
            let id = needed[i].clone();
            i += 1;
            if brought.iter().chain(&made).any(|b| id_of(b) == Some(id.as_str())) {
                continue;
            }
            // A library may keep its components inside a board.
            match find(ours, &id) {
                Some(c) => {
                    refs(c, &mut needed);
                    brought.push(c.clone());
                }
                None => lost.push(format!("the library has no component {id}")),
            }
        }
        brought.extend(made);
        if !brought.is_empty() {
            for b in brought.iter_mut().filter_map(|b| b.as_object_mut()) {
                b.remove("x");
                b.remove("y");
            }
            let children = doc.entry("children").or_insert_with(|| J::Array(vec![]));
            let right = children.as_array().into_iter().flatten().filter_map(|n| Some(n.get("x")?.as_f64()? + n.get("width").and_then(|w| w.as_f64()).unwrap_or(0.0))).fold(0.0, f64::max);
            let top = children.as_array().into_iter().flatten().filter_map(|n| n.get("y")?.as_f64()).fold(f64::INFINITY, f64::min);
            let shelf = serde_json::json!({
                "type": "frame", "id": format!("{prefix}library"), "name": "Library components",
                "context": format!("The components this document uses from the library built from {}, which stand for the ones it was drawn with ({}).", self.to, self.from),
                "x": right + 400.0, "y": if top.is_finite() { top } else { 0.0 },
                "layout": "vertical", "gap": 56, "padding": 48, "fill": "$--background", "children": brought,
            });
            if let Some(list) = children.as_array_mut() {
                list.push(shelf);
            }
        }

        // Their variables and themes are ours by the same names; ours come along.
        let vars = doc.entry("variables").or_insert_with(|| J::Object(Map::new()));
        if let Some(vars) = vars.as_object_mut() {
            for (k, v) in library.get("variables").and_then(|v| v.as_object()).into_iter().flatten() {
                vars.entry(k.clone()).or_insert_with(|| v.clone());
            }
            for (k, v) in &self.variables {
                vars.entry(k.clone()).or_insert_with(|| serde_json::json!({ "type": "color", "value": v }));
            }
        }
        let themes = doc.entry("themes").or_insert_with(|| J::Object(Map::new()));
        if let Some(themes) = themes.as_object_mut() {
            for (k, v) in library.get("themes").and_then(|v| v.as_object()).into_iter().flatten() {
                themes.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if let Some(J::Object(imports)) = doc.get_mut("imports") {
            imports.retain(|_, v| v.as_str() != Some(self.from.as_str()));
            if imports.is_empty() {
                doc.remove("imports");
            }
        }
        lost.sort();
        let mut counted: Vec<String> = vec![];
        for (i, l) in lost.iter().enumerate() {
            if i == 0 || lost[i - 1] != *l {
                let n = lost.iter().filter(|o| *o == l).count();
                counted.push(if n > 1 { format!("{l} ({n} times)") } else { l.clone() });
            }
        }
        counted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dictionary() -> Aliases {
        Aliases::for_registry("@shadcn").into_iter().next().expect("a dictionary for @shadcn")
    }

    /// The few components of our library these tests stand on.
    fn library() -> Map<String, J> {
        let text = |id: &str| json!({ "type": "text", "id": id, "content": "Text", "fill": "$--primary-foreground" });
        json!({
            "themes": { "Mode": ["Light", "Dark"] },
            "variables": { "--primary": { "type": "color", "value": "#171717" } },
            "children": [
                { "type": "frame", "id": "button-default", "reusable": true, "x": 40, "y": 80, "padding": [8, 16], "fill": "$--primary", "children": [text("button-default__text")] },
                { "type": "frame", "id": "badge-outline", "reusable": true, "children": [text("badge-outline__text")] },
                { "type": "frame", "id": "label", "reusable": true, "children": [text("label__text")] },
                { "type": "frame", "id": "input", "reusable": true, "children": [text("input__value")] },
            ],
        })
        .as_object()
        .unwrap()
        .clone()
    }

    #[test]
    fn the_pencil_dictionary_reads_and_points_inside_its_own_components() {
        let a = dictionary();
        assert_eq!(a.from, "pencil:shadcn.lib.pen");
        let badge = &a.components["3IiAS"];
        assert_eq!(badge.to.as_deref(), Some("badge-outline"));
        assert_eq!(badge.layers["zHpCv"].as_deref(), Some("badge-outline__text"));
        for (id, c) in &a.components {
            assert!(c.to.is_none() || c.compose.is_none(), "{id} is both one component of ours and a composition");
            // A layer of a plain alias belongs to the component it is listed under.
            if let Some(to) = &c.to {
                for ours in c.layers.values().flatten() {
                    assert!(ours == to || ours.starts_with(&format!("{to}__")), "{id}: {ours} is not a layer of {to}");
                }
            } else {
                assert!(c.compose.is_some() || c.layers.is_empty(), "{id} maps layers but no component");
            }
        }
        assert!(a.mapped() > 50 && a.mapped() < a.components.len());
    }

    #[test]
    fn ids_a_library_no_longer_has_are_reported() {
        let a = dictionary();
        let lib = library();
        let stale = a.stale(lib["children"].as_array().unwrap());
        for here in ["button-default", "button-default__text", "label__text", "input__value"] {
            assert!(!stale.contains(&here.to_string()), "{here} is in the library");
        }
        assert!(stale.contains(&"badge-default".to_string()));
        // A composition's own layer ids are not looked for in the library.
        assert!(!stale.contains(&"QRy7x".to_string()));
    }

    #[test]
    fn a_composition_is_built_from_our_layers() {
        let a = dictionary();
        let lib = library();
        let ours = lib["children"].as_array().unwrap();
        // A button with its icon slot: our button, holding an icon and a copy of its own label.
        let button = a.composed("VSnC2", ours).unwrap();
        assert_eq!((button["type"].as_str(), button["ref"].as_str()), (Some("ref"), Some("button-default")));
        assert_eq!(button["children"][0]["type"], "icon");
        assert_eq!(button["children"][1], json!({ "type": "text", "id": "8tnXG", "content": "Button", "fill": "$--primary-foreground" }));
        // A label over its field: two instances of ours under their layer ids.
        let field = a.composed("1415a", ours).unwrap();
        assert_eq!(field["children"][0]["ref"], "label");
        assert_eq!(field["children"][1]["id"], "i0Z3E");
        assert_eq!(a.components["1415a"].layers["SDRKn"].as_deref(), Some("i0Z3E/input__value"));
        // One made of a layer the library lacks is not built.
        assert!(a.composed("coMmv", ours).is_none());
        assert!(a.composed("3IiAS", ours).is_none(), "a plain alias has no composition");
    }

    #[test]
    fn a_document_drawn_on_their_library_comes_to_stand_on_ours() {
        let a = dictionary();
        let mut doc = json!({
            "imports": { "L": "pencil:shadcn.lib.pen" },
            "children": [{ "type": "frame", "id": "screen", "x": 0, "y": 0, "width": 390, "fill": "$L:--primary", "children": [
                { "type": "ref", "id": "b", "ref": "L:3IiAS", "descendants": { "L:zHpCv": { "content": "New", "fill": "$L:--primary" } } },
                { "type": "ref", "id": "f", "ref": "L:1415a", "width": "fill_container", "descendants": { "L:BX0XX": { "content": "Name" }, "L:SDRKn": { "content": "Ana" } } },
                { "type": "ref", "id": "s", "ref": "L:VSnC2", "descendants": { "L:8jVfJ": { "enabled": false }, "L:8tnXG": { "content": "Save" } } },
                { "type": "ref", "id": "t", "ref": "L:PV1ln" },
            ]}],
        })
        .as_object()
        .unwrap()
        .clone();
        let lost = a.adopt(&mut doc, &library());
        assert_eq!(lost, vec!["PV1ln: no component of ours stands for it"]);
        assert!(doc.get("imports").is_none());
        let screen = &doc["children"][0];
        assert_eq!(screen["fill"], "$--primary");
        // A plain alias: the instance points at our component, its override at our layer.
        assert_eq!(screen["children"][0]["ref"], "badge-outline");
        assert_eq!(screen["children"][0]["descendants"], json!({ "badge-outline__text": { "content": "New", "fill": "$--primary" } }));
        // A composition keeps their id; overrides go through its instances or to its own layers.
        assert_eq!(screen["children"][1]["ref"], "L:1415a");
        assert_eq!(screen["children"][1]["descendants"], json!({ "QRy7x/label__text": { "content": "Name" }, "i0Z3E/input__value": { "content": "Ana" } }));
        assert_eq!(screen["children"][2]["descendants"], json!({ "WNalu": { "enabled": false }, "8tnXG": { "content": "Save" } }));
        // What is used comes along, off to the side, with what it is made of; and our variables.
        let shelf = &doc["children"][1];
        assert!(shelf["x"].as_f64().unwrap() > 390.0);
        let brought: Vec<&str> = shelf["children"].as_array().unwrap().iter().filter_map(|c| c["id"].as_str()).collect();
        assert_eq!(brought, vec!["badge-outline", "label", "input", "button-default", "L:1415a", "L:VSnC2"]);
        assert!(shelf["children"].as_array().unwrap().iter().all(|c| c["reusable"] == true && c.get("x").is_none()));
        assert_eq!(doc["variables"]["--primary"]["value"], "#171717");
        assert_eq!(doc["variables"]["--white"], json!({ "type": "color", "value": "#ffffff" }));
        assert_eq!(doc["themes"]["Mode"], json!(["Light", "Dark"]));

        // The document really shows: every instance finds its component.
        let d = crate::doc::Document { json: doc, path: None };
        let mut bc = crate::model::BuildCtx::new(&d);
        let tree = bc.build_list(d.children(), &HashMap::new(), None, 0);
        assert_eq!(tree[0].children.len(), 3, "the three instances that could be carried over are drawn");
    }
}
