//! Sizes and positions for the render tree: absolute placement plus flex rows/columns
//! with gap, padding, justify, align, fit_content and fill_container.

use crate::geom::Affine;
use crate::model::{Align, Axis, Dim, Growth, Justify, Kind, RNode, TextSpec};
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use std::collections::HashMap;

pub type TextMeasure<'a> = dyn FnMut(&TextSpec, Option<f32>) -> Vec2 + 'a;

pub struct Layouter<'a> {
    measure_text: &'a mut TextMeasure<'a>,
    cache: HashMap<(usize, Option<u32>, Option<u32>), Vec2>,
}

fn in_flow(n: &RNode) -> bool {
    n.visible && !n.absolute
}

impl<'a> Layouter<'a> {
    pub fn new(measure_text: &'a mut TextMeasure<'a>) -> Self {
        Layouter { measure_text, cache: HashMap::new() }
    }

    pub fn layout_roots(&mut self, roots: &mut [RNode]) {
        for n in roots.iter_mut() {
            let size = self.natural(n, None, None);
            let pos = pos2(n.x, n.y);
            self.arrange(n, &Affine::IDENTITY, pos, size);
        }
    }

    /// The size a node takes on its own (no stretching), optionally with a width/height already decided.
    pub fn natural(&mut self, n: &RNode, known_w: Option<f32>, known_h: Option<f32>) -> Vec2 {
        let key = (n.idx, known_w.map(f32::to_bits), known_h.map(f32::to_bits));
        if let Some(v) = self.cache.get(&key) {
            return *v;
        }
        let fixed_w = known_w.or(match n.w {
            Dim::Fixed(v) => Some(v),
            _ => None,
        });
        let fixed_h = known_h.or(match n.h {
            Dim::Fixed(v) => Some(v),
            _ => None,
        });
        let result = if let (Some(w), Some(h)) = (fixed_w, fixed_h) {
            vec2(w, h)
        } else {
            let content = self.content_size(n, fixed_w, fixed_h);
            let pick = |d: Dim, fixed: Option<f32>, c: Option<f32>| -> f32 {
                if let Some(f) = fixed {
                    return f;
                }
                match d {
                    Dim::Fixed(v) => v,
                    Dim::Fit(fb) => c.or(fb).unwrap_or(0.0),
                    Dim::Fill(fb) => fb.or(c).unwrap_or(0.0),
                }
            };
            vec2(pick(n.w, fixed_w, content.map(|c| c.x)), pick(n.h, fixed_h, content.map(|c| c.y)))
        };
        let result = vec2(result.x.max(0.0), result.y.max(0.0));
        self.cache.insert(key, result);
        result
    }

    /// Size of the node's content, or None when it has none (falls back to the sizing fallback).
    fn content_size(&mut self, n: &RNode, w: Option<f32>, h: Option<f32>) -> Option<Vec2> {
        match n.kind {
            Kind::Text => {
                let t = n.text.as_ref()?;
                let wrap = match t.growth {
                    Growth::Auto => None,
                    _ => w,
                };
                let m = (self.measure_text)(t, wrap);
                Some(vec2(if t.growth == Growth::Auto { m.x } else { w.unwrap_or(m.x) }, m.y))
            }
            Kind::Frame | Kind::Group => {
                let flow: Vec<&RNode> = n.children.iter().filter(|c| c.visible).collect();
                if flow.is_empty() {
                    return None;
                }
                match n.layout {
                    Some(axis) => Some(self.flex_content(n, axis, w, h)),
                    None => {
                        let mut max = vec2(0.0, 0.0);
                        for c in &n.children {
                            if !c.visible {
                                continue;
                            }
                            let s = self.natural(c, None, None);
                            max.x = max.x.max(c.x + s.x);
                            max.y = max.y.max(c.y + s.y);
                        }
                        Some(max)
                    }
                }
            }
            _ => None,
        }
    }

    fn flex_content(&mut self, n: &RNode, axis: Axis, w: Option<f32>, h: Option<f32>) -> Vec2 {
        let [pt, pr, pb, pl] = n.padding;
        let inner_w = w.map(|w| (w - pl - pr).max(0.0));
        let inner_h = h.map(|h| (h - pt - pb).max(0.0));
        let sizes = self.flow_sizes(n, axis, inner_w, inner_h);
        let count = sizes.len();
        let gaps = if count > 1 { n.gap * (count - 1) as f32 } else { 0.0 };
        match axis {
            Axis::Horizontal => {
                let main: f32 = sizes.iter().map(|s| s.x).sum::<f32>() + gaps;
                let cross = sizes.iter().map(|s| s.y).fold(0.0, f32::max);
                vec2(main + pl + pr, cross + pt + pb)
            }
            Axis::Vertical => {
                let main: f32 = sizes.iter().map(|s| s.y).sum::<f32>() + gaps;
                let cross = sizes.iter().map(|s| s.x).fold(0.0, f32::max);
                vec2(cross + pl + pr, main + pt + pb)
            }
        }
    }

    /// Sizes of the in-flow children of a flex container whose inner size may be known.
    fn flow_sizes(&mut self, n: &RNode, axis: Axis, inner_w: Option<f32>, inner_h: Option<f32>) -> Vec<Vec2> {
        let flow: Vec<&RNode> = n.children.iter().filter(|c| in_flow(c)).collect();
        let count = flow.len();
        let gaps = if count > 1 { n.gap * (count - 1) as f32 } else { 0.0 };
        let inner_main = match axis {
            Axis::Horizontal => inner_w,
            Axis::Vertical => inner_h,
        };
        let main_of = |c: &RNode| match axis {
            Axis::Horizontal => c.w,
            Axis::Vertical => c.h,
        };
        // Main sizes first.
        let mut mains: Vec<Option<f32>> = Vec::with_capacity(count);
        let mut used = 0.0;
        let mut fills = 0;
        for c in &flow {
            let is_fill = matches!(main_of(c), Dim::Fill(_)) && inner_main.is_some();
            if is_fill {
                fills += 1;
                mains.push(None);
            } else {
                let s = match axis {
                    Axis::Horizontal => {
                        let cross_known = if matches!(c.h, Dim::Fill(_)) { inner_h } else { None };
                        self.natural(c, None, cross_known).x
                    }
                    Axis::Vertical => {
                        let cw = if matches!(c.w, Dim::Fill(_)) { inner_w } else { None };
                        let cw = cw.or_else(|| Some(self.natural(c, None, None).x));
                        self.natural(c, cw, None).y
                    }
                };
                used += s;
                mains.push(Some(s));
            }
        }
        let share = if fills > 0 { ((inner_main.unwrap_or(0.0) - used - gaps) / fills as f32).max(0.0) } else { 0.0 };
        let mut out = Vec::with_capacity(count);
        for (c, m) in flow.iter().zip(mains) {
            let main = m.unwrap_or(share);
            let size = match axis {
                Axis::Horizontal => {
                    let cross = if matches!(c.h, Dim::Fill(_)) && inner_h.is_some() {
                        inner_h.unwrap()
                    } else {
                        self.natural(c, Some(main), None).y
                    };
                    vec2(main, cross)
                }
                Axis::Vertical => {
                    let cross = if matches!(c.w, Dim::Fill(_)) && inner_w.is_some() {
                        inner_w.unwrap()
                    } else {
                        self.natural(c, None, None).x
                    };
                    vec2(cross, main)
                }
            };
            out.push(size);
        }
        out
    }

    /// Place a node at `pos` (in its parent's local box) with `size`, then its children.
    pub fn arrange(&mut self, n: &mut RNode, parent_xf: &Affine, pos: Pos2, size: Vec2) {
        let mut local = Affine::translate(pos.x, pos.y);
        if n.rotation != 0.0 {
            local = local.mul(&Affine::rotate_ccw_deg(n.rotation));
        }
        if n.flip_x || n.flip_y {
            let f = Affine::translate(size.x / 2.0, size.y / 2.0)
                .mul(&Affine::scale(if n.flip_x { -1.0 } else { 1.0 }, if n.flip_y { -1.0 } else { 1.0 }))
                .mul(&Affine::translate(-size.x / 2.0, -size.y / 2.0));
            local = local.mul(&f);
        }
        n.xf = parent_xf.mul(&local);
        n.size = size;

        // Plan child boxes.
        let mut plans: Vec<(Pos2, Vec2)> = vec![(Pos2::ZERO, Vec2::ZERO); n.children.len()];
        if let Some(axis) = n.layout {
            let [pt, pr, pb, pl] = n.padding;
            let inner = Rect::from_min_max(pos2(pl, pt), pos2((size.x - pr).max(pl), (size.y - pb).max(pt)));
            let sizes = self.flow_sizes(n, axis, Some(inner.width()), Some(inner.height()));
            let count = sizes.len();
            let main_total: f32 = sizes.iter().map(|s| if axis == Axis::Horizontal { s.x } else { s.y }).sum::<f32>()
                + if count > 1 { n.gap * (count - 1) as f32 } else { 0.0 };
            let inner_main = if axis == Axis::Horizontal { inner.width() } else { inner.height() };
            let free = (inner_main - main_total).max(0.0);
            let (mut cursor, extra_gap) = match n.justify {
                Justify::Start => (0.0, 0.0),
                Justify::Center => (free / 2.0, 0.0),
                Justify::End => (free, 0.0),
                Justify::SpaceBetween => {
                    if count > 1 { (0.0, free / (count - 1) as f32) } else { (0.0, 0.0) }
                }
                Justify::SpaceAround => {
                    if count > 0 {
                        let g = free / count as f32;
                        (g / 2.0, g)
                    } else {
                        (0.0, 0.0)
                    }
                }
            };
            let mut si = 0;
            for (i, c) in n.children.iter().enumerate() {
                if !in_flow(c) {
                    continue;
                }
                let s = sizes[si];
                si += 1;
                let (main_s, cross_s, inner_cross) = match axis {
                    Axis::Horizontal => (s.x, s.y, inner.height()),
                    Axis::Vertical => (s.y, s.x, inner.width()),
                };
                let cross_off = match n.align {
                    Align::Start => 0.0,
                    Align::Center => (inner_cross - cross_s) / 2.0,
                    Align::End => inner_cross - cross_s,
                };
                let p = match axis {
                    Axis::Horizontal => pos2(inner.min.x + cursor, inner.min.y + cross_off),
                    Axis::Vertical => pos2(inner.min.x + cross_off, inner.min.y + cursor),
                };
                plans[i] = (p, s);
                cursor += main_s + n.gap + extra_gap;
            }
        }
        for (i, c) in n.children.iter().enumerate() {
            if n.layout.is_some() && in_flow(c) {
                continue;
            }
            let fw = match c.w {
                Dim::Fill(None) if n.layout.is_some() => Some(size.x),
                _ => None,
            };
            let fh = match c.h {
                Dim::Fill(None) if n.layout.is_some() => Some(size.y),
                _ => None,
            };
            let s = self.natural(c, fw, fh);
            plans[i] = (pos2(c.x, c.y), s);
        }
        let xf = n.xf;
        for (c, (p, s)) in n.children.iter_mut().zip(plans) {
            self.arrange(c, &xf, p, s);
        }

        n.bounds = subtree_bounds(n);
    }
}

/// A laid-out node's world bounds: its own box (with its stroke) plus its children's bounds
/// that overflow it, unless it clips them. Children must already have theirs.
pub fn subtree_bounds(n: &RNode) -> Rect {
    let mut b = n.xf.bounds_of(n.size.x, n.size.y);
    if let Some(st) = &n.stroke {
        let w = st.widths.iter().cloned().fold(0.0, f32::max) * n.xf.scale_factor();
        b = b.expand(w);
    }
    if !n.clip {
        for c in &n.children {
            if c.visible && c.bounds.is_finite() {
                b = b.union(c.bounds);
            }
        }
    }
    b
}
