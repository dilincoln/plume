//! Design variables shared by the sidebar, the AI tools and the MCP server.
//!
//! A variable has a `type` - `color`, `number` or `string` - and a value that is either one plain
//! value or a list of `{ "value": v, "theme": { "Axis": "Value" } }` entries (see guide.rs). A
//! property binds to one with the string `"$name"`. In the sidebar, colour fields take colour
//! variables, number fields number variables and the font family picker string variables;
//! position, size and rotation take no variable.

use crate::doc::Document;
use crate::model::{parse_color, BuildCtx};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub const KINDS: [&str; 3] = ["color", "number", "string"];

/// Properties a colour variable can drive (also inside fill objects, gradient stops, strokes and
/// shadows).
pub const COLOR_PROPS: &[&str] = &["fill", "color", "stroke"];
/// Properties a number variable can drive. Not x, y, width, height or rotation.
pub const NUMBER_PROPS: &[&str] = &[
    "gap", "padding", "cornerRadius", "opacity", "strokeWidth", "thickness", "fontSize", "lineHeight", "letterSpacing", "blur", "spread", "polygonCount", "startAngle", "sweepAngle", "innerRadius", "position",
];
/// Properties a string variable can drive.
pub const STRING_PROPS: &[&str] = &["fontFamily"];
/// Properties that never take a variable in the editor's sidebar.
pub const NO_VARIABLE_PROPS: &[&str] = &["x", "y", "width", "height", "rotation"];

/// What a property expects, when it can be bound at all.
pub fn prop_kind(key: &str) -> Option<&'static str> {
    if COLOR_PROPS.contains(&key) {
        Some("color")
    } else if NUMBER_PROPS.contains(&key) {
        Some("number")
    } else if STRING_PROPS.contains(&key) {
        Some("string")
    } else {
        None
    }
}

/// The bindable properties per type, as tools report them to agents.
pub fn bindable() -> Value {
    json!({
        "color": "fill (a colour fill, the colour of a fill object or of a gradient stop), text fill, stroke colour (`stroke` or `stroke.fill`), shadow `color`, note `color`",
        "number": "gap, padding (or one side of it), cornerRadius (or one corner), opacity, strokeWidth / stroke.thickness, fontSize, lineHeight, letterSpacing, shadow offset x / y, blur and spread, polygonCount, startAngle, sweepAngle, innerRadius, gradient stop position",
        "string": "fontFamily",
        "never": "x, y, width, height and rotation take plain numbers only"
    })
}

/// The variable a value binds to (`"$name"` → `name`).
pub fn bound(v: Option<&Value>) -> Option<&str> {
    v.and_then(|v| v.as_str()).and_then(|s| s.strip_prefix('$')).filter(|s| !s.is_empty())
}

/// Follow `$name` references (at most 8 deep) to a plain value under `theme`.
pub fn resolve(doc: &Document, theme: &HashMap<String, String>, v: &Value) -> Value {
    let mut cur = v.clone();
    for _ in 0..8 {
        let Some(name) = bound(Some(&cur)).map(String::from) else { return cur };
        let Some(var) = doc.variable(&name) else { return Value::Null };
        cur = match var.get("value").cloned().unwrap_or(Value::Null) {
            Value::Array(entries) => crate::model::pick_theme_value(&entries, theme),
            other => other,
        };
    }
    cur
}

/// A property's number, through variables.
pub fn num(doc: &Document, theme: &HashMap<String, String>, v: Option<&Value>) -> Option<f32> {
    v.map(|v| resolve(doc, theme, v)).and_then(|v| v.as_f64()).map(|f| f as f32)
}

pub fn kind_of<'a>(doc: &'a Document, name: &str) -> Option<&'a str> {
    doc.variable(name).and_then(|v| v.get("type")).and_then(|t| t.as_str())
}

/// Every variable of each type with its value under `theme`, sorted by name.
pub fn choices(doc: &Document, theme: &HashMap<String, String>) -> HashMap<&'static str, Vec<(String, Value)>> {
    let bc = BuildCtx::new(doc);
    let mut out: HashMap<&'static str, Vec<(String, Value)>> = KINDS.iter().map(|k| (*k, vec![])).collect();
    // The document's own, then those of the libraries it imports, by the names it binds them
    // with (`L:--border`).
    let own = doc.variables().into_iter().flatten().map(|(name, var)| (name.clone(), var));
    let imported = doc.imports().into_iter().flat_map(|l| l.variables.iter().map(move |(name, var)| (format!("{}:{name}", l.alias), var)));
    for (name, var) in own.chain(imported) {
        let kind = var.get("type").and_then(|t| t.as_str()).unwrap_or("string");
        let Some(k) = KINDS.iter().find(|k| **k == kind) else { continue };
        let resolved = bc.resolve(&Value::String(format!("${name}")), theme);
        out.get_mut(k).expect("every kind").push((name, resolved));
    }
    for list in out.values_mut() {
        list.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    }
    out
}

fn value_fits(kind: &str, v: &Value) -> bool {
    match (kind, v) {
        (_, Value::String(s)) if s.starts_with('$') => true,
        ("color", Value::String(s)) => parse_color(s).is_some(),
        ("number", Value::Number(_)) => true,
        ("string", Value::String(_)) => true,
        _ => false,
    }
}

fn refs_in(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => s.strip_prefix('$').map(|n| vec![n.to_string()]).unwrap_or_default(),
        Value::Array(a) => a.iter().filter_map(|e| e.get("value")).flat_map(refs_in).collect(),
        _ => vec![],
    }
}

/// Define, change or remove variables.
/// `variables`: name → `{type, value}`; `replace` drops the others first; `remove` lists names to
/// delete. Theme axes and values used by entries that the document lacks are registered.
pub fn set_variables(doc: &mut Map<String, Value>, args: &Value) -> Result<Value, String> {
    let given = args.get("variables").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    let remove: Vec<String> = args.get("remove").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(|s| s.trim_start_matches('$').to_string())).collect()).unwrap_or_default();
    let replace = args.get("replace").and_then(|v| v.as_bool()).unwrap_or(false);
    if given.is_empty() && remove.is_empty() && !replace {
        return Err("give `variables` to set (name → {type, value}) or `remove` to delete".into());
    }
    let mut vars: Map<String, Value> = if replace { Map::new() } else { doc.get("variables").and_then(|v| v.as_object()).cloned().unwrap_or_default() };
    let mut themes: Map<String, Value> = doc.get("themes").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    let mut errors = vec![];
    let mut set = vec![];
    for (name, def) in &given {
        if name.trim().is_empty() || name.starts_with('$') {
            errors.push(format!("`{name}`: a variable's name must not be empty or start with $ (the $ only goes in references)"));
            continue;
        }
        let Some(obj) = def.as_object() else {
            errors.push(format!("`{name}`: give an object {{\"type\": \"color\" | \"number\" | \"string\", \"value\": ...}}, not a bare value"));
            continue;
        };
        let kind = obj.get("type").and_then(|t| t.as_str()).unwrap_or("");
        if !KINDS.contains(&kind) {
            errors.push(format!("`{name}`: `type` must be \"color\", \"number\" or \"string\""));
            continue;
        }
        let Some(value) = obj.get("value") else {
            errors.push(format!("`{name}`: `value` is missing"));
            continue;
        };
        let ok = match value {
            Value::Array(entries) => {
                !entries.is_empty()
                    && entries.iter().all(|e| {
                        e.get("value").is_some_and(|v| value_fits(kind, v))
                            && e.get("theme").is_none_or(|t| t.as_object().is_some_and(|t| t.values().all(|v| v.is_string())))
                    })
            }
            v => value_fits(kind, v),
        };
        if !ok {
            let want = match kind {
                "color" => "a hex colour such as \"#4F6BFF\"",
                "number" => "a number",
                _ => "text",
            };
            errors.push(format!("`{name}`: each value must be {want} or a \"$other\" reference, alone or as a list of {{\"value\", \"theme\": {{\"Axis\": \"Value\"}}}} entries"));
            continue;
        }
        // Register theme axes and values the entries use.
        if let Value::Array(entries) = value {
            for t in entries.iter().filter_map(|e| e.get("theme").and_then(|t| t.as_object())) {
                for (axis, val) in t {
                    let list = themes.entry(axis.clone()).or_insert_with(|| json!([]));
                    if let (Value::Array(l), Some(v)) = (list, val.as_str()) {
                        if !l.iter().any(|x| x.as_str() == Some(v)) {
                            l.push(json!(v));
                        }
                    }
                }
            }
        }
        vars.insert(name.clone(), json!({ "type": kind, "value": value }));
        set.push(name.clone());
    }
    for n in &remove {
        vars.shift_remove(n);
    }
    // References must name a variable of the same type, and never loop back.
    for name in set.clone() {
        let kind = vars[&name]["type"].as_str().unwrap_or("").to_string();
        for r in refs_in(&vars[&name]["value"]) {
            let problem = match vars.get(&r).and_then(|v| v.get("type")).and_then(|t| t.as_str()) {
                None => Some(format!("`{name}` refers to `${r}`, which isn't a variable")),
                Some(k) if k != kind => Some(format!("`{name}` is a {kind} variable but `${r}` is a {k} variable")),
                _ => None,
            };
            if let Some(p) = problem {
                errors.push(p);
                vars.shift_remove(&name);
                set.retain(|s| *s != name);
                break;
            }
        }
    }
    for name in set.clone() {
        let mut seen = vec![name.clone()];
        let mut todo = refs_in(&vars[&name]["value"]);
        while let Some(r) = todo.pop() {
            if r == name {
                errors.push(format!("`{name}` would refer to itself through `${}`", seen.last().cloned().unwrap_or_default()));
                vars.shift_remove(&name);
                set.retain(|s| *s != name);
                break;
            }
            if seen.contains(&r) {
                continue;
            }
            seen.push(r.clone());
            if let Some(v) = vars.get(&r) {
                todo.extend(refs_in(&v["value"]));
            }
        }
    }
    if set.is_empty() && remove.is_empty() && !replace {
        return Err(errors.join("; "));
    }
    doc.insert("variables".into(), Value::Object(vars));
    if !themes.is_empty() {
        doc.insert("themes".into(), Value::Object(themes.clone()));
    }
    Ok(json!({ "set": set, "removed": remove, "themes": themes, "errors": errors }))
}

/// Problems with the `$name` references in a node (and its children): names that aren't
/// variables, a variable of the wrong type for the property, and variables on properties that
/// don't take them.
pub fn reference_warnings(doc: &Document, node: &Value) -> Vec<String> {
    fn check(doc: &Document, owner: &str, key: &str, v: &Value, out: &mut Vec<String>) {
        let Some(name) = bound(Some(v)) else { return };
        if NO_VARIABLE_PROPS.contains(&key) {
            out.push(format!("{owner}: `{key}` takes a plain number, not a variable (`${name}`)"));
            return;
        }
        let Some(want) = prop_kind(key) else { return };
        match kind_of(doc, name) {
            None => out.push(format!("{owner}: `{key}` uses `${name}`, which isn't a variable (set it with set_variables or use a value)")),
            Some(k) if k != want => out.push(format!("{owner}: `{key}` needs a {want} variable but `${name}` is a {k} variable")),
            _ => {}
        }
    }
    fn walk(doc: &Document, owner: &str, key: &str, v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(_) => check(doc, owner, key, v, out),
            Value::Array(a) => a.iter().for_each(|x| walk(doc, owner, key, x, out)),
            Value::Object(o) if key == "children" => {
                let id = o.get("id").and_then(|i| i.as_str()).unwrap_or("?");
                for (k, x) in o {
                    if k != "context" && k != "content" && k != "name" && k != "id" && k != "interactions" {
                        walk(doc, id, k, x, out);
                    }
                }
            }
            Value::Object(o) => {
                for (k, x) in o {
                    // Inside a fill / stroke / effect object the keys say what they hold; a
                    // shadow offset's x and y are numbers that do take variables.
                    let k2 = match (key, k.as_str()) {
                        ("offset", "x" | "y") => "blur",
                        (_, "fill") => "fill",
                        _ => k.as_str(),
                    };
                    walk(doc, owner, k2, x, out);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(doc, "", "children", node, &mut out);
    out.truncate(20);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::from_str(r##"{"version":"2.6","children":[],"variables":{"--ink":{"type":"color","value":"#111111"},"--gap":{"type":"number","value":8}}}"##).unwrap()
    }

    #[test]
    fn set_variables_checks_types_references_and_themes() {
        let mut d = doc();
        let r = set_variables(
            &mut d.json,
            &json!({"variables": {
                "--bg": {"type": "color", "value": [{"value": "#FFFFFF"}, {"value": "#000000", "theme": {"Mode": "Dark"}}]},
                "--space": {"type": "number", "value": "$--gap"},
                "--bad": {"type": "number", "value": "$--ink"},
                "$--nope": {"type": "color", "value": "#000"},
                "--loop": {"type": "number", "value": "$--loop"}
            }}),
        )
        .unwrap();
        assert_eq!(r["set"], json!(["--bg", "--space"]));
        assert_eq!(r["errors"].as_array().unwrap().len(), 3);
        assert_eq!(d.json["themes"]["Mode"], json!(["Dark"]));
        assert!(d.variables().unwrap().contains_key("--ink"));
        let r = set_variables(&mut d.json, &json!({"remove": ["--ink"]})).unwrap();
        assert_eq!(r["removed"], json!(["--ink"]));
        assert!(!d.variables().unwrap().contains_key("--ink"));
    }

    #[test]
    fn warnings_name_wrong_kinds_and_unknown_names() {
        let d = doc();
        let node = json!({"id": "a", "fill": "$--gap", "gap": "$--gap", "padding": ["$--gap", "$--nope"], "width": "$--gap",
            "effect": {"type": "shadow", "offset": {"x": "$--gap", "y": 2}, "color": "$--ink"}, "content": "$5"});
        let w = reference_warnings(&d, &node);
        assert_eq!(w.len(), 3, "{w:?}");
        assert!(w.iter().any(|s| s.contains("`fill` needs a color")));
        assert!(w.iter().any(|s| s.contains("$--nope")));
        assert!(w.iter().any(|s| s.contains("`width` takes a plain number")));
    }
}
