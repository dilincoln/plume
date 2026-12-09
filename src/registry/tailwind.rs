//! Tailwind utility classes read as style: what `h-9 px-4 rounded-md bg-primary` means for a box.
//!
//! This is the part of Tailwind a static picture needs (box, layout, paint, type). Classes about
//! behaviour or motion are recognised and ignored; an unknown class changes nothing.

use super::color;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Len {
    /// Not set by any class.
    #[default]
    Auto,
    Px(f32),
    /// `w-full`: as wide as the parent allows.
    Full,
    /// `w-fit`: as wide as the content.
    Fit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// A theme colour (`bg-primary`), optionally faded (`bg-primary/90`).
    Var(String, Option<u8>),
    Hex(String),
    Transparent,
    /// `currentColor`: the text colour.
    Current,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Radius {
    Px(f32),
    /// One of the theme's radius steps (`rounded-md` → `md`).
    Step(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Display {
    /// Not set: the element's own default applies.
    #[default]
    Unset,
    Block,
    Inline,
    Flex,
    InlineFlex,
    Grid,
    Hidden,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Line {
    /// A multiple of the font size.
    Times(f32),
    Px(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Paint,
}

#[derive(Clone, Debug, Default)]
pub struct Style {
    pub display: Display,
    pub column: Option<bool>,
    pub grid_cols: Option<usize>,
    pub gap: Option<f32>,
    pub gap_x: Option<f32>,
    pub gap_y: Option<f32>,
    /// Top, right, bottom, left.
    pub pad: [f32; 4],
    pub w: Len,
    pub h: Len,
    pub max_w: Option<f32>,
    pub min_w: Option<f32>,
    pub min_h: Option<f32>,
    pub aspect_square: bool,
    pub items: Option<&'static str>,
    pub justify: Option<&'static str>,
    pub grow: bool,
    pub bg: Option<Paint>,
    pub border: [f32; 4],
    pub border_color: Option<Paint>,
    /// Top-left, top-right, bottom-right, bottom-left.
    pub radius: [Option<Radius>; 4],
    pub shadows: Option<Vec<Shadow>>,
    pub ring: Option<f32>,
    pub ring_color: Option<Paint>,
    pub opacity: Option<f32>,
    pub clip: bool,
    /// The grid column a cell is placed in (`col-start-2`).
    pub col_start: Option<usize>,
    /// `ml-auto`: pushed to the far end of its row.
    pub push_end: bool,
    pub absolute: bool,
    /// Top, right, bottom, left offsets of an absolute box.
    pub inset: [Option<f32>; 4],
    // Type, inherited by what is inside.
    pub color: Option<Paint>,
    pub font_size: Option<f32>,
    pub line_from_size: Option<Line>,
    pub line: Option<Line>,
    pub weight: Option<u16>,
    pub family: Option<&'static str>,
    pub tracking_em: Option<f32>,
    pub align: Option<&'static str>,
    pub nowrap: Option<bool>,
    pub uppercase: Option<bool>,
}

/// What the registry's theme defines, which decides how colour and radius names read.
#[derive(Default)]
pub struct Theme {
    /// Colour variables by name (`primary`, `muted-foreground`).
    pub colors: Vec<String>,
    /// Whether the theme derives its radius steps from one `radius` variable.
    pub radius_steps: bool,
    palette: HashMap<&'static str, String>,
}

impl Theme {
    pub fn new(colors: Vec<String>, radius_steps: bool) -> Self {
        let mut palette = HashMap::new();
        for l in include_str!("tailwind-palette.txt").lines() {
            if let Some((name, value)) = l.split_once(' ').filter(|_| !l.starts_with('#')) {
                if let Some(c) = color::parse(value) {
                    palette.insert(name, color::hex(c));
                }
            }
        }
        Theme { colors, radius_steps, palette }
    }

    /// A colour name with an optional `/alpha`: `primary/90`, `red-500`, `[#fff]`, `white/10`.
    pub fn paint(&self, value: &str) -> Option<Paint> {
        let (name, alpha) = match value.rsplit_once('/') {
            Some((n, a)) => {
                let a = a.trim_matches(|c| c == '[' || c == ']');
                let pct = a.parse::<f32>().ok().map(|v| if a.contains('.') && v <= 1.0 { v * 100.0 } else { v })?;
                (n, Some(pct.clamp(0.0, 100.0).round() as u8))
            }
            None => (value, None),
        };
        let fade = |hex: String| match (alpha, color::parse(&hex)) {
            (Some(a), Some(c)) => color::hex([c[0], c[1], c[2], c[3] * a as f32 / 100.0]),
            _ => hex,
        };
        match name {
            "transparent" => return Some(Paint::Transparent),
            "current" | "inherit" => return Some(Paint::Current),
            _ => {}
        }
        if self.colors.iter().any(|c| c == name) {
            return Some(Paint::Var(name.to_string(), alpha.filter(|a| *a < 100)));
        }
        if let Some(hex) = self.palette.get(name) {
            return Some(Paint::Hex(fade(hex.clone())));
        }
        let inner = name.strip_prefix('[').and_then(|n| n.strip_suffix(']'))?;
        color::parse(&inner.replace('_', " ")).map(|c| Paint::Hex(fade(color::hex(c))))
    }
}

/// A length written in brackets: `[3px]`, `[1.15rem]`, `[180px]`.
fn arbitrary_px(v: &str) -> Option<f32> {
    let inner = v.strip_prefix('[')?.strip_suffix(']')?;
    if let Some(px) = inner.strip_suffix("px") {
        return px.parse().ok();
    }
    if let Some(rem) = inner.strip_suffix("rem").or_else(|| inner.strip_suffix("em")) {
        return rem.parse::<f32>().ok().map(|r| r * 16.0);
    }
    inner.parse().ok()
}

/// A step of the spacing scale (`4` → 16px), `px`, or a bracketed length.
fn space(v: &str) -> Option<f32> {
    match v {
        "px" => Some(1.0),
        _ => v.parse::<f32>().ok().map(|n| n * 4.0).or_else(|| arbitrary_px(v)),
    }
}

const CONTAINERS: [(&str, f32); 13] =
    [("3xs", 256.0), ("2xs", 288.0), ("xs", 320.0), ("sm", 384.0), ("md", 448.0), ("lg", 512.0), ("xl", 576.0), ("2xl", 672.0), ("3xl", 768.0), ("4xl", 896.0), ("5xl", 1024.0), ("6xl", 1152.0), ("7xl", 1280.0)];

fn size(v: &str) -> Option<Len> {
    match v {
        "full" | "screen" | "dvw" | "dvh" | "svh" => return Some(Len::Full),
        "fit" | "min" | "max" => return Some(Len::Fit),
        "auto" => return Some(Len::Auto),
        _ => {}
    }
    if let Some((_, px)) = CONTAINERS.iter().find(|(n, _)| *n == v) {
        return Some(Len::Px(*px));
    }
    if let Some(px) = space(v) {
        return Some(Len::Px(px));
    }
    // `calc(100% - 1px)` and fractions: as wide as there is room, near enough.
    (v.contains("100%") || v.contains('/')).then_some(Len::Full)
}

const TEXT_SIZES: [(&str, f32, f32); 13] = [
    ("xs", 12.0, 16.0),
    ("sm", 14.0, 20.0),
    ("base", 16.0, 24.0),
    ("lg", 18.0, 28.0),
    ("xl", 20.0, 28.0),
    ("2xl", 24.0, 32.0),
    ("3xl", 30.0, 36.0),
    ("4xl", 36.0, 40.0),
    ("5xl", 48.0, 48.0),
    ("6xl", 60.0, 60.0),
    ("7xl", 72.0, 72.0),
    ("8xl", 96.0, 96.0),
    ("9xl", 128.0, 128.0),
];

const WEIGHTS: [(&str, u16); 9] = [("thin", 100), ("extralight", 200), ("light", 300), ("normal", 400), ("medium", 500), ("semibold", 600), ("bold", 700), ("extrabold", 800), ("black", 900)];

fn radius(v: &str, theme: &Theme) -> Option<Radius> {
    let steps: [(&'static str, f32); 8] = [("xs", 2.0), ("sm", 4.0), ("md", 6.0), ("lg", 8.0), ("xl", 12.0), ("2xl", 16.0), ("3xl", 24.0), ("4xl", 32.0)];
    match v {
        "" => Some(Radius::Px(4.0)),
        "none" => Some(Radius::Px(0.0)),
        "full" => Some(Radius::Px(9999.0)),
        _ => match steps.iter().find(|(n, _)| *n == v) {
            Some((name, _)) if theme.radius_steps && *name != "xs" => Some(Radius::Step(name)),
            Some((_, px)) => Some(Radius::Px(*px)),
            None => arbitrary_px(v).map(Radius::Px),
        },
    }
}

fn shadow(v: &str) -> Option<Vec<Shadow>> {
    let black = |a: &str| Paint::Hex(format!("#000000{a}"));
    let s = |y: f32, blur: f32, spread: f32, a: &str| Shadow { x: 0.0, y, blur, spread, color: black(a) };
    Some(match v {
        "none" => vec![],
        "2xs" => vec![s(1.0, 0.0, 0.0, "0d")],
        "xs" => vec![s(1.0, 2.0, 0.0, "0d")],
        "" | "sm" => vec![s(1.0, 3.0, 0.0, "1a"), s(1.0, 2.0, -1.0, "1a")],
        "md" => vec![s(4.0, 6.0, -1.0, "1a"), s(2.0, 4.0, -2.0, "1a")],
        "lg" => vec![s(10.0, 15.0, -3.0, "1a"), s(4.0, 6.0, -4.0, "1a")],
        "xl" => vec![s(20.0, 25.0, -5.0, "1a"), s(8.0, 10.0, -6.0, "1a")],
        "2xl" => vec![s(25.0, 50.0, -12.0, "40")],
        _ => return None,
    })
}

/// Classes that are about behaviour, motion or things a still picture has no use for.
fn ignored(class: &str) -> bool {
    const EXACT: &[&str] =
        &["group", "peer", "relative", "static", "sticky", "isolate", "antialiased", "shrink", "italic", "not-italic", "underline", "no-underline", "line-through", "tabular-nums", "resize-none", "appearance-none", "list-none", "break-words", "text-balance", "text-pretty", "text-wrap", "border-solid"];
    const PREFIXES: &[&str] = &[
        "group/", "peer/", "@container", "transition", "duration-", "ease-", "delay-", "animate-", "cursor-", "pointer-events-", "select-", "outline", "z-", "shrink-", "basis-", "origin-", "translate-", "-translate-", "scale-", "rotate-", "-rotate-", "will-change-", "touch-", "scroll-", "snap-", "backdrop-", "underline-offset-", "decoration-",
        "object-", "order-", "col-span-", "col-end-", "col-auto", "row-", "auto-rows-", "grid-rows-",
    ];
    EXACT.contains(&class) || PREFIXES.iter().any(|p| class.starts_with(p))
}

/// Applies one utility (no variants) to `style`. False when the class is not understood.
pub fn apply(st: &mut Style, class: &str, theme: &Theme) -> bool {
    let class = class.trim_matches('!');
    let (negative, class) = match class.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, class),
    };
    let sign = if negative { -1.0 } else { 1.0 };
    match class {
        "flex" => st.display = Display::Flex,
        "inline-flex" => st.display = Display::InlineFlex,
        "grid" | "inline-grid" => st.display = Display::Grid,
        "block" | "table" | "flow-root" | "list-item" => st.display = Display::Block,
        "inline" | "inline-block" | "contents" => st.display = Display::Inline,
        "hidden" | "sr-only" | "invisible" | "collapse" => st.display = Display::Hidden,
        "flex-row" | "flex-row-reverse" | "grid-flow-col" => st.column = Some(false),
        "flex-col" | "flex-col-reverse" => st.column = Some(true),
        "flex-1" | "flex-auto" | "grow" | "flex-grow" => st.grow = true,
        "flex-none" | "grow-0" | "flex-wrap" | "flex-nowrap" | "flex-initial" => {}
        "items-start" | "items-baseline" => st.items = Some("start"),
        "items-center" => st.items = Some("center"),
        "items-end" => st.items = Some("end"),
        "items-stretch" => st.items = Some("stretch"),
        "justify-start" | "justify-normal" => st.justify = Some("start"),
        "justify-center" => st.justify = Some("center"),
        "justify-end" => st.justify = Some("end"),
        "justify-between" => st.justify = Some("space_between"),
        "justify-around" | "justify-evenly" => st.justify = Some("space_around"),
        "place-items-center" | "place-content-center" => {
            st.items = Some("center");
            st.justify = Some("center");
        }
        // Nothing scrolls on a canvas: what would scroll is cut at the box.
        "overflow-hidden" | "overflow-clip" | "overflow-x-hidden" | "overflow-y-hidden" | "overflow-auto" | "overflow-scroll" | "overflow-x-auto" | "overflow-y-auto" | "overflow-x-scroll" | "overflow-y-scroll" => st.clip = true,
        "truncate" => {
            st.clip = true;
            st.nowrap = Some(true);
        }
        "whitespace-nowrap" => st.nowrap = Some(true),
        "whitespace-normal" => st.nowrap = Some(false),
        "uppercase" => st.uppercase = Some(true),
        "normal-case" => st.uppercase = Some(false),
        "absolute" | "fixed" => st.absolute = true,
        "aspect-square" => st.aspect_square = true,
        "ml-auto" | "ms-auto" => st.push_end = true,
        "border" => st.border = [1.0; 4],
        "rounded" => st.radius = [radius("", theme); 4],
        "shadow" => st.shadows = shadow(""),
        "ring" => st.ring = Some(1.0),
        "text-left" | "text-start" => st.align = Some("left"),
        "text-center" => st.align = Some("center"),
        "text-right" | "text-end" => st.align = Some("right"),
        "text-justify" => st.align = Some("left"),
        "font-sans" => st.family = Some("sans"),
        "font-serif" => st.family = Some("serif"),
        "font-mono" => st.family = Some("mono"),
        _ if ignored(class) => {}
        _ => return apply_valued(st, class, sign, theme),
    }
    true
}

fn apply_valued(st: &mut Style, class: &str, sign: f32, theme: &Theme) -> bool {
    let Some((head, v)) = class.split_once('-') else { return false };
    // Longer prefixes first: `gap-x-2`, `max-w-sm`, `border-t-2`, `rounded-tl-md`.
    let (head, v) = match (head, v.split_once('-')) {
        ("gap" | "space" | "inset" | "border" | "rounded" | "overflow", Some((axis, rest))) if matches!(axis, "x" | "y" | "t" | "r" | "b" | "l" | "s" | "e" | "tl" | "tr" | "br" | "bl") => (&class[..head.len() + 1 + axis.len()], rest),
        ("gap" | "space" | "inset" | "border" | "rounded", None) if matches!(v, "x" | "y" | "t" | "r" | "b" | "l" | "s" | "e" | "tl" | "tr" | "br" | "bl") => (class, ""),
        ("max" | "min", Some((dim, rest))) if matches!(dim, "w" | "h") => (&class[..head.len() + 2], rest),
        ("grid", Some(("cols", rest))) => ("grid-cols", rest),
        ("col", Some(("start", rest))) => ("col-start", rest),
        _ => (head, v),
    };
    match head {
        "w" => return size(v).map(|l| st.w = l).is_some(),
        "h" => return size(v).map(|l| st.h = l).is_some(),
        "size" => {
            return size(v)
                .map(|l| {
                    st.w = l;
                    st.h = l;
                })
                .is_some()
        }
        "max-w" => {
            if let Some(Len::Px(px)) = size(v) {
                st.max_w = Some(px);
            }
        }
        "min-w" => {
            if let Some(Len::Px(px)) = size(v) {
                st.min_w = Some(px);
            }
        }
        "min-h" => {
            if let Some(Len::Px(px)) = size(v) {
                st.min_h = Some(px);
            }
        }
        "max-h" | "overflow" | "overflow-x" | "overflow-y" => {}
        "p" | "px" | "py" | "pt" | "pr" | "pb" | "pl" | "ps" | "pe" => {
            let Some(px) = space(v) else { return false };
            let sides: &[usize] = match head {
                "p" => &[0, 1, 2, 3],
                "px" => &[1, 3],
                "py" => &[0, 2],
                "pt" => &[0],
                "pr" | "pe" => &[1],
                "pb" => &[2],
                _ => &[3],
            };
            sides.iter().for_each(|i| st.pad[*i] = px);
        }
        // Margins have no counterpart in a layout frame: spacing comes from gaps and padding.
        "m" | "mx" | "my" | "mt" | "mr" | "mb" | "ml" | "ms" | "me" => {}
        "gap" => return space(v).map(|px| st.gap = Some(px)).is_some(),
        "gap-x" | "space-x" => return space(v).map(|px| st.gap_x = Some(px * sign)).is_some(),
        "gap-y" | "space-y" => return space(v).map(|px| st.gap_y = Some(px * sign)).is_some(),
        "col-start" => {
            st.col_start = v.parse().ok();
            return st.col_start.is_some();
        }
        "grid-cols" => {
            let n = v.parse::<usize>().ok().or_else(|| v.strip_prefix('[').map(|inner| inner.trim_end_matches(']').split('_').count()));
            st.grid_cols = n;
            return n.is_some();
        }
        "inset" | "inset-x" | "inset-y" | "top" | "right" | "bottom" | "left" | "start" | "end" => {
            let Some(px) = space(v).map(|p| p * sign) else { return v == "auto" || v == "full" || v.contains('/') };
            let sides: &[usize] = match head {
                "inset" => &[0, 1, 2, 3],
                "inset-x" => &[1, 3],
                "inset-y" => &[0, 2],
                "top" => &[0],
                "right" | "end" => &[1],
                "bottom" => &[2],
                _ => &[3],
            };
            sides.iter().for_each(|i| st.inset[*i] = Some(px));
        }
        "bg" => match theme.paint(v) {
            Some(p) => st.bg = Some(p),
            // Gradients, images and blend modes are not read yet.
            None => return v.starts_with("linear") || v.starts_with("gradient") || v.starts_with("clip") || v == "none",
        },
        "text" => {
            if let Some((_, px, line)) = TEXT_SIZES.iter().find(|(n, ..)| *n == v) {
                st.font_size = Some(*px);
                st.line_from_size = Some(Line::Px(*line));
            } else if let Some(px) = arbitrary_px(v) {
                st.font_size = Some(px);
            } else if let Some(p) = theme.paint(v) {
                st.color = Some(p);
            } else {
                return false;
            }
        }
        "font" => match WEIGHTS.iter().find(|(n, _)| *n == v) {
            Some((_, w)) => st.weight = Some(*w),
            None => return false,
        },
        "leading" => {
            st.line = Some(match v {
                "none" => Line::Times(1.0),
                "tight" => Line::Times(1.25),
                "snug" => Line::Times(1.375),
                "normal" => Line::Times(1.5),
                "relaxed" => Line::Times(1.625),
                "loose" => Line::Times(2.0),
                _ => match space(v) {
                    Some(px) => Line::Px(px),
                    None => return false,
                },
            })
        }
        "tracking" => {
            st.tracking_em = Some(match v {
                "tighter" => -0.05,
                "tight" => -0.025,
                "normal" => 0.0,
                "wide" => 0.025,
                "wider" => 0.05,
                "widest" => 0.1,
                _ => return false,
            })
        }
        "border" | "border-x" | "border-y" | "border-t" | "border-r" | "border-b" | "border-l" | "border-s" | "border-e" => {
            let sides: &[usize] = match head {
                "border" => &[0, 1, 2, 3],
                "border-x" => &[1, 3],
                "border-y" => &[0, 2],
                "border-t" => &[0],
                "border-r" | "border-e" => &[1],
                "border-b" => &[2],
                _ => &[3],
            };
            let width = if v.is_empty() { Some(1.0) } else { v.parse::<f32>().ok().or_else(|| arbitrary_px(v)) };
            match width {
                Some(px) => sides.iter().for_each(|i| st.border[*i] = px),
                None => match theme.paint(v) {
                    Some(p) => st.border_color = Some(p),
                    None => return matches!(v, "none" | "dashed" | "dotted" | "collapse" | "separate"),
                },
            }
        }
        "rounded" | "rounded-t" | "rounded-r" | "rounded-b" | "rounded-l" | "rounded-s" | "rounded-e" | "rounded-tl" | "rounded-tr" | "rounded-br" | "rounded-bl" => {
            let Some(r) = radius(v, theme) else { return false };
            let corners: &[usize] = match head {
                "rounded" => &[0, 1, 2, 3],
                "rounded-t" => &[0, 1],
                "rounded-r" | "rounded-e" => &[1, 2],
                "rounded-b" => &[2, 3],
                "rounded-l" | "rounded-s" => &[0, 3],
                "rounded-tl" => &[0],
                "rounded-tr" => &[1],
                "rounded-br" => &[2],
                _ => &[3],
            };
            corners.iter().for_each(|i| st.radius[*i] = Some(r));
        }
        "shadow" => match shadow(v) {
            Some(s) => st.shadows = Some(s),
            None => return theme.paint(v).is_some() || v.starts_with('['),
        },
        "ring" => match v.parse::<f32>().ok().or_else(|| arbitrary_px(v)) {
            Some(px) => st.ring = Some(px),
            None => match theme.paint(v) {
                Some(p) => st.ring_color = Some(p),
                None => return v.starts_with("offset") || v == "inset",
            },
        },
        "opacity" => return v.parse::<f32>().ok().map(|p| st.opacity = Some(p / 100.0)).is_some(),
        "fill" | "stroke" => return theme.paint(v).is_some() || v == "none",
        "aspect" | "line" | "whitespace" | "break" | "align" | "self" | "justify" | "place" | "content" | "float" | "clear" | "box" | "table" | "caption" | "accent" | "caret" | "mix" | "filter" | "blur" | "grayscale" | "invert" | "saturate" | "brightness" | "contrast" | "drop" | "from" | "via" | "to" | "divide" | "list" | "indent" | "hyphens" | "field" | "perspective" | "mask" => {}
        _ => return false,
    }
    true
}

/// A class split into its variants and its utility: `dark:hover:bg-input/50` →
/// (`["dark", "hover"]`, `bg-input/50`). Colons inside brackets do not split.
pub fn split_variants(class: &str) -> (Vec<&str>, &str) {
    let mut parts = vec![];
    let (mut depth, mut from) = (0i32, 0usize);
    for (i, c) in class.char_indices() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            ':' if depth == 0 => {
                parts.push(&class[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    (parts, &class[from..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(classes: &str) -> Style {
        let theme = Theme::new(vec!["primary".into(), "border".into(), "input".into()], true);
        let mut st = Style::default();
        for c in classes.split_whitespace() {
            assert!(apply(&mut st, c, &theme), "{c} is understood");
        }
        st
    }

    #[test]
    fn box_utilities_read_as_pixels() {
        let st = styled("inline-flex h-9 px-4 py-2 gap-1.5 rounded-md border border-input bg-primary/90 w-[180px] p-[3px] pt-px");
        assert_eq!(st.display, Display::InlineFlex);
        assert_eq!(st.h, Len::Px(36.0));
        assert_eq!(st.w, Len::Px(180.0));
        assert_eq!(st.pad, [1.0, 3.0, 3.0, 3.0]);
        assert_eq!(st.gap, Some(6.0));
        assert_eq!(st.radius[0], Some(Radius::Step("md")));
        assert_eq!(st.border, [1.0; 4]);
        assert_eq!(st.border_color, Some(Paint::Var("input".into(), None)));
        assert_eq!(st.bg, Some(Paint::Var("primary".into(), Some(90))));
    }

    #[test]
    fn type_utilities_set_size_colour_and_weight() {
        let st = styled("text-sm font-medium text-red-500 leading-none tracking-tight text-white/50 -space-x-2 size-full border-b-2 rounded-t-lg");
        assert_eq!(st.font_size, Some(14.0));
        assert_eq!(st.line, Some(Line::Times(1.0)));
        assert_eq!(st.weight, Some(500));
        assert_eq!(st.color, Some(Paint::Hex("#ffffff80".into())));
        assert_eq!(st.gap_x, Some(-8.0));
        assert_eq!((st.w, st.h), (Len::Full, Len::Full));
        assert_eq!(st.border, [0.0, 0.0, 2.0, 0.0]);
        assert_eq!(st.radius, [Some(Radius::Step("lg")), Some(Radius::Step("lg")), None, None]);
    }

    #[test]
    fn variants_split_outside_brackets() {
        assert_eq!(split_variants("dark:hover:bg-input/50"), (vec!["dark", "hover"], "bg-input/50"));
        assert_eq!(split_variants("[&_svg:not([class*='size-'])]:size-4"), (vec!["[&_svg:not([class*='size-'])]"], "size-4"));
        assert_eq!(split_variants("group-data-[size=sm]/avatar:text-xs"), (vec!["group-data-[size=sm]/avatar"], "text-xs"));
        assert_eq!(split_variants("flex"), (vec![], "flex"));
    }
}
