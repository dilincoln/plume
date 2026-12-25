//! The design document: kept as JSON so files round-trip with every property intact.

use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;

pub const WRITE_VERSION: &str = "2.22";

/// The extension Plume gives a design file it names itself.
pub const EXT: &str = "plm";
/// What a design file may end in, as the file dialogs filter: Plume's own extension first, then
/// `.pen`, the one the format came with. A `.pen` file is opened and saved under its own name.
pub const EXTS: [&str; 2] = [".plm", ".pen"];

/// A design's file name without its extension: "landing.plm" and "landing.pen" are both "landing".
pub fn stem(name: &str) -> &str {
    EXTS.iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name)
}

#[derive(Clone)]
pub struct Document {
    pub json: Map<String, Value>,
    pub path: Option<PathBuf>,
}

/// A path of child indices from the document root to a node.
pub type NodePath = Vec<usize>;

impl Document {
    pub fn empty() -> Self {
        let mut json = Map::new();
        json.insert("version".into(), json!(WRITE_VERSION));
        json.insert("children".into(), json!([]));
        Document { json, path: None }
    }

    pub fn from_str(text: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("Not a design file: {e}"))?;
        let Value::Object(mut json) = v else {
            return Err("Not a design file: the top level is not an object".into());
        };
        if !json.get("children").map(|c| c.is_array()).unwrap_or(false) {
            json.insert("children".into(), json!([]));
        }
        let mut doc = Document { json, path: None };
        doc.ensure_ids();
        Ok(doc)
    }

    pub fn load(path: &std::path::Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let mut d = Self::from_str(&text)?;
        d.path = Some(path.to_path_buf());
        Ok(d)
    }

    pub fn to_string_pretty(&self) -> String {
        let mut json = self.json.clone();
        json.insert("version".into(), json!(WRITE_VERSION));
        crate::imports::as_written(&mut json);
        serde_json::to_string_pretty(&Value::Object(json)).unwrap_or_default()
    }

    pub fn save_to(&mut self, path: &std::path::Path) -> Result<(), String> {
        std::fs::write(path, self.to_string_pretty()).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
        self.path = Some(path.to_path_buf());
        Ok(())
    }

    pub fn file_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("Untitled.{EXT}"))
    }

    pub fn children(&self) -> &Vec<Value> {
        static EMPTY: Vec<Value> = Vec::new();
        self.json.get("children").and_then(|c| c.as_array()).unwrap_or(&EMPTY)
    }

    pub fn children_mut(&mut self) -> &mut Vec<Value> {
        let c = self.json.entry("children").or_insert_with(|| json!([]));
        if !c.is_array() {
            *c = json!([]);
        }
        c.as_array_mut().unwrap()
    }

    pub fn variables(&self) -> Option<&Map<String, Value>> {
        self.json.get("variables").and_then(|v| v.as_object())
    }

    /// The libraries this document imports that Plume ships (see [`crate::imports`]).
    pub fn imports(&self) -> Vec<&'static crate::imports::Mounted> {
        crate::imports::of(&self.json)
    }

    /// A variable by name: one of the document's own, or one of a library it imports
    /// (`L:--border`).
    pub fn variable(&self, name: &str) -> Option<&Value> {
        if let Some(v) = self.variables().and_then(|m| m.get(name)) {
            return Some(v);
        }
        let (alias, theirs) = name.split_once(':')?;
        crate::imports::mounted(&self.json, alias)?.variables.get(theirs)
    }

    /// The theme axes with their values: the document's own, then those of the libraries it
    /// imports (their variables change with them).
    pub fn themes(&self) -> Vec<(String, Vec<String>)> {
        let mut out = Vec::new();
        if let Some(Value::Object(t)) = self.json.get("themes") {
            for (k, v) in t {
                let vals: Vec<String> = v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                out.push((k.clone(), vals));
            }
        }
        for library in self.imports() {
            for (axis, values) in &library.themes {
                if !out.iter().any(|(a, _)| a == axis) {
                    out.push((axis.clone(), values.clone()));
                }
            }
        }
        out
    }

    // ---------- tree navigation ----------

    pub fn node(&self, path: &[usize]) -> Option<&Value> {
        let mut list = self.children();
        let mut node: Option<&Value> = None;
        for &i in path {
            let n = list.get(i)?;
            node = Some(n);
            list = match n.get("children").and_then(|c| c.as_array()) {
                Some(c) => c,
                None => {
                    static EMPTY: Vec<Value> = Vec::new();
                    &EMPTY
                }
            };
        }
        node
    }

    pub fn node_mut(&mut self, path: &[usize]) -> Option<&mut Value> {
        let (first, rest) = path.split_first()?;
        let mut node = self.children_mut().get_mut(*first)?;
        for &i in rest {
            node = node.get_mut("children")?.as_array_mut()?.get_mut(i)?;
        }
        Some(node)
    }

    /// The child list of the node at `path` (the root list when `path` is empty).
    pub fn list_mut(&mut self, path: &[usize]) -> Option<&mut Vec<Value>> {
        if path.is_empty() {
            return Some(self.children_mut());
        }
        let n = self.node_mut(path)?.as_object_mut()?;
        let c = n.entry("children").or_insert_with(|| json!([]));
        if !c.is_array() {
            *c = json!([]);
        }
        c.as_array_mut()
    }

    pub fn list_len(&self, path: &[usize]) -> usize {
        if path.is_empty() {
            return self.children().len();
        }
        self.node(path).and_then(|n| n.get("children")).and_then(|c| c.as_array()).map(|a| a.len()).unwrap_or(0)
    }

    pub fn find_path(&self, id: &str) -> Option<NodePath> {
        fn walk(list: &[Value], id: &str, path: &mut NodePath) -> bool {
            for (i, n) in list.iter().enumerate() {
                path.push(i);
                if n.get("id").and_then(|v| v.as_str()) == Some(id) {
                    return true;
                }
                if let Some(c) = n.get("children").and_then(|c| c.as_array()) {
                    if walk(c, id, path) {
                        return true;
                    }
                }
                path.pop();
            }
            false
        }
        let mut p = Vec::new();
        if walk(self.children(), id, &mut p) {
            Some(p)
        } else {
            None
        }
    }

    pub fn node_by_id(&self, id: &str) -> Option<&Value> {
        self.find_path(id).and_then(|p| self.node(&p))
    }

    pub fn node_by_id_mut(&mut self, id: &str) -> Option<&mut Value> {
        let p = self.find_path(id)?;
        self.node_mut(&p)
    }

    pub fn parent_id(&self, id: &str) -> Option<String> {
        let p = self.find_path(id)?;
        if p.len() < 2 {
            return None;
        }
        self.node(&p[..p.len() - 1]).and_then(|n| n.get("id")).and_then(|v| v.as_str()).map(String::from)
    }

    pub fn remove(&mut self, path: &[usize]) -> Option<Value> {
        let (last, parent) = path.split_last()?;
        let list = self.list_mut(parent)?;
        if *last < list.len() {
            Some(list.remove(*last))
        } else {
            None
        }
    }

    pub fn insert(&mut self, parent: &[usize], index: usize, node: Value) {
        if let Some(list) = self.list_mut(parent) {
            let i = index.min(list.len());
            list.insert(i, node);
        }
    }

    /// Every id in the document, with how deep it sits.
    pub fn all_ids(&self) -> Vec<String> {
        let mut out = Vec::new();
        fn walk(list: &[Value], out: &mut Vec<String>) {
            for n in list {
                if let Some(id) = n.get("id").and_then(|v| v.as_str()) {
                    out.push(id.to_string());
                }
                if let Some(c) = n.get("children").and_then(|c| c.as_array()) {
                    walk(c, out);
                }
            }
        }
        walk(self.children(), &mut out);
        out
    }

    /// Give every node without an id (or with a duplicate one) a fresh unique id.
    pub fn ensure_ids(&mut self) {
        let mut seen: HashMap<String, ()> = HashMap::new();
        fn walk(list: &mut [Value], seen: &mut HashMap<String, ()>) {
            for n in list.iter_mut() {
                if let Some(obj) = n.as_object_mut() {
                    let id = obj.get("id").and_then(|v| v.as_str()).map(String::from);
                    let fresh = match id {
                        Some(id) if !id.is_empty() && !id.contains('/') && !seen.contains_key(&id) => id,
                        _ => {
                            let mut nid = new_id();
                            while seen.contains_key(&nid) {
                                nid = new_id();
                            }
                            obj.insert("id".into(), json!(nid.clone()));
                            nid
                        }
                    };
                    seen.insert(fresh, ());
                    if let Some(Value::Array(c)) = obj.get_mut("children") {
                        walk(c, seen);
                    }
                }
            }
        }
        walk(self.children_mut(), &mut seen);
    }
}

/// Give copied nodes and everything inside them fresh ids (used by duplicate and paste). Nodes
/// copied together go in one call, so interactions between them link the copies to each other.
pub fn reassign_ids(nodes: &mut [Value]) {
    fn walk(v: &mut Value, ids: &mut HashMap<String, String>) {
        if let Some(obj) = v.as_object_mut() {
            let new = new_id();
            if let Some(Value::String(old)) = obj.insert("id".into(), json!(new)) {
                ids.insert(old, new);
            }
            if let Some(Value::Array(c)) = obj.get_mut("children") {
                for ch in c {
                    walk(ch, ids);
                }
            }
        }
    }
    let mut ids = HashMap::new();
    nodes.iter_mut().for_each(|n| walk(n, &mut ids));
    nodes.iter_mut().for_each(|n| crate::flow::retarget(n, &ids));
}

/// A short random id: five letters and digits.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static STATE: AtomicU64 = AtomicU64::new(0);
    let mut s = STATE.load(Ordering::Relaxed);
    if s == 0 {
        s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    }
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(5);
    for _ in 0..5 {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        out.push(CHARS[(s % CHARS.len() as u64) as usize] as char);
    }
    STATE.store(s, Ordering::Relaxed);
    out
}

pub fn get_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

pub fn node_type(v: &Value) -> &str {
    get_str(v, "type").unwrap_or("")
}

pub fn node_id(v: &Value) -> &str {
    get_str(v, "id").unwrap_or("")
}

pub fn can_have_children(t: &str) -> bool {
    matches!(t, "frame" | "group")
}

pub fn default_name(t: &str) -> &'static str {
    match t {
        "frame" => "Frame",
        "group" => "Group",
        "rectangle" => "Rectangle",
        "ellipse" => "Ellipse",
        "polygon" => "Polygon",
        "path" => "Path",
        "line" => "Line",
        "text" => "Text",
        "note" => "Note",
        "icon" | "icon_font" => "Icon",
        "ref" => "Instance",
        "script" => "Script",
        "browser" => "Browser",
        "prompt" => "Prompt",
        _ => "Layer",
    }
}

/// Display name of a node: its `name`, or a short version of its text, or its type.
pub fn display_name(v: &Value) -> String {
    if let Some(n) = get_str(v, "name") {
        if !n.is_empty() {
            return n.to_string();
        }
    }
    let t = node_type(v);
    if t == "text" || t == "note" {
        if let Some(c) = get_str(v, "content") {
            let c: String = c.lines().next().unwrap_or("").chars().take(40).collect();
            if !c.is_empty() {
                return c;
            }
        }
    }
    default_name(t).to_string()
}

#[cfg(test)]
mod ext_tests {
    use super::*;

    #[test]
    fn a_new_design_is_named_with_plumes_own_extension() {
        assert_eq!(Document::empty().file_name(), "Untitled.plm");
    }

    #[test]
    fn a_pen_file_keeps_its_name_and_both_extensions_drop_for_a_label() {
        let mut d = Document::empty();
        d.path = Some(PathBuf::from("/designs/landing.pen"));
        assert_eq!(d.file_name(), "landing.pen");
        assert_eq!(stem("landing.pen"), "landing");
        assert_eq!(stem("landing.plm"), "landing");
        assert_eq!(stem("notes.json"), "notes.json");
    }
}
