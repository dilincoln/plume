//! Builds a library document out of a registry: its theme as variables, its components as
//! reusable frames.
//!
//! A registry holds component source, not drawings, so the drawings come from running it. Each
//! component's own example (`button-demo`) is rendered, and every use of the component found in
//! it becomes a library component with the example's real content. Then each design prop is
//! swept through the values the source declares, so `Button/Destructive` exists even though the
//! example only shows `outline`.

use super::color;
use super::eval::{self, Interp, Node, El, V};
use super::nodes::{title_case, Converter};
use super::source::Source;
use super::tailwind::Theme;
use serde_json::{json, Map, Value as J};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Default)]
pub struct Options {
    /// Build only these items (all of the registry's components when empty).
    pub only: Vec<String>,
}

#[derive(Default, Debug)]
pub struct Report {
    pub items: usize,
    pub components: usize,
    /// Items that gave no component, each with the reason.
    pub skipped: Vec<(String, String)>,
    /// Classes met that were not understood, most frequent first.
    pub unknown: Vec<(String, usize)>,
}

/// The room an example is rendered in, like the preview pane of a registry's site.
const PREVIEW_WIDTH: f32 = 640.0;
const BOARD_WIDTH: f32 = 1440.0;
/// At most this many variants of one component.
const MAX_VARIANTS: usize = 64;

fn s<'j>(n: &'j J, key: &str) -> &'j str {
    n.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

/// The source of an item's component file.
fn main_source(item: &J) -> Option<String> {
    let files = item.get("files")?.as_array()?;
    files.iter().find(|f| s(f, "path").ends_with(".tsx") && f.get("content").is_some()).or_else(|| files.iter().find(|f| f.get("content").is_some())).and_then(|f| f["content"].as_str()).map(String::from)
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if c.is_alphanumeric() {
            // A new word starts at a capital after a small letter, and at the last capital of a
            // run of them (`InputOTPGroup` → `input-otp-group`).
            let after_small = i > 0 && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit());
            let ends_run = i > 0 && chars[i - 1].is_uppercase() && chars.get(i + 1).map(|n| n.is_lowercase()).unwrap_or(false);
            if c.is_uppercase() && (after_small || ends_run) && !out.ends_with('-') {
                out.push('-');
            }
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// `TabsList` → `Tabs List`.
fn spaced(pascal: &str) -> String {
    title_case(&slug(pascal))
}

/// A registry length (`0.625rem`, `8px`) in pixels.
fn length_px(v: &str) -> Option<f32> {
    let v = v.trim();
    v.strip_suffix("rem").and_then(|r| r.parse::<f32>().ok()).map(|r| r * 16.0).or_else(|| v.strip_suffix("px").and_then(|p| p.parse().ok()))
}

/// One base theme of the registry: its name and its light and dark values.
struct Palette {
    name: String,
    light: Map<String, J>,
    dark: Map<String, J>,
}

fn palettes(index: &[J], source: &mut dyn Source) -> Vec<Palette> {
    let mut out: Vec<Palette> = vec![];
    for it in index.iter().filter(|i| s(i, "type") == "registry:theme") {
        let full = if it.get("cssVars").is_some() { it.clone() } else { source.item(s(it, "name")).unwrap_or(J::Null) };
        let vars = &full["cssVars"];
        let Some(light) = vars.get("light").and_then(|l| l.as_object()).filter(|l| !l.is_empty()) else { continue };
        let name = s(it, "name").trim_start_matches("theme-");
        out.push(Palette { name: title_case(name), light: light.clone(), dark: vars.get("dark").and_then(|d| d.as_object()).cloned().unwrap_or_default() });
    }
    // The default style's own base comes first: it is what the document shows until switched.
    out.sort_by_key(|p| p.name != "Neutral");
    out
}

/// The theme as document variables, with the theme axes they vary on.
fn variables(palettes: &[Palette], extra: &[(String, String, Option<String>)]) -> (Map<String, J>, Map<String, J>, Theme) {
    let mut vars = Map::new();
    let mut colors: Vec<String> = vec![];
    let many = palettes.len() > 1;
    let Some(first) = palettes.first() else { return (vars, Map::new(), Theme::new(vec![], false)) };
    for name in first.light.keys() {
        let mut entries = vec![];
        for (i, p) in palettes.iter().enumerate() {
            let hex = |m: &Map<String, J>| m.get(name).and_then(|v| v.as_str()).and_then(color::parse).map(color::hex);
            let base = (many && i > 0).then(|| p.name.clone());
            if let Some(h) = hex(&p.light) {
                entries.push(match &base {
                    Some(b) => json!({ "value": h, "theme": { "Base": b } }),
                    None => json!({ "value": h }),
                });
            }
            if let Some(h) = hex(&p.dark) {
                entries.push(match &base {
                    Some(b) => json!({ "value": h, "theme": { "Base": b, "Mode": "Dark" } }),
                    None => json!({ "value": h, "theme": { "Mode": "Dark" } }),
                });
            }
        }
        if !entries.is_empty() {
            vars.insert(format!("--{name}"), json!({ "type": "color", "value": entries }));
            colors.push(name.clone());
        }
    }
    // Colours single components bring along (a sidebar's own tokens).
    for (name, light, dark) in extra {
        if vars.contains_key(&format!("--{name}")) {
            continue;
        }
        let Some(l) = color::parse(light).map(color::hex) else { continue };
        let mut entries = vec![json!({ "value": l })];
        if let Some(d) = dark.as_deref().and_then(color::parse).map(color::hex) {
            entries.push(json!({ "value": d, "theme": { "Mode": "Dark" } }));
        }
        vars.insert(format!("--{name}"), json!({ "type": "color", "value": entries }));
        colors.push(name.clone());
    }
    let radius = first.light.get("radius").and_then(|r| r.as_str()).and_then(length_px);
    if let Some(r) = radius {
        vars.insert("--radius".into(), json!({ "type": "number", "value": r }));
        // The steps shadcn derives from the one radius: sm and md below it, the rest above.
        for (step, delta) in [("sm", -4.0), ("md", -2.0), ("lg", 0.0), ("xl", 4.0), ("2xl", 8.0), ("3xl", 12.0), ("4xl", 16.0)] {
            vars.insert(format!("--radius-{step}"), json!({ "type": "number", "value": (r + delta).max(0.0) }));
        }
    }
    for (role, family) in [("sans", "Geist"), ("mono", "Geist Mono"), ("serif", "Georgia")] {
        vars.insert(format!("--font-{role}"), json!({ "type": "string", "value": family }));
    }
    let mut themes = Map::new();
    themes.insert("Mode".into(), json!(["Light", "Dark"]));
    if many {
        themes.insert("Base".into(), J::Array(palettes.iter().map(|p| json!(p.name)).collect()));
    }
    (vars, themes, Theme::new(colors, radius.is_some()))
}

/// A faded copy of a colour variable: the same entries, each with its alpha scaled.
fn faded(base: &J, percent: u8) -> J {
    let fade = |hex: &str| color::parse(hex).map(|c| color::hex([c[0], c[1], c[2], c[3] * percent as f32 / 100.0]));
    let entries: Vec<J> = base["value"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    let mut e = e.clone();
                    let h = e["value"].as_str().and_then(fade)?;
                    e["value"] = json!(h);
                    Some(e)
                })
                .collect()
        })
        .unwrap_or_default();
    json!({ "type": "color", "value": entries })
}

/// The classes the registry's base layer puts on every element (`* { @apply border-border }`).
fn base_classes(style_item: &J) -> Vec<String> {
    let mut out = vec![];
    if let Some(rules) = style_item["css"]["@layer base"]["*"].as_object() {
        for key in rules.keys() {
            if let Some(classes) = key.strip_prefix("@apply ") {
                out.extend(classes.split_whitespace().filter(|c| !c.starts_with("outline")).map(String::from));
            }
        }
    }
    out
}

/// Variant values per axis for each `const x = cva(...)` of a file: const name → axis → values.
fn cva_tables(program: &J) -> HashMap<String, Vec<(String, Vec<String>)>> {
    let mut out = HashMap::new();
    for st in program["body"].as_array().into_iter().flatten() {
        let decl = if s(st, "type") == "ExportNamedDeclaration" { &st["declaration"] } else { st };
        for d in decl["declarations"].as_array().into_iter().flatten() {
            let init = &d["init"];
            if s(init, "type") != "CallExpression" || s(&init["callee"], "name") != "cva" {
                continue;
            }
            let mut axes = vec![];
            for p in init["arguments"][1]["properties"].as_array().into_iter().flatten() {
                if s(&p["key"], "name") != "variants" {
                    continue;
                }
                for axis in p["value"]["properties"].as_array().into_iter().flatten() {
                    let key = |k: &J| k.get("name").or(k.get("value")).and_then(|v| v.as_str()).map(String::from);
                    let values = axis["value"]["properties"].as_array().into_iter().flatten().filter_map(|v| key(&v["key"])).collect();
                    if let Some(name) = key(&axis["key"]) {
                        axes.push((name, values));
                    }
                }
            }
            out.insert(s(&d["id"], "name").to_string(), axes);
        }
    }
    out
}

fn identifiers(n: &J, out: &mut HashSet<String>) {
    match n {
        J::Object(o) => {
            if o.get("type").and_then(|t| t.as_str()) == Some("Identifier") {
                if let Some(name) = o.get("name").and_then(|n| n.as_str()) {
                    out.insert(name.to_string());
                }
            }
            o.values().for_each(|v| identifiers(v, out));
        }
        J::Array(a) => a.iter().for_each(|v| identifiers(v, out)),
        _ => {}
    }
}

/// Removes the converter's private marks (`_comp`, `_room`) everywhere under `n`.
fn strip_marks(n: &mut J) {
    if let Some(o) = n.as_object_mut() {
        o.retain(|k, _| !k.starts_with('_'));
        if let Some(J::Array(kids)) = o.get_mut("children") {
            kids.iter_mut().for_each(strip_marks);
        }
    }
}

/// The outermost call of one of `item`'s components among those that made a layer.
fn use_of<'n>(n: &'n J, item: &str) -> Option<&'n J> {
    n["_comp"].as_array()?.iter().rev().find(|c| s(c, "item") == item)
}

/// Uses of `item`'s components found in a rendered example, outermost uses only.
fn harvest(n: &J, item: &str, out: &mut Vec<J>) {
    if use_of(n, item).is_some() {
        out.push(n.clone());
        return;
    }
    for c in n["children"].as_array().into_iter().flatten() {
        harvest(c, item, out);
    }
}

/// A component as it stands in the library, not in the example it came from: no position, and
/// the width it filled there written out.
fn detach(mut n: J) -> J {
    let room = n.get("_room").cloned();
    if let Some(o) = n.as_object_mut() {
        o.remove("layoutPosition");
        o.remove("x");
        o.remove("y");
        if o.get("width").and_then(|w| w.as_str()) == Some("fill_container") {
            match room {
                Some(r) => drop(o.insert("width".into(), r)),
                None => drop(o.remove("width")),
            }
        }
        if o.get("height").and_then(|h| h.as_str()) == Some("fill_container") {
            o.remove("height");
        }
    }
    n
}

fn axes_of(used: &J) -> Vec<(String, String)> {
    used["axes"].as_array().into_iter().flatten().filter_map(|p| Some((p[0].as_str()?.to_string(), p[1].as_str()?.to_string()))).collect()
}

/// `Button/Outline/Icon`: the component, then each design prop that is not at its default.
fn variant_name(export: &str, axes: &[(String, String)], defaults: &[(String, String)]) -> String {
    let mut parts = vec![spaced(export)];
    for (k, v) in axes {
        let is_default = defaults.iter().any(|(dk, dv)| dk == k && dv == v);
        if !is_default {
            parts.push(if v == "true" { title_case(k) } else { title_case(v) });
        }
    }
    if parts.len() == 1 && !defaults.is_empty() {
        parts.push("Default".into());
    }
    parts.join("/")
}

/// Gives every layer of a component an id that stays the same from one build to the next, so
/// instances made from an older build keep finding the layers they override.
fn assign_ids(n: &mut J, root: &str, used: &mut HashSet<String>, is_root: bool) {
    let Some(o) = n.as_object_mut() else { return };
    let want = if is_root { root.to_string() } else { format!("{root}__{}", slug(o.get("name").and_then(|n| n.as_str()).unwrap_or("layer"))) };
    let mut id = want.clone();
    let mut i = 2;
    while !used.insert(id.clone()) {
        id = format!("{want}-{i}");
        i += 1;
    }
    o.insert("id".into(), json!(id));
    if let Some(J::Array(kids)) = o.get_mut("children") {
        kids.iter_mut().for_each(|k| assign_ids(k, root, used, false));
    }
}

fn width_of(n: &J) -> f32 {
    n.get("width").and_then(|w| w.as_f64()).map(|w| w as f32).unwrap_or(180.0)
}

/// Whether a converted component draws anything at all.
fn draws(n: &J) -> bool {
    match s(n, "type") {
        "text" | "icon" => true,
        _ => n.get("fill").is_some() || n.get("stroke").is_some() || n["children"].as_array().map(|c| c.iter().any(draws)).unwrap_or(false),
    }
}

struct Built {
    name: String,
    node: J,
    /// What it draws: the export and the design props it was called with.
    export: String,
    axes: Vec<(String, String)>,
}

/// Everything one registry item contributes.
fn components_of(item: &str, interp: &mut Interp, conv: &Converter, program: Option<&J>) -> Result<Vec<Built>, String> {
    let module = interp.module(item).ok_or("its source is not in the registry")?;
    let exports: Vec<(String, Rc<eval::Closure>)> = module
        .exports
        .iter()
        .filter_map(|(name, v)| match v {
            V::Fn(c) if c.origin.as_ref().map(|o| o.0 == item).unwrap_or(false) && name.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) => Some((if name == "default" { c.origin.as_ref().map(|o| o.1.clone()).unwrap_or_default() } else { name.clone() }, c.clone())),
            _ => None,
        })
        .collect();
    if exports.is_empty() {
        return Err("it exports no component".into());
    }
    let render = |interp: &mut Interp, f: &Rc<eval::Closure>, props: Vec<(String, V)>, width: Option<f32>| -> Option<J> {
        let mut nodes = interp.render(&V::Jsx(Rc::new((V::Fn(f.clone()), props))));
        let root = match nodes.len() {
            0 => return None,
            1 => match nodes.remove(0) {
                Node::El(e) => e,
                Node::Text(_) => return None,
            },
            _ => El { tag: "div".into(), class: "flex flex-col gap-4".into(), children: nodes, ..Default::default() },
        };
        conv.convert(&root, &[], width)
    };

    // 1. Uses of the component in its own example.
    //    Rendered twice: as the page first shows it, then with its menus and dialogs open, which
    //    is where a floating component's own look is.
    let mut found: Vec<J> = vec![];
    if let Some(demo) = interp.module(&format!("{item}-demo")) {
        let entry = demo.export("default").or_else(|| demo.exports.iter().map(|(_, v)| v).find(|v| matches!(v, V::Fn(_)))).cloned();
        if let Some(V::Fn(f)) = entry {
            for open in [false, true] {
                interp.open_overlays = open;
                if let Some(tree) = render(interp, &f, vec![], Some(PREVIEW_WIDTH)) {
                    let from = found.len();
                    harvest(&tree, item, &mut found);
                    if open {
                        found[from..].iter_mut().for_each(|n| n["_open"] = json!(true));
                    }
                }
            }
            interp.open_overlays = false;
        }
    }
    let mut out: Vec<Built> = vec![];
    let mut seen: HashSet<(String, Vec<(String, String)>)> = HashSet::new();
    let defaults_of = |f: &Rc<eval::Closure>| eval::design_axes(&f.func, &[]);
    let keep = |seen: &mut HashSet<(String, Vec<(String, String)>)>, export: &str, axes: Vec<(String, String)>, node: J, defaults: &[(String, String)], out: &mut Vec<Built>, shown: bool| {
        if !draws(&node) || !seen.insert((export.to_string(), axes.clone())) {
            return;
        }
        let mut node = detach(node);
        let props = axes.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", ");
        // Where its content comes from matters to whoever compares it with the registry's own page.
        let origin = if shown { ", as the registry's example shows it" } else { "" };
        node["context"] = json!(format!("{export} from the registry item `{item}`{}{origin}.", if props.is_empty() { String::new() } else { format!(" ({props})") }));
        out.push(Built { name: variant_name(export, &axes, defaults), node, export: export.to_string(), axes });
    };
    let mut used_exports: Vec<String> = vec![];
    for n in found {
        let Some(used) = use_of(&n, item).cloned() else { continue };
        let export = s(&used, "export").to_string();
        let Some((_, f)) = exports.iter().find(|(name, _)| *name == export) else { continue };
        if !used_exports.contains(&export) {
            used_exports.push(export.clone());
        }
        let mut axes = axes_of(&used);
        // The same component, seen again with its floating content open, is its open state,
        // when that looks any different.
        if n["_open"] == true && seen.contains(&(export.clone(), axes.clone())) {
            let mut bare = detach(n.clone());
            strip_marks(&mut bare);
            let known = out.iter().any(|b: &Built| {
                let mut other = b.node.clone();
                strip_marks(&mut other);
                other.as_object_mut().map(|o| o.remove("context"));
                other == bare
            });
            if known {
                continue;
            }
            axes.push(("open".into(), "true".into()));
        }
        keep(&mut seen, &export, axes, n, &defaults_of(f), &mut out, true);
    }
    // No example (or none that uses it): each exported component on its own.
    let standalone = used_exports.is_empty();
    if standalone {
        used_exports = exports.iter().map(|(n, _)| n.clone()).collect();
    }

    // 2. The values each design prop can take that the example did not show.
    let tables = program.map(cva_tables).unwrap_or_default();
    for export in &used_exports {
        let Some((_, f)) = exports.iter().find(|(name, _)| name == export) else { continue };
        let defaults = defaults_of(f);
        let calls = interp.samples.get(&(item.to_string(), export.clone())).cloned().unwrap_or_default();
        let fallback = vec![("children".to_string(), V::Str(spaced(export)))];
        let mut mentioned = HashSet::new();
        identifiers(&f.func, &mut mentioned);
        let mut sweep: Vec<Vec<(String, String)>> = vec![defaults.clone()];
        let mut grid: Vec<(String, Vec<String>)> = vec![];
        for (axis, default) in &defaults {
            let mut values = eval::declared_values(&f.func, axis);
            for (name, axes) in &tables {
                if mentioned.contains(name) {
                    values.extend(axes.iter().filter(|(a, _)| a == axis).flat_map(|(_, v)| v.iter().cloned()));
                }
            }
            let mut all = vec![default.clone()];
            for v in values {
                if !all.contains(&v) {
                    sweep.push(defaults.iter().map(|(k, d)| (k.clone(), if k == axis { v.clone() } else { d.clone() })).collect());
                    all.push(v);
                }
            }
            grid.push((axis.clone(), all));
        }
        // Then the props together (an outline button, large), while that stays a set one can
        // look through.
        if grid.len() > 1 && grid.iter().map(|(_, v)| v.len()).product::<usize>() <= MAX_VARIANTS {
            let mut combos: Vec<Vec<(String, String)>> = vec![vec![]];
            for (axis, values) in &grid {
                combos = combos.iter().flat_map(|c| values.iter().map(move |v| c.iter().cloned().chain([(axis.clone(), v.clone())]).collect())).collect();
            }
            sweep.extend(combos.into_iter().filter(|c| !sweep.contains(c)).collect::<Vec<_>>());
        }
        for state in super::radix::STATE_PROPS {
            let mut on = defaults.clone();
            on.push((state.to_string(), "true".into()));
            sweep.push(on);
        }
        // The call from the example closest to a variant lends it its content.
        let props_for = |axes: &[(String, String)]| {
            let score = |call: &Vec<(String, V)>| {
                let used = eval::design_axes(&f.func, call);
                axes.iter().filter(|(k, v)| used.iter().any(|(uk, uv)| uk == k && (uv == v || uv.split('-').next() == v.split('-').next()))).count()
            };
            // An icon-only size holds an icon and the others a label: a call of the other kind
            // would lend the wrong content.
            let icon_only = |axes: &[(String, String)]| axes.iter().any(|(_, v)| v.split('-').next() == Some("icon"));
            let alike = |call: &&Vec<(String, V)>| icon_only(&eval::design_axes(&f.func, call)) == icon_only(axes);
            let mut props = calls.iter().filter(alike).max_by_key(|c| score(c)).cloned().unwrap_or_else(|| fallback.clone());
            props.retain(|(k, _)| !axes.iter().any(|(a, _)| a == k) && k != "className");
            for (k, v) in axes {
                let is_state = super::radix::STATE_PROPS.contains(&k.as_str());
                props.push((k.clone(), if is_state { V::Bool(true) } else { V::Str(v.clone()) }));
            }
            props
        };
        let unmarked = |mut n: J| {
            strip_marks(&mut n);
            n
        };
        let resting = render(interp, f, props_for(&defaults), None).map(unmarked);
        for axes in sweep.into_iter().take(MAX_VARIANTS) {
            if seen.contains(&(export.clone(), axes.clone())) {
                continue;
            }
            let Some(node) = render(interp, f, props_for(&axes), None) else { continue };
            // A state the component does not react to makes no variant.
            if axes.len() > defaults.len() && Some(unmarked(node.clone())) == resting {
                continue;
            }
            keep(&mut seen, export, axes, node, &defaults, &mut out, false);
        }
    }
    if out.is_empty() {
        return Err("nothing it renders draws on a still canvas".into());
    }
    Ok(out)
}

/// Builds the library document of the registry behind `source`. `theme_source` lends a theme
/// when the registry ships none of its own (most build on shadcn's).
pub fn build(source: &mut dyn Source, mut theme_source: Option<Box<dyn Source>>, opts: &Options, progress: &mut dyn FnMut(&str)) -> Result<(Map<String, J>, Report), String> {
    let label = source.label();
    let index = source.item("registry").ok_or_else(|| format!("{label} has no list of items (registry.json)"))?;
    let items: Vec<J> = index.get("items").and_then(|i| i.as_array()).cloned().or_else(|| index.as_array().cloned()).ok_or("the registry's list of items is not readable")?;

    let mut bases = palettes(&items, source);
    let mut style = source.item("index").unwrap_or(J::Null);
    if bases.is_empty() {
        if let Some(ts) = theme_source.as_mut() {
            let theirs = ts.item("registry").and_then(|r| r.get("items").and_then(|i| i.as_array()).cloned()).unwrap_or_default();
            bases = palettes(&theirs, ts.as_mut());
            if base_classes(&style).is_empty() {
                style = ts.item("index").unwrap_or(J::Null);
            }
        }
    }
    let wanted: Vec<&J> = items.iter().filter(|i| matches!(s(i, "type"), "registry:ui" | "registry:component")).filter(|i| opts.only.is_empty() || opts.only.iter().any(|o| o == s(i, "name"))).collect();
    if wanted.is_empty() {
        return Err(if opts.only.is_empty() { format!("{label} lists no components") } else { format!("{label} has no component called {}", opts.only.join(", ")) });
    }
    // Colours that components declare for themselves.
    let mut extra = vec![];
    for it in &wanted {
        if let Some(light) = it["cssVars"]["light"].as_object() {
            for (k, v) in light {
                if let Some(v) = v.as_str() {
                    extra.push((k.clone(), v.to_string(), it["cssVars"]["dark"][k].as_str().map(String::from)));
                }
            }
        }
    }
    let (mut vars, themes, theme) = variables(&bases, &extra);
    let conv = Converter::new(&theme, base_classes(&style));

    let mut report = Report::default();
    let mut sections: Vec<(String, Vec<Built>)> = vec![];
    {
        let cache: std::cell::RefCell<HashMap<String, Option<String>>> = Default::default();
        let src = std::cell::RefCell::new(&mut *source);
        let mut interp = Interp::new(Box::new(|name: &str| cache.borrow_mut().entry(name.to_string()).or_insert_with(|| src.borrow_mut().item(name).as_ref().and_then(main_source)).clone()));
        for it in &wanted {
            let name = s(it, "name");
            progress(name);
            report.items += 1;
            // Loading the module first puts its source in the cache the syntax tree is read from.
            let _ = interp.module(name);
            let program = cache.borrow().get(name).cloned().flatten().and_then(|src| super::tsx::parse(&src).ok());
            match components_of(name, &mut interp, &conv, program.as_ref()) {
                Ok(built) => {
                    report.components += built.len();
                    sections.push((name.to_string(), built));
                }
                Err(why) => report.skipped.push((name.to_string(), why)),
            }
        }
    }
    for (name, alpha) in conv.faded.borrow().iter() {
        if let Some(base) = vars.get(&format!("--{name}")).cloned() {
            vars.insert(format!("--{name}-a{alpha}"), faded(&base, *alpha));
        }
    }
    let mut unknown: Vec<(String, usize)> = conv.unknown.borrow().iter().map(|(k, v)| (k.clone(), *v)).collect();
    unknown.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    report.unknown = unknown;

    let mut children = instanced(sections);
    arrange(&mut children, &|n| (width_of(n), 120.0));
    let mut doc = Map::new();
    doc.insert("version".into(), json!(crate::doc::WRITE_VERSION));
    doc.insert("context".into(), json!(format!("A component library built by Plume from the registry at {label}. Each component is drawn from the registry's own source and examples; place one with a `ref` to its id.")));
    doc.insert("themes".into(), J::Object(themes));
    doc.insert("variables".into(), J::Object(vars));
    doc.insert("children".into(), J::Array(children));
    Ok((doc, report))
}

/// The design props of a component use, in one order whatever order they were written in.
fn key_of(item: &str, export: &str, axes: &[(String, String)]) -> (String, String, Vec<(String, String)>) {
    let mut axes = axes.to_vec();
    axes.sort();
    (item.to_string(), export.to_string(), axes)
}

/// The library's top layers: each item's title, then its components, every one a component of
/// its own on the canvas. Where a component is built out of another one (the button in a card),
/// that part becomes an instance of it, so a change to the button reaches the card.
fn instanced(sections: Vec<(String, Vec<Built>)>) -> Vec<J> {
    // Ids first: instances name the layers they override by them.
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut sections: Vec<(String, Vec<Built>)> = sections
        .into_iter()
        .map(|(item, built)| {
            let built = built
                .into_iter()
                .map(|mut b| {
                    assign_ids(&mut b.node, &slug(&b.name), &mut used_ids, true);
                    b.node["name"] = json!(b.name);
                    b.node["reusable"] = json!(true);
                    b
                })
                .collect();
            (item, built)
        })
        .collect();
    let mut by_key: HashMap<(String, String, Vec<(String, String)>), J> = HashMap::new();
    for (item, built) in &sections {
        for b in built {
            let mut clean = b.node.clone();
            strip_marks(&mut clean);
            by_key.entry(key_of(item, &b.export, &b.axes)).or_insert(clean);
        }
    }
    // Only a component made of no other one is instanced. Its layers are then the same in the
    // library as in the copy the overrides were worked out against, and no two components can
    // end up holding each other.
    let target = |n: &J, by_key: &HashMap<_, J>| -> Option<J> {
        n["_comp"].as_array()?.iter().rev().find_map(|u| by_key.get(&key_of(s(u, "item"), s(u, "export"), &axes_of(u))).cloned())
    };
    fn holds(n: &J, own: &str, by_key: &HashMap<(String, String, Vec<(String, String)>), J>, target: &dyn Fn(&J, &HashMap<(String, String, Vec<(String, String)>), J>) -> Option<J>) -> bool {
        n["children"].as_array().into_iter().flatten().any(|c| target(c, by_key).is_some_and(|t| s(&t, "id") != own) || holds(c, own, by_key, target))
    }
    let composed: HashSet<String> = sections.iter().flat_map(|(_, built)| built.iter()).filter(|b| holds(&b.node, s(&b.node, "id"), &by_key, &target)).map(|b| s(&b.node, "id").to_string()).collect();
    by_key.retain(|_, c| !composed.contains(s(c, "id")));

    fn place(n: &mut J, own: &str, by_key: &HashMap<(String, String, Vec<(String, String)>), J>, target: &dyn Fn(&J, &HashMap<(String, String, Vec<(String, String)>), J>) -> Option<J>) {
        let Some(kids) = n.get_mut("children").and_then(|c| c.as_array_mut()) else { return };
        for k in kids.iter_mut() {
            match target(k, by_key).filter(|t| s(t, "id") != own).and_then(|t| instance_of(k, &t)) {
                Some(inst) => *k = inst,
                None => place(k, own, by_key, target),
            }
        }
    }
    let mut out = vec![];
    for (item, built) in sections.iter_mut() {
        out.push(json!({
            "type": "text", "id": format!("section-{item}"), "name": format!("Section/{}", title_case(item)), "content": title_case(item),
            "fill": "$--foreground", "fontFamily": "$--font-sans", "fontSize": 24, "fontWeight": "600", "lineHeight": 1.4,
        }));
        for b in built.iter_mut() {
            let own = s(&b.node, "id").to_string();
            place(&mut b.node, &own, &by_key, &target);
            strip_marks(&mut b.node);
            out.push(b.node.take());
        }
    }
    out
}

/// Properties that say which layer a node is, not how it looks.
const IDENTITY: &[&str] = &["id", "name", "context", "reusable", "children"];

/// `n`, a part of a component, as an instance of the library component `of` it was drawn from:
/// what differs from the component is all the instance carries. None when it cannot be said
/// that way (the component sets something this use of it does not have).
fn instance_of(n: &J, of: &J) -> Option<J> {
    let mut bare = n.clone();
    strip_marks(&mut bare);
    let (no, co) = (bare.as_object()?, of.as_object()?);
    if s(&bare, "type") != s(of, "type") {
        return None;
    }
    let lost = |n: &Map<String, J>, c: &Map<String, J>| c.keys().any(|k| !IDENTITY.contains(&k.as_str()) && !n.contains_key(k));
    if lost(no, co) {
        return None;
    }
    let mut inst = Map::new();
    inst.insert("type".into(), json!("ref"));
    inst.insert("id".into(), no.get("id").cloned().unwrap_or(J::Null));
    inst.insert("name".into(), no.get("name").cloned().unwrap_or(J::Null));
    inst.insert("ref".into(), co.get("id").cloned()?);
    for (k, v) in no {
        if !IDENTITY.contains(&k.as_str()) && co.get(k) != Some(v) {
            inst.insert(k.clone(), v.clone());
        }
    }
    /// The overrides that turn the component's layers into this use's, by layer id. False when
    /// the two are not the same layers with other values.
    fn overrides(n: &J, c: &J, out: &mut Map<String, J>) -> bool {
        let (nk, ck) = (n["children"].as_array().map(|a| a.as_slice()).unwrap_or(&[]), c["children"].as_array().map(|a| a.as_slice()).unwrap_or(&[]));
        if nk.len() != ck.len() {
            return false;
        }
        for (a, b) in nk.iter().zip(ck) {
            let (Some(ao), Some(bo)) = (a.as_object(), b.as_object()) else { return false };
            if s(a, "type") != s(b, "type") || bo.keys().any(|k| !IDENTITY.contains(&k.as_str()) && !ao.contains_key(k)) {
                return false;
            }
            let diff: Map<String, J> = ao.iter().filter(|(k, v)| !IDENTITY.contains(&k.as_str()) && bo.get(*k) != Some(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
            if !diff.is_empty() {
                out.insert(s(b, "id").to_string(), J::Object(diff));
            }
            if !overrides(a, b, out) {
                return false;
            }
        }
        true
    }
    let mut desc = Map::new();
    if overrides(&bare, of, &mut desc) {
        if !desc.is_empty() {
            inst.insert("descendants".into(), J::Object(desc));
        }
    } else {
        // Other content altogether (an icon next to the label, say): the instance keeps the
        // component's box and brings its own children.
        inst.insert("children".into(), bare.get("children").filter(|c| c.is_array()).cloned().unwrap_or_else(|| json!([])));
    }
    Some(J::Object(inst))
}

/// Lays the library's top layers out on the canvas: each item's title, then its components in
/// rows under it. `size` says how much room a component takes.
pub fn arrange(children: &mut [J], size: &dyn Fn(&J) -> (f32, f32)) {
    let (gap, label) = (48.0, 40.0);
    let (mut x, mut y, mut row_h) = (0.0f32, 0.0f32, 0.0f32);
    for n in children.iter_mut() {
        let (w, h) = size(n);
        if s(n, "type") == "text" {
            // A title starts its item's block.
            y += if y > 0.0 { row_h + 96.0 } else { 0.0 };
            n["x"] = json!(0);
            n["y"] = json!(y.round());
            y += h + 32.0 + label;
            (x, row_h) = (0.0, 0.0);
            continue;
        }
        // The canvas writes a component's name over it: leave that room too.
        let w = w.max(s(n, "name").chars().count() as f32 * 9.0);
        if x > 0.0 && x + w > BOARD_WIDTH {
            y += row_h + gap + label;
            (x, row_h) = (0.0, 0.0);
        }
        n["x"] = json!(x.round());
        n["y"] = json!(y.round());
        x += w + gap;
        row_h = row_h.max(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::source::Memory;

    fn file(path: &str, content: &str) -> J {
        json!({ "files": [{ "path": path, "content": content }] })
    }

    fn registry() -> Memory {
        let mut m = Memory::default();
        m.0.insert(
            "registry".into(),
            json!({ "name": "test", "items": [
                { "name": "button", "type": "registry:ui" },
                { "name": "button-demo", "type": "registry:example" },
                { "name": "switch", "type": "registry:ui" },
                { "name": "theme-neutral", "type": "registry:theme", "cssVars": {
                    "light": { "background": "oklch(1 0 0)", "foreground": "oklch(0.145 0 0)", "primary": "oklch(0.205 0 0)", "primary-foreground": "oklch(0.985 0 0)", "border": "oklch(0.922 0 0)", "input": "oklch(0.922 0 0)", "radius": "0.625rem" },
                    "dark": { "background": "oklch(0.145 0 0)", "foreground": "oklch(0.985 0 0)", "primary": "oklch(0.922 0 0)", "primary-foreground": "oklch(0.205 0 0)", "border": "oklch(1 0 0 / 10%)", "input": "oklch(1 0 0 / 15%)" } } },
                { "name": "theme-zinc", "type": "registry:theme", "cssVars": { "light": { "background": "oklch(1 0 0)", "foreground": "oklch(0.141 0.005 285.823)" }, "dark": { "background": "oklch(0.141 0.005 285.823)" } } },
            ]}),
        );
        m.0.insert("index".into(), json!({ "css": { "@layer base": { "*": { "@apply border-border outline-ring/50": {} } } } }));
        m.0.insert(
            "button".into(),
            file(
                "ui/button.tsx",
                r#"import { cva } from "class-variance-authority"
import { cn } from "@/lib/utils"
const buttonVariants = cva("inline-flex items-center justify-center gap-2 rounded-md text-sm font-medium [&_svg:not([class*='size-'])]:size-4", {
  variants: {
    variant: { default: "bg-primary text-primary-foreground hover:bg-primary/90", outline: "border bg-background" },
    size: { default: "h-9 px-4 py-2", icon: "size-9" },
  },
  defaultVariants: { variant: "default", size: "default" },
})
function Button({ className, variant = "default", size = "default", ...props }) {
  return <button data-slot="button" className={cn(buttonVariants({ variant, size, className }))} {...props} />
}
export { Button, buttonVariants }"#,
            ),
        );
        m.0.insert(
            "button-demo".into(),
            file(
                "examples/button-demo.tsx",
                r#"import { ArrowUpIcon } from "lucide-react"
import { Button } from "@/registry/ui/button"
export default function ButtonDemo() {
  return (
    <div className="flex flex-wrap items-center gap-2">
      <Button variant="outline">Button</Button>
      <Button variant="outline" size="icon" aria-label="Submit"><ArrowUpIcon /></Button>
    </div>
  )
}"#,
            ),
        );
        m.0.insert(
            "switch".into(),
            file(
                "ui/switch.tsx",
                r#"import { Switch as SwitchPrimitive } from "radix-ui"
import { cn } from "@/lib/utils"
function Switch({ className, size = "default", ...props }: { size?: "sm" | "default" }) {
  return (
    <SwitchPrimitive.Root data-slot="switch" data-size={size} className={cn("group/switch inline-flex items-center rounded-full border border-transparent data-[size=default]:h-[1.15rem] data-[size=default]:w-8 data-[size=sm]:h-3.5 data-[size=sm]:w-6 data-[state=checked]:bg-primary data-[state=unchecked]:bg-input", className)} {...props}>
      <SwitchPrimitive.Thumb data-slot="switch-thumb" className={cn("block rounded-full bg-background group-data-[size=default]/switch:size-4 group-data-[size=sm]/switch:size-3")} />
    </SwitchPrimitive.Root>
  )
}
export { Switch }"#,
            ),
        );
        m
    }

    fn component<'d>(doc: &'d Map<String, J>, id: &str) -> &'d J {
        fn find<'d>(n: &'d J, id: &str) -> Option<&'d J> {
            if n["id"] == id {
                return Some(n);
            }
            n["children"].as_array()?.iter().find_map(|c| find(c, id))
        }
        doc["children"].as_array().unwrap().iter().find_map(|c| find(c, id)).unwrap_or_else(|| panic!("no component {id}"))
    }

    #[test]
    fn a_registry_becomes_a_library_of_named_variants() {
        let mut m = registry();
        let (doc, report) = build(&mut m, None, &Options::default(), &mut |_| {}).unwrap();
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        let names: Vec<&str> = {
            fn walk<'d>(n: &'d J, out: &mut Vec<&'d str>) {
                if n["reusable"] == true {
                    out.push(n["name"].as_str().unwrap());
                }
                n["children"].as_array().into_iter().flatten().for_each(|c| walk(c, out));
            }
            let mut out = vec![];
            doc["children"].as_array().unwrap().iter().for_each(|c| walk(c, &mut out));
            out
        };
        assert_eq!(names, vec!["Button/Outline", "Button/Outline/Icon", "Button/Default", "Button/Icon", "Switch/Default", "Switch/Sm", "Switch/Checked"]);

        // What the example shows keeps the example's content.
        let outline = component(&doc, "button-outline");
        assert_eq!(outline["stroke"], "$--border");
        assert_eq!(outline["children"][0]["content"], "Button");
        assert_eq!(outline["children"][0]["id"], "button-outline__text");
        // A variant only the source declares borrows content from the closest call.
        assert_eq!(component(&doc, "button-default")["fill"], "$--primary");
        assert_eq!(component(&doc, "button-icon")["children"][0]["type"], "icon");
        assert_eq!(component(&doc, "switch-checked")["fill"], "$--primary");
        assert_eq!(component(&doc, "switch-default")["fill"], "$--input");
    }

    #[test]
    fn a_component_made_of_another_holds_an_instance_of_it() {
        let mut m = registry();
        m.0.get_mut("registry").unwrap()["items"].as_array_mut().unwrap().extend([json!({ "name": "panel", "type": "registry:ui" }), json!({ "name": "panel-demo", "type": "registry:example" })]);
        m.0.insert("panel".into(), file("ui/panel.tsx", r#"function Panel({ className, ...props }) { return <div data-slot="panel" className="flex flex-col gap-4 rounded-xl border p-6" {...props} /> }
export { Panel }"#));
        m.0.insert(
            "panel-demo".into(),
            file(
                "examples/panel-demo.tsx",
                r#"import { Button } from "@/registry/ui/button"
import { Panel } from "@/registry/ui/panel"
export default function PanelDemo() {
  return <Panel><Button variant="outline">Save</Button></Panel>
}"#,
            ),
        );
        let (doc, _) = build(&mut m, None, &Options::default(), &mut |_| {}).unwrap();
        // Every component is a top layer of its own, under its item's title.
        let top: Vec<&J> = doc["children"].as_array().unwrap().iter().collect();
        assert!(top.iter().all(|n| n["reusable"] == true || n["type"] == "text"));
        let part = &component(&doc, "panel")["children"][0];
        assert_eq!((part["type"].as_str(), part["ref"].as_str()), (Some("ref"), Some("button-outline")));
        assert_eq!(part["descendants"], json!({ "button-outline__text": { "content": "Save" } }));
        // No two of them sit on the same spot.
        let spots: HashSet<(i64, i64)> = top.iter().map(|n| (n["x"].as_f64().unwrap() as i64, n["y"].as_f64().unwrap() as i64)).collect();
        assert_eq!(spots.len(), top.len());
    }

    #[test]
    fn the_theme_becomes_variables_per_mode_and_base() {
        let mut m = registry();
        let (doc, _) = build(&mut m, None, &Options::default(), &mut |_| {}).unwrap();
        assert_eq!(doc["themes"], json!({ "Mode": ["Light", "Dark"], "Base": ["Neutral", "Zinc"] }));
        assert_eq!(
            doc["variables"]["--foreground"]["value"],
            json!([{ "value": "#0a0a0a" }, { "value": "#fafafa", "theme": { "Mode": "Dark" } }, { "value": "#09090b", "theme": { "Base": "Zinc" } }])
        );
        assert_eq!(doc["variables"]["--border"]["value"][1], json!({ "value": "#ffffff1a", "theme": { "Mode": "Dark" } }));
        assert_eq!(doc["variables"]["--radius-md"], json!({ "type": "number", "value": 8.0 }));
        assert_eq!(doc["variables"]["--font-sans"]["value"], "Geist");
    }
}
