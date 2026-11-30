//! Small 2D affine transform plus an SVG path parser that flattens curves to polylines.

use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};

/// Affine transform `[a c tx; b d ty]` mapping (x, y) -> (a*x + c*y + tx, b*x + d*y + ty).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub tx: f32,
    pub ty: f32,
}

impl Default for Affine {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, tx: 0.0, ty: 0.0 };

    pub fn translate(x: f32, y: f32) -> Self {
        Affine { tx: x, ty: y, ..Self::IDENTITY }
    }

    pub fn scale(sx: f32, sy: f32) -> Self {
        Affine { a: sx, d: sy, ..Self::IDENTITY }
    }

    /// Rotation by `deg` degrees counter-clockwise as seen on screen (y axis points down).
    pub fn rotate_ccw_deg(deg: f32) -> Self {
        let r = (-deg).to_radians();
        let (s, c) = r.sin_cos();
        Affine { a: c, b: s, c: -s, d: c, tx: 0.0, ty: 0.0 }
    }

    /// `self * other`: apply `other` first, then `self`.
    pub fn mul(&self, o: &Affine) -> Affine {
        Affine {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            tx: self.a * o.tx + self.c * o.ty + self.tx,
            ty: self.b * o.tx + self.d * o.ty + self.ty,
        }
    }

    pub fn apply(&self, p: Pos2) -> Pos2 {
        pos2(self.a * p.x + self.c * p.y + self.tx, self.b * p.x + self.d * p.y + self.ty)
    }

    pub fn apply_vec(&self, v: Vec2) -> Vec2 {
        vec2(self.a * v.x + self.c * v.y, self.b * v.x + self.d * v.y)
    }

    pub fn inverse(&self) -> Affine {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-12 {
            return Self::IDENTITY;
        }
        let inv = 1.0 / det;
        let a = self.d * inv;
        let b = -self.b * inv;
        let c = -self.c * inv;
        let d = self.a * inv;
        Affine { a, b, c, d, tx: -(a * self.tx + c * self.ty), ty: -(b * self.tx + d * self.ty) }
    }

    /// True when the transform keeps axes aligned (only translation and positive/negative scale).
    pub fn is_axis_aligned(&self) -> bool {
        self.b.abs() < 1e-5 && self.c.abs() < 1e-5
    }

    pub fn scale_factor(&self) -> f32 {
        (self.a * self.d - self.b * self.c).abs().sqrt()
    }

    /// Bounding box of the transformed local rectangle `0..w, 0..h`.
    pub fn bounds_of(&self, w: f32, h: f32) -> Rect {
        let pts = [pos2(0.0, 0.0), pos2(w, 0.0), pos2(w, h), pos2(0.0, h)].map(|p| self.apply(p));
        Rect::from_points(&pts)
    }
}

/// One sub-path of a flattened SVG path.
#[derive(Clone, Debug, Default)]
pub struct Contour {
    pub points: Vec<Pos2>,
    pub closed: bool,
}

/// Parse an SVG path `d` string into flattened contours (curves become line segments).
pub fn parse_svg_path(d: &str) -> Vec<Contour> {
    let mut lex = Lexer { s: d.as_bytes(), i: 0 };
    let mut out: Vec<Contour> = Vec::new();
    let mut cur = Contour::default();
    let mut pos = pos2(0.0, 0.0);
    let mut start = pos;
    let mut last_ctrl: Option<Pos2> = None;
    let mut last_qctrl: Option<Pos2> = None;
    let mut cmd = b'M';

    let flush = |cur: &mut Contour, out: &mut Vec<Contour>| {
        if cur.points.len() > 1 {
            out.push(std::mem::take(cur));
        } else {
            cur.points.clear();
            cur.closed = false;
        }
    };

    loop {
        lex.skip_ws();
        if lex.i >= lex.s.len() {
            break;
        }
        let ch = lex.s[lex.i];
        if ch.is_ascii_alphabetic() {
            cmd = ch;
            lex.i += 1;
            if cmd == b'Z' || cmd == b'z' {
                cur.closed = true;
                pos = start;
                flush(&mut cur, &mut out);
                last_ctrl = None;
                last_qctrl = None;
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let base = if rel { pos } else { pos2(0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            b'M' => {
                let (Some(x), Some(y)) = (lex.num(), lex.num()) else { break };
                flush(&mut cur, &mut out);
                pos = pos2(base.x + x, base.y + y);
                start = pos;
                cur.points.push(pos);
                // Following pairs are implicit line-tos.
                cmd = if rel { b'l' } else { b'L' };
                last_ctrl = None;
                last_qctrl = None;
            }
            b'L' => {
                let (Some(x), Some(y)) = (lex.num(), lex.num()) else { break };
                pos = pos2(base.x + x, base.y + y);
                push_point(&mut cur, pos, start);
                last_ctrl = None;
                last_qctrl = None;
            }
            b'H' => {
                let Some(x) = lex.num() else { break };
                pos = pos2(if rel { pos.x + x } else { x }, pos.y);
                push_point(&mut cur, pos, start);
                last_ctrl = None;
                last_qctrl = None;
            }
            b'V' => {
                let Some(y) = lex.num() else { break };
                pos = pos2(pos.x, if rel { pos.y + y } else { y });
                push_point(&mut cur, pos, start);
                last_ctrl = None;
                last_qctrl = None;
            }
            b'C' => {
                let v: Option<Vec<f32>> = (0..6).map(|_| lex.num()).collect();
                let Some(v) = v else { break };
                let c1 = pos2(base.x + v[0], base.y + v[1]);
                let c2 = pos2(base.x + v[2], base.y + v[3]);
                let p = pos2(base.x + v[4], base.y + v[5]);
                cubic(&mut cur, pos, c1, c2, p, start);
                last_ctrl = Some(c2);
                last_qctrl = None;
                pos = p;
            }
            b'S' => {
                let v: Option<Vec<f32>> = (0..4).map(|_| lex.num()).collect();
                let Some(v) = v else { break };
                let c1 = match last_ctrl {
                    Some(c) => pos2(2.0 * pos.x - c.x, 2.0 * pos.y - c.y),
                    None => pos,
                };
                let c2 = pos2(base.x + v[0], base.y + v[1]);
                let p = pos2(base.x + v[2], base.y + v[3]);
                cubic(&mut cur, pos, c1, c2, p, start);
                last_ctrl = Some(c2);
                last_qctrl = None;
                pos = p;
            }
            b'Q' => {
                let v: Option<Vec<f32>> = (0..4).map(|_| lex.num()).collect();
                let Some(v) = v else { break };
                let c = pos2(base.x + v[0], base.y + v[1]);
                let p = pos2(base.x + v[2], base.y + v[3]);
                quad(&mut cur, pos, c, p, start);
                last_qctrl = Some(c);
                last_ctrl = None;
                pos = p;
            }
            b'T' => {
                let v: Option<Vec<f32>> = (0..2).map(|_| lex.num()).collect();
                let Some(v) = v else { break };
                let c = match last_qctrl {
                    Some(c) => pos2(2.0 * pos.x - c.x, 2.0 * pos.y - c.y),
                    None => pos,
                };
                let p = pos2(base.x + v[0], base.y + v[1]);
                quad(&mut cur, pos, c, p, start);
                last_qctrl = Some(c);
                last_ctrl = None;
                pos = p;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rot)) = (lex.num(), lex.num(), lex.num()) else { break };
                let (Some(large), Some(sweep)) = (lex.flag(), lex.flag()) else { break };
                let (Some(x), Some(y)) = (lex.num(), lex.num()) else { break };
                let p = pos2(base.x + x, base.y + y);
                arc(&mut cur, pos, rx, ry, rot, large, sweep, p, start);
                pos = p;
                last_ctrl = None;
                last_qctrl = None;
            }
            _ => {
                // Unknown command: skip a character to avoid looping forever.
                lex.i += 1;
            }
        }
    }
    flush(&mut cur, &mut out);
    out
}

fn push_point(cur: &mut Contour, p: Pos2, start: Pos2) {
    if cur.points.is_empty() {
        cur.points.push(start);
    }
    cur.points.push(p);
}

fn cubic(cur: &mut Contour, p0: Pos2, c1: Pos2, c2: Pos2, p3: Pos2, start: Pos2) {
    if cur.points.is_empty() {
        cur.points.push(start);
    }
    let len = (c1 - p0).length() + (c2 - c1).length() + (p3 - c2).length();
    let n = ((len / 2.0).sqrt() * 2.0).clamp(4.0, 48.0) as usize;
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let mt = 1.0 - t;
        let x = mt * mt * mt * p0.x + 3.0 * mt * mt * t * c1.x + 3.0 * mt * t * t * c2.x + t * t * t * p3.x;
        let y = mt * mt * mt * p0.y + 3.0 * mt * mt * t * c1.y + 3.0 * mt * t * t * c2.y + t * t * t * p3.y;
        cur.points.push(pos2(x, y));
    }
}

fn quad(cur: &mut Contour, p0: Pos2, c: Pos2, p2: Pos2, start: Pos2) {
    if cur.points.is_empty() {
        cur.points.push(start);
    }
    let n = 16;
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let mt = 1.0 - t;
        let x = mt * mt * p0.x + 2.0 * mt * t * c.x + t * t * p2.x;
        let y = mt * mt * p0.y + 2.0 * mt * t * c.y + t * t * p2.y;
        cur.points.push(pos2(x, y));
    }
}

#[allow(clippy::too_many_arguments)]
fn arc(cur: &mut Contour, p0: Pos2, rx: f32, ry: f32, rot_deg: f32, large: bool, sweep: bool, p1: Pos2, start: Pos2) {
    if cur.points.is_empty() {
        cur.points.push(start);
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx < 1e-6 || ry < 1e-6 || (p0 - p1).length() < 1e-6 {
        cur.points.push(p1);
        return;
    }
    // Endpoint to center parameterisation (SVG implementation notes F.6.5).
    let phi = rot_deg.to_radians();
    let (sp, cp) = phi.sin_cos();
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let x1 = cp * dx + sp * dy;
    let y1 = -sp * dx + cp * dy;
    let lam = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut co = (num / den).max(0.0).sqrt();
    if large == sweep {
        co = -co;
    }
    let cx1 = co * rx * y1 / ry;
    let cy1 = -co * ry * x1 / rx;
    let cx = cp * cx1 - sp * cy1 + (p0.x + p1.x) / 2.0;
    let cy = sp * cx1 + cp * cy1 + (p0.y + p1.y) / 2.0;
    let ang = |ux: f32, uy: f32, vx: f32, vy: f32| {
        let dot = ux * vx + uy * vy;
        let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let mut a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            a = -a;
        }
        a
    };
    let t1 = ang(1.0, 0.0, (x1 - cx1) / rx, (y1 - cy1) / ry);
    let mut dt = ang((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry);
    if !sweep && dt > 0.0 {
        dt -= std::f32::consts::TAU;
    } else if sweep && dt < 0.0 {
        dt += std::f32::consts::TAU;
    }
    let n = ((dt.abs() / std::f32::consts::TAU) * 48.0).ceil().max(4.0) as usize;
    for i in 1..=n {
        let t = t1 + dt * i as f32 / n as f32;
        let (st, ct) = t.sin_cos();
        let x = cp * rx * ct - sp * ry * st + cx;
        let y = sp * rx * ct + cp * ry * st + cy;
        cur.points.push(pos2(x, y));
    }
}

struct Lexer<'a> {
    s: &'a [u8],
    i: usize,
}

impl Lexer<'_> {
    fn skip_ws(&mut self) {
        while self.i < self.s.len() && (self.s[self.i].is_ascii_whitespace() || self.s[self.i] == b',') {
            self.i += 1;
        }
    }

    fn flag(&mut self) -> Option<bool> {
        self.skip_ws();
        let c = *self.s.get(self.i)?;
        self.i += 1;
        match c {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        }
    }

    fn num(&mut self) -> Option<f32> {
        self.skip_ws();
        let start = self.i;
        let s = self.s;
        if self.i < s.len() && (s[self.i] == b'-' || s[self.i] == b'+') {
            self.i += 1;
        }
        let mut seen_dot = false;
        let mut seen_digit = false;
        while self.i < s.len() {
            let c = s[self.i];
            if c.is_ascii_digit() {
                seen_digit = true;
                self.i += 1;
            } else if c == b'.' && !seen_dot {
                seen_dot = true;
                self.i += 1;
            } else if (c == b'e' || c == b'E') && seen_digit {
                self.i += 1;
                if self.i < s.len() && (s[self.i] == b'-' || s[self.i] == b'+') {
                    self.i += 1;
                }
            } else {
                break;
            }
        }
        if !seen_digit {
            self.i = start;
            return None;
        }
        std::str::from_utf8(&s[start..self.i]).ok()?.parse().ok()
    }
}

/// Tight bounding box of a set of contours.
pub fn contours_bounds(contours: &[Contour]) -> Option<Rect> {
    let mut r = Rect::NOTHING;
    for c in contours {
        for p in &c.points {
            r.extend_with(*p);
        }
    }
    if r.is_positive() || (r.width() >= 0.0 && r.height() >= 0.0 && r.min.x.is_finite()) {
        Some(r)
    } else {
        None
    }
}

/// Points of a rounded rectangle `0..w, 0..h` (radii: top-left, top-right, bottom-right, bottom-left).
pub fn rounded_rect_points(w: f32, h: f32, r: [f32; 4]) -> Vec<Pos2> {
    let maxr = (w.min(h) / 2.0).max(0.0);
    let r = r.map(|x| x.clamp(0.0, maxr));
    let mut pts = Vec::new();
    let corner = |pts: &mut Vec<Pos2>, c: Pos2, rad: f32, a0: f32| {
        if rad <= 0.01 {
            let (s, co) = (a0 + std::f32::consts::FRAC_PI_4).sin_cos();
            let _ = (s, co);
            pts.push(c);
            return;
        }
        let n = 6;
        for i in 0..=n {
            let a = a0 + std::f32::consts::FRAC_PI_2 * i as f32 / n as f32;
            pts.push(pos2(c.x + rad * a.cos(), c.y + rad * a.sin()));
        }
    };
    use std::f32::consts::PI;
    // top-left corner: angle from PI to 1.5PI
    if r[0] > 0.01 { corner(&mut pts, pos2(r[0], r[0]), r[0], PI) } else { pts.push(pos2(0.0, 0.0)) }
    if r[1] > 0.01 { corner(&mut pts, pos2(w - r[1], r[1]), r[1], 1.5 * PI) } else { pts.push(pos2(w, 0.0)) }
    if r[2] > 0.01 { corner(&mut pts, pos2(w - r[2], h - r[2]), r[2], 0.0) } else { pts.push(pos2(w, h)) }
    if r[3] > 0.01 { corner(&mut pts, pos2(r[3], h - r[3]), r[3], 0.5 * PI) } else { pts.push(pos2(0.0, h)) }
    pts
}

/// Points of an ellipse inscribed in `0..w, 0..h`, optionally an arc (degrees CCW from the right).
pub fn ellipse_points(w: f32, h: f32, start_deg: f32, sweep_deg: f32, segments: usize) -> Vec<Pos2> {
    let c = pos2(w / 2.0, h / 2.0);
    let n = segments.max(8);
    (0..=n)
        .map(|i| {
            let a = (start_deg + sweep_deg * i as f32 / n as f32).to_radians();
            pos2(c.x + w / 2.0 * a.cos(), c.y - h / 2.0 * a.sin())
        })
        .collect()
}

/// SVG path data of an ellipse arc, pie slice or ring inscribed in `0..w, 0..h` (angles in degrees
/// counter-clockwise from the right, as the canvas draws them; `inner` is the hole's share of the
/// radius, 0..1), or None for a whole ellipse, which a plain ellipse already shows. Exact elliptical
/// arcs (`A`), split into pieces of at most 180 degrees so each piece's direction is unambiguous.
pub fn ellipse_arc_d(w: f32, h: f32, start_deg: f32, sweep_deg: f32, inner: f32) -> Option<String> {
    let sweep = sweep_deg.clamp(-360.0, 360.0);
    let inner = inner.clamp(0.0, 0.999);
    if sweep.abs() >= 359.9 && inner <= 0.0 {
        return None;
    }
    if sweep.abs() < 0.001 {
        return Some(String::new());
    }
    let n = (sweep.abs() / 180.0).ceil().max(1.0) as usize;
    let num = |v: f32| {
        let t = format!("{:.3}", v);
        let t = t.trim_end_matches('0').trim_end_matches('.').to_string();
        if t == "-0" { "0".to_string() } else { t }
    };
    let at = |k: f32, deg: f32| {
        let a = deg.to_radians();
        (w / 2.0 + k * w / 2.0 * a.cos(), h / 2.0 - k * h / 2.0 * a.sin())
    };
    // Counter-clockwise on screen (y down) is SVG's sweep-flag 0.
    let ring = |k: f32, from: f32, by: f32, d: &mut String| {
        let flag = if by > 0.0 { 0 } else { 1 };
        for i in 1..=n {
            let (x, y) = at(k, from + by * i as f32 / n as f32);
            d.push_str(&format!(" A{} {} 0 0 {flag} {} {}", num(k * w / 2.0), num(k * h / 2.0), num(x), num(y)));
        }
    };
    let (x0, y0) = at(1.0, start_deg);
    let mut d = format!("M{} {}", num(x0), num(y0));
    ring(1.0, start_deg, sweep, &mut d);
    if inner > 0.0 {
        let (x1, y1) = at(inner, start_deg + sweep);
        d.push_str(&format!(" L{} {}", num(x1), num(y1)));
        ring(inner, start_deg + sweep, -sweep, &mut d);
    } else {
        d.push_str(&format!(" L{} {}", num(w / 2.0), num(h / 2.0)));
    }
    d.push_str(" Z");
    Some(d)
}

/// Points of a regular polygon inscribed in `0..w, 0..h`, first vertex at the top.
pub fn polygon_points(w: f32, h: f32, count: usize) -> Vec<Pos2> {
    let n = count.max(3);
    (0..n)
        .map(|i| {
            let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / n as f32;
            pos2(w / 2.0 + w / 2.0 * a.cos(), h / 2.0 + h / 2.0 * a.sin())
        })
        .collect()
}

/// Even-odd point-in-polygon test.
pub fn point_in_polygon(p: Pos2, poly: &[Pos2]) -> bool {
    let mut inside = false;
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y + 1e-12) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Triangulate a simple polygon by ear clipping. Returns triangle index triples.
pub fn triangulate(poly: &[Pos2]) -> Vec<[u32; 3]> {
    let n = poly.len();
    if n < 3 {
        return vec![];
    }
    let area: f32 = (0..n).map(|i| {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        a.x * b.y - b.x * a.y
    }).sum();
    let mut idx: Vec<usize> = if area > 0.0 { (0..n).collect() } else { (0..n).rev().collect() };
    let mut tris = Vec::with_capacity(n);
    let cross = |o: Pos2, a: Pos2, b: Pos2| (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (ia, ib, ic) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (a, b, c) = (poly[ia], poly[ib], poly[ic]);
            if cross(a, b, c) <= 0.0 {
                continue;
            }
            let mut ear = true;
            for &k in &idx {
                if k == ia || k == ib || k == ic {
                    continue;
                }
                let p = poly[k];
                if cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0 {
                    ear = false;
                    break;
                }
            }
            if ear {
                tris.push([ia as u32, ib as u32, ic as u32]);
                idx.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Degenerate polygon: fall back to a fan.
            for i in 1..idx.len() - 1 {
                tris.push([idx[0] as u32, idx[i] as u32, idx[i + 1] as u32]);
            }
            return tris;
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0] as u32, idx[1] as u32, idx[2] as u32]);
    }
    tris
}
