//! Turns the JSON document into a typed render tree: variables resolved, component
//! instances (`ref`) expanded, sizes and paints parsed.

use crate::doc::{get_str, node_type, Document};
use eframe::egui::{pos2, vec2, Color32, Pos2, Rect, Vec2};
use serde_json::{Map, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dim {
    Fixed(f32),
    Fit(Option<f32>),
    Fill(Option<f32>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Justify {
    Start,
    Center,
    End,
    SpaceBetween,
    SpaceAround,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Growth {
    Auto,
    FixedWidth,
    FixedWidthHeight,
}

#[derive(Clone, Debug)]
pub enum Paint {
    Solid(Color32),
    /// Stops (position 0..1, colour) and where the gradient sits in the box (`Grad`).
    /// `exact` keeps each stop's colour as the file wrote it (unpremultiplied sRGBA, opacity
    /// applied), for code export: `Color32` is premultiplied, so a clear stop like `#0E0E0F00`
    /// would otherwise come out as `#00000000`.
    Linear { stops: Vec<(f32, Color32)>, geo: Grad, exact: Vec<[u8; 4]> },
    Radial { stops: Vec<(f32, Color32)>, geo: Grad, exact: Vec<[u8; 4]> },
    /// A sweep around `geo.center`, starting `geo.rotation` degrees counter-clockwise from up.
    Angular { stops: Vec<(f32, Color32)>, geo: Grad, exact: Vec<[u8; 4]> },
    Image { url: String, opacity: f32 },
}

/// What an icon layer draws.
#[derive(Clone, Debug)]
pub struct IconSpec {
    pub family: String,
    pub name: String,
    pub weight: f32,
}

/// A gradient's place in its box, as the file gives it: `center` as fractions of
/// the box (0.5, 0.5 by default), `size` as fractions of the box (1, 1; for a linear gradient
/// `size.y` is the length of the run), `rotation` in degrees counter-clockwise with 0 = up.
#[derive(Clone, Copy, Debug)]
pub struct Grad {
    pub center: Vec2,
    pub size: Vec2,
    pub rotation: f32,
}

impl Grad {
    /// In a `w` × `h` box: the centre, the vector to the end of the run ("up" turned and
    /// stretched with the box) and the vector to the ellipse's side ("right" likewise).
    pub fn frame(&self, w: f32, h: f32) -> (Pos2, Vec2, Vec2) {
        let (s, c) = (-self.rotation).to_radians().sin_cos();
        let turn = |x: f32, y: f32| vec2(x * c - y * s, x * s + y * c);
        let up = turn(0.0, -self.size.y / 2.0);
        let side = turn(self.size.x / 2.0, 0.0);
        (pos2(self.center.x * w, self.center.y * h), vec2(up.x * w, up.y * h), vec2(side.x * w, side.y * h))
    }
}

impl Paint {
    pub fn representative(&self) -> Color32 {
        match self {
            Paint::Solid(c) => *c,
            Paint::Linear { stops, .. } | Paint::Radial { stops, .. } | Paint::Angular { stops, .. } => stops.first().map(|s| s.1).unwrap_or(Color32::GRAY),
            Paint::Image { .. } => Color32::from_gray(200),
        }
    }
}

#[derive(Clone, Debug)]
pub struct StrokeSpec {
    pub color: Color32,
    /// top, right, bottom, left
    pub widths: [f32; 4],
    pub align: StrokeAlign,
    pub round: bool,
    /// `strokeLinecap` / `strokeLinejoin` as written ("butt", "round", "square" / "miter",
    /// "round", "bevel"), for exports; None when unset.
    pub cap: Option<String>,
    pub join: Option<String>,
}

impl StrokeSpec {
    /// The SVG attributes for the line ends and corners, when set.
    pub fn svg_line_attrs(&self) -> String {
        let mut s = String::new();
        if let Some(c) = self.cap.as_deref().filter(|c| matches!(*c, "butt" | "round" | "square")) {
            s.push_str(&format!(" stroke-linecap=\"{c}\""));
        }
        if let Some(j) = self.join.as_deref().filter(|j| matches!(*j, "miter" | "round" | "bevel")) {
            s.push_str(&format!(" stroke-linejoin=\"{j}\""));
        }
        s
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeAlign {
    Inner,
    Center,
    Outer,
}

#[derive(Clone, Debug)]
pub struct ShadowSpec {
    pub inner: bool,
    pub offset: Vec2,
    pub blur: f32,
    pub spread: f32,
    pub color: Color32,
}

#[derive(Clone, Debug)]
pub struct TextSpec {
    pub content: String,
    pub size: f32,
    pub weight: u32,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub align: TextAlign,
    pub valign: VAlign,
    pub line_height: Option<f32>,
    pub letter_spacing: f32,
    pub growth: Growth,
    pub family: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VAlign {
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Frame,
    Group,
    Rect,
    Ellipse,
    Polygon,
    Path,
    Line,
    Text,
    Note,
    Icon,
    /// Something this version can't draw (script, browser, prompt...): drawn as a labelled box.
    Placeholder,
}

#[derive(Clone, Debug)]
pub struct RNode {
    /// Index into the flat list of nodes of the tree (used for layout caching).
    pub idx: usize,
    /// The colours its fill and stroke name, exactly as written (unpremultiplied sRGBA), so code
    /// export writes `#FF8A1F33` and not the premultiplied round trip `#FF8C1E33`.
    pub exact_colors: Vec<[u8; 4]>,
    /// The document id of the node a click on this one selects (instance contents select the instance).
    pub select_id: String,
    /// Some when this node exists in the document itself (not generated by an instance).
    pub doc_id: Option<String>,
    /// The node's id as a path through the instances above it: `inst/layer` for a layer inside
    /// the instance `inst`, `inst/inner/layer` one instance deeper. It is the key that instance's
    /// `descendants` override it with. A node in the document itself has its own id.
    pub path_id: String,
    /// The variables its properties are bound to, for code export that writes `var(--name)`
    /// instead of the resolved value. Keys: `fill`, `stroke`, `fontFamily`, `gap`, `opacity`,
    /// `fontSize`, `lineHeight`, `letterSpacing`, `padding.<side>` and `strokeWidth.<side>`
    /// (top, right, bottom, left), `cornerRadius.<n>` (0..4 from the top left, clockwise), and
    /// `shadow.<n>.<x|y|blur|spread>` (n counts the shadows drawn).
    pub bindings: Vec<(String, String)>,
    /// For an instance: the id of the component it shows (its `ref`).
    pub component: Option<String>,
    /// For an instance: its component's name.
    pub component_name: Option<String>,
    /// The theme this node sets for itself and what's inside (its `theme`: axis -> value).
    pub theme: Vec<(String, String)>,
    pub type_name: String,
    pub kind: Kind,
    pub name: String,
    /// The node's `context` notes (not drawn; carried into HTML and SVG exports).
    pub context: Option<String>,
    /// What it does when the prototype plays (its `interactions`, see `flow`).
    pub interactions: Vec<crate::flow::Interaction>,
    pub x: f32,
    pub y: f32,
    pub w: Dim,
    pub h: Dim,
    pub visible: bool,
    pub opacity: f32,
    pub rotation: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    pub absolute: bool,
    pub clip: bool,
    pub fills: Vec<Paint>,
    pub stroke: Option<StrokeSpec>,
    pub radius: [f32; 4],
    pub shadows: Vec<ShadowSpec>,
    pub layout: Option<Axis>,
    pub gap: f32,
    /// top, right, bottom, left
    pub padding: [f32; 4],
    pub justify: Justify,
    pub align: Align,
    pub text: Option<TextSpec>,
    pub geometry: Option<String>,
    /// An icon layer's family, name and weight (`library`/`iconFontFamily`, `icon`/`iconFontName`,
    /// `weight`/`iconFontWeight`).
    pub icon: Option<IconSpec>,
    pub view_box: Option<[f32; 4]>,
    pub inner_radius: f32,
    pub start_angle: f32,
    pub sweep_angle: f32,
    pub polygon_count: usize,
    pub reusable: bool,
    pub is_instance: bool,
    pub children: Vec<RNode>,
    // ---- filled in by layout ----
    pub size: Vec2,
    /// local box (0..w, 0..h) -> world
    pub xf: crate::geom::Affine,
    pub bounds: Rect,
}

pub struct BuildCtx<'a> {
    pub doc: &'a Document,
    /// Every node by id (any node can be referenced), borrowed from the document: copying them
    /// here made every rebuild of a large file copy it whole again, once per nesting level.
    pub reusable: HashMap<String, &'a Value>,
    pub counter: usize,
    /// The path id of the instance being built (None outside instances).
    pub prefix: Option<String>,
    /// The libraries the document imports.
    pub imports: Vec<&'static crate::imports::Mounted>,
}

impl<'a> BuildCtx<'a> {
    pub fn new(doc: &'a Document) -> Self {
        let mut reusable = HashMap::new();
        fn collect<'d>(list: &'d [Value], out: &mut HashMap<String, &'d Value>) {
            for n in list {
                if let Some(id) = get_str(n, "id") {
                    // Any node can be referenced; reusable ones are the common case.
                    out.insert(id.to_string(), n);
                }
                if let Some(c) = n.get("children").and_then(|c| c.as_array()) {
                    collect(c, out);
                }
            }
        }
        collect(doc.children(), &mut reusable);
        // A library's layers go by the name the document imports it under (`L:button-default`),
        // and by the ids its maker gave them, which is what a document of theirs holds.
        let imports = doc.imports();
        for library in &imports {
            let mut own = HashMap::new();
            collect(&library.nodes, &mut own);
            for (their, ours) in library.names() {
                if let Some(n) = own.get(ours) {
                    reusable.insert(format!("{}:{their}", library.alias), *n);
                }
            }
            reusable.extend(own.into_iter().map(|(id, n)| (format!("{}:{id}", library.alias), n)));
        }
        BuildCtx { doc, reusable, counter: 0, prefix: None, imports }
    }

    /// Resolve `$variable` references (recursively) under the current theme.
    pub fn resolve<'v>(&self, v: &'v Value, theme: &HashMap<String, String>) -> Value {
        let mut cur = v.clone();
        for _ in 0..8 {
            let Some(s) = cur.as_str() else { return cur };
            let Some(name) = s.strip_prefix('$') else { return cur };
            let Some(var) = self.doc.variable(name).or_else(|| self.doc.variable(s)) else { return Value::Null };
            let val = var.get("value").cloned().unwrap_or(Value::Null);
            cur = match val {
                Value::Array(entries) => pick_theme_value(&entries, theme),
                other => other,
            };
        }
        cur
    }
}

pub fn pick_theme_value(entries: &[Value], theme: &HashMap<String, String>) -> Value {
    let mut best: Option<(usize, &Value)> = None;
    for e in entries {
        let val = e.get("value").unwrap_or(&Value::Null);
        match e.get("theme").and_then(|t| t.as_object()) {
            None => {
                if best.is_none() {
                    best = Some((0, val));
                }
            }
            Some(t) => {
                let all = t.iter().all(|(k, v)| theme.get(k).map(|s| Some(s.as_str()) == v.as_str()).unwrap_or(false));
                if all && best.map(|b| t.len() >= b.0).unwrap_or(true) {
                    best = Some((t.len(), val));
                }
            }
        }
    }
    best.map(|b| b.1.clone()).unwrap_or(Value::Null)
}

pub fn parse_color(s: &str) -> Option<Color32> {
    let h = s.trim().strip_prefix('#')?;
    let hex = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).ok();
    match h.len() {
        3 => {
            let r = hex(0, 1)? * 17;
            let g = hex(1, 1)? * 17;
            let b = hex(2, 1)? * 17;
            Some(Color32::from_rgb(r, g, b))
        }
        4 => Some(Color32::from_rgba_unmultiplied(hex(0, 1)? * 17, hex(1, 1)? * 17, hex(2, 1)? * 17, hex(3, 1)? * 17)),
        6 => Some(Color32::from_rgb(hex(0, 2)?, hex(2, 2)?, hex(4, 2)?)),
        8 => Some(Color32::from_rgba_unmultiplied(hex(0, 2)?, hex(2, 2)?, hex(4, 2)?, hex(6, 2)?)),
        _ => None,
    }
}

/// A `#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA` colour as unpremultiplied sRGBA bytes.
pub fn parse_rgba(s: &str) -> Option<[u8; 4]> {
    let h = s.trim().strip_prefix('#')?;
    let hex = |i: usize, n: usize| u8::from_str_radix(h.get(i..i + n)?, 16).ok();
    Some(match h.len() {
        3 => [hex(0, 1)? * 17, hex(1, 1)? * 17, hex(2, 1)? * 17, 255],
        4 => [hex(0, 1)? * 17, hex(1, 1)? * 17, hex(2, 1)? * 17, hex(3, 1)? * 17],
        6 => [hex(0, 2)?, hex(2, 2)?, hex(4, 2)?, 255],
        8 => [hex(0, 2)?, hex(2, 2)?, hex(4, 2)?, hex(6, 2)?],
        _ => return None,
    })
}

pub fn color_to_hex(c: Color32) -> String {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    }
}

fn parse_dim(v: Option<&Value>, default: Dim) -> Dim {
    let Some(v) = v else { return default };
    if let Some(n) = v.as_f64() {
        return Dim::Fixed(n as f32);
    }
    if let Some(s) = v.as_str() {
        let fallback = s.find('(').and_then(|i| s[i + 1..].trim_end_matches(')').trim().parse::<f32>().ok());
        if s.starts_with("fit_content") {
            return Dim::Fit(fallback);
        }
        if s.starts_with("fill_container") {
            return Dim::Fill(fallback);
        }
        if let Ok(n) = s.parse::<f32>() {
            return Dim::Fixed(n);
        }
    }
    default
}

fn num(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32).or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

impl BuildCtx<'_> {
    fn num_of(&self, obj: &Map<String, Value>, key: &str, theme: &HashMap<String, String>) -> Option<f32> {
        obj.get(key).map(|v| self.resolve(v, theme)).and_then(|v| num(&v))
    }

    fn bool_of(&self, obj: &Map<String, Value>, key: &str, theme: &HashMap<String, String>) -> Option<bool> {
        obj.get(key).map(|v| self.resolve(v, theme)).and_then(|v| v.as_bool())
    }

    fn color_of(&self, v: &Value, theme: &HashMap<String, String>) -> Option<Color32> {
        let r = self.resolve(v, theme);
        r.as_str().and_then(parse_color)
    }

    /// Every colour string under `v` (variables resolved), as written.
    fn collect_colors(&self, v: &Value, theme: &HashMap<String, String>, out: &mut Vec<[u8; 4]>, depth: usize) {
        if depth > 6 {
            return;
        }
        match v {
            Value::String(_) => {
                if let Some(c) = self.resolve(v, theme).as_str().and_then(parse_rgba) {
                    if !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| self.collect_colors(x, theme, out, depth + 1)),
            Value::Object(o) => o.values().for_each(|x| self.collect_colors(x, theme, out, depth + 1)),
            _ => {}
        }
    }

    fn paints(&self, v: Option<&Value>, theme: &HashMap<String, String>) -> Vec<Paint> {
        let Some(v) = v else { return vec![] };
        let list: Vec<&Value> = match v {
            Value::Array(a) => a.iter().collect(),
            other => vec![other],
        };
        let mut out = Vec::new();
        for f in list {
            if let Some(c) = self.color_of(f, theme) {
                out.push(Paint::Solid(c));
                continue;
            }
            let Some(obj) = f.as_object() else { continue };
            if self.bool_of(obj, "enabled", theme) == Some(false) {
                continue;
            }
            let opacity = self.num_of(obj, "opacity", theme).unwrap_or(1.0);
            match obj.get("type").and_then(|t| t.as_str()).unwrap_or("color") {
                "color" => {
                    if let Some(c) = obj.get("color").and_then(|c| self.color_of(c, theme)) {
                        out.push(Paint::Solid(c));
                    }
                }
                "gradient" => {
                    let mut full: Vec<(f32, Color32, [u8; 4])> = obj
                        .get("colors")
                        .and_then(|c| c.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|s| {
                                    let raw = s.get("color").map(|c| self.resolve(c, theme))?;
                                    let c = raw.as_str().and_then(parse_color)?;
                                    let mut e = raw.as_str().and_then(parse_rgba).unwrap_or_else(|| c.to_srgba_unmultiplied());
                                    e[3] = (e[3] as f32 * opacity.clamp(0.0, 1.0)).round() as u8;
                                    let p = s.get("position").map(|p| self.resolve(p, theme)).and_then(|p| num(&p)).unwrap_or(0.0);
                                    Some((p, c.gamma_multiply(opacity), e))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    full.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                    if full.is_empty() {
                        continue;
                    }
                    let stops: Vec<(f32, Color32)> = full.iter().map(|s| (s.0, s.1)).collect();
                    let exact: Vec<[u8; 4]> = full.iter().map(|s| s.2).collect();
                    let rotation = self.num_of(obj, "rotation", theme).unwrap_or(0.0);
                    let sub = |o: Option<&Value>, k: &str| o.and_then(|o| o.get(k)).map(|v| self.resolve(v, theme)).and_then(|v| num(&v));
                    let (c, sz) = (obj.get("center"), obj.get("size"));
                    let geo = Grad {
                        center: vec2(sub(c, "x").unwrap_or(0.5), sub(c, "y").unwrap_or(0.5)),
                        size: vec2(sub(sz, "width").unwrap_or(1.0), sub(sz, "height").unwrap_or(1.0)),
                        rotation,
                    };
                    match obj.get("gradientType").and_then(|t| t.as_str()).unwrap_or("linear") {
                        "linear" => out.push(Paint::Linear { stops, geo, exact }),
                        "angular" => out.push(Paint::Angular { stops, geo, exact }),
                        _ => out.push(Paint::Radial { stops, geo, exact }),
                    }
                }
                "image" => {
                    let url = obj.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
                    out.push(Paint::Image { url, opacity });
                }
                "mesh_gradient" => {
                    if let Some(c) = obj.get("colors").and_then(|c| c.as_array()).and_then(|a| a.first()).and_then(|c| self.color_of(c, theme)) {
                        out.push(Paint::Solid(c.gamma_multiply(opacity)));
                    }
                }
                _ => {
                    // Shader fills can't be drawn here: a soft neutral stands in.
                    out.push(Paint::Solid(Color32::from_rgba_unmultiplied(120, 120, 140, 90)));
                }
            }
        }
        out
    }

    fn stroke(&self, obj: &Map<String, Value>, theme: &HashMap<String, String>) -> Option<StrokeSpec> {
        let sv = obj.get("stroke")?;
        // Old form: {"fill": ..., "thickness": .., "align": ..}
        let (paint_v, width_v, align_s) = if let Some(so) = sv.as_object().filter(|o| o.contains_key("thickness") || (o.contains_key("fill") && !o.contains_key("type"))) {
            (so.get("fill").cloned(), so.get("thickness").cloned(), so.get("align").and_then(|a| a.as_str()).map(String::from))
        } else {
            (Some(sv.clone()), obj.get("strokeWidth").cloned(), obj.get("strokeAlignment").and_then(|a| a.as_str()).map(String::from))
        };
        // A stroke draws only with both a paint and a width, as in Pencil, which leaves out the
        // one a layer does not have: `{"align": "inside", "thickness": 1}` on a layer with no
        // stroke, and a colour with no `strokeWidth` on the last row of a list, whose divider
        // is 0 wide.
        let color = self.paints(Some(paint_v.as_ref()?), theme).first().map(|p| p.representative())?;
        let widths = match width_v.as_ref().map(|w| self.resolve(w, theme)) {
            Some(Value::Object(o)) => {
                let g = |k: &str| o.get(k).map(|v| self.resolve(v, theme)).and_then(|v| num(&v)).unwrap_or(0.0);
                [g("top"), g("right"), g("bottom"), g("left")]
            }
            Some(v) => {
                let w = num(&v).unwrap_or(1.0);
                [w; 4]
            }
            None => return None,
        };
        if widths.iter().all(|w| *w <= 0.0) {
            return None;
        }
        let align = match align_s.as_deref() {
            Some("inner") | Some("inside") => StrokeAlign::Inner,
            Some("outer") | Some("outside") => StrokeAlign::Outer,
            _ => StrokeAlign::Center,
        };
        let round = obj.get("strokeLinecap").and_then(|v| v.as_str()) == Some("round") || obj.get("strokeLinejoin").and_then(|v| v.as_str()) == Some("round");
        let cap = obj.get("strokeLinecap").and_then(|v| v.as_str()).map(String::from);
        let join = obj.get("strokeLinejoin").and_then(|v| v.as_str()).map(String::from);
        Some(StrokeSpec { color, widths, align, round, cap, join })
    }

    fn shadows(&self, obj: &Map<String, Value>, theme: &HashMap<String, String>) -> Vec<ShadowSpec> {
        let Some(ev) = obj.get("effect") else { return vec![] };
        let list: Vec<&Value> = match ev {
            Value::Array(a) => a.iter().collect(),
            o => vec![o],
        };
        let mut out = Vec::new();
        for e in list {
            let Some(o) = e.as_object() else { continue };
            if o.get("type").and_then(|t| t.as_str()) != Some("shadow") {
                continue;
            }
            if self.bool_of(o, "enabled", theme) == Some(false) {
                continue;
            }
            let offset = o
                .get("offset")
                .map(|off| {
                    let g = |k: &str| off.get(k).map(|v| self.resolve(v, theme)).and_then(|v| num(&v)).unwrap_or(0.0);
                    Vec2::new(g("x"), g("y"))
                })
                .unwrap_or(Vec2::ZERO);
            let color = o.get("color").and_then(|c| self.color_of(c, theme)).unwrap_or(Color32::from_black_alpha(64));
            out.push(ShadowSpec {
                inner: o.get("shadowType").and_then(|t| t.as_str()) == Some("inner"),
                offset,
                blur: self.num_of(o, "blur", theme).unwrap_or(4.0),
                spread: self.num_of(o, "spread", theme).unwrap_or(0.0),
                color,
            });
        }
        out
    }

    /// An instance (`type: "ref"`) expanded into a copy of its component: the instance's own
    /// properties on top (its id included), `reusable` removed, its `descendants` applied.
    /// Nested instances inside stay refs, carrying the overrides meant for them.
    pub fn expand_ref(&self, v: &Value) -> Option<Value> {
        let obj = v.as_object()?;
        let target = get_str(v, "ref")?;
        let mut base = self.reusable.get(target).map(|v| (*v).clone())?;
        if let Some(bo) = base.as_object_mut() {
            bo.remove("reusable");
            for (k, val) in obj {
                if matches!(k.as_str(), "type" | "ref" | "descendants") {
                    continue;
                }
                bo.insert(k.clone(), val.clone());
            }
        }
        if let Some(Value::Object(desc)) = obj.get("descendants") {
            // A document names the layers of a library it imports by the ids the library's
            // maker gave them.
            let library = target.split_once(':').and_then(|(alias, _)| self.imports.iter().find(|m| m.alias == alias));
            for (path, ov) in desc {
                let path = library.map(|l| l.path(path)).unwrap_or_else(|| path.clone());
                if get_str(&base, "type") == Some("ref") {
                    // The component is a variant, itself an instance of another: what this
                    // instance overrides goes on top of what the variant does.
                    override_in_instance(&mut base, &path, ov);
                } else {
                    apply_descendant(&mut base, &path, ov);
                }
            }
        }
        Some(base)
    }

    /// Build the render tree for a list of document nodes.
    pub fn build_list(&mut self, list: &[Value], theme: &HashMap<String, String>, instance_of: Option<&str>, depth: usize) -> Vec<RNode> {
        list.iter().filter_map(|n| self.build(n, theme, instance_of, depth)).collect()
    }

    pub fn build(&mut self, v: &Value, parent_theme: &HashMap<String, String>, instance_of: Option<&str>, depth: usize) -> Option<RNode> {
        if depth > 48 {
            return None;
        }
        let obj = v.as_object()?;
        let mut theme = parent_theme.clone();
        if let Some(Value::Object(t)) = obj.get("theme") {
            for (k, val) in t {
                if let Some(s) = val.as_str() {
                    theme.insert(k.clone(), s.to_string());
                }
            }
        }
        let t = node_type(v).to_string();
        let id = get_str(v, "id").unwrap_or("").to_string();

        if t == "ref" {
            if depth > 24 {
                return None;
            }
            let base = self.expand_ref(v)?;
            let sel = instance_of.map(String::from).unwrap_or_else(|| id.clone());
            let my_path = match &self.prefix {
                Some(p) => format!("{p}/{id}"),
                None => id.clone(),
            };
            let outer = self.prefix.replace(my_path.clone());
            let node = self.build(&base, &theme, Some(&sel), depth + 1);
            self.prefix = outer;
            let mut node = node?;
            node.doc_id = if instance_of.is_none() { Some(id.clone()) } else { None };
            node.path_id = my_path;
            node.component = get_str(v, "ref").map(String::from);
            node.component_name = node.component.as_ref().and_then(|c| self.reusable.get(c.as_str())).map(|c| crate::doc::display_name(c));
            node.select_id = sel;
            node.is_instance = true;
            node.type_name = "ref".into();
            return Some(node);
        }

        let kind = match t.as_str() {
            "frame" => Kind::Frame,
            "group" => Kind::Group,
            "rectangle" => Kind::Rect,
            "ellipse" => Kind::Ellipse,
            "polygon" => Kind::Polygon,
            "path" => Kind::Path,
            "line" => Kind::Line,
            "text" => Kind::Text,
            "note" | "sticky_note" => Kind::Note,
            "icon" | "icon_font" => Kind::Icon,
            _ => Kind::Placeholder,
        };

        let is_frame = kind == Kind::Frame;
        let default_dim = if is_frame || kind == Kind::Group { Dim::Fit(None) } else { Dim::Fixed(0.0) };
        let mut w = parse_dim(obj.get("width").map(|x| self.resolve(x, &theme)).as_ref(), default_dim);
        let mut h = parse_dim(obj.get("height").map(|x| self.resolve(x, &theme)).as_ref(), default_dim);

        let layout = if is_frame {
            match obj.get("layout").and_then(|l| l.as_str()) {
                Some("none") => None,
                Some("vertical") => Some(Axis::Vertical),
                _ => Some(Axis::Horizontal),
            }
        } else {
            None
        };

        let padding = match obj.get("padding").map(|p| self.resolve(p, &theme)) {
            Some(Value::Array(a)) => {
                let n: Vec<f32> = a.iter().map(|x| num(&self.resolve(x, &theme)).unwrap_or(0.0)).collect();
                match n.len() {
                    2 => [n[0], n[1], n[0], n[1]],
                    4 => [n[0], n[1], n[2], n[3]],
                    1 => [n[0]; 4],
                    _ => [0.0; 4],
                }
            }
            Some(v) => [num(&v).unwrap_or(0.0); 4],
            None => [0.0; 4],
        };

        let radius = match obj.get("cornerRadius").map(|p| self.resolve(p, &theme)) {
            Some(Value::Array(a)) => {
                let n: Vec<f32> = a.iter().map(|x| num(&self.resolve(x, &theme)).unwrap_or(0.0)).collect();
                if n.len() == 4 { [n[0], n[1], n[2], n[3]] } else { [n.first().copied().unwrap_or(0.0); 4] }
            }
            Some(v) => [num(&v).unwrap_or(0.0); 4],
            None => [0.0; 4],
        };

        let mut fills = self.paints(obj.get("fill"), &theme);
        let text = if kind == Kind::Text || kind == Kind::Note {
            // Text that starts with `$` but names no variable is just text: a price like "$250.00".
            let content = obj
                .get("content")
                .map(|c| match self.resolve(c, &theme) {
                    Value::Null => c.clone(),
                    v => v,
                })
                .and_then(|c| c.as_str().map(String::from))
                .unwrap_or_default();
            let growth = match obj.get("textGrowth").and_then(|g| g.as_str()) {
                Some("fixed-width") => Growth::FixedWidth,
                Some("fixed-width-height") => Growth::FixedWidthHeight,
                Some(_) => Growth::Auto,
                None => {
                    // Older files size text by width without saying how it grows.
                    if kind == Kind::Note {
                        Growth::FixedWidthHeight
                    } else if obj.contains_key("width") && !matches!(w, Dim::Fit(_)) {
                        Growth::FixedWidth
                    } else {
                        Growth::Auto
                    }
                }
            };
            let weight = obj
                .get("fontWeight")
                .map(|x| self.resolve(x, &theme))
                .and_then(|x| match &x {
                    Value::Number(n) => n.as_u64().map(|n| n as u32),
                    Value::String(s) => s.parse::<u32>().ok().or(match s.as_str() {
                        "bold" => Some(700),
                        "normal" | "regular" => Some(400),
                        _ => None,
                    }),
                    _ => None,
                })
                .unwrap_or(400);
            let align = match obj.get("textAlign").and_then(|a| a.as_str()) {
                Some("center") => TextAlign::Center,
                Some("right") => TextAlign::Right,
                _ => TextAlign::Left,
            };
            let valign = match obj.get("textAlignVertical").and_then(|a| a.as_str()) {
                Some("middle") => VAlign::Middle,
                Some("bottom") => VAlign::Bottom,
                _ => VAlign::Top,
            };
            Some(TextSpec {
                content,
                size: self.num_of(obj, "fontSize", &theme).unwrap_or(if kind == Kind::Note { 16.0 } else { 14.0 }),
                weight,
                italic: obj.get("fontStyle").and_then(|s| s.as_str()).map(|s| s.contains("italic")).unwrap_or(false),
                underline: self.bool_of(obj, "underline", &theme).unwrap_or(false),
                strike: self.bool_of(obj, "strikethrough", &theme).unwrap_or(false),
                align,
                valign,
                line_height: self.num_of(obj, "lineHeight", &theme),
                letter_spacing: self.num_of(obj, "letterSpacing", &theme).unwrap_or(0.0),
                growth,
                family: obj.get("fontFamily").map(|x| self.resolve(x, &theme)).and_then(|x| x.as_str().map(String::from)).unwrap_or_default(),
            })
        } else {
            None
        };
        if let Some(ts) = &text {
            match ts.growth {
                Growth::Auto => {
                    w = Dim::Fit(None);
                    h = Dim::Fit(None);
                }
                Growth::FixedWidth => {
                    h = Dim::Fit(None);
                }
                Growth::FixedWidthHeight => {}
            }
        }
        if kind == Kind::Note {
            let c = obj.get("color").and_then(|c| self.color_of(c, &theme)).unwrap_or(Color32::from_rgb(0xFE, 0xE4, 0x84));
            fills = vec![Paint::Solid(c)];
        }
        if kind == Kind::Text && fills.is_empty() {
            fills.push(Paint::Solid(Color32::BLACK));
        }

        let idx = self.counter;
        self.counter += 1;
        let select_id = instance_of.map(String::from).unwrap_or_else(|| id.clone());
        let children = match obj.get("children").and_then(|c| c.as_array()) {
            Some(c) if matches!(kind, Kind::Frame | Kind::Group) => self.build_list(c, &theme, instance_of, depth + 1),
            _ => vec![],
        };
        let enabled = self.bool_of(obj, "enabled", &theme).unwrap_or(true);
        let mut bindings = Vec::new();
        for k in ["fill", "stroke", "fontFamily"] {
            let v = match (k, obj.get(k)) {
                ("stroke", Some(s)) => s.get("fill").or(Some(s)),
                (_, v) => v,
            };
            let v = match v {
                Some(Value::Array(a)) if a.len() == 1 => a.first(),
                other => other,
            };
            // A solid paint written as an object names its colour under `color`.
            let v = match v {
                Some(Value::Object(o)) if o.get("enabled").and_then(|e| e.as_bool()) != Some(false) => o.get("color"),
                other => other,
            };
            if let Some(name) = v.and_then(|v| v.as_str()).and_then(|s| s.strip_prefix('$')) {
                bindings.push((k.to_string(), name.to_string()));
            }
        }
        number_bindings(obj, &mut bindings);
        let mut exact_colors = Vec::new();
        for k in ["fill", "stroke"] {
            if let Some(v) = obj.get(k) {
                self.collect_colors(v, &theme, &mut exact_colors, 0);
            }
        }
        Some(RNode {
            idx,
            exact_colors,
            select_id,
            path_id: match &self.prefix {
                Some(p) => format!("{p}/{id}"),
                None => id.clone(),
            },
            bindings,
            component: None,
            component_name: None,
            theme: match obj.get("theme") {
                Some(Value::Object(t)) => t.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect(),
                _ => Vec::new(),
            },
            doc_id: if instance_of.is_none() { Some(id) } else { None },
            type_name: t.clone(),
            kind,
            name: crate::doc::display_name(v),
            context: obj.get("context").and_then(|c| c.as_str()).map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
            interactions: crate::flow::of(obj),
            x: self.num_of(obj, "x", &theme).unwrap_or(0.0),
            y: self.num_of(obj, "y", &theme).unwrap_or(0.0),
            w,
            h,
            visible: enabled,
            opacity: self.num_of(obj, "opacity", &theme).unwrap_or(1.0).clamp(0.0, 1.0),
            rotation: self.num_of(obj, "rotation", &theme).unwrap_or(0.0),
            flip_x: self.bool_of(obj, "flipX", &theme).unwrap_or(false),
            flip_y: self.bool_of(obj, "flipY", &theme).unwrap_or(false),
            absolute: obj.get("layoutPosition").and_then(|p| p.as_str()) == Some("absolute"),
            clip: self.bool_of(obj, "clip", &theme).unwrap_or(false),
            fills,
            stroke: self.stroke(obj, &theme),
            radius,
            shadows: self.shadows(obj, &theme),
            layout,
            gap: self.num_of(obj, "gap", &theme).unwrap_or(0.0),
            padding,
            justify: match obj.get("justifyContent").and_then(|j| j.as_str()) {
                Some("center") => Justify::Center,
                Some("end") => Justify::End,
                Some("space_between") => Justify::SpaceBetween,
                Some("space_around") => Justify::SpaceAround,
                _ => Justify::Start,
            },
            align: match obj.get("alignItems").and_then(|j| j.as_str()) {
                Some("center") => Align::Center,
                Some("end") => Align::End,
                _ => Align::Start,
            },
            text,
            geometry: obj.get("geometry").and_then(|g| g.as_str()).map(String::from),
            icon: (kind == Kind::Icon).then(|| {
                let pick = |a: &str, b: &str| obj.get(a).or_else(|| obj.get(b)).map(|v| self.resolve(v, &theme));
                IconSpec {
                    family: pick("library", "iconFontFamily").and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| crate::icons::DEFAULT_FAMILY.into()),
                    name: pick("icon", "iconFontName").and_then(|v| v.as_str().map(String::from)).unwrap_or_default(),
                    weight: pick("weight", "iconFontWeight").and_then(|v| num(&v)).unwrap_or(crate::icons::DEFAULT_WEIGHT),
                }
            }),
            view_box: obj.get("viewBox").and_then(|v| v.as_array()).and_then(|a| {
                if a.len() == 4 {
                    Some([num(&a[0])?, num(&a[1])?, num(&a[2])?, num(&a[3])?])
                } else {
                    None
                }
            }),
            inner_radius: self.num_of(obj, "innerRadius", &theme).unwrap_or(0.0),
            start_angle: self.num_of(obj, "startAngle", &theme).unwrap_or(0.0),
            sweep_angle: self.num_of(obj, "sweepAngle", &theme).unwrap_or(360.0),
            polygon_count: self.num_of(obj, "polygonCount", &theme).unwrap_or(3.0).max(3.0) as usize,
            reusable: obj.get("reusable").and_then(|r| r.as_bool()).unwrap_or(false),
            is_instance: false,
            children,
            size: Vec2::ZERO,
            xf: crate::geom::Affine::IDENTITY,
            bounds: Rect::NOTHING,
        })
    }
}

/// The number properties of a node bound to variables, by the keys `RNode::bindings` lists.
fn number_bindings(obj: &Map<String, Value>, out: &mut Vec<(String, String)>) {
    fn var(v: Option<&Value>) -> Option<String> {
        v.and_then(|v| v.as_str()).and_then(|s| s.strip_prefix('$')).filter(|s| !s.is_empty()).map(String::from)
    }
    const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
    for k in ["gap", "opacity", "fontSize", "lineHeight", "letterSpacing"] {
        if let Some(n) = var(obj.get(k)) {
            out.push((k.to_string(), n));
        }
    }
    // padding: one value, [vertical, horizontal], or [top, right, bottom, left].
    match obj.get("padding") {
        Some(Value::Array(a)) => {
            let at: [usize; 4] = match a.len() {
                1 => [0, 0, 0, 0],
                2 => [0, 1, 0, 1],
                4 => [0, 1, 2, 3],
                _ => [usize::MAX; 4],
            };
            for (side, i) in SIDES.iter().zip(at) {
                if let Some(n) = var(a.get(i)) {
                    out.push((format!("padding.{side}"), n));
                }
            }
        }
        v => {
            if let Some(n) = var(v) {
                SIDES.iter().for_each(|side| out.push((format!("padding.{side}"), n.clone())));
            }
        }
    }
    match obj.get("cornerRadius") {
        Some(Value::Array(a)) if a.len() == 4 => {
            for (i, c) in a.iter().enumerate() {
                if let Some(n) = var(Some(c)) {
                    out.push((format!("cornerRadius.{i}"), n));
                }
            }
        }
        Some(Value::Array(a)) => {
            if let Some(n) = var(a.first()) {
                (0..4).for_each(|i| out.push((format!("cornerRadius.{i}"), n.clone())));
            }
        }
        v => {
            if let Some(n) = var(v) {
                (0..4).for_each(|i| out.push((format!("cornerRadius.{i}"), n.clone())));
            }
        }
    }
    // The stroke's width: `strokeWidth`, or the older `stroke.thickness`; one value or per side.
    let width = match obj.get("stroke").and_then(|s| s.as_object()).filter(|o| o.contains_key("thickness")) {
        Some(so) => so.get("thickness"),
        None => obj.get("strokeWidth"),
    };
    match width {
        Some(Value::Object(o)) => {
            for side in SIDES {
                if let Some(n) = var(o.get(side)) {
                    out.push((format!("strokeWidth.{side}"), n));
                }
            }
        }
        v => {
            if let Some(n) = var(v) {
                SIDES.iter().for_each(|side| out.push((format!("strokeWidth.{side}"), n.clone())));
            }
        }
    }
    // Shadows, counted as `shadows()` keeps them.
    let list: Vec<&Value> = match obj.get("effect") {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(o) => vec![o],
        None => vec![],
    };
    let mut k = 0;
    for e in list {
        let Some(o) = e.as_object() else { continue };
        if o.get("type").and_then(|t| t.as_str()) != Some("shadow") || o.get("enabled").and_then(|e| e.as_bool()) == Some(false) {
            continue;
        }
        let off = o.get("offset");
        for (part, v) in [("x", off.and_then(|f| f.get("x"))), ("y", off.and_then(|f| f.get("y"))), ("blur", o.get("blur")), ("spread", o.get("spread"))] {
            if let Some(n) = var(v) {
                out.push((format!("shadow.{k}.{part}"), n));
            }
        }
        k += 1;
    }
}

/// Apply one `descendants` override to an expanded component copy. The key is a path of ids:
/// the first names a layer anywhere inside the component, and each `/` steps into an instance
/// there (`glyph/key`: the layer `key` inside the instance `glyph`), where the rest of the path
/// is handed to that instance's own `descendants`, on top of what it already overrides.
/// Adds an override to the ones an instance already carries: over the same layer, the new
/// properties win, and a whole new layer (one with a `type`) takes the old one's place.
fn override_in_instance(instance: &mut Value, path: &str, ov: &Value) {
    let Some(t) = instance.as_object_mut() else { return };
    let desc = t.entry("descendants").or_insert_with(|| Value::Object(Map::new()));
    let Some(desc) = desc.as_object_mut() else { return };
    match (desc.get_mut(path), ov.as_object()) {
        (Some(Value::Object(old)), Some(new)) if !new.contains_key("type") => {
            for (k, v) in new {
                old.insert(k.clone(), v.clone());
            }
        }
        _ => {
            desc.insert(path.to_string(), ov.clone());
        }
    }
}

fn apply_descendant(base: &mut Value, path: &str, ov: &Value) {
    fn find<'v>(n: &'v mut Value, id: &str) -> Option<&'v mut Value> {
        let kids = n.get_mut("children")?.as_array_mut()?;
        if let Some(i) = kids.iter().position(|c| get_str(c, "id") == Some(id)) {
            return kids.get_mut(i);
        }
        kids.iter_mut().find_map(|c| find(c, id))
    }
    let (first, rest) = match path.split_once('/') {
        Some((a, b)) => (a, Some(b)),
        None => (path, None),
    };
    let Some(target) = find(base, first) else { return };
    if let Some(rest) = rest {
        if get_str(target, "type") != Some("ref") {
            // Not an instance: keep walking down by id.
            apply_descendant(target, rest, ov);
            return;
        }
        override_in_instance(target, rest, ov);
        return;
    }
    let Some(ov) = ov.as_object() else { return };
    if ov.contains_key("type") {
        let id = get_str(target, "id").map(String::from);
        let mut repl = Value::Object(ov.clone());
        if let (Some(id), Some(o)) = (id, repl.as_object_mut()) {
            o.entry("id").or_insert(Value::String(id));
        }
        *target = repl;
    } else if let Some(t) = target.as_object_mut() {
        for (k, v) in ov {
            t.insert(k.clone(), v.clone());
        }
    }
}

