//! The libraries a document imports: `"imports": { "L": "pencil:shadcn.lib.pen" }` makes that
//! library's components and variables the document's, under the name it gives (`L:VSnC2` is a
//! component of it, `$L:--border` a variable). This is how Pencil writes a document drawn with
//! one of its bundled libraries, and the document is read and saved that way, untouched.
//!
//! Plume ships its own copy of such a library, the same layers under ids that say what each is
//! (see `registry::pencil`), with the dictionary from their ids to ours: a document goes on
//! naming Pencil's ids, and they are looked up here.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What `imports` may name: the library as a Plume document, and the dictionary of its ids.
const SHIPPED: &[(&str, &str, &str)] = &[("pencil:shadcn.lib.pen", include_str!("registry/pencil/shadcn.lib.plm"), include_str!("registry/pencil/shadcn.ids.json"))];

/// A library as one document sees it, under the name the document imports it by.
pub struct Mounted {
    /// The name the document gives it (`L`).
    pub alias: String,
    /// Its layers. What they name of the library's own is written as the document would write
    /// it (`L:button-default`, `$L:--border`), so one lookup serves both.
    pub nodes: Vec<Value>,
    pub variables: Map<String, Value>,
    pub themes: Vec<(String, Vec<String>)>,
    /// The ids the library's maker gave its layers → ours.
    ids: HashMap<String, String>,
    /// Ours → theirs.
    back: HashMap<String, String>,
}

impl Mounted {
    /// The id of ours for one a document names (`VSnC2`, or already ours).
    pub fn ours<'s>(&'s self, id: &'s str) -> &'s str {
        self.ids.get(id).map(|s| s.as_str()).unwrap_or(id)
    }

    /// A path to a layer an instance overrides (`8tnXG`, `i0Z3E/SDRKn`), in our ids.
    pub fn path(&self, path: &str) -> String {
        let prefix = format!("{}:", self.alias);
        path.split('/').map(|step| self.ours(step.strip_prefix(&prefix).unwrap_or(step))).collect::<Vec<_>>().join("/")
    }

    /// The id the library's maker gave a layer, for one of ours (or theirs already).
    fn theirs<'s>(&'s self, id: &'s str) -> &'s str {
        self.back.get(id).map(|s| s.as_str()).unwrap_or(id)
    }

    /// Every id a document may name a layer of this library by, with ours for it.
    pub fn names(&self) -> impl Iterator<Item = (&str, &str)> {
        self.ids.iter().map(|(their, ours)| (their.as_str(), ours.as_str()))
    }
}

/// Writes what a library names of its own the way a document importing it as `alias` would.
fn qualify(v: &mut Value, alias: &str, variables: &Map<String, Value>) {
    match v {
        // `$45.00` in a text is not a variable: only names the library has are bindings.
        Value::String(s) => {
            if s.strip_prefix('$').is_some_and(|name| variables.contains_key(name)) {
                *s = format!("${alias}:{}", &s[1..]);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|c| qualify(c, alias, variables)),
        Value::Object(o) => {
            if o.get("type").and_then(|t| t.as_str()) == Some("ref") {
                if let Some(Value::String(r)) = o.get_mut("ref") {
                    *r = format!("{alias}:{r}");
                }
            }
            for (k, c) in o.iter_mut() {
                match (k.as_str(), c) {
                    // The components a slot takes.
                    ("slot", Value::Array(slot)) => slot.iter_mut().for_each(|s| {
                        if let Value::String(s) = s {
                            *s = format!("{alias}:{s}");
                        }
                    }),
                    ("ref", _) => {}
                    (_, c) => qualify(c, alias, variables),
                }
            }
        }
        _ => {}
    }
}

fn mount(alias: &str, library: &str, ids: &str) -> Option<Mounted> {
    let library = crate::doc::Document::from_str(library).ok()?;
    let ids: Value = serde_json::from_str(ids).ok()?;
    let own = library.variables().cloned().unwrap_or_default();
    let mut nodes = library.children().clone();
    nodes.iter_mut().for_each(|n| qualify(n, alias, &own));
    let mut variables = own.clone();
    variables.values_mut().for_each(|v| qualify(v, alias, &own));
    let layers = ids.get("layers").and_then(|l| l.as_object()).into_iter().flatten().filter_map(|(their, ours)| Some((their.clone(), ours.as_str()?.to_string())));
    let components = ids.get("components").and_then(|c| c.as_object()).into_iter().flatten().filter_map(|(their, c)| Some((their.clone(), c.get("to")?.as_str()?.to_string())));
    let ids: HashMap<String, String> = layers.chain(components).collect();
    let back = ids.iter().map(|(their, ours)| (ours.clone(), their.clone())).collect();
    Some(Mounted { alias: alias.to_string(), nodes, variables, themes: library.themes(), ids, back })
}

/// The library `json` (a document) imports as `alias`, when Plume ships it. A library is read
/// once for each name it is imported by, and kept.
pub fn mounted(json: &Map<String, Value>, alias: &str) -> Option<&'static Mounted> {
    static KEPT: OnceLock<Mutex<HashMap<String, HashMap<String, Option<&'static Mounted>>>>> = OnceLock::new();
    let from = json.get("imports")?.as_object()?.get(alias)?.as_str()?;
    let mut kept = KEPT.get_or_init(Default::default).lock().ok()?;
    if let Some(m) = kept.get(from).and_then(|by| by.get(alias)) {
        return *m;
    }
    let made = SHIPPED.iter().find(|(name, _, _)| *name == from).and_then(|(_, library, ids)| mount(alias, library, ids)).map(|m| &*Box::leak(Box::new(m)));
    kept.entry(from.to_string()).or_default().insert(alias.to_string(), made);
    made
}

/// Writes what `json` (a document) names of the libraries it imports by the ids their maker
/// gave them, whichever way it was named while the document was open. Ours and theirs both
/// read here, but the tool the document came from only knows its own: a file is always saved
/// in its words.
pub fn as_written(json: &mut Map<String, Value>) {
    fn walk(v: &mut Value, libraries: &[&'static Mounted]) {
        match v {
            Value::Array(list) => list.iter_mut().for_each(|c| walk(c, libraries)),
            Value::Object(o) => {
                let library = match (o.get("type").and_then(|t| t.as_str()), o.get("ref").and_then(|r| r.as_str()).and_then(|r| r.split_once(':'))) {
                    (Some("ref"), Some((alias, id))) => libraries.iter().find(|m| m.alias == alias).map(|m| (*m, id.to_string())),
                    _ => None,
                };
                if let Some((m, id)) = library {
                    o.insert("ref".into(), Value::String(format!("{}:{}", m.alias, m.theirs(&id))));
                    if let Some(Value::Object(desc)) = o.get_mut("descendants") {
                        let prefix = format!("{}:", m.alias);
                        // Only what is named by an id of ours is rewritten, as they write it
                        // (`L:8tnXG`); the rest stays letter for letter.
                        let theirs = |step: &str| match m.back.get(step.strip_prefix(&prefix).unwrap_or(step)) {
                            Some(their) => format!("{prefix}{their}"),
                            None => step.to_string(),
                        };
                        let mut written = Map::new();
                        for (path, ov) in std::mem::take(desc) {
                            let path = path.split('/').map(theirs).collect::<Vec<_>>().join("/");
                            // The same layer named both ways is one override.
                            match (written.get_mut(&path), ov) {
                                (Some(Value::Object(old)), Value::Object(new)) => old.extend(new),
                                (_, ov) => drop(written.insert(path, ov)),
                            }
                        }
                        *desc = written;
                    }
                }
                o.values_mut().for_each(|c| walk(c, libraries));
            }
            _ => {}
        }
    }
    let libraries = of(json);
    if libraries.is_empty() {
        return;
    }
    if let Some(children) = json.get_mut("children") {
        walk(children, &libraries);
    }
}

/// Every library `json` imports that Plume ships.
pub fn of(json: &Map<String, Value>) -> Vec<&'static Mounted> {
    let Some(imports) = json.get("imports").and_then(|i| i.as_object()) else { return vec![] };
    imports.keys().filter_map(|alias| mounted(json, alias)).collect()
}

#[cfg(test)]
mod tests {
    use crate::doc::Document;
    use crate::model::{BuildCtx, RNode};
    use std::collections::HashMap;

    /// A document as Pencil writes one drawn with its shadcn library.
    fn theirs() -> Document {
        Document::from_str(r##"{"version":"2.17","imports":{"L":"pencil:shadcn.lib.pen"},"children":[
            {"type":"frame","id":"screen","width":390,"height":200,"fill":"$L:--background","layout":"vertical","children":[
                {"type":"ref","id":"go","ref":"L:C3KOZ","descendants":{"L:NEMHS":{"content":"Liberar acesso"}}},
                {"type":"ref","id":"tag","ref":"L:WuUMk","descendants":{"zHpCv":{"content":"Financeiro"}}},
                {"type":"text","id":"t","content":"Olá","fill":"$L:--foreground"}
            ]}
        ]}"##).unwrap()
    }

    fn texts(n: &RNode, out: &mut Vec<String>) {
        out.extend(n.text.as_ref().map(|t| t.content.clone()));
        n.children.iter().for_each(|c| texts(c, out));
    }

    #[test]
    fn a_document_drawn_with_pencils_library_shows() {
        let d = theirs();
        let mut bc = BuildCtx::new(&d);
        let tree = bc.build_list(d.children(), &HashMap::new(), None, 0);
        let screen = &tree[0];
        assert!(!screen.fills.is_empty(), "a colour of the library fills the screen");
        assert_eq!(screen.children.len(), 3, "both instances find their components");
        // What an instance overrides is named by Pencil's ids and lands on our layers, also
        // through a variant (Badge/Secondary is Badge/Default with another fill).
        let mut said = vec![];
        texts(screen, &mut said);
        assert_eq!(said, ["Liberar acesso", "Financeiro", "Olá"]);
        assert_eq!(screen.children[0].component_name.as_deref(), Some("Button/Large/Default"));
    }

    #[test]
    fn the_librarys_themes_are_the_documents() {
        let d = theirs();
        assert!(d.themes().iter().any(|(axis, values)| axis == "Mode" && values.contains(&"Dark".to_string())));
        let ink = |mode: &str| crate::vars::resolve(&d, &HashMap::from([("Mode".to_string(), mode.to_string())]), &serde_json::json!("$L:--foreground"));
        assert_ne!(ink("Light"), ink("Dark"));
        assert!(ink("Light").is_string());
        // The file itself is as it came: nothing of the library is written into it.
        assert!(d.json.get("variables").is_none() && d.json.get("themes").is_none());
        assert_eq!(d.json["imports"]["L"], "pencil:shadcn.lib.pen");
    }

    #[test]
    fn a_document_is_saved_in_the_words_of_the_tool_it_came_from() {
        // Pencil only knows its own ids: what was named by ours while the document was open
        // (an agent placing `L:button-large-default`, an override on one of our layers) goes
        // to the file as Pencil would have written it.
        let mut d = theirs();
        d.children_mut()[0]["children"].as_array_mut().unwrap().push(serde_json::json!(
            {"type":"ref","id":"more","ref":"L:button-large-default","descendants":{"button-large-default__button":{"content":"Mais"},"L:NEMHS":{"fill":"#fff"}}}
        ));
        let saved: serde_json::Value = serde_json::from_str(&d.to_string_pretty()).unwrap();
        let kids = saved["children"][0]["children"].as_array().unwrap();
        assert_eq!(kids[3]["ref"], "L:C3KOZ");
        assert_eq!(kids[3]["descendants"], serde_json::json!({ "L:NEMHS": { "content": "Mais", "fill": "#fff" } }));
        // What was theirs already is as it was, and nothing of the library is in the file.
        assert_eq!(kids[0], theirs().json["children"][0]["children"][0]);
        assert_eq!(saved["imports"]["L"], "pencil:shadcn.lib.pen");
        assert!(saved.get("variables").is_none());
        // Saved and read again, it shows the same.
        let again = Document::from_str(&d.to_string_pretty()).unwrap();
        let mut said = vec![];
        let mut bc = BuildCtx::new(&again);
        texts(&bc.build_list(again.children(), &HashMap::new(), None, 0)[0], &mut said);
        assert_eq!(said, ["Liberar acesso", "Financeiro", "Olá", "Mais"]);
    }

    #[test]
    fn the_librarys_variables_can_be_picked() {
        let d = theirs();
        let colours = &crate::vars::choices(&d, &HashMap::new())["color"];
        assert!(colours.iter().any(|(name, value)| name == "L:--border" && value.is_string()));
    }

    #[test]
    fn a_library_plume_does_not_have_is_left_alone() {
        let d = Document::from_str(r##"{"imports":{"X":"pencil:unknown.lib.pen"},"children":[{"type":"ref","id":"a","ref":"X:abcde"}]}"##).unwrap();
        assert!(d.imports().is_empty());
        let mut bc = BuildCtx::new(&d);
        assert!(bc.build_list(d.children(), &HashMap::new(), None, 0).is_empty());
    }
}
