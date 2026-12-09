//! A library drawn in Pencil, as a Plume library: the same layers under ids of ours, and the
//! dictionary from their ids to ours (read by [`super::aliases`]).
//!
//! Pencil gives every layer a five-letter id (`VSnC2`); ours say what the layer is
//! (`button-default`, `button-default__text`), so a document that uses the library reads without
//! the library open beside it.

use serde_json::{json, Map, Value as J};
use std::collections::{HashMap, HashSet};

/// Components Pencil's bundled libraries left unnamed, or gave a name another one already has.
const NAMES: &[(&str, &str)] = &[
    ("spbsy", "Accordion/Closed"),
    ("K53jF", "Alert/Destructive"),
    ("Sx6Z0", "Icon Button/Ghost"),
    ("J7Uph", "Checkbox/Unchecked"),
    ("LgAeW", "Combobox/Filled"),
];

pub struct Translated {
    /// The library as a Plume document: theirs layer for layer, as Pencil lays it out (the
    /// components inside the board that shows them), with only the ids changed.
    pub library: Map<String, J>,
    /// Their ids → ours, in the form [`super::aliases::Aliases`] reads.
    pub dictionary: J,
}

fn text<'n>(n: &'n J, key: &str) -> Option<&'n str> {
    n.get(key).and_then(|v| v.as_str())
}

/// `Input OTP Group/Default` → `input-otp-group-default`.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// `wanted`, or the first `wanted-2`, `wanted-3`… nothing has yet.
fn free(wanted: String, taken: &mut HashSet<String>) -> String {
    let mut id = wanted.clone();
    let mut n = 1;
    while !taken.insert(id.clone()) {
        n += 1;
        id = format!("{wanted}-{n}");
    }
    id
}

/// The components of a document: its reusable layers, wherever a board holds them.
fn components<'d>(v: &'d J, out: &mut Vec<&'d J>) {
    match v {
        J::Array(list) => list.iter().for_each(|c| components(c, out)),
        J::Object(o) => {
            if o.get("reusable").and_then(|r| r.as_bool()) == Some(true) && o.contains_key("id") {
                out.push(v);
            }
            o.values().for_each(|c| components(c, out));
        }
        _ => {}
    }
}

/// Gives every layer an id of ours. A layer is anything with an id: a child, and a layer an
/// instance puts in place of one of its component's. A component has its id already (`given`);
/// a layer inside one is named under it, and one outside any under the top layer it is in.
fn name_layers(v: &J, owner: Option<&str>, given: &HashMap<String, String>, ids: &mut HashMap<String, String>, taken: &mut HashSet<String>) {
    match v {
        J::Array(list) => list.iter().for_each(|c| name_layers(c, owner, given, ids, taken)),
        J::Object(o) => {
            let mut inside = owner.map(String::from);
            if let Some(their) = o.get("id").and_then(|i| i.as_str()) {
                let ours = match given.get(their) {
                    Some(component) => component.clone(),
                    None => {
                        let what = text(v, "name").map(slug).filter(|s| !s.is_empty())
                            // An instance with no name of its own is called after its component.
                            .or_else(|| text(v, "ref").and_then(|r| given.get(r)).cloned())
                            .or_else(|| text(v, "iconFontName").map(slug))
                            .unwrap_or_else(|| slug(text(v, "type").unwrap_or("layer")));
                        free(owner.map(|o| format!("{o}__{what}")).unwrap_or(what), taken)
                    }
                };
                if owner.is_none() || given.contains_key(their) {
                    inside = Some(ours.clone());
                }
                ids.insert(their.to_string(), ours);
            }
            o.values().for_each(|c| name_layers(c, inside.as_deref(), given, ids, taken));
        }
        _ => {}
    }
}

/// Writes ours wherever a layer names another by id: its own id, the component an instance is
/// of, the layers an instance overrides, and the components a slot takes.
fn rename(v: &mut J, ids: &HashMap<String, String>, unknown: &mut Vec<String>) {
    let mut ours = |their: &str| match ids.get(their) {
        Some(id) => id.clone(),
        None => {
            unknown.push(their.to_string());
            their.to_string()
        }
    };
    match v {
        J::Array(list) => list.iter_mut().for_each(|c| rename(c, ids, unknown)),
        J::Object(o) => {
            for key in ["id", "ref"] {
                if let Some(J::String(s)) = o.get_mut(key) {
                    *s = ours(s);
                }
            }
            if let Some(J::Array(slot)) = o.get_mut("slot") {
                for s in slot.iter_mut() {
                    if let J::String(s) = s {
                        *s = ours(s);
                    }
                }
            }
            if let Some(J::Object(desc)) = o.get_mut("descendants") {
                // A key is a layer, or a path to one through instances.
                *desc = std::mem::take(desc).into_iter().map(|(path, ov)| (path.split('/').map(&mut ours).collect::<Vec<_>>().join("/"), ov)).collect();
            }
            o.values_mut().for_each(|c| rename(c, ids, unknown));
        }
        _ => {}
    }
}

/// `theirs`, a Pencil library document, under our ids. `from` is how a document's `imports`
/// names it (`pencil:shadcn.lib.pen`) and `to` the name of the library this makes.
pub fn translate(theirs: &Map<String, J>, from: &str, to: &str) -> Result<Translated, String> {
    let layers = theirs.get("children").ok_or("the library has no layers")?;
    let mut list = vec![];
    components(layers, &mut list);
    if list.is_empty() {
        return Err("the library has no components (layers marked reusable)".into());
    }

    // Names first: a variant Pencil left unnamed is called after the component it is made from.
    let named: HashMap<&str, &str> = NAMES.iter().copied().collect();
    let by_id: HashMap<&str, &J> = list.iter().filter_map(|c| Some((text(c, "id")?, *c))).collect();
    let name_of = |c: &J| -> String {
        if let Some(n) = named.get(text(c, "id").unwrap_or_default()) {
            return n.to_string();
        }
        match (text(c, "name"), text(c, "ref").and_then(|r| by_id.get(r)).and_then(|b| text(b, "name"))) {
            (Some(n), _) => n.to_string(),
            (None, Some(base)) => format!("{base} variant"),
            _ => "Component".to_string(),
        }
    };

    let mut taken = HashSet::new();
    let mut entries = Map::new();
    let mut given: HashMap<String, String> = HashMap::new();
    for c in &list {
        let (their, name) = (text(c, "id").unwrap_or_default(), name_of(c));
        let ours = free(slug(&name), &mut taken);
        entries.insert(their.to_string(), json!({ "name": name, "to": ours }));
        given.insert(their.to_string(), ours);
    }
    let mut ids = HashMap::new();
    name_layers(layers, None, &given, &mut ids, &mut taken);

    let mut library = theirs.clone();
    let mut unknown = vec![];
    if let Some(children) = library.get_mut("children") {
        rename(children, &ids, &mut unknown);
    }
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        return Err(format!("the library names layers it does not have: {}", unknown.join(", ")));
    }

    // Sorted by ours, so a component's layers read together.
    let mut layers: Vec<(&String, &String)> = ids.iter().filter(|(their, _)| !given.contains_key(*their)).collect();
    layers.sort_by(|a, b| a.1.cmp(b.1));
    let dictionary = json!({
        "about": format!("Pencil's ids for the layers of its library {from}, and the ids the same layers have in Plume's copy of it ({to}), which is that library with nothing but the ids changed. `components` gives each of their components its name and ours (a name is ours where Pencil left the component unnamed); `layers` gives every other layer, whichever component it is in (an instance of a variant overrides the layers of the component the variant is made from). Written by `plume --library --translate`; an id here is never given to another layer once a document may hold it."),
        "from": from,
        "to": to,
        "components": entries,
        "layers": layers.into_iter().map(|(a, b)| (a.clone(), json!(b))).collect::<Map<String, J>>(),
    });
    Ok(Translated { library, dictionary })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn theirs() -> Map<String, J> {
        json!({
            "variables": { "--primary": { "type": "color", "value": "#171717" } },
            "children": [{ "type": "frame", "id": "BOARD", "name": "Kit: components", "x": 100, "y": 50, "layout": "none", "children": [
                { "type": "frame", "id": "AAAAA", "name": "Button/Default", "reusable": true, "x": 10, "y": 20, "children": [
                    { "type": "icon_font", "id": "IIIII", "iconFontName": "plus" },
                    { "type": "text", "id": "TTTTT", "name": "Label", "content": "Button" },
                ] },
                { "type": "ref", "id": "BBBBB", "ref": "AAAAA", "reusable": true, "x": 10, "y": 80, "descendants": {
                    "TTTTT": { "enabled": false },
                    "IIIII": { "type": "frame", "id": "RRRRR", "name": "Spinner", "children": [{ "type": "path", "id": "PPPPP" }] },
                } },
                { "type": "frame", "id": "CCCCC", "name": "Card", "reusable": true, "x": 300, "y": 20, "children": [
                    { "type": "frame", "id": "SSSSS", "name": "Actions", "slot": ["AAAAA", "BBBBB"], "children": [
                        { "type": "ref", "id": "UUUUU", "ref": "BBBBB", "descendants": { "RRRRR/PPPPP": { "fill": "#f00" } } },
                    ] },
                ] },
                { "type": "ref", "id": "EEEEE", "ref": "CCCCC", "x": 600, "y": 20 },
            ] }],
        })
        .as_object()
        .unwrap()
        .clone()
    }

    /// `v` with every id of ours written back as theirs.
    fn back(v: &J, theirs: &HashMap<&str, &str>) -> J {
        let id = |s: &str| theirs.get(s).map(|t| t.to_string()).unwrap_or_else(|| s.to_string());
        match v {
            J::Array(list) => J::Array(list.iter().map(|c| back(c, theirs)).collect()),
            J::Object(o) => J::Object(o.iter().map(|(k, c)| match (k.as_str(), c) {
                ("id" | "ref", J::String(s)) => (k.clone(), json!(id(s))),
                ("slot", J::Array(slot)) => (k.clone(), slot.iter().map(|s| json!(id(s.as_str().unwrap_or_default()))).collect()),
                ("descendants", J::Object(d)) => (k.clone(), J::Object(d.iter().map(|(path, ov)| (path.split('/').map(&id).collect::<Vec<_>>().join("/"), back(ov, theirs))).collect())),
                _ => (k.clone(), back(c, theirs)),
            }).collect()),
            other => other.clone(),
        }
    }

    #[test]
    fn every_layer_gets_an_id_that_says_what_it_is() {
        let t = translate(&theirs(), "pencil:test.lib.pen", "pencil-test").unwrap();
        // The board stays, with the components inside it where they were.
        let board = &t.library["children"][0];
        assert_eq!((board["id"].as_str(), board["x"].as_f64()), (Some("kit-components"), Some(100.0)));
        let list = board["children"].as_array().unwrap();
        assert_eq!((list[0]["id"].as_str(), list[0]["x"].as_f64(), list[0]["y"].as_f64()), (Some("button-default"), Some(10.0), Some(20.0)));
        assert_eq!(list[0]["children"][0]["id"], "button-default__plus");
        assert_eq!(list[0]["children"][1]["id"], "button-default__label");
        // A variant with no name gets its id from the component it is made from, and stays
        // unnamed; what it overrides is found under our ids.
        let variant = &list[1];
        assert_eq!((variant["id"].as_str(), variant["ref"].as_str(), variant.get("name")), (Some("button-default-variant"), Some("button-default"), None));
        assert_eq!(variant["descendants"]["button-default__label"]["enabled"], false);
        assert_eq!(variant["descendants"]["button-default__plus"]["id"], "button-default-variant__spinner");
        // Slots, instances inside components and paths through them follow.
        let actions = &list[2]["children"][0];
        assert_eq!(actions["slot"], json!(["button-default", "button-default-variant"]));
        assert_eq!(actions["children"][0]["id"], "card__button-default-variant");
        assert!(actions["children"][0]["descendants"].get("button-default-variant__spinner/button-default-variant__path").is_some());
        // A layer of the board that is no component is named under the board.
        assert_eq!(list[3]["id"], "kit-components__card");
    }

    #[test]
    fn nothing_but_the_ids_changes() {
        let theirs = theirs();
        let t = translate(&theirs, "pencil:test.lib.pen", "pencil-test").unwrap();
        let d = &t.dictionary;
        let pairs = d["layers"].as_object().unwrap().iter().map(|(their, ours)| (ours.as_str().unwrap(), their.as_str()));
        let ids: HashMap<&str, &str> = pairs.chain(d["components"].as_object().unwrap().iter().map(|(their, c)| (c["to"].as_str().unwrap(), their.as_str()))).collect();
        assert_eq!(back(&J::Object(t.library), &ids), J::Object(theirs));
    }

    /// The copy of Pencil's shadcn library and its dictionary, as this repository keeps them.
    const LIBRARY: &str = include_str!("pencil/shadcn.lib.plm");
    const IDS: &str = include_str!("pencil/shadcn.ids.json");

    #[test]
    fn the_kept_copy_and_its_dictionary_agree() {
        let library = crate::doc::Document::from_str(LIBRARY).unwrap();
        let ids = crate::registry::aliases::Aliases::read(IDS).expect("the dictionary reads");
        assert_eq!((ids.from.as_str(), ids.to.as_str()), ("pencil:shadcn.lib.pen", "pencil-shadcn"));
        assert_eq!((ids.components.len(), ids.mapped()), (87, 87));
        // Every id of ours the dictionary gives is a layer of the copy.
        assert_eq!(ids.stale(library.children()), Vec::<String>::new());
        // No two of theirs share one of ours.
        let ours: HashSet<&String> = ids.layers.values().chain(ids.components.values().filter_map(|c| c.to.as_ref())).collect();
        assert_eq!(ours.len(), ids.layers.len() + ids.components.len());
        // It is laid out as Pencil has it: one board, the components inside, and they draw
        // (an instance finds what it is an instance of).
        let mut bc = crate::model::BuildCtx::new(&library);
        let tree = bc.build_list(library.children(), &HashMap::new(), None, 0);
        assert_eq!(tree.len(), 1);
        let button = tree[0].children.iter().find(|n| n.doc_id.as_deref() == Some("icon-button-ghost")).expect("the variant Pencil left unnamed");
        assert!(!button.children.is_empty(), "a variant is drawn from the component it is made from");
    }

    #[test]
    fn a_stroke_draws_only_with_both_a_paint_and_a_width() {
        // Pencil leaves out the one a layer does not have: neither a black line nor a line one
        // wide may come of it.
        let d = crate::doc::Document::from_str(r##"{"children":[
            {"type":"frame","id":"no-paint","width":10,"height":10,"stroke":{"align":"inside","thickness":1}},
            {"type":"frame","id":"no-width","width":10,"height":10,"stroke":"#ff0000","strokeAlignment":"inner"},
            {"type":"frame","id":"no-thickness","width":10,"height":10,"stroke":{"align":"inside","fill":"#ff0000"}},
            {"type":"frame","id":"old","width":10,"height":10,"stroke":{"align":"inside","thickness":1,"fill":"#ff0000"}},
            {"type":"frame","id":"new","width":10,"height":10,"stroke":"#ff0000","strokeWidth":{"bottom":1}}
        ]}"##).unwrap();
        let mut bc = crate::model::BuildCtx::new(&d);
        let tree = bc.build_list(d.children(), &HashMap::new(), None, 0);
        let drawn: Vec<bool> = tree.iter().map(|n| n.stroke.is_some()).collect();
        assert_eq!(drawn, [false, false, false, true, true]);
    }

    #[test]
    fn the_dictionary_has_every_id_of_theirs() {
        let t = translate(&theirs(), "pencil:test.lib.pen", "pencil-test").unwrap();
        assert_eq!(t.dictionary["components"]["BBBBB"], json!({ "name": "Button/Default variant", "to": "button-default-variant" }));
        assert_eq!(t.dictionary["layers"]["PPPPP"], "button-default-variant__path");
        assert_eq!(t.dictionary["layers"]["UUUUU"], "card__button-default-variant");
        assert_eq!(t.dictionary["layers"]["BOARD"], "kit-components");
        assert_eq!(t.dictionary["components"].as_object().unwrap().len() + t.dictionary["layers"].as_object().unwrap().len(), 11);
    }
}
