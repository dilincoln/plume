//! Turn laid-out nodes into HTML (with CSS rules or Tailwind classes) and SVG.

use crate::geom::Affine;
use crate::model::{color_to_hex, Align, Axis, Dim, Justify, Kind, Paint, RNode, StrokeAlign, TextAlign};
use crate::render::path_contours;
use eframe::egui::{Color32, Rect};
use std::fmt::Write;

thread_local! {
    /// The colours the layers being exported name, as written; `css_color` prefers them.
    static EXACT: std::cell::RefCell<Vec<[u8; 4]>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The options of the export running now, and the variables it has written as `var()`.
    static CODE: std::cell::RefCell<(CodeOpts, Vec<(String, Unit)>)> = std::cell::RefCell::new(Default::default());
}

/// Code export choices beyond the default (resolved values and inline SVG icons): for agents
/// that turn a design into a real code base.
#[derive(Clone, Debug, Default)]
pub struct CodeOpts {
    /// Write colours and fonts bound to these variables as `var(--name)`, declared in a `:root`
    /// block (with a `[data-<axis>="<value>"]` block per themed value).
    pub vars: Option<VarSheet>,
    /// Icons as `<i data-icon-name data-icon-set>` tags for an icon library, not SVG paths.
    pub icon_ref: bool,
    /// Mark each instance's element with `data-component` (its component's name) and
    /// `data-component-id`.
    pub components: bool,
}

/// The document's variables for a code export.
#[derive(Clone, Debug, Default)]
pub struct VarSheet {
    /// The document's `variables`.
    pub vars: serde_json::Map<String, serde_json::Value>,
    /// Each theme axis's default value (its first), which `:root` carries.
    pub defaults: std::collections::HashMap<String, String>,
    /// The theme shown on the canvas now; where it differs from the default the page's body
    /// selects it with `data-<axis>` attributes, so the page looks like the canvas.
    pub shown: std::collections::HashMap<String, String>,
}

/// A variable's CSS custom property name: `color.ok` -> `--color-ok`, `--accent` stays.
pub fn css_var_name(name: &str) -> String {
    let base: String = name.trim_start_matches('-').chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    format!("--{base}")
}

/// A theme axis as a data attribute name: `Vision` -> `data-vision`.
fn data_attr(axis: &str) -> String {
    let s: String = axis.trim().chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    format!("data-{s}")
}

/// How a variable's value is declared in `:root`: as written (colours, fonts), as a length in
/// px, or as a plain number (opacity, line height).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unit {
    AsIs,
    Px,
    Number,
}

/// `var(--name)` for the variable property `key` of `n` is bound to, when exporting with
/// variables, recording how the variable is declared. A number variable used both as a length
/// and as a plain number can only be declared one way: the first use decides, and a use the
/// other way gets the plain value instead.
fn var_use(n: &RNode, key: &str, unit: Unit) -> Option<String> {
    CODE.with(|c| {
        let st = &mut *c.borrow_mut();
        let sheet = st.0.vars.as_ref()?;
        let (_, name) = n.bindings.iter().find(|(k, _)| k == key)?;
        let var = sheet.vars.get(name)?;
        let is_number = var.get("type").and_then(|t| t.as_str()) == Some("number");
        if is_number == (unit == Unit::AsIs) {
            return None;
        }
        match st.1.iter().find(|(u, _)| u == name) {
            Some((_, u)) if *u != unit => return None,
            Some(_) => {}
            None => st.1.push((name.clone(), unit)),
        }
        Some(format!("var({})", css_var_name(name)))
    })
}

/// `var(--name)` for a colour or font variable property `key` of `n` is bound to.
fn var_ref(n: &RNode, key: &str) -> Option<String> {
    var_use(n, key, Unit::AsIs)
}

/// A length: the variable it is bound to, or `fallback`.
fn len_var(n: &RNode, key: &str, fallback: String) -> String {
    var_use(n, key, Unit::Px).unwrap_or(fallback)
}

/// A plain number: the variable it is bound to, or `fallback`.
fn num_var(n: &RNode, key: &str, fallback: String) -> String {
    var_use(n, key, Unit::Number).unwrap_or(fallback)
}

/// Whether property `key` of `n` is bound to a variable this export writes as `var()`.
fn bound(n: &RNode, key: &str) -> bool {
    vars_mode() && n.bindings.iter().any(|(k, _)| k == key)
}

/// Four sides (or corners) as the shortest CSS list: one value, two, or all four.
fn sides_css(v: &[String; 4]) -> String {
    if v.iter().all(|x| *x == v[0]) {
        v[0].clone()
    } else if v[0] == v[2] && v[1] == v[3] {
        format!("{} {}", v[0], v[1])
    } else {
        v.join(" ")
    }
}

fn icon_ref_mode() -> bool {
    CODE.with(|c| c.borrow().0.icon_ref)
}

fn vars_mode() -> bool {
    CODE.with(|c| c.borrow().0.vars.is_some())
}

/// A variable's value in CSS: a colour as `#RRGGBB(AA)`, a font name quoted, a reference to
/// another variable as its `var()`.
fn var_css_value(ty: &str, v: &serde_json::Value, unit: Unit) -> String {
    if let Some(r) = v.as_str().and_then(|s| s.strip_prefix('$')) {
        return format!("var({})", css_var_name(r));
    }
    match (ty, v) {
        (_, serde_json::Value::Number(x)) if unit == Unit::Px => format!("{}px", num(x.as_f64().unwrap_or(0.0) as f32)),
        ("color", serde_json::Value::String(s)) => crate::model::parse_rgba(s).map(rgba_hex).unwrap_or_else(|| s.clone()),
        (_, serde_json::Value::String(s)) => format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")),
        (_, serde_json::Value::Number(n)) => n.to_string(),
        (_, other) => other.to_string(),
    }
}

/// The `:root` block (and one block per themed value) for the variables an export used,
/// with the variables they refer to.
fn var_block(opts: &CodeOpts, used: &[(String, Unit)]) -> String {
    use serde_json::Value;
    let Some(sheet) = &opts.vars else { return String::new() };
    let mut names: Vec<(String, Unit)> = used.to_vec();
    let mut i = 0;
    while i < names.len() {
        let unit = names[i].1;
        if let Some(var) = sheet.vars.get(&names[i].0) {
            let vals: Vec<&Value> = match var.get("value") {
                Some(Value::Array(e)) => e.iter().filter_map(|e| e.get("value")).collect(),
                Some(v) => vec![v],
                None => vec![],
            };
            for v in vals {
                if let Some(r) = v.as_str().and_then(|s| s.strip_prefix('$')) {
                    // A variable referred to is declared the same way as the one using it.
                    if sheet.vars.contains_key(r) && !names.iter().any(|(n, _)| n == r) {
                        names.push((r.to_string(), unit));
                    }
                }
            }
        }
        i += 1;
    }
    if names.is_empty() {
        return String::new();
    }
    let mut root: Vec<String> = Vec::new();
    let mut themed: Vec<(String, Vec<String>)> = Vec::new();
    for (name, unit) in &names {
        let unit = *unit;
        let Some(var) = sheet.vars.get(name) else { continue };
        let ty = var.get("type").and_then(|t| t.as_str()).unwrap_or("");
        let prop = css_var_name(name);
        match var.get("value") {
            Some(Value::Array(entries)) => {
                let plain = entries.iter().find(|e| e.get("theme").and_then(|t| t.as_object()).is_none_or(|t| t.is_empty())).and_then(|e| e.get("value")).cloned();
                let plain = plain.unwrap_or_else(|| crate::model::pick_theme_value(entries, &sheet.defaults));
                root.push(format!("  {prop}: {};", var_css_value(ty, &plain, unit)));
                if let Some(sel) = default_theme_selector(entries, &sheet.defaults) {
                    let line = format!("  {prop}: {};", var_css_value(ty, &plain, unit));
                    match themed.iter_mut().find(|(s, _)| *s == sel) {
                        Some((_, lines)) => lines.push(line),
                        None => themed.push((sel, vec![line])),
                    }
                }
                for e in entries {
                    let Some(t) = e.get("theme").and_then(|t| t.as_object()).filter(|t| !t.is_empty()) else { continue };
                    let sel: String = t.iter().map(|(k, v)| format!("[{}=\"{}\"]", data_attr(k), esc(v.as_str().unwrap_or("")))).collect();
                    let line = format!("  {prop}: {};", var_css_value(ty, e.get("value").unwrap_or(&Value::Null), unit));
                    match themed.iter_mut().find(|(s, _)| *s == sel) {
                        Some((_, lines)) => lines.push(line),
                        None => themed.push((sel, vec![line])),
                    }
                }
            }
            Some(v) => root.push(format!("  {prop}: {};", var_css_value(ty, v, unit))),
            None => {}
        }
    }
    let mut out = format!(":root {{\n{}\n}}\n", root.join("\n"));
    for (sel, lines) in themed {
        let _ = write!(out, "\n{sel} {{\n{}\n}}\n", lines.join("\n"));
    }
    out
}

/// The selector of the default theme for a variable whose values vary along one axis, unless an
/// entry already names that theme. `:root` alone doesn't do: a layer set to the default theme
/// inside a page (or layer) set to another would inherit the other's values. A variable that
/// varies along several axes has none, as one axis's default would undo the others' choice.
fn default_theme_selector(entries: &[serde_json::Value], defaults: &std::collections::HashMap<String, String>) -> Option<String> {
    let themes: Vec<_> = entries.iter().filter_map(|e| e.get("theme")?.as_object()).filter(|t| !t.is_empty()).collect();
    let axis = themes.first()?.keys().next()?;
    let default = defaults.get(axis)?;
    let one_axis = themes.iter().all(|t| t.len() == 1 && t.contains_key(axis));
    let named = themes.iter().any(|t| t.get(axis).and_then(|v| v.as_str()) == Some(default));
    (one_axis && !named).then(|| format!("[{}=\"{}\"]", data_attr(axis), esc(default)))
}

/// The body's `data-<axis>` attributes for the theme shown, where it isn't the default.
fn body_theme_attrs(opts: &CodeOpts) -> String {
    let Some(sheet) = &opts.vars else { return String::new() };
    let mut axes: Vec<(&String, &String)> = sheet.shown.iter().filter(|(k, v)| sheet.defaults.get(*k) != Some(*v)).collect();
    axes.sort();
    axes.iter().map(|(k, v)| format!(" {}=\"{}\"", data_attr(k), esc(v))).collect()
}

/// Remember the exact colours of these layers (and everything inside) for this export.
fn learn_colors(nodes: &[&RNode]) {
    fn walk(n: &RNode, out: &mut Vec<[u8; 4]>) {
        for c in &n.exact_colors {
            if !out.contains(c) {
                out.push(*c);
            }
        }
        n.children.iter().for_each(|c| walk(c, out));
    }
    EXACT.with(|e| {
        let mut v = e.borrow_mut();
        v.clear();
        nodes.iter().for_each(|n| walk(n, &mut v));
    });
}

/// A colour as written in code: `#RRGGBB`, with `AA` added when it isn't opaque.
fn css_color(c: Color32) -> String {
    let [r, g, b, a] = EXACT.with(|e| e.borrow().iter().copied().find(|x| Color32::from_rgba_unmultiplied(x[0], x[1], x[2], x[3]) == c)).unwrap_or_else(|| c.to_srgba_unmultiplied());
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn class_name(n: &RNode, used: &mut std::collections::HashMap<String, usize>) -> String {
    let mut base: String = n
        .name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while base.contains("--") {
        base = base.replace("--", "-");
    }
    let mut base = base.trim_matches('-').to_string();
    if base.is_empty() || base.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) {
        base = format!("n-{base}");
    }
    let count = used.entry(base.clone()).or_insert(0);
    *count += 1;
    if *count > 1 {
        format!("{base}-{count}")
    } else {
        base
    }
}

/// A fraction as a percentage (`60%`, `33.333%`).
fn pct(v: f32) -> String {
    format!("{}%", num(v * 100.0))
}

/// A stop's colour as written in the file when known, else from the drawn colour.
fn stop_rgba(stops: &[(f32, Color32)], exact: &[[u8; 4]], i: usize) -> [u8; 4] {
    if exact.len() == stops.len() {
        exact[i]
    } else {
        stops[i].1.to_srgba_unmultiplied()
    }
}

fn rgba_hex([r, g, b, a]: [u8; 4]) -> String {
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

/// The stops (already in order) as `colour position%`.
fn stop_list(stops: &[(f32, Color32)], exact: &[[u8; 4]]) -> String {
    (0..stops.len()).map(|i| format!("{} {}", rgba_hex(stop_rgba(stops, exact, i)), pct(stops[i].0))).collect::<Vec<_>>().join(", ")
}

/// A gradient fill of a `w` × `h` box as a CSS image:
/// linear with its angle and the stops moved onto CSS's gradient line, radial as an ellipse at
/// the centre (a turned one as an SVG picture, which CSS can't turn), angular as a conic.
fn gradient_css(p: &Paint, w: f32, h: f32) -> Option<String> {
    match p {
        Paint::Linear { stops, geo, exact, .. } => {
            let (c, up, _) = geo.frame(w, h);
            let len = up.length();
            if len < 1e-6 {
                return Some(format!("linear-gradient(0deg, {})", stop_list(stops, exact)));
            }
            let deg = up.x.atan2(-up.y).to_degrees();
            let i = up / len;
            let line = (w * i.x).abs() + (h * i.y).abs();
            let line = if line == 0.0 { 1e-6 } else { line };
            let s: Vec<String> = (0..stops.len())
                .map(|k| {
                    let u = c + up * (2.0 * stops[k].0 - 1.0);
                    let d = ((u.x - w / 2.0) * i.x + (u.y - h / 2.0) * i.y) / line;
                    format!("{} {}", rgba_hex(stop_rgba(stops, exact, k)), pct(0.5 + d))
                })
                .collect();
            Some(format!("linear-gradient({}deg, {})", num(deg), s.join(", ")))
        }
        Paint::Radial { stops, geo, exact } => {
            let (c, up, side) = geo.frame(w, h);
            if geo.rotation != 0.0 {
                return Some(format!("url(\"data:image/svg+xml,{}\")", uri_component(&radial_svg(stops, exact, c, up, side, w, h))));
            }
            Some(format!("radial-gradient(ellipse {} {} at {} {}, {})", pct(side.length() / w.max(1e-6)), pct(up.length() / h.max(1e-6)), pct(geo.center.x), pct(geo.center.y), stop_list(stops, exact)))
        }
        Paint::Angular { stops, geo, exact } => Some(format!("conic-gradient(from {}deg at {} {}, {})", num(-geo.rotation), pct(geo.center.x), pct(geo.center.y), stop_list(stops, exact))),
        _ => None,
    }
}

/// A turned radial gradient as a small SVG picture.
fn radial_svg(stops: &[(f32, Color32)], exact: &[[u8; 4]], c: eframe::egui::Pos2, up: eframe::egui::Vec2, side: eframe::egui::Vec2, w: f32, h: f32) -> String {
    let mut st = String::new();
    for (k, (o, _)) in stops.iter().enumerate() {
        let [r, g, b, a] = stop_rgba(stops, exact, k);
        let _ = write!(st, "<stop offset='{}' stop-color='#{r:02X}{g:02X}{b:02X}' stop-opacity='{}'/>", num(*o), num(a as f32 / 255.0));
    }
    let (w, h) = (w.max(1.0), h.max(1.0));
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}' preserveAspectRatio='none'><defs><radialGradient id='g' gradientUnits='userSpaceOnUse' cx='0' cy='0' r='1' gradientTransform='matrix({} {} {} {} {} {})'>{st}</radialGradient></defs><rect width='{w}' height='{h}' fill='url(#g)'/></svg>",
        num(side.x), num(side.y), num(up.x), num(up.y), num(c.x), num(c.y)
    )
}

/// JavaScript's `encodeURIComponent`.
fn uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// The text styles the nodes use: (family, weight, italic).
fn used_fonts(nodes: &[&RNode]) -> Vec<(String, u16, bool)> {
    fn walk(n: &RNode, out: &mut Vec<(String, u16, bool)>) {
        if let Some(t) = &n.text {
            if !t.family.trim().is_empty() {
                let k = (t.family.trim().to_string(), t.weight.min(1000) as u16, t.italic);
                if !out.contains(&k) {
                    out.push(k);
                }
            }
        }
        for c in &n.children {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    for n in nodes {
        walk(n, &mut out);
    }
    out
}

/// An `@import` of the Google Fonts stylesheet for the Google families the nodes use, so the
/// exported page or picture shows them where the reader is online.
fn font_import(nodes: &[&RNode]) -> String {
    match crate::fonts::google_css_url(&used_fonts(nodes)) {
        Some(url) => format!("@import url('{}');\n", url.replace('\'', "%27")),
        None => String::new(),
    }
}

/// How the HTML carries its styles: Tailwind classes (the default) or a CSS stylesheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Flavor {
    /// Tailwind utility classes on each element (`w-[120px] bg-[#3366ff] flex-col`...).
    #[default]
    Tailwind,
    /// A CSS rule per layer in a `<style>` block, each element carrying its class.
    Css,
}

impl Flavor {
    pub fn label(self) -> &'static str {
        match self {
            Flavor::Tailwind => "HTML + Tailwind",
            Flavor::Css => "HTML + CSS",
        }
    }
}

/// HTML + CSS for one or more nodes. `scaffold` wraps it in a full page.
#[cfg(test)]
pub fn to_html(nodes: &[&RNode], scaffold: bool) -> String {
    to_html_as(nodes, scaffold, Flavor::Css)
}

/// How the markup is wrapped: a full page and centred contents are both on by default.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    /// A whole page: doctype, head with the fonts' links and the reset, body.
    pub scaffold: bool,
    /// Centre what's in the body (`min-height: 100vh` and flex centring).
    pub center: bool,
    /// The body's background colour: the exported layers' nearest frame with an opaque fill.
    pub body: Option<Color32>,
    /// Several layers keep the places they have on the canvas (one box of their joint size,
    /// each layer positioned in it) instead of following one another in the page's flow.
    pub canvas: bool,
}

/// The Tailwind CDN with its reset ("preflight") off, so the page keeps the browser's defaults
/// like the CSS export. Setting `tailwind = { config }` before loading the script is ignored by
/// today's CDN (its reset still ran, measured in Chrome: `html { line-height: 1.5 }` spaced every
/// unstyled text line wider); setting `tailwind.config` after the script, as Tailwind documents,
/// turns it off.
const TAILWIND_SCRIPT: &str = "<script src=\"https://cdn.tailwindcss.com\"></script>\n<script>\n  tailwind.config = { corePlugins: { preflight: false } };\n</script>";

/// The reset every scaffolded page carries.
const RESET: &str = "*, ::before, ::after {\n  box-sizing: border-box;\n}\n\nbody {\n  margin: 0;\n}";

/// Centring the body's contents.
const CENTER: &str = "<style>\nbody {\n  min-height: 100vh;\n  display: flex;\n  align-items: center;\n  justify-content: center;\n}\n</style>";

/// Links to the Google Fonts stylesheet for the Google families used.
fn font_links(nodes: &[&RNode]) -> String {
    match crate::fonts::google_css_url(&used_fonts(nodes)) {
        Some(url) => format!(
            "<link rel=\"preconnect\" href=\"https://fonts.googleapis.com\">\n<link rel=\"preconnect\" href=\"https://fonts.gstatic.com\" crossorigin>\n<link href=\"{}\" rel=\"stylesheet\">",
            url
        ),
        None => String::new(),
    }
}

fn indent(text: &str, n: usize) -> String {
    let pad = " ".repeat(n);
    text.lines().map(|l| if l.is_empty() { String::new() } else { format!("{pad}{l}") }).collect::<Vec<_>>().join("\n")
}

/// The page around the markup.
fn page_html(head: &str, body: &str, page: Page, body_attrs: &str) -> String {
    let head = if page.center { format!("{head}\n\n{CENTER}") } else { head.to_string() };
    let open = match page.body {
        Some(c) => format!("  <body{body_attrs} style=\"background-color: {}\">", css_color(c)),
        None => format!("  <body{body_attrs}>"),
    };
    format!(
        "<!doctype html>\n<html lang=\"en\">\n  <head>\n    <meta charset=\"UTF-8\">\n    <meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n{}\n  </head>\n{open}\n{}\n  </body>\n</html>\n",
        indent(&head, 4),
        indent(body.trim_end(), 4)
    )
}

/// The colour a page of these nodes gets (for nodes without their parents): a single frame's
/// own fill when it is one opaque colour.
pub fn own_page_color(nodes: &[&RNode]) -> Option<Color32> {
    match nodes {
        [n] if n.kind == Kind::Frame => match n.fills.first() {
            Some(Paint::Solid(c)) if c.a() == 255 => Some(*c),
            _ => None,
        },
        _ => None,
    }
}

/// HTML for one or more nodes in either flavour. `scaffold` wraps it in a full page, centred,
/// on the colour of the frame exported (see `to_html_page`).
#[cfg(test)]
pub fn to_html_as(nodes: &[&RNode], scaffold: bool, flavor: Flavor) -> String {
    to_html_page(nodes, flavor, Page { scaffold, center: true, body: own_page_color(nodes), canvas: false })
}

/// HTML for one or more nodes in either flavour.
pub fn to_html_page(nodes: &[&RNode], flavor: Flavor, page: Page) -> String {
    to_html_code(nodes, flavor, page, &CodeOpts::default())
}

/// HTML for one or more nodes, with the code export choices in `opts`.
pub fn to_html_code(nodes: &[&RNode], flavor: Flavor, page: Page, opts: &CodeOpts) -> String {
    learn_colors(nodes);
    CODE.with(|c| *c.borrow_mut() = (opts.clone(), Vec::new()));
    let mut css = String::new();
    let mut html = String::new();
    let mut used = std::collections::HashMap::new();
    if page.canvas && nodes.len() > 1 {
        // One box of the layers' joint size, each layer at its place in it.
        let mut bounds = Rect::NOTHING;
        for n in nodes {
            bounds = bounds.union(n.xf.bounds_of(n.size.x, n.size.y));
        }
        // Auto margins centre the box in a centred page and, unlike the page's own centring,
        // leave one wider than the window scrollable from its left edge instead of cut off.
        let margin = if page.center { "  margin: auto;\n" } else { "" };
        let rule = format!("  position: relative;\n  width: {:.0}px;\n  height: {:.0}px;\n  flex-shrink: 0;\n{margin}", bounds.width(), bounds.height());
        used.insert("canvas".to_string(), 1);
        let class = match flavor {
            Flavor::Css => {
                let _ = write!(css, ".canvas {{\n{rule}}}\n");
                "canvas".to_string()
            }
            Flavor::Tailwind => tailwind_classes(&rule).0,
        };
        let _ = writeln!(html, "<div class=\"{}\">", esc(&class));
        for n in nodes {
            html_node(n, None, Some(eframe::egui::vec2(n.x - bounds.min.x, n.y - bounds.min.y)), &mut css, &mut html, &mut used, 1, flavor);
        }
        html.push_str("</div>\n");
    } else {
        for n in nodes {
            html_node(n, None, None, &mut css, &mut html, &mut used, 0, flavor);
        }
    }
    let vars_css = CODE.with(|c| {
        let st = c.borrow();
        var_block(&st.0, &st.1)
    });
    let body_attrs = body_theme_attrs(opts);
    CODE.with(|c| *c.borrow_mut() = Default::default());
    // The variables' block goes first in the style block, a blank line before what follows.
    let vars_first = if vars_css.is_empty() { String::new() } else { format!("{vars_css}\n") };
    let links = if page.scaffold { font_links(nodes) } else { String::new() };
    if flavor == Flavor::Tailwind {
        // Without the scaffold the markup goes out alone (zJe.finalize), after its variables.
        if !page.scaffold {
            return if vars_css.is_empty() { html } else { format!("<style>\n{vars_css}</style>\n\n{html}") };
        }
        let script = if html.contains("class=") { TAILWIND_SCRIPT } else { "" };
        let style = if vars_css.is_empty() { format!("<style>\n{RESET}\n</style>") } else { format!("<style>\n{RESET}\n\n{vars_css}</style>") };
        let head = [script, links.as_str(), &style].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n");
        return page_html(&head, &html, page, &body_attrs);
    }
    if page.scaffold {
        let style = format!("<style>\n{RESET}\n\n{vars_first}{}</style>", css);
        let head = [links.as_str(), &style].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
        page_html(&head, &html, page, &body_attrs)
    } else {
        // A fragment keeps its fonts as an import in its own style block.
        format!("<style>\n{}{vars_first}{css}</style>\n\n{html}", font_import(nodes))
    }
}

/// A side of a layer's box: as laid out, or as the file fixes it when not laid out yet.
fn box_len(laid: f32, d: Dim) -> f32 {
    match d {
        Dim::Fixed(v) if laid <= 0.0 => v,
        _ => laid,
    }
}

/// A length times a factor: `0` for zero, a plain number of pixels, or a `calc()` of a variable.
fn scaled_len(len: &str, k: f32) -> String {
    if k == 0.0 {
        return "0".into();
    }
    match len.strip_suffix("px").and_then(|v| v.parse::<f32>().ok()) {
        Some(v) if v * k == 0.0 => "0".into(),
        Some(v) => format!("{}px", num(v * k)),
        None => format!("calc({len} * {})", num(k)),
    }
}

fn dim_css(prop: &str, d: Dim, size: f32, parent: Option<&RNode>, axis_main: bool) -> Option<String> {
    match d {
        Dim::Fixed(v) => Some(format!("  {prop}: {v:.0}px;\n")),
        Dim::Fill(_) => match parent.and_then(|p| p.layout) {
            Some(_) if axis_main => Some(format!("  flex: 1 1 0;\n  min-{prop}: 0;\n")),
            Some(_) => Some(if prop == "width" { "  align-self: stretch;\n".into() } else { "  align-self: stretch;\n".into() }),
            None => Some(format!("  {prop}: {size:.0}px;\n")),
        },
        Dim::Fit(_) => None,
    }
}

fn html_node(n: &RNode, parent: Option<&RNode>, at: Option<eframe::egui::Vec2>, css: &mut String, html: &mut String, used: &mut std::collections::HashMap<String, usize>, depth: usize, flavor: Flavor) {
    if !n.visible {
        return;
    }
    let cls = class_name(n, used);
    let ind = "  ".repeat(depth);
    let mut rule = String::new();
    let in_flow = parent.map(|p| p.layout.is_some() && !n.absolute).unwrap_or(false);
    if !in_flow {
        if parent.is_some() {
            rule.push_str("  position: absolute;\n");
            let _ = write!(rule, "  left: {:.0}px;\n  top: {:.0}px;\n", n.x, n.y);
        } else if let Some(at) = at {
            // A top layer placed where it sits on the canvas (`Page::canvas`).
            rule.push_str("  position: absolute;\n");
            let _ = write!(rule, "  left: {:.0}px;\n  top: {:.0}px;\n", at.x, at.y);
        } else {
            rule.push_str("  position: relative;\n");
        }
    }
    let main_is_w = parent.and_then(|p| p.layout).map(|a| a == Axis::Horizontal).unwrap_or(false);
    let main_is_h = parent.and_then(|p| p.layout).map(|a| a == Axis::Vertical).unwrap_or(false);
    let text_auto = n.text.as_ref().map(|t| t.growth == crate::model::Growth::Auto).unwrap_or(false);
    if !text_auto {
        if let Some(s) = dim_css("width", n.w, n.size.x, parent, main_is_w) {
            rule.push_str(&s);
        }
    }
    if n.kind != Kind::Text {
        if let Some(s) = dim_css("height", n.h, n.size.y, parent, main_is_h) {
            rule.push_str(&s);
        }
    }
    if in_flow && n.kind != Kind::Text {
        // A fixed or hugging layer keeps its length along the row or column instead of being
        // squeezed, as the canvas lays it out.
        let main = if main_is_w { n.w } else { n.h };
        if !matches!(main, Dim::Fill(_)) {
            rule.push_str("  flex-shrink: 0;\n");
        }
    }
    if matches!(n.kind, Kind::Frame | Kind::Group) && (n.layout.is_none() || n.kind == Kind::Group) {
        // Absolute children need a sized, positioned box.
        if matches!(n.w, Dim::Fit(_)) {
            let _ = writeln!(rule, "  width: {:.0}px;", n.size.x);
        }
        if matches!(n.h, Dim::Fit(_)) {
            let _ = writeln!(rule, "  height: {:.0}px;", n.size.y);
        }
        if n.layout.is_none() && !in_flow && parent.is_none() {
            // already relative
        } else if in_flow {
            rule.push_str("  position: relative;\n");
        }
    }
    if let Some(axis) = n.layout {
        rule.push_str("  display: flex;\n");
        if axis == Axis::Vertical {
            rule.push_str("  flex-direction: column;\n");
        }
        if n.gap != 0.0 || bound(n, "gap") {
            let _ = writeln!(rule, "  gap: {};", len_var(n, "gap", format!("{:.0}px", n.gap)));
        }
        let [t, r, b, l] = n.padding;
        const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
        if SIDES.iter().any(|s| bound(n, &format!("padding.{s}"))) {
            let v: [String; 4] = std::array::from_fn(|i| len_var(n, &format!("padding.{}", SIDES[i]), format!("{:.0}px", n.padding[i])));
            let _ = writeln!(rule, "  padding: {};", sides_css(&v));
        } else if [t, r, b, l].iter().any(|x| *x != 0.0) {
            let _ = writeln!(rule, "  padding: {t:.0}px {r:.0}px {b:.0}px {l:.0}px;");
        }
        let j = match n.justify {
            Justify::Start => None,
            Justify::Center => Some("center"),
            Justify::End => Some("flex-end"),
            Justify::SpaceBetween => Some("space-between"),
            Justify::SpaceAround => Some("space-around"),
        };
        if let Some(j) = j {
            let _ = writeln!(rule, "  justify-content: {j};");
        }
        let a = match n.align {
            Align::Start => "flex-start",
            Align::Center => "center",
            Align::End => "flex-end",
        };
        let _ = writeln!(rule, "  align-items: {a};");
        // (Out of the flow it is positioned already; a second `position` would undo that.)
        if in_flow && n.children.iter().any(|c| c.absolute) {
            rule.push_str("  position: relative;\n");
        }
    }
    if n.kind != Kind::Text && n.kind != Kind::Path && n.kind != Kind::Icon {
        // One solid fill is the background colour; otherwise every fill is a background image
        // (a solid one as a flat gradient), the last fill on top.
        if let [Paint::Solid(c)] = n.fills.as_slice() {
            let _ = writeln!(rule, "  background-color: {};", var_ref(n, "fill").unwrap_or_else(|| css_color(*c)));
        } else {
            let mut imgs: Vec<String> = Vec::new();
            let mut sizes: Vec<&str> = Vec::new();
            for p in n.fills.iter().rev() {
                match p {
                    Paint::Solid(c) => {
                        imgs.push(format!("linear-gradient({0}, {0})", css_color(*c)));
                        sizes.push("100% 100%");
                    }
                    Paint::Image { url, .. } => {
                        imgs.push(format!("url(\"{}\")", esc(url)));
                        sizes.push("cover");
                    }
                    g => {
                        if let Some(s) = gradient_css(g, box_len(n.size.x, n.w), box_len(n.size.y, n.h)) {
                            imgs.push(s);
                            sizes.push("100% 100%");
                        }
                    }
                }
            }
            if !imgs.is_empty() {
                let _ = writeln!(rule, "  background-image: {};", imgs.join(", "));
                rule.push_str("  background-repeat: no-repeat;\n");
                if sizes.iter().all(|s| *s == sizes[0]) {
                    let _ = writeln!(rule, "  background-size: {};", sizes[0]);
                } else {
                    let _ = writeln!(rule, "  background-size: {};", sizes.join(", "));
                }
                if sizes.contains(&"cover") {
                    rule.push_str("  background-position: center;\n");
                }
            }
        }
    }
    if n.kind == Kind::Ellipse {
        // An arc, pie slice or ring keeps only its shape as a clip-path, as the canvas draws it;
        // a whole ellipse is a round box.
        match crate::geom::ellipse_arc_d(n.size.x, n.size.y, n.start_angle, n.sweep_angle, n.inner_radius) {
            Some(d) => {
                let _ = writeln!(rule, "  clip-path: path('{d}');");
            }
            None => rule.push_str("  border-radius: 50%;\n"),
        }
    } else if (0..4).any(|i| bound(n, &format!("cornerRadius.{i}"))) {
        let v: [String; 4] = std::array::from_fn(|i| len_var(n, &format!("cornerRadius.{i}"), format!("{:.0}px", n.radius[i])));
        let _ = writeln!(rule, "  border-radius: {};", sides_css(&v));
    } else if n.radius.iter().any(|r| *r > 0.0) {
        let [a, b, c, d] = n.radius;
        if a == b && b == c && c == d {
            let _ = writeln!(rule, "  border-radius: {a:.0}px;");
        } else {
            let _ = writeln!(rule, "  border-radius: {a:.0}px {b:.0}px {c:.0}px {d:.0}px;");
        }
    }
    // Strokes never take room in the layout (the canvas lays children out from the box's own
    // edge), so they are painted with an outline or box shadows rather than a border.
    let mut shadows: Vec<String> = Vec::new();
    if let Some(st) = &n.stroke {
        if n.kind != Kind::Text && n.kind != Kind::Path {
            let col = var_ref(n, "stroke").unwrap_or_else(|| css_color(st.color));
            let sides = ["top", "right", "bottom", "left"];
            let ws: [String; 4] = std::array::from_fn(|i| len_var(n, &format!("strokeWidth.{}", sides[i]), format!("{}px", num(st.widths[i]))));
            // The share of the stroke inside the box.
            let inner = match st.align {
                StrokeAlign::Inner => 1.0,
                StrokeAlign::Center => 0.5,
                StrokeAlign::Outer => 0.0,
            };
            if ws.iter().all(|w| *w == ws[0]) {
                let t = &ws[0];
                if st.widths[0] > 0.0 || t.starts_with("var(") {
                    match st.align {
                        StrokeAlign::Inner => shadows.push(format!("inset 0 0 0 {t} {col}")),
                        StrokeAlign::Outer => {
                            let _ = writeln!(rule, "  outline: {t} solid {col};");
                        }
                        StrokeAlign::Center => {
                            // A centred stroke is an outline pulled in by half its width.
                            let _ = writeln!(rule, "  outline: {t} solid {col};\n  outline-offset: {};", scaled_len(t, -0.5));
                        }
                    }
                }
            } else {
                // One shadow per side: the inside part as an inset shadow, the outside part as a
                // shadow pushed out past that edge.
                let dirs: [(f32, f32); 4] = [(0.0, 1.0), (-1.0, 0.0), (0.0, -1.0), (1.0, 0.0)];
                for (i, (dx, dy)) in dirs.iter().enumerate() {
                    if !(st.widths[i] > 0.0 || ws[i].starts_with("var(")) {
                        continue;
                    }
                    let off = |k: f32| (scaled_len(&ws[i], dx * k), scaled_len(&ws[i], dy * k));
                    if inner > 0.0 {
                        let (x, y) = off(inner);
                        shadows.push(format!("inset {x} {y} 0 0 {col}"));
                    }
                    if inner < 1.0 {
                        let (x, y) = off(inner - 1.0);
                        shadows.push(format!("{x} {y} 0 0 {col}"));
                    }
                }
            }
        }
    }
    shadows.extend(n.shadows.iter().enumerate().map(|(k, s)| {
        let part = |p: &str, v: f32| len_var(n, &format!("shadow.{k}.{p}"), format!("{v:.0}px"));
        format!("{}{} {} {} {} {}", if s.inner { "inset " } else { "" }, part("x", s.offset.x), part("y", s.offset.y), part("blur", s.blur), part("spread", s.spread), css_color(s.color))
    }));
    if !shadows.is_empty() {
        let _ = writeln!(rule, "  box-shadow: {};", shadows.join(", "));
    }
    if n.opacity < 1.0 || bound(n, "opacity") {
        let _ = writeln!(rule, "  opacity: {};", num_var(n, "opacity", format!("{:.2}", n.opacity)));
    }
    if n.clip {
        rule.push_str("  overflow: hidden;\n");
    }
    if n.kind == Kind::Icon {
        // The glyph may reach past its box.
        rule.push_str("  overflow: visible;\n");
        if icon_ref_mode() {
            // An icon library draws the glyph as text: its size is the font size (the box's
            // shorter side, as the canvas draws it) and its colour the text colour.
            let side = box_len(n.size.x, n.w).min(box_len(n.size.y, n.h));
            let _ = writeln!(rule, "  font-size: {}px;", num(side));
            rule.push_str("  line-height: 1;\n");
            let col = var_ref(n, "fill").unwrap_or_else(|| n.fills.first().map(|p| css_color(p.representative())).unwrap_or_else(|| "#000000".into()));
            let _ = writeln!(rule, "  color: {col};");
        }
    }
    if n.rotation != 0.0 {
        let _ = writeln!(rule, "  transform-origin: 0 0;\n  transform: rotate({:.2}deg);", -n.rotation);
    }
    if let Some(t) = &n.text {
        let _ = writeln!(rule, "  font-size: {};", len_var(n, "fontSize", format!("{:.0}px", t.size)));
        if t.weight != 400 {
            let _ = writeln!(rule, "  font-weight: {};", t.weight);
        }
        if let Some(v) = var_ref(n, "fontFamily") {
            let _ = writeln!(rule, "  font-family: {v}, system-ui, sans-serif;");
        } else if !t.family.is_empty() {
            let _ = writeln!(rule, "  font-family: \"{}\", system-ui, sans-serif;", t.family);
        }
        // Every text states its line height (`normal` when the file gives none), so a page's own
        // base styles (Tailwind's preflight sets 1.5) can't change it.
        match t.line_height {
            Some(lh) => {
                let _ = writeln!(rule, "  line-height: {};", num_var(n, "lineHeight", format!("{lh:.2}")));
            }
            None if n.kind == Kind::Text => rule.push_str("  line-height: normal;\n"),
            None => {}
        }
        if t.letter_spacing != 0.0 || bound(n, "letterSpacing") {
            let _ = writeln!(rule, "  letter-spacing: {};", len_var(n, "letterSpacing", format!("{:.2}px", t.letter_spacing)));
        }
        match t.align {
            TextAlign::Center => rule.push_str("  text-align: center;\n"),
            TextAlign::Right => rule.push_str("  text-align: right;\n"),
            TextAlign::Left => {}
        }
        if t.italic {
            rule.push_str("  font-style: italic;\n");
        }
        if n.kind == Kind::Text {
            if let Some(c) = n.fills.first() {
                let _ = writeln!(rule, "  color: {};", var_ref(n, "fill").unwrap_or_else(|| css_color(c.representative())));
            }
            if t.growth == crate::model::Growth::Auto {
                rule.push_str("  white-space: pre;\n");
            } else {
                rule.push_str("  white-space: pre-wrap;\n");
            }
        } else {
            rule.push_str("  padding: 16px;\n  white-space: pre-wrap;\n");
        }
    }
    // The element's style: a class with a rule in the style block, or Tailwind classes on it.
    let class_attr = match flavor {
        Flavor::Css => {
            let _ = write!(css, ".{cls} {{\n{rule}}}\n");
            format!(" class=\"{cls}\"")
        }
        Flavor::Tailwind => {
            let (classes, inline) = tailwind_classes(&rule);
            let mut a = String::new();
            if !classes.is_empty() {
                let _ = write!(a, " class=\"{}\"", esc(&classes));
            }
            if !inline.is_empty() {
                let _ = write!(a, " style=\"{}\"", esc(&inline));
            }
            // Utility classes don't say which layer an element is, so its name goes along.
            if !n.name.trim().is_empty() {
                let _ = write!(a, " data-name=\"{}\"", esc(n.name.trim()));
            }
            a
        }
    };

    // The node's context notes travel with the code, for whoever (or whatever) builds it.
    let mut ctx_attr = n.context.as_ref().map(|c| format!(" data-context=\"{}\"", esc(c))).unwrap_or_default();
    if !n.interactions.is_empty() && CODE.with(|c| c.borrow().0.components) {
        // What it does, for the agent building it; the editor's own exports stay plain markup.
        let list: Vec<_> = n.interactions.iter().map(crate::flow::describe).collect();
        let _ = write!(ctx_attr, " data-interactions=\"{}\"", esc(&serde_json::Value::Array(list).to_string()));
    }
    if n.is_instance && CODE.with(|c| c.borrow().0.components) {
        // Which component an instance shows, so code generators can map it to their own.
        if let Some(name) = &n.component_name {
            let _ = write!(ctx_attr, " data-component=\"{}\"", esc(name));
        }
        if let Some(id) = &n.component {
            let _ = write!(ctx_attr, " data-component-id=\"{}\"", esc(id));
        }
    }
    if vars_mode() {
        // A layer that sets its own theme selects it for the variables inside.
        for (axis, v) in &n.theme {
            let _ = write!(ctx_attr, " {}=\"{}\"", data_attr(axis), esc(v));
        }
    }
    let icon_ref = n.kind == Kind::Icon && icon_ref_mode() && n.icon.is_some();
    let icon_path = if n.kind == Kind::Icon && !icon_ref { icon_d(n) } else { None };
    match n.kind {
        Kind::Icon if icon_ref => {
            let ic = n.icon.as_ref().expect("checked above");
            let weight = if (ic.weight - crate::icons::DEFAULT_WEIGHT).abs() > 0.5 { format!(" data-icon-weight=\"{}\"", num(ic.weight)) } else { String::new() };
            let _ = writeln!(html, "{ind}<i{class_attr}{ctx_attr} data-icon-name=\"{}\" data-icon-set=\"{}\"{weight}></i>", esc(&ic.name), esc(&ic.family));
        }
        Kind::Text | Kind::Note => {
            let content = n.text.as_ref().map(|t| esc(&t.content)).unwrap_or_default();
            // Text is a `div` (a `p` would bring the browser's margins).
            let tag = if n.kind == Kind::Text { "div" } else { "aside" };
            let _ = writeln!(html, "{ind}<{tag}{class_attr}{ctx_attr}>{content}</{tag}>");
        }
        Kind::Icon if icon_path.is_some() => {
            let ic = n.icon.as_ref().expect("an icon path needs an icon");
            let (w, h) = (num(box_len(n.size.x, n.w)), num(box_len(n.size.y, n.h)));
            let _ = writeln!(
                html,
                "{ind}<svg{class_attr}{ctx_attr} viewBox=\"0 0 {w} {h}\" preserveAspectRatio=\"xMidYMid meet\" data-icon-name=\"{}\" data-icon-set=\"{}\" xmlns=\"http://www.w3.org/2000/svg\"><path d=\"{}\" fill=\"{}\"/></svg>",
                esc(&ic.name),
                esc(&ic.family),
                icon_path.unwrap_or_default(),
                match var_ref(n, "fill") {
                    // A presentation attribute can't hold var(); the style can.
                    Some(v) => format!("{}\" style=\"fill: {v}", icon_fill(n)),
                    None => icon_fill(n),
                }
            );
        }
        Kind::Path | Kind::Line => {
            let svg = svg_for_path(n);
            let _ = writeln!(html, "{ind}<svg{class_attr}{ctx_attr} width=\"{:.0}\" height=\"{:.0}\" viewBox=\"0 0 {:.2} {:.2}\">{svg}</svg>", n.size.x, n.size.y, n.size.x, n.size.y);
        }
        _ => {
            if n.children.is_empty() {
                let _ = writeln!(html, "{ind}<div{class_attr}{ctx_attr}></div>");
            } else {
                let _ = writeln!(html, "{ind}<div{class_attr}{ctx_attr}>");
                for c in &n.children {
                    html_node(c, Some(n), None, css, html, used, depth + 1, flavor);
                }
                let _ = writeln!(html, "{ind}</div>");
            }
        }
    }
}

/// A CSS rule's body (`  prop: value;` lines) as Tailwind classes: known properties to utilities (`flex`, `flex-col`, `items-center`, `font-semibold`,
/// `overflow-hidden`...), lengths and colours as arbitrary values (`w-[120px]`, `bg-[#3366ff]`),
/// font size and line height together (`text-[16px]/[1.2]`), anything else as an arbitrary
/// property (`[box-shadow:0px_4px_8px_0px_#0000001a]`). Pictures embedded as data go to the
/// `style` attribute instead, returned second.
fn tailwind_classes(rule: &str) -> (String, String) {
    let decls: Vec<(&str, &str)> = rule
        .lines()
        .filter_map(|l| {
            let l = l.trim().trim_end_matches(';');
            let (k, v) = l.split_once(':')?;
            Some((k.trim(), v.trim()))
        })
        .collect();
    let get = |k: &str| decls.iter().find(|(p, _)| *p == k).map(|(_, v)| *v);
    let mut out: Vec<String> = Vec::new();
    let mut inline: Vec<String> = Vec::new();
    // `text-[size]` with the line height after a slash.
    if let Some(size) = get("font-size") {
        // `text-[var(..)]` would be read as a colour; the hint says it is a length.
        let mut c = if size.starts_with("var(") { format!("text-[length:{}]", arb_value(size)) } else { arb("text", size) };
        if let Some(lh) = get("line-height") {
            match lh.parse::<f32>() {
                Ok(v) => c.push_str(&format!("/[{}]", num(v))),
                Err(_) => c.push_str(&format!("/{}", len(lh))),
            }
        }
        out.push(c);
    }
    for (k, v) in &decls {
        let c: Option<String> = match *k {
            "font-size" | "line-height" => continue,
            "background" if v.contains("data:image") => {
                inline.push(format!("{k}: {v}"));
                continue;
            }
            "background" => Some(if is_color(v) { color("bg", v) } else { prop("background", v) }),
            "background-image" if v.contains("data:image") => {
                inline.push(format!("{k}: {v}"));
                continue;
            }
            "background-color" => Some(color("bg", v)),
            "background-image" => Some(prop("background-image", v)),
            "background-repeat" => pick(v, &[("no-repeat", "bg-no-repeat"), ("repeat", "bg-repeat")]),
            "background-size" => pick(v, &[("contain", "bg-contain"), ("cover", "bg-cover"), ("100% 100%", "bg-[length:100%_100%]")]),
            "background-position" => pick(v, &[("center", "bg-center")]),
            "align-items" => pick(v, &[("center", "items-center"), ("flex-end", "items-end"), ("flex-start", "items-start")]),
            "border-radius" => Some(arb("rounded", v)),
            "color" => Some(color("text", v)),
            "display" if *v == "flex" => Some("flex".into()),
            "flex-direction" => pick(v, &[("column", "flex-col"), ("row", "flex-row")]),
            "flex-shrink" if *v == "0" => Some("shrink-0".into()),
            "font-family" if v.starts_with("var(") => {
                // `font-[var(..)]` would be read as a font weight; the property says what it is.
                Some(prop("font-family", &font_list(v)))
            }
            "font-family" => Some(if *v == "system-ui, sans-serif" { "font-sans".into() } else { arb("font", &font_list(v)) }),
            "font-style" if *v == "italic" => Some("italic".into()),
            "font-weight" => pick(
                v,
                &[("100", "font-thin"), ("200", "font-extralight"), ("300", "font-light"), ("400", "font-normal"), ("500", "font-medium"), ("600", "font-semibold"), ("700", "font-bold"), ("800", "font-extrabold"), ("900", "font-black")],
            )
            .or_else(|| Some(arb("font", v))),
            "gap" => Some(format!("gap-{}", len(v))),
            "height" => Some(size("h", v)),
            "width" => Some(size("w", v)),
            "justify-content" => pick(
                v,
                &[("center", "justify-center"), ("flex-end", "justify-end"), ("flex-start", "justify-start"), ("space-around", "justify-around"), ("space-between", "justify-between")],
            ),
            "left" => Some(format!("left-{}", len(v))),
            "top" => Some(format!("top-{}", len(v))),
            "letter-spacing" if *v == "0px" => continue,
            "letter-spacing" => Some(arb("tracking", v)),
            "opacity" => Some(arb("opacity", v)),
            "overflow" => pick(v, &[("hidden", "overflow-hidden"), ("visible", "overflow-visible")]),
            "padding" => Some(format!("p-{}", len(v))),
            "position" => Some(v.to_string()),
            "text-align" => pick(v, &[("center", "text-center"), ("justify", "text-justify"), ("left", "text-left"), ("right", "text-right")]),
            "white-space" => pick(v, &[("pre-line", "whitespace-pre-line"), ("pre-wrap", "whitespace-pre-wrap")]),
            "box-sizing" if *v == "border-box" => Some("box-border".into()),
            _ => None,
        };
        out.push(c.unwrap_or_else(|| prop(k, v)));
    }
    (out.join(" "), inline.join("; "))
}

/// A fixed table of values to classes.
fn pick(v: &str, table: &[(&str, &str)]) -> Option<String> {
    table.iter().find(|(k, _)| *k == v).map(|(_, c)| c.to_string())
}

/// An arbitrary value, spaces as underscores and brackets escaped.
fn arb_value(v: &str) -> String {
    v.replace('\\', "\\\\").split_whitespace().collect::<Vec<_>>().join("_").replace('[', "\\[").replace(']', "\\]")
}

/// `prefix-[value]`.
fn arb(prefix: &str, v: &str) -> String {
    format!("{prefix}-[{}]", arb_value(v))
}

/// An arbitrary property, `[prop:value]`.
fn prop(k: &str, v: &str) -> String {
    format!("[{k}:{}]", arb_value(v))
}

/// A length; zero is a plain `0`.
fn len(v: &str) -> String {
    match v.strip_suffix("px").and_then(|n| n.parse::<f32>().ok()) {
        Some(x) if x == 0.0 => "0".into(),
        _ => format!("[{}]", arb_value(v)),
    }
}

/// Widths and heights, with `fit` and `full` for those keywords.
fn size(prefix: &str, v: &str) -> String {
    match v {
        "fit-content" => format!("{prefix}-fit"),
        "100%" => format!("{prefix}-full"),
        _ => format!("{prefix}-{}", len(v)),
    }
}

/// A colour class.
fn color(prefix: &str, v: &str) -> String {
    match v {
        "black" | "white" => format!("{prefix}-{v}"),
        _ => arb(prefix, v),
    }
}

fn is_color(v: &str) -> bool {
    v.starts_with('#') || v.starts_with("rgb")
}

/// A font stack for `font-[...]`, quotes dropped, names with spaces in single
/// quotes (`'Space_Grotesk',system-ui,sans-serif`).
fn font_list(v: &str) -> String {
    v.split(',')
        .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\''))
        .filter(|f| !f.is_empty())
        .map(|f| if f.contains(char::is_whitespace) { format!("'{}'", f.split_whitespace().collect::<Vec<_>>().join("_")) } else { f.to_string() })
        .collect::<Vec<_>>()
        .join(",")
}

/// A number without trailing zeros (`1.20` -> `1.2`).
fn num(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn path_d(n: &RNode, xf: Option<&Affine>) -> String {
    let mut d = String::new();
    for c in path_contours(n) {
        for (i, p) in c.points.iter().enumerate() {
            let p = xf.map(|x| x.apply(*p)).unwrap_or(*p);
            let _ = write!(d, "{}{:.2} {:.2} ", if i == 0 { "M" } else { "L" }, p.x, p.y);
        }
        if c.closed {
            d.push_str("Z ");
        }
    }
    d.trim_end().to_string()
}

fn svg_for_path(n: &RNode) -> String {
    let fill = n.fills.first().map(|p| css_color(p.representative())).unwrap_or_else(|| "none".into());
    let (stroke, sw) = n.stroke.as_ref().map(|s| (css_color(s.color), s.widths[0])).unwrap_or(("none".into(), 0.0));
    let cap = n.stroke.as_ref().map(|s| s.svg_line_attrs()).unwrap_or_default();
    format!("<path d=\"{}\" fill=\"{fill}\" stroke=\"{stroke}\" stroke-width=\"{sw}\"{cap}/>", path_d(n, None))
}

/// An icon layer's glyph as path data in its own box, when its icon and font can be had.
fn icon_d(n: &RNode) -> Option<String> {
    let ic = n.icon.as_ref()?;
    crate::icons::svg_path(&ic.family, &ic.name, ic.weight, box_len(n.size.x, n.w), box_len(n.size.y, n.h))
}

/// An icon's colour as written on the path (lowercase hex).
fn icon_fill(n: &RNode) -> String {
    n.fills.first().map(|p| css_color(p.representative()).to_lowercase()).unwrap_or_else(|| "#000000".into())
}

/// An SVG document for the given nodes, framed by their combined bounds.
pub fn to_svg(nodes: &[&RNode]) -> String {
    learn_colors(nodes);
    let mut bounds = Rect::NOTHING;
    for n in nodes {
        bounds = bounds.union(n.xf.bounds_of(n.size.x, n.size.y));
    }
    if !bounds.is_finite() {
        bounds = Rect::from_min_size(Default::default(), eframe::egui::vec2(1.0, 1.0));
    }
    let origin = Affine::translate(-bounds.min.x, -bounds.min.y);
    let mut defs = String::new();
    let mut body = String::new();
    let mut gid = 0;
    for n in nodes {
        svg_node(n, &origin, &mut defs, &mut body, &mut gid, 1.0);
    }
    let fi = font_import(nodes);
    if !fi.is_empty() {
        defs.insert_str(0, &format!("<style>{}</style>\n", fi.trim_end()));
    }
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.2} {h:.2}\">\n<defs>\n{defs}</defs>\n{body}</svg>\n",
        w = bounds.width(),
        h = bounds.height()
    )
}

fn svg_stops(defs: &mut String, stops: &[(f32, Color32)], exact: &[[u8; 4]]) {
    for (k, (o, _)) in stops.iter().enumerate() {
        let [r, g, b, a] = stop_rgba(stops, exact, k);
        let op = if a < 255 { format!(" stop-opacity=\"{}\"", num(a as f32 / 255.0)) } else { String::new() };
        let _ = writeln!(defs, "  <stop offset=\"{o:.3}\" stop-color=\"#{r:02X}{g:02X}{b:02X}\"{op}/>");
    }
}

/// A fill for a `w` × `h` shape: gradients in the shape's own coordinates, with the same
/// geometry as the canvas (an angular one, which SVG lacks, as a radial).
fn svg_paint(p: &Paint, defs: &mut String, gid: &mut usize, w: f32, h: f32) -> String {
    match p {
        Paint::Solid(c) => css_color(*c),
        Paint::Linear { stops, geo, exact, .. } => {
            *gid += 1;
            let (c, up, _) = geo.frame(w, h);
            let (a, b) = (c - up, c + up);
            let _ = writeln!(defs, "<linearGradient id=\"g{gid}\" gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\">", num(a.x), num(a.y), num(b.x), num(b.y));
            svg_stops(defs, stops, exact);
            defs.push_str("</linearGradient>\n");
            format!("url(#g{gid})")
        }
        Paint::Radial { stops, geo, exact } | Paint::Angular { stops, geo, exact } => {
            *gid += 1;
            let (c, up, side) = geo.frame(w, h);
            let _ = writeln!(
                defs,
                "<radialGradient id=\"g{gid}\" gradientUnits=\"userSpaceOnUse\" cx=\"0\" cy=\"0\" r=\"1\" gradientTransform=\"matrix({} {} {} {} {} {})\">",
                num(side.x), num(side.y), num(up.x), num(up.y), num(c.x), num(c.y)
            );
            svg_stops(defs, stops, exact);
            defs.push_str("</radialGradient>\n");
            format!("url(#g{gid})")
        }
        Paint::Image { .. } => "#d6dae0".into(),
    }
}

fn matrix(x: &Affine) -> String {
    format!("matrix({:.4} {:.4} {:.4} {:.4} {:.2} {:.2})", x.a, x.b, x.c, x.d, x.tx, x.ty)
}

/// A node in SVG; one with context notes is wrapped in a group carrying them
/// (`data-name`, `data-context`).
fn svg_node(n: &RNode, origin: &Affine, defs: &mut String, out: &mut String, gid: &mut usize, op: f32) {
    match (&n.context, n.visible) {
        (Some(c), true) => {
            let _ = writeln!(out, "<g data-name=\"{}\" data-context=\"{}\">", esc(&n.name), esc(c));
            svg_node_inner(n, origin, defs, out, gid, op);
            out.push_str("</g>\n");
        }
        _ => svg_node_inner(n, origin, defs, out, gid, op),
    }
}

fn svg_node_inner(n: &RNode, origin: &Affine, defs: &mut String, out: &mut String, gid: &mut usize, op: f32) {
    if !n.visible {
        return;
    }
    let op = op * n.opacity;
    let t = origin.mul(&n.xf);
    let (w, h) = (n.size.x, n.size.y);
    let opacity = if op < 1.0 { format!(" opacity=\"{op:.3}\"") } else { String::new() };
    let fill = n.fills.first().map(|p| svg_paint(p, defs, gid, w, h)).unwrap_or_else(|| "none".into());
    let stroke = n
        .stroke
        .as_ref()
        .map(|s| format!(" stroke=\"{}\" stroke-width=\"{}\"", css_color(s.color), s.widths[0]))
        .unwrap_or_default();
    let tr = matrix(&t);
    match n.kind {
        Kind::Frame | Kind::Rect | Kind::Note | Kind::Placeholder | Kind::Icon => {
            if n.kind == Kind::Icon {
                if let Some(d) = icon_d(n) {
                    let _ = writeln!(out, "<path transform=\"{tr}\" d=\"{d}\" fill=\"{fill}\"{opacity}/>");
                }
            } else {
                let _ = writeln!(out, "<rect transform=\"{tr}\" width=\"{w:.2}\" height=\"{h:.2}\" rx=\"{:.2}\" fill=\"{fill}\"{stroke}{opacity}/>", n.radius[0]);
            }
            if n.kind == Kind::Note {
                text_svg(n, &tr, out, 16.0, "#3a331c", &opacity);
            }
        }
        Kind::Ellipse if crate::geom::ellipse_arc_d(w, h, n.start_angle, n.sweep_angle, n.inner_radius).is_some() => {
            let d = crate::geom::ellipse_arc_d(w, h, n.start_angle, n.sweep_angle, n.inner_radius).unwrap_or_default();
            let _ = writeln!(out, "<path transform=\"{tr}\" d=\"{d}\" fill=\"{fill}\"{stroke}{opacity}/>");
        }
        Kind::Ellipse => {
            let _ = writeln!(out, "<ellipse transform=\"{tr}\" cx=\"{:.2}\" cy=\"{:.2}\" rx=\"{:.2}\" ry=\"{:.2}\" fill=\"{fill}\"{stroke}{opacity}/>", w / 2.0, h / 2.0, w / 2.0, h / 2.0);
        }
        Kind::Polygon => {
            let pts: Vec<String> = crate::geom::polygon_points(w, h, n.polygon_count).iter().map(|p| format!("{:.2},{:.2}", p.x, p.y)).collect();
            let _ = writeln!(out, "<polygon transform=\"{tr}\" points=\"{}\" fill=\"{fill}\"{stroke}{opacity}/>", pts.join(" "));
        }
        Kind::Path | Kind::Line => {
            let cap = n.stroke.as_ref().map(|s| s.svg_line_attrs()).unwrap_or_default();
            let _ = writeln!(out, "<path transform=\"{tr}\" d=\"{}\" fill=\"{fill}\"{stroke}{cap}{opacity}/>", path_d(n, None));
        }
        Kind::Text => {
            text_svg(n, &tr, out, 0.0, &fill, &opacity);
        }
        Kind::Group => {}
    }
    for c in &n.children {
        svg_node(c, origin, defs, out, gid, op);
    }
}

fn text_svg(n: &RNode, tr: &str, out: &mut String, inset: f32, fill: &str, opacity: &str) {
    let Some(t) = &n.text else { return };
    let lh = t.line_height.unwrap_or(1.2) * t.size;
    let (anchor, x) = match t.align {
        TextAlign::Left => ("start", inset),
        TextAlign::Center => ("middle", n.size.x / 2.0),
        TextAlign::Right => ("end", n.size.x - inset),
    };
    let fam = if t.family.is_empty() { "sans-serif".to_string() } else { format!("{}, sans-serif", esc(&t.family)) };
    let _ = write!(
        out,
        "<text transform=\"{tr}\" font-family=\"{fam}\" font-size=\"{}\" font-weight=\"{}\" fill=\"{fill}\" text-anchor=\"{anchor}\"{opacity}>",
        t.size, t.weight
    );
    for (i, line) in t.content.lines().enumerate() {
        let y = inset + t.size * 0.9 + lh * i as f32;
        let _ = write!(out, "<tspan x=\"{x:.2}\" y=\"{y:.2}\">{}</tspan>", esc(line));
    }
    out.push_str("</text>\n");
}

#[allow(dead_code)]
pub fn hex(c: Color32) -> String {
    color_to_hex(c)
}

#[cfg(test)]
mod context_tests {
    use crate::doc::Document;
    use crate::model::BuildCtx;
    use std::collections::HashMap;

    #[test]
    fn context_notes_travel_into_html_and_svg() {
        let doc = Document::from_str(crate::sample::WELCOME).unwrap();
        let theme = HashMap::new();
        let mut bc = BuildCtx::new(&doc);
        let children = doc.children().clone();
        let tree = bc.build_list(&children, &theme, None, 0);
        let nodes: Vec<&crate::model::RNode> = tree.iter().collect();
        let html = super::to_html(&nodes, true);
        assert!(html.contains("data-context=\"The author&#39;s photo") || html.contains("data-context=\"The author's photo"), "html keeps the Avatar's context");
        let svg = super::to_svg(&nodes);
        assert!(svg.contains("<g data-name=\"Avatar\" data-context=\"The author's photo"));
    }
}

#[cfg(test)]
mod tailwind_tests {
    use super::{tailwind_classes, to_html_as, Flavor};
    use crate::doc::Document;
    use crate::model::BuildCtx;
    use std::collections::HashMap;

    #[test]
    fn css_declarations_become_tailwind_classes() {
        let rule = "  position: absolute;\n  left: 10px;\n  top: 0px;\n  width: 120px;\n  display: flex;\n  flex-direction: column;\n  gap: 8px;\n  padding: 16px 8px 16px 8px;\n  align-items: center;\n  background: #3366ff;\n  border-radius: 6px;\n  box-shadow: 0px 4px 8px 0px rgba(0, 0, 0, 0.100);\n  font-size: 16px;\n  font-weight: 600;\n  font-family: \"Space Grotesk\", system-ui, sans-serif;\n  line-height: 1.20;\n  overflow: hidden;\n  white-space: pre-wrap;\n";
        let (c, inline) = tailwind_classes(rule);
        assert_eq!(
            c,
            "text-[16px]/[1.2] absolute left-[10px] top-0 w-[120px] flex flex-col gap-[8px] p-[16px_8px_16px_8px] items-center bg-[#3366ff] rounded-[6px] [box-shadow:0px_4px_8px_0px_rgba(0,_0,_0,_0.100)] font-semibold font-['Space_Grotesk',system-ui,sans-serif] overflow-hidden whitespace-pre-wrap"
        );
        assert!(inline.is_empty());
        let (_, inline) = tailwind_classes("  background: url(\"data:image/png;base64,AAAA\") center / cover no-repeat;\n");
        assert!(inline.starts_with("background: url("), "embedded pictures stay inline: {inline}");
    }

    #[test]
    fn pages_carry_font_links_icons_and_exact_gradient_colours() {
        let doc = Document::from_str(r##"{"version":"2.8","children":[{"type":"frame","id":"f","name":"Card","width":200,"height":100,"fill":"#0E0E0F","children":[
            {"type":"icon","id":"i","name":"Header Icon","x":4,"y":4,"width":16,"height":16,"icon":"radio-tower","library":"lucide","fill":"#FF8A1F"},
            {"type":"text","id":"t","name":"Title","x":30,"y":4,"content":"Hi","fontFamily":"Big Shoulders Stencil","fontSize":20,"fontWeight":"800"},
            {"type":"rectangle","id":"g","name":"Glow","x":0,"y":40,"width":200,"height":60,"fill":{"type":"gradient","gradientType":"linear","rotation":270,"colors":[{"color":"#0E0E0F","position":0},{"color":"#0E0E0F00","position":1}]}}
        ]}]}"##).unwrap();
        let theme = HashMap::new();
        let mut bc = BuildCtx::new(&doc);
        let tree = bc.build_list(doc.children(), &theme, None, 0);
        let nodes: Vec<&crate::model::RNode> = tree.iter().collect();
        let page = to_html_as(&nodes, true, Flavor::Tailwind);
        assert!(page.starts_with("<!doctype html>"), "{page}");
        assert!(page.contains("family=Big+Shoulders+Stencil%3Awght%40100..900"), "{page}");
        assert!(page.contains("<body style=\"background-color: #0E0E0F\">"));
        assert!(page.contains("data-icon-name=\"radio-tower\" data-icon-set=\"lucide\"") && page.contains("viewBox=\"0 0 16 16\"") && page.contains("<path d=\"M3.12") && page.contains("fill=\"#ff8a1f\""), "{page}");
        assert!(page.contains("linear-gradient(90deg,_#0E0E0F_0%,_#0E0E0F00_100%)"), "{page}");
    }

    #[test]
    fn top_layers_keep_their_canvas_places() {
        let doc = Document::from_str(r##"{"version":"2.6","children":[
            {"type":"frame","id":"a","name":"One","x":100,"y":50,"width":200,"height":100,"fill":"#ffffff"},
            {"type":"frame","id":"b","name":"Two","x":140,"y":400,"width":300,"height":120,"layout":"vertical","fill":"#ffffff","children":[{"type":"rectangle","id":"c","name":"Badge","layoutPosition":"absolute","x":4,"y":4,"width":10,"height":10,"fill":"#ff0000"}]}
        ]}"##).unwrap();
        let theme = HashMap::new();
        let mut bc = BuildCtx::new(&doc);
        let mut tree = bc.build_list(doc.children(), &theme, None, 0);
        let mut measure = |_: &crate::model::TextSpec, _: Option<f32>| eframe::egui::vec2(0.0, 0.0);
        crate::layout::Layouter::new(&mut measure).layout_roots(&mut tree);
        let nodes: Vec<&crate::model::RNode> = tree.iter().collect();
        let page = |canvas| super::Page { scaffold: true, center: true, body: None, canvas };
        let css = super::to_html_page(&nodes, Flavor::Css, page(true)).replace("\n    ", "\n");
        assert!(css.contains(".canvas {\n  position: relative;\n  width: 340px;\n  height: 470px;"), "{css}");
        assert!(css.contains(".one {\n  position: absolute;\n  left: 0px;\n  top: 0px;"), "{css}");
        assert!(css.contains(".two {\n  position: absolute;\n  left: 40px;\n  top: 350px;"), "{css}");
        let tw = super::to_html_page(&nodes, Flavor::Tailwind, page(true));
        assert!(tw.contains("<div class=\"relative w-[340px] h-[470px] shrink-0 "), "{tw}");
        assert!(tw.contains("absolute left-[40px] top-[350px]"), "{tw}");
        // A laid-out frame holding an absolute child stays where it was put.
        assert!(!css.contains("position: relative;\n}\n.badge"), "{css}");
        assert_eq!(css.matches("position: relative").count(), 1, "only the canvas box: {css}");
        // Without it, as before: the layers follow one another.
        let flow = super::to_html_page(&nodes, Flavor::Css, page(false));
        assert!(!flow.contains("canvas") && !flow.contains("left: 40px"), "{flow}");
    }

    #[test]
    fn tailwind_page_has_classes_and_no_style_rules() {
        let doc = Document::from_str(crate::sample::WELCOME).unwrap();
        let theme = HashMap::new();
        let mut bc = BuildCtx::new(&doc);
        let tree = bc.build_list(doc.children(), &theme, None, 0);
        let nodes: Vec<&crate::model::RNode> = tree.iter().collect();
        let page = to_html_as(&nodes, true, Flavor::Tailwind);
        assert!(page.contains("https://cdn.tailwindcss.com"));
        assert!(page.contains(" class=\"") && page.contains(" data-name=\""));
        assert!(!page.contains("{\n  position"), "no per-layer CSS rules");
        let bare = to_html_as(&nodes, false, Flavor::Tailwind);
        assert!(!bare.contains("<script") && !bare.contains("<style"));
        // Dump both flavours for a side-by-side look when asked.
        if let Ok(dir) = std::env::var("PLUME_DUMP_HTML") {
            std::fs::write(format!("{dir}/tailwind.html"), page).unwrap();
            std::fs::write(format!("{dir}/css.html"), to_html_as(&nodes, true, Flavor::Css)).unwrap();
        }
    }
}
