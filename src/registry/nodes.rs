//! Rendered elements with Tailwind classes into Plume layers: frames with layout, text, icons.
//!
//! A browser lays a page out from CSS; a design frame states its layout outright. So each
//! element's classes are resolved here against where it stands (its own attributes, the groups
//! around it), and the result is written as the frame, text or icon that looks the same.

use super::eval::{El, Node};
use super::tailwind::{self, Display, Len, Line, Paint, Radius, Style, Theme};
use serde_json::{json, Map, Value as J};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

pub struct Converter<'t> {
    pub theme: &'t Theme,
    /// Classes every element starts from (the registry's base layer, e.g. `border-border`).
    pub base: Vec<String>,
    /// Theme colours used faded (`bg-primary/90`): each needs a variable of its own.
    pub faded: RefCell<BTreeSet<(String, u8)>>,
    /// Utilities met that this reader does not understand, with how often.
    pub unknown: RefCell<BTreeMap<String, usize>>,
}

/// The type settings text inherits from the elements around it.
#[derive(Clone)]
struct Type {
    color: Paint,
    size: f32,
    line: Line,
    weight: u16,
    family: &'static str,
    tracking_em: f32,
    align: &'static str,
    nowrap: bool,
    uppercase: bool,
}

/// What a child needs to know about the box it sits in.
#[derive(Clone, Copy)]
struct Parent {
    column: bool,
    /// Children span the cross axis unless they say otherwise (CSS's `align-items: stretch`).
    stretch: bool,
    /// The width is known from outside, so a child may ask to fill it.
    bounded: bool,
    outer_w: Option<f32>,
    outer_h: Option<f32>,
    inner_w: Option<f32>,
}

/// A rule an ancestor sets on the icons inside it (`[&_svg]:size-4`).
#[derive(Clone)]
struct IconRule {
    utility: String,
    /// Only for icons with no class starting with this (`size-`).
    unless: Option<String>,
}

enum Hit {
    Yes,
    No,
    Icons { unless: Option<String>, direct: bool },
    Placeholder,
}

const INLINE_TAGS: [&str; 16] = ["span", "a", "b", "i", "strong", "em", "small", "code", "kbd", "label", "button", "svg", "img", "input", "abbr", "sup"];

fn tokens(el: &El) -> impl Iterator<Item = &str> {
    el.class.split_whitespace()
}

/// `card-title` → `Card Title`.
pub fn title_case(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn name_of(el: &El) -> String {
    match (el.attr("data-slot"), el.comps.first()) {
        (Some(slot), _) if !slot.is_empty() => title_case(slot),
        (_, Some(c)) => c.export.clone(),
        _ => title_case(&el.tag),
    }
}

/// `data-[state=checked]`, `data-[disabled]` or `data-disabled` against an element.
fn data_matches(spec: &str, el: &El) -> bool {
    let inner = spec.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(spec);
    match inner.split_once('=') {
        Some((k, v)) => el.attr(&format!("data-{k}")) == Some(v.trim_matches(|c| c == '\'' || c == '"')),
        None => el.attr(&format!("data-{inner}")).map(|v| v != "false").unwrap_or(false),
    }
}

fn any_descendant(el: &El, test: &dyn Fn(&El) -> bool) -> bool {
    el.children.iter().any(|c| match c {
        Node::El(e) => test(e) || any_descendant(e, test),
        Node::Text(_) => false,
    })
}

fn group<'e>(ancestors: &[&'e El], name: Option<&str>) -> Option<&'e El> {
    let want = match name {
        Some(n) => format!("group/{n}"),
        None => "group".to_string(),
    };
    ancestors.iter().rev().find(|a| tokens(a).any(|t| t == want)).copied()
}

fn variant(v: &str, el: &El, ancestors: &[&El], pos: (usize, usize)) -> Hit {
    let yes = |b: bool| if b { Hit::Yes } else { Hit::No };
    match v {
        "sm" | "md" | "lg" | "xl" | "ltr" | "motion-safe" => return Hit::Yes,
        "placeholder" => return Hit::Placeholder,
        "disabled" => return yes(el.attr("disabled").is_some()),
        "first" => return yes(pos.0 == 0),
        "last" => return yes(pos.0 + 1 == pos.1),
        "only" => return yes(pos.1 == 1),
        "has-[>svg]" => return yes(el.children.iter().any(|c| matches!(c, Node::El(e) if e.icon.is_some()))),
        _ => {}
    }
    if let Some(rest) = v.strip_prefix("group-data-") {
        let (spec, name) = match rest.rsplit_once('/') {
            Some((s, n)) if !n.contains(']') => (s, Some(n)),
            _ => (rest, None),
        };
        return yes(group(ancestors, name).map(|g| data_matches(spec, g)).unwrap_or(false));
    }
    if let Some(rest) = v.strip_prefix("group-has-data-") {
        let (spec, name) = match rest.rsplit_once('/') {
            Some((s, n)) if !n.contains(']') => (s, Some(n)),
            _ => (rest, None),
        };
        return yes(group(ancestors, name).map(|g| any_descendant(g, &|d| data_matches(spec, d))).unwrap_or(false));
    }
    if let Some(spec) = v.strip_prefix("has-data-") {
        return yes(any_descendant(el, &|d| data_matches(spec, d)));
    }
    if let Some(spec) = v.strip_prefix("in-data-") {
        return yes(ancestors.iter().any(|a| data_matches(spec, a)));
    }
    if let Some(spec) = v.strip_prefix("not-data-") {
        return yes(!data_matches(spec, el));
    }
    if let Some(spec) = v.strip_prefix("data-") {
        return yes(data_matches(spec, el));
    }
    if let Some(spec) = v.strip_prefix("aria-") {
        let inner = spec.trim_matches(|c| c == '[' || c == ']');
        let (k, want) = inner.split_once('=').unwrap_or((inner, "true"));
        return yes(el.attr(&format!("aria-{k}")) == Some(want));
    }
    if let Some(inner) = v.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if let Some(class) = inner.strip_prefix('.') {
            return yes(tokens(el).any(|t| t == class));
        }
        for (prefix, direct) in [("&_svg", false), ("&>svg", true), ("&_svg", false)] {
            if let Some(rest) = inner.strip_prefix(prefix) {
                if rest.is_empty() {
                    return Hit::Icons { unless: None, direct };
                }
                // `:not([class*='size-'])`
                if let Some(q) = rest.strip_prefix(":not([class*=").and_then(|r| r.strip_suffix("])")) {
                    return Hit::Icons { unless: Some(q.trim_matches(|c| c == '\'' || c == '"').to_string()), direct };
                }
            }
        }
    }
    Hit::No
}

fn px(v: f32) -> J {
    if v.fract() == 0.0 {
        json!(v as i64)
    } else {
        json!((v as f64 * 100.0).round() / 100.0)
    }
}

impl<'t> Converter<'t> {
    pub fn new(theme: &'t Theme, base: Vec<String>) -> Self {
        Converter { theme, base, faded: RefCell::new(BTreeSet::new()), unknown: RefCell::new(BTreeMap::new()) }
    }

    fn root_type(&self) -> Type {
        let color = if self.theme.colors.iter().any(|c| c == "foreground") { Paint::Var("foreground".into(), None) } else { Paint::Hex("#0a0a0a".into()) };
        Type { color, size: 16.0, line: Line::Times(1.5), weight: 400, family: "sans", tracking_em: 0.0, align: "left", nowrap: false, uppercase: false }
    }

    /// An element's own style, with the icon rules and placeholder classes it sets.
    fn compute(&self, el: &El, ancestors: &[&El], pos: (usize, usize)) -> (Style, Vec<(IconRule, bool)>, Vec<String>) {
        let mut plain: Vec<(usize, &str)> = vec![];
        let (mut icons, mut placeholder) = (vec![], vec![]);
        for class in self.base.iter().map(|s| s.as_str()).chain(tokens(el)) {
            let (variants, utility) = tailwind::split_variants(class);
            let mut target = Hit::Yes;
            let mut ok = true;
            for v in &variants {
                match variant(v, el, ancestors, pos) {
                    Hit::Yes => {}
                    Hit::No => {
                        ok = false;
                        break;
                    }
                    other => target = other,
                }
            }
            if !ok {
                continue;
            }
            match target {
                Hit::Icons { unless, direct } => icons.push((IconRule { utility: utility.to_string(), unless }, direct)),
                Hit::Placeholder => placeholder.push(utility.to_string()),
                _ => plain.push((variants.len(), utility)),
            }
        }
        // A class with a condition beats one without, as in the stylesheet Tailwind writes.
        plain.sort_by_key(|(n, _)| *n);
        let mut st = Style::default();
        for (_, utility) in plain {
            if !tailwind::apply(&mut st, utility, self.theme) {
                *self.unknown.borrow_mut().entry(utility.to_string()).or_insert(0) += 1;
            }
        }
        (st, icons, placeholder)
    }

    fn paint(&self, p: &Paint, ty: &Type) -> Option<J> {
        match p {
            Paint::Var(name, None) => Some(json!(format!("$--{name}"))),
            Paint::Var(name, Some(alpha)) => {
                self.faded.borrow_mut().insert((name.clone(), *alpha));
                Some(json!(format!("$--{name}-a{alpha}")))
            }
            Paint::Hex(h) => Some(json!(h)),
            Paint::Transparent => None,
            Paint::Current => match &ty.color {
                Paint::Current => None,
                c => self.paint(c, ty),
            },
        }
    }

    fn inherit(&self, ty: &Type, st: &Style) -> Type {
        let mut t = ty.clone();
        if let Some(c) = &st.color {
            t.color = c.clone();
        }
        if let Some(s) = st.font_size {
            t.size = s;
        }
        if let Some(l) = st.line.or(st.line_from_size) {
            t.line = l;
        }
        t.weight = st.weight.unwrap_or(t.weight);
        t.family = st.family.unwrap_or(t.family);
        t.tracking_em = st.tracking_em.unwrap_or(t.tracking_em);
        t.align = st.align.unwrap_or(t.align);
        t.nowrap = st.nowrap.unwrap_or(t.nowrap);
        t.uppercase = st.uppercase.unwrap_or(t.uppercase);
        t
    }

    fn text(&self, content: &str, name: &str, ty: &Type, wrap: bool) -> J {
        let content = if ty.uppercase { content.to_uppercase() } else { content.to_string() };
        let mut n = Map::new();
        n.insert("type".into(), json!("text"));
        n.insert("name".into(), json!(name));
        n.insert("content".into(), json!(content));
        if let Some(fill) = self.paint(&ty.color, ty) {
            n.insert("fill".into(), fill);
        }
        n.insert("fontFamily".into(), json!(format!("$--font-{}", ty.family)));
        n.insert("fontSize".into(), px(ty.size));
        n.insert("fontWeight".into(), json!(ty.weight.to_string()));
        let times = match ty.line {
            Line::Times(m) => m,
            Line::Px(p) => p / ty.size,
        };
        n.insert("lineHeight".into(), json!((times as f64 * 10000.0).round() / 10000.0));
        if ty.tracking_em != 0.0 {
            n.insert("letterSpacing".into(), px(ty.tracking_em * ty.size));
        }
        // Text that hugs its content has nothing to align within: its box places it instead.
        if ty.align != "left" && wrap {
            n.insert("textAlign".into(), json!(ty.align));
        }
        if wrap {
            n.insert("textGrowth".into(), json!("fixed-width"));
            n.insert("width".into(), json!("fill_container"));
        }
        J::Object(n)
    }

    fn icon(&self, el: &El, st: &Style, ty: &Type, rules: &[IconRule]) -> J {
        // Rules from the elements around the icon, then the icon's own classes on top.
        let mut ruled = Style::default();
        for r in rules {
            let skip = r.unless.as_ref().map(|prefix| tokens(el).any(|t| t.starts_with(prefix.as_str()))).unwrap_or(false);
            if !skip {
                tailwind::apply(&mut ruled, &r.utility, self.theme);
            }
        }
        let side = |own: Len, from_rule: Len| match (own, from_rule) {
            (Len::Px(p), _) | (_, Len::Px(p)) => p,
            _ => 24.0,
        };
        let ty = self.inherit(&self.inherit(ty, &ruled), st);
        let mut n = Map::new();
        n.insert("type".into(), json!("icon"));
        n.insert("name".into(), json!(title_case(el.icon.as_deref().unwrap_or("icon"))));
        n.insert("icon".into(), json!(el.icon));
        n.insert("library".into(), json!("lucide"));
        n.insert("width".into(), px(side(st.w, ruled.w)));
        n.insert("height".into(), px(side(st.h, ruled.h)));
        if let Some(fill) = self.paint(&ty.color, &ty) {
            n.insert("fill".into(), fill);
        }
        if let Some(o) = st.opacity.or(ruled.opacity) {
            n.insert("opacity".into(), px(o));
        }
        J::Object(n)
    }

    /// Converts a rendered tree. `ancestors` are the elements around it (outermost first), which
    /// its classes may refer to; `width` is the room it had there, when that is known.
    pub fn convert(&self, el: &El, ancestors: &[&El], width: Option<f32>) -> Option<J> {
        let mut ty = self.root_type();
        for (i, a) in ancestors.iter().enumerate() {
            let (st, ..) = self.compute(a, &ancestors[..i], (0, 1));
            ty = self.inherit(&ty, &st);
        }
        let parent = Parent { column: true, stretch: true, bounded: width.is_some(), outer_w: width, outer_h: None, inner_w: width };
        let mut stack: Vec<&El> = ancestors.to_vec();
        self.node(el, &mut stack, &ty, &[], &[], parent, (0, 1))
    }

    #[allow(clippy::too_many_arguments)]
    fn node<'e>(&self, el: &'e El, ancestors: &mut Vec<&'e El>, ty: &Type, deep: &[IconRule], direct: &[IconRule], parent: Parent, pos: (usize, usize)) -> Option<J> {
        let (mut st, icon_rules, placeholder) = self.compute(el, ancestors, pos);
        if st.display == Display::Hidden {
            return None;
        }
        if el.icon.is_some() {
            let rules: Vec<IconRule> = deep.iter().chain(direct).cloned().collect();
            return Some(self.mark(el, &st, self.icon(el, &st, ty, &rules), None));
        }
        let ty = self.inherit(ty, &st);
        let is_field = matches!(el.tag.as_str(), "input" | "textarea");
        let display = match st.display {
            Display::Unset if INLINE_TAGS.contains(&el.tag.as_str()) => Display::Inline,
            Display::Unset => Display::Block,
            d => d,
        };
        let block_level = matches!(display, Display::Block | Display::Flex | Display::Grid);

        // Width and height, as CSS would settle them.
        if st.aspect_square {
            match (st.w, st.h) {
                (Len::Px(_), Len::Auto) => st.h = st.w,
                (Len::Auto, Len::Px(_)) => st.w = st.h,
                _ => {}
            }
        }
        #[derive(PartialEq, Clone, Copy)]
        enum Size {
            Px(f32),
            Fill,
            Hug,
        }
        let wants_fill = match st.w {
            Len::Full => true,
            Len::Auto => (block_level || is_field) && parent.column && parent.stretch || st.grow && !parent.column,
            _ => false,
        };
        let w = match (st.w, st.max_w) {
            (Len::Px(p), _) => Size::Px(p),
            (_, Some(max)) if wants_fill && parent.inner_w.map(|pw| pw > max).unwrap_or(true) => Size::Px(max),
            _ if wants_fill && parent.bounded => Size::Fill,
            _ => match st.min_w {
                Some(min) if !wants_fill => Size::Px(min),
                _ => Size::Hug,
            },
        };
        let outer_w = match w {
            Size::Px(p) => Some(p),
            Size::Fill => parent.inner_w,
            Size::Hug => None,
        };
        let h = match st.h {
            Len::Px(p) => Size::Px(p),
            Len::Full if parent.outer_h.is_some() => Size::Fill,
            _ => match st.min_h {
                Some(min) => Size::Px(min),
                None if st.grow && parent.column && parent.outer_h.is_some() => Size::Fill,
                None => Size::Hug,
            },
        };
        let outer_h = match h {
            Size::Px(p) => Some(p),
            _ => None,
        };

        // Layout direction.
        let has_block_child = el.children.iter().any(|c| matches!(c, Node::El(e) if !INLINE_TAGS.contains(&e.tag.as_str()) && e.icon.is_none()));
        let cols = st.grid_cols.filter(|n| *n > 1 && display == Display::Grid);
        let column = match display {
            Display::Flex | Display::InlineFlex => st.column.unwrap_or(false),
            Display::Grid => st.column.unwrap_or(true),
            _ => el.tag != "tr" && has_block_child,
        };
        let stretch = match display {
            Display::Flex | Display::InlineFlex | Display::Grid => st.items.map(|i| i == "stretch").unwrap_or(true),
            _ => true,
        };
        let pad = [st.pad[0] + st.border[0], st.pad[1] + st.border[1], st.pad[2] + st.border[2], st.pad[3] + st.border[3]];
        let me = Parent {
            // A grid cell's content spans its cell.
            column: column || cols.is_some(),
            stretch: stretch || cols.is_some(),
            bounded: outer_w.is_some() || (w == Size::Fill && parent.bounded),
            outer_w,
            outer_h,
            inner_w: outer_w.map(|ow| (ow - pad[1] - pad[3]).max(0.0)).map(|iw| match cols {
                Some(n) => (iw - st.gap_x.or(st.gap).unwrap_or(0.0) * (n as f32 - 1.0)) / n as f32,
                None => iw,
            }),
        };

        // Children.
        let deep_below: Vec<IconRule> = deep.iter().cloned().chain(icon_rules.iter().filter(|(_, d)| !d).map(|(r, _)| r.clone())).collect();
        let direct_below: Vec<IconRule> = icon_rules.iter().filter(|(_, d)| *d).map(|(r, _)| r.clone()).collect();
        let count = el.children.iter().filter(|c| matches!(c, Node::El(_))).count();
        let mut kids: Vec<J> = vec![];
        let mut index = 0;
        let only_text = el.children.iter().all(|c| matches!(c, Node::Text(_))) && !el.children.is_empty();
        ancestors.push(el);
        for c in &el.children {
            match c {
                Node::Text(t) => {
                    let t = if only_text { t.trim() } else { t.as_str() };
                    if !t.trim().is_empty() {
                        // In a row that centres or ends its content the text is an item like any
                        // other: it hugs, and the row places it.
                        let placed = matches!(display, Display::Flex) && !me.column && matches!(st.justify, Some("center" | "end"));
                        let wrap = !ty.nowrap && me.bounded && (me.column || only_text) && !matches!(display, Display::InlineFlex) && !placed;
                        kids.push(self.text(t, "Text", &ty, wrap));
                    }
                }
                Node::El(e) => {
                    if let Some(k) = self.node(e, ancestors, &ty, &deep_below, &direct_below, me, (index, count)) {
                        kids.push(k);
                    }
                    index += 1;
                }
            }
        }
        ancestors.pop();
        if is_field {
            let value = el.attr("value").or(el.attr("defaultValue")).filter(|v| !v.is_empty());
            let shown = match (value, el.attr("placeholder")) {
                (Some(v), _) if el.attr("type") == Some("password") => Some(("•".repeat(v.chars().count().min(12)), ty.clone())),
                (Some(v), _) => Some((v.to_string(), ty.clone())),
                (None, Some(p)) if !p.is_empty() => {
                    let mut pst = Style::default();
                    placeholder.iter().for_each(|u| {
                        tailwind::apply(&mut pst, u, self.theme);
                    });
                    Some((p.to_string(), self.inherit(&ty, &pst)))
                }
                _ => None,
            };
            if let Some((content, text_type)) = shown {
                kids.push(self.text(&content, "Value", &text_type, false));
            }
        }

        let boxed = st.bg.is_some() || st.border.iter().any(|b| *b > 0.0) || st.pad.iter().any(|p| *p > 0.0) || st.radius.iter().any(|r| r.is_some()) || st.shadows.is_some() || st.ring.is_some() || st.clip || st.opacity.is_some() || st.absolute || matches!(w, Size::Px(_)) || matches!(h, Size::Px(_)) || is_field;
        // Text and nothing else, in an element that draws no box: just the text.
        if only_text && !boxed && kids.len() == 1 && !matches!(display, Display::Flex | Display::InlineFlex | Display::Grid) {
            let mut t = kids.remove(0);
            t["name"] = json!(name_of(el));
            if w == Size::Hug {
                if let Some(o) = t.as_object_mut() {
                    o.remove("textGrowth");
                    o.remove("width");
                }
            }
            return Some(self.mark(el, &st, t, wants_fill.then_some(parent.inner_w).flatten()));
        }

        let mut n = Map::new();
        n.insert("type".into(), json!("frame"));
        n.insert("name".into(), json!(name_of(el)));
        match w {
            Size::Px(p) => drop(n.insert("width".into(), px(p))),
            Size::Fill => drop(n.insert("width".into(), json!("fill_container"))),
            Size::Hug => {}
        }
        match h {
            Size::Px(p) => drop(n.insert("height".into(), px(p))),
            Size::Fill => drop(n.insert("height".into(), json!("fill_container"))),
            Size::Hug => {}
        }
        // Out of the flow only when there is a box to place it in. A floating panel whose
        // parent's size is unknown (a fixed sidebar, a sheet) stays in the flow, where it shows.
        let small = matches!((w, h), (Size::Px(_), Size::Px(_)));
        if st.absolute && (small || (parent.outer_w.is_some() && parent.outer_h.is_some())) {
            n.insert("layoutPosition".into(), json!("absolute"));
            let x = match (st.inset[3], st.inset[1], parent.outer_w, outer_w) {
                (Some(left), ..) => left,
                (None, Some(right), Some(pw), Some(ow)) => pw - ow - right,
                _ => 0.0,
            };
            let y = match (st.inset[0], st.inset[2], parent.outer_h, outer_h) {
                (Some(top), ..) => top,
                (None, Some(bottom), Some(ph), Some(oh)) => ph - oh - bottom,
                _ => 0.0,
            };
            n.insert("x".into(), px(x));
            n.insert("y".into(), px(y));
        }
        n.insert("layout".into(), json!(if column { "vertical" } else { "horizontal" }));
        let gap = if column { st.gap_y.or(st.gap) } else { st.gap_x.or(st.gap) };
        if let Some(g) = gap.filter(|g| *g != 0.0) {
            n.insert("gap".into(), px(g));
        }
        if pad.iter().any(|p| *p != 0.0) {
            let v = if pad.iter().all(|p| *p == pad[0]) {
                px(pad[0])
            } else if pad[0] == pad[2] && pad[1] == pad[3] {
                json!([px(pad[0]), px(pad[1])])
            } else {
                json!([px(pad[0]), px(pad[1]), px(pad[2]), px(pad[3])])
            };
            n.insert("padding".into(), v);
        }
        let items = match st.items {
            Some("stretch") | None if is_field || (matches!(display, Display::Inline) && matches!(h, Size::Px(_))) => Some("center"),
            Some("stretch") => None,
            i => i,
        };
        if let Some(i) = items {
            n.insert("alignItems".into(), json!(i));
        }
        // `ml-auto` on the last child of a row sends it to the far end.
        let pushed = !column && cols.is_none() && kids.len() > 1 && kids.last().map(|k| k["_push"] == true).unwrap_or(false);
        // `text-center` / `text-right` on a box of hugging text: the box places the text.
        let by_text = (only_text && ty.align != "left").then_some(if ty.align == "center" { "center" } else { "end" });
        if let Some(j) = st.justify.or(pushed.then_some("space_between")).or(by_text.filter(|_| !column)) {
            n.insert("justifyContent".into(), json!(j));
        }
        if let Some(fill) = st.bg.as_ref().and_then(|p| self.paint(p, &ty)) {
            n.insert("fill".into(), fill);
        }
        if st.border.iter().any(|b| *b > 0.0) {
            let color = st.border_color.clone().unwrap_or(Paint::Current);
            if let Some(stroke) = self.paint(&color, &ty) {
                n.insert("stroke".into(), stroke);
                let b = st.border;
                let width = if b.iter().all(|x| *x == b[0]) { px(b[0]) } else { json!({ "top": px(b[0]), "right": px(b[1]), "bottom": px(b[2]), "left": px(b[3]) }) };
                n.insert("strokeWidth".into(), width);
                n.insert("strokeAlignment".into(), json!("inner"));
            }
        }
        if st.radius.iter().any(|r| r.is_some()) {
            let one = |r: &Option<Radius>| match r {
                Some(Radius::Px(p)) => px(*p),
                Some(Radius::Step(name)) => json!(format!("$--radius-{name}")),
                None => json!(0),
            };
            let v = if st.radius.iter().all(|r| *r == st.radius[0]) { one(&st.radius[0]) } else { J::Array(st.radius.iter().map(one).collect()) };
            n.insert("cornerRadius".into(), v);
        }
        let mut effects: Vec<J> = vec![];
        for s in st.shadows.iter().flatten() {
            if let Some(color) = self.paint(&s.color, &ty) {
                effects.push(json!({ "type": "shadow", "shadowType": "outer", "offset": { "x": px(s.x), "y": px(s.y) }, "blur": px(s.blur), "spread": px(s.spread), "color": color }));
            }
        }
        if let Some(width) = st.ring.filter(|r| *r > 0.0) {
            if let Some(color) = self.paint(st.ring_color.as_ref().unwrap_or(&Paint::Current), &ty) {
                effects.push(json!({ "type": "shadow", "shadowType": "outer", "offset": { "x": 0, "y": 0 }, "blur": 0, "spread": px(width), "color": color }));
            }
        }
        match effects.len() {
            0 => {}
            1 => drop(n.insert("effect".into(), effects.remove(0))),
            _ => drop(n.insert("effect".into(), J::Array(effects))),
        }
        if let Some(o) = st.opacity {
            n.insert("opacity".into(), px(o));
        }
        if st.clip {
            n.insert("clip".into(), json!(true));
        }
        if let Some(cols) = cols {
            let col_gap = st.gap_x.or(st.gap).unwrap_or(0.0);
            let row_gap = st.gap_y.or(st.gap).unwrap_or(0.0);
            let cell_frame = |name: &str, vertical: bool, gap: f32, fill: bool, children: Vec<J>| {
                let mut r = Map::new();
                r.insert("type".into(), json!("frame"));
                r.insert("name".into(), json!(name));
                if fill {
                    r.insert("width".into(), json!("fill_container"));
                }
                r.insert("layout".into(), json!(if vertical { "vertical" } else { "horizontal" }));
                if gap != 0.0 {
                    r.insert("gap".into(), px(gap));
                }
                r.insert("children".into(), J::Array(children));
                J::Object(r)
            };
            let placed = kids.iter().any(|k| k["_col"].as_u64().map(|c| c > 1).unwrap_or(false));
            if placed {
                // Cells placed in a column by name (`col-start-2`): one stack per column, the
                // first taking the room the others leave.
                let mut stacks: Vec<Vec<J>> = vec![vec![]; cols];
                for k in kids.drain(..) {
                    let at = k["_col"].as_u64().map(|c| c as usize).unwrap_or(1).clamp(1, cols) - 1;
                    stacks[at].push(k);
                }
                kids = stacks.into_iter().enumerate().filter(|(_, s)| !s.is_empty()).map(|(i, s)| cell_frame("Column", true, row_gap, i == 0 && me.bounded, s)).collect();
                n.insert("layout".into(), json!("horizontal"));
                n.remove("gap");
                if col_gap != 0.0 {
                    n.insert("gap".into(), px(col_gap));
                }
            } else {
                // Cells in reading order: rows of equal cells.
                kids = kids.chunks(cols).map(|row| cell_frame("Row", false, col_gap, me.bounded, row.to_vec())).collect();
                n.insert("layout".into(), json!("vertical"));
                n.remove("gap");
                if row_gap != 0.0 {
                    n.insert("gap".into(), px(row_gap));
                }
            }
        }
        if el.tag == "table" {
            if tokens(el).any(|t| t == "caption-bottom") {
                kids.sort_by_key(|k| k["_tag"] == "caption");
            }
            if me.bounded {
                table_columns(&mut kids);
            }
        }
        if !kids.is_empty() {
            n.insert("children".into(), J::Array(kids));
        }
        Some(self.mark(el, &st, J::Object(n), wants_fill.then_some(parent.inner_w).flatten()))
    }

    /// Leaves private notes on a layer for whoever reads it next, all under `_` keys that never
    /// reach the document: the registry components that made it (`_comp`, innermost first) with
    /// the room it filled (`_room`), and where its classes place it in its parent (`_col`,
    /// `_push`).
    fn mark(&self, el: &El, st: &Style, mut node: J, room: Option<f32>) -> J {
        let Some(o) = node.as_object_mut() else { return node };
        if !el.comps.is_empty() {
            let uses: Vec<J> = el.comps.iter().map(|c| json!({ "item": c.item, "export": c.export, "axes": c.axes.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>() })).collect();
            o.insert("_comp".into(), J::Array(uses));
            if let Some(r) = room {
                o.insert("_room".into(), px(r));
            }
        }
        if let Some(c) = st.col_start {
            o.insert("_col".into(), json!(c));
        }
        if matches!(el.tag.as_str(), "tr" | "td" | "th" | "caption") {
            o.insert("_tag".into(), json!(el.tag));
            if el.attr("colSpan").map(|c| c != "1").unwrap_or(false) {
                o.insert("_span".into(), json!(true));
            }
        }
        if st.push_end {
            o.insert("_push".into(), json!(true));
        }
        node
    }
}

/// Gives a table's cells the widths of their columns: a column one cell sizes in pixels has
/// that width in every row, and the others share what is left, so cells line up down the table
/// as a browser's table layout makes them.
fn table_columns(sections: &mut [J]) {
    fn rows<'n>(n: &'n mut J, out: &mut Vec<&'n mut J>) {
        if n["_tag"] == "tr" {
            out.push(n);
        } else if let Some(J::Array(kids)) = n.get_mut("children") {
            kids.iter_mut().for_each(|k| rows(k, out));
        }
    }
    let mut all = vec![];
    sections.iter_mut().for_each(|s| rows(s, &mut all));
    let mut fixed: Vec<Option<J>> = vec![];
    for r in all.iter() {
        let cells = r["children"].as_array().map(|c| c.as_slice()).unwrap_or(&[]);
        if cells.iter().any(|c| c["_span"] == true) {
            continue;
        }
        for (i, c) in cells.iter().enumerate() {
            if fixed.len() <= i {
                fixed.push(None);
            }
            if c["width"].is_number() {
                fixed[i] = Some(c["width"].clone());
            }
        }
    }
    for r in all {
        let spans = r["children"].as_array().map(|c| c.iter().any(|c| c["_span"] == true)).unwrap_or(false);
        for (i, c) in r["children"].as_array_mut().into_iter().flatten().enumerate() {
            c["width"] = match fixed.get(i).cloned().flatten() {
                Some(w) if !spans => w,
                // The last cell of a row with a spanning cell keeps the width of the last column.
                _ if spans && c["_span"] != true => fixed.last().cloned().flatten().unwrap_or(json!("fill_container")),
                _ => json!("fill_container"),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(tag: &str, class: &str, children: Vec<Node>) -> El {
        El { tag: tag.into(), class: class.into(), children, ..Default::default() }
    }

    fn convert(e: &El) -> J {
        let theme = Theme::new(["primary", "primary-foreground", "foreground", "border", "muted", "muted-foreground", "input"].iter().map(|s| s.to_string()).collect(), true);
        let c = Converter::new(&theme, vec!["border-border".into()]);
        c.convert(e, &[], None).unwrap()
    }

    #[test]
    fn a_button_becomes_a_frame_with_layout_and_its_label() {
        let mut icon = el("svg", "", vec![]);
        icon.icon = Some("arrow-up".into());
        let b = el(
            "button",
            "inline-flex items-center justify-center gap-2 rounded-md text-sm font-medium bg-primary text-primary-foreground hover:bg-primary/90 h-9 px-4 py-2 [&_svg:not([class*='size-'])]:size-4",
            vec![Node::El(icon), Node::Text("Save".into())],
        );
        let n = convert(&b);
        assert_eq!(n["type"], "frame");
        assert_eq!(n["layout"], "horizontal");
        assert_eq!(n["height"], 36);
        assert_eq!(n["padding"], json!([8, 16]));
        assert_eq!(n["gap"], 8);
        assert_eq!(n["fill"], "$--primary");
        assert_eq!(n["cornerRadius"], "$--radius-md");
        assert_eq!(n["alignItems"], "center");
        assert_eq!(n["children"][0]["type"], "icon");
        assert_eq!(n["children"][0]["width"], 16);
        assert_eq!(n["children"][0]["fill"], "$--primary-foreground");
        let label = &n["children"][1];
        assert_eq!((label["content"].as_str(), label["fontSize"].as_i64(), label["fontWeight"].as_str()), (Some("Save"), Some(14), Some("500")));
        assert_eq!(label["lineHeight"], json!(1.4286));
    }

    #[test]
    fn classes_follow_the_state_of_the_element_and_of_its_group() {
        let mut thumb = el("div", "block rounded-full bg-background group-data-[size=default]/switch:size-4", vec![]);
        thumb.attrs.push(("data-state".into(), "checked".into()));
        let mut root = el("div", "group/switch inline-flex border border-transparent data-[size=default]:h-[1.15rem] data-[size=default]:w-8 data-[state=checked]:bg-primary data-[state=unchecked]:bg-input", vec![Node::El(thumb)]);
        root.attrs.push(("data-size".into(), "default".into()));
        root.attrs.push(("data-state".into(), "checked".into()));
        let n = convert(&root);
        assert_eq!(n["fill"], "$--primary");
        assert_eq!(n["width"], 32);
        assert_eq!(n["height"], json!(18.4));
        assert!(n.get("stroke").is_none(), "a transparent border draws nothing");
        assert_eq!(n["padding"], 1, "but still takes its room");
        assert_eq!(n["children"][0]["width"], 16);
    }

    #[test]
    fn text_alone_in_a_plain_element_is_just_text() {
        let n = convert(&el("div", "text-sm text-muted-foreground", vec![Node::Text("Make changes here.".into())]));
        assert_eq!(n["type"], "text");
        assert_eq!(n["fill"], "$--muted-foreground");
        assert_eq!(n["name"], "Div");
    }

    #[test]
    fn a_field_shows_its_placeholder_in_the_placeholder_colour() {
        let mut input = el("input", "h-9 w-full rounded-md border border-input px-3 py-1 text-base md:text-sm placeholder:text-muted-foreground", vec![]);
        input.attrs.push(("placeholder".into(), "Email".into()));
        let theme = Theme::new(["foreground", "border", "muted-foreground", "input"].iter().map(|s| s.to_string()).collect(), true);
        let c = Converter::new(&theme, vec![]);
        let n = c.convert(&input, &[], Some(320.0)).unwrap();
        assert_eq!(n["width"], "fill_container");
        assert_eq!(n["stroke"], "$--input");
        assert_eq!(n["padding"], json!([5, 13]));
        assert_eq!(n["children"][0]["content"], "Email");
        assert_eq!(n["children"][0]["fill"], "$--muted-foreground");
        assert_eq!(n["children"][0]["fontSize"], 14);
    }
}
