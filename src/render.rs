//! Paints the laid-out render tree onto the canvas.

use crate::geom::{self, Affine};
use crate::model::{Growth, Kind, Paint, RNode, StrokeAlign, TextAlign, TextSpec, VAlign};
use eframe::egui::{
    self, epaint, pos2, text::LayoutJob, vec2, Color32, CornerRadius, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke,
    StrokeKind, TextFormat, TextureHandle, Vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;

/// Font family for a text style: the layer's own font once it has loaded (see `fonts`), the
/// built-in one meanwhile.
pub fn family_for(t: &TextSpec) -> FontFamily {
    crate::fonts::face(&t.family, t.weight, t.italic).0
}

/// The text layout job for a text node at a given scale (1.0 = document units).
pub fn text_job(t: &TextSpec, color: Color32, scale: f32, wrap: Option<f32>) -> LayoutJob {
    let size = (t.size * scale).max(0.5);
    let (family, slant) = crate::fonts::face(&t.family, t.weight, t.italic);
    let mut fmt = TextFormat {
        font_id: FontId::new(size, family),
        color,
        extra_letter_spacing: t.letter_spacing * scale,
        line_height: t.line_height.map(|lh| lh * size),
        italics: slant,
        ..Default::default()
    };
    if t.underline {
        fmt.underline = Stroke::new((size / 14.0).max(1.0), color);
    }
    if t.strike {
        fmt.strikethrough = Stroke::new((size / 14.0).max(1.0), color);
    }
    let text = if t.content.is_empty() { " ".to_string() } else { t.content.clone() };
    let mut job = LayoutJob::single_section(text, fmt);
    job.wrap.max_width = wrap.map(|w| (w * scale).max(1.0)).unwrap_or(f32::INFINITY);
    job.halign = match t.align {
        TextAlign::Left => egui::Align::LEFT,
        TextAlign::Center => egui::Align::Center,
        TextAlign::Right => egui::Align::RIGHT,
    };
    job.round_output_to_gui = false;
    job
}

pub struct ImageCache {
    pub base_dir: Option<PathBuf>,
    pub textures: HashMap<String, Option<TextureHandle>>,
}

impl ImageCache {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn get(&mut self, ctx: &egui::Context, url: &str) -> Option<TextureHandle> {
        if let Some(t) = self.textures.get(url) {
            return t.clone();
        }
        let tex = self.load(ctx, url);
        self.textures.insert(url.to_string(), tex.clone());
        tex
    }

    /// In the browser client the desktop app reads the file: nothing is drawn until it arrives,
    /// and only an answer (the picture, or that there is none) is remembered.
    #[cfg(target_arch = "wasm32")]
    pub fn get(&mut self, ctx: &egui::Context, url: &str) -> Option<TextureHandle> {
        if let Some(t) = self.textures.get(url) {
            return t.clone();
        }
        if url.starts_with("http:") || url.starts_with("https:") || url.starts_with("data:") {
            return None;
        }
        let tex = match crate::client::picture(ctx, url) {
            crate::client::Picture::Waiting => return None,
            crate::client::Picture::Ready(img) => Some(ctx.load_texture(url, (*img).clone(), egui::TextureOptions::LINEAR)),
            crate::client::Picture::Missing => None,
        };
        self.textures.insert(url.to_string(), tex.clone());
        tex
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn load(&self, ctx: &egui::Context, url: &str) -> Option<TextureHandle> {
        if url.starts_with("http:") || url.starts_with("https:") || url.starts_with("data:") {
            return None;
        }
        let rel = url.strip_prefix("file://").unwrap_or(url);
        let p = PathBuf::from(rel);
        let p = if p.is_absolute() { p } else { self.base_dir.as_ref()?.join(p) };
        let img = image::open(&p).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
        Some(ctx.load_texture(url, ci, egui::TextureOptions::LINEAR))
    }
}

pub struct RenderCtx<'a> {
    pub painter: Painter,
    pub cam: Affine,
    pub images: &'a mut ImageCache,
    pub egui_ctx: egui::Context,
    pub view: Rect,
}

pub fn paint_nodes(rc: &mut RenderCtx, nodes: &[RNode], opacity: f32) {
    for n in nodes {
        paint_node(rc, n, opacity);
    }
}

fn mul_alpha(c: Color32, a: f32) -> Color32 {
    if a >= 0.999 {
        c
    } else {
        c.gamma_multiply(a)
    }
}

/// Local outline of a node's shape (in its own 0..w, 0..h box).
pub fn local_outline(n: &RNode) -> Vec<Pos2> {
    let (w, h) = (n.size.x, n.size.y);
    match n.kind {
        Kind::Ellipse => {
            let mut pts = geom::ellipse_points(w, h, n.start_angle, n.sweep_angle.clamp(-360.0, 360.0), 64);
            // A whole turn ends where it began. The outline is a closed loop, and a loop with
            // two points a rounding error apart has an edge of no real direction between them:
            // the anti-aliasing then pushes that corner anywhere, biting a notch out of the fill.
            if n.sweep_angle.abs() >= 359.9 {
                pts.pop();
            }
            pts
        }
        Kind::Polygon => geom::polygon_points(w, h, n.polygon_count),
        _ => geom::rounded_rect_points(w, h, n.radius),
    }
}

fn paint_node(rc: &mut RenderCtx, n: &RNode, parent_opacity: f32) {
    if !n.visible {
        return;
    }
    if !n.bounds.is_finite() || !rc.cam_rect(n.bounds).intersects(rc.view) {
        return;
    }
    let opacity = parent_opacity * n.opacity;
    if opacity <= 0.001 {
        return;
    }
    let t = rc.cam.mul(&n.xf);
    let (w, h) = (n.size.x, n.size.y);

    match n.kind {
        Kind::Frame | Kind::Rect | Kind::Note | Kind::Placeholder | Kind::Ellipse | Kind::Polygon => {
            paint_shadows(rc, n, &t, opacity, false);
            for p in &n.fills {
                paint_fill(rc, n, &t, p, opacity);
            }
            if n.kind == Kind::Note {
                paint_text(rc, n, &t, opacity, 16.0);
            }
            if n.kind == Kind::Placeholder {
                paint_placeholder(rc, n, &t, opacity);
            }
            paint_shadows(rc, n, &t, opacity, true);
            if n.kind != Kind::Frame {
                paint_stroke(rc, n, &t, opacity);
            }
        }
        Kind::Text => paint_text(rc, n, &t, opacity, 0.0),
        Kind::Path | Kind::Line => paint_path(rc, n, &t, opacity),
        Kind::Icon => paint_icon(rc, n, &t, opacity),
        Kind::Group => {}
    }

    if !n.children.is_empty() {
        if n.clip && t.is_axis_aligned() {
            let clip = Rect::from_two_pos(t.apply(Pos2::ZERO), t.apply(pos2(w, h)));
            let old = rc.painter.clip_rect();
            rc.painter.set_clip_rect(old.intersect(clip));
            let layer = rc.painter.layer_id();
            let start = rc.egui_ctx.graphics_mut(|g| g.entry(layer).next_idx());
            paint_nodes(rc, &n.children, opacity);
            rc.painter.set_clip_rect(old);
            if n.kind == Kind::Frame && n.radius.iter().any(|r| *r > 0.0) {
                // The painter clips to rectangles only: cut what the children drew to the
                // frame's rounded outline.
                let s = t.scale_factor();
                let segs = ((n.radius.iter().cloned().fold(0.0, f32::max) * s / 3.0).ceil() as usize).clamp(4, 48);
                let poly: Vec<Pos2> = rounded_outline(w, h, n.radius, segs).into_iter().map(|p| t.apply(p)).collect();
                clip_shapes_to_polygon(rc, layer, start, &poly);
            }
        } else {
            paint_nodes(rc, &n.children, opacity);
        }
    }
    // Frame strokes go on top of their contents.
    if n.kind == Kind::Frame {
        paint_stroke(rc, n, &t, opacity);
    }
}

impl RenderCtx<'_> {
    pub fn cam_rect(&self, r: Rect) -> Rect {
        Rect::from_two_pos(self.cam.apply(r.min), self.cam.apply(r.max))
    }
}

fn corner(r: [f32; 4], s: f32) -> Option<CornerRadius> {
    let m = r.iter().cloned().fold(0.0, f32::max) * s;
    if m > 250.0 {
        return None;
    }
    let c = |x: f32| (x * s).round().clamp(0.0, 255.0) as u8;
    Some(CornerRadius { nw: c(r[0]), ne: c(r[1]), se: c(r[2]), sw: c(r[3]) })
}

fn screen_rect(t: &Affine, w: f32, h: f32) -> Rect {
    Rect::from_two_pos(t.apply(Pos2::ZERO), t.apply(pos2(w, h)))
}

fn is_plain_box(n: &RNode) -> bool {
    matches!(n.kind, Kind::Frame | Kind::Rect | Kind::Note | Kind::Placeholder)
}

fn paint_shadows(rc: &mut RenderCtx, n: &RNode, t: &Affine, opacity: f32, inner: bool) {
    if n.shadows.is_empty() || !t.is_axis_aligned() {
        return;
    }
    let s = t.scale_factor();
    let r = screen_rect(t, n.size.x, n.size.y);
    for sh in n.shadows.iter().filter(|sh| sh.inner == inner) {
        let color = mul_alpha(sh.color, opacity);
        if inner {
            // Inner shadows: a soft band along the edges, shifted by the offset.
            let band = Stroke::new((sh.blur * s / 2.0).max(1.0), color.gamma_multiply(0.6));
            let rr = r.translate(sh.offset * s).intersect(r);
            rc.painter.rect_stroke(rr, corner(n.radius, s).unwrap_or_default(), band, StrokeKind::Inside);
            continue;
        }
        let rr = r.translate(sh.offset * s).expand(sh.spread * s);
        if n.kind == Kind::Ellipse {
            rc.painter.add(Shape::ellipse_filled(rr.center(), rr.size() / 2.0, color.gamma_multiply(0.5)));
        } else {
            let shape = epaint::RectShape::filled(rr, corner(n.radius, s).unwrap_or_default(), color).with_blur_width(sh.blur * s * 2.0);
            rc.painter.add(shape);
        }
    }
}

fn paint_fill(rc: &mut RenderCtx, n: &RNode, t: &Affine, p: &Paint, opacity: f32) {
    let (w, h) = (n.size.x, n.size.y);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let s = t.scale_factor();
    match p {
        Paint::Solid(c) => {
            let c = mul_alpha(*c, opacity);
            if c.a() == 0 {
                return;
            }
            if is_plain_box(n) && t.is_axis_aligned() {
                if let Some(cr) = corner(n.radius, s) {
                    rc.painter.rect_filled(screen_rect(t, w, h), cr, c);
                    return;
                }
            }
            fill_outline(rc, n, t, c);
        }
        // A linear gradient runs from centre − `up` (position 0) to centre +
        // `up` (position 1), with lines of equal colour square to it on screen; a radial one is
        // an ellipse at the centre through `up` and `side`; an angular one sweeps clockwise
        // from its rotation.
        Paint::Linear { stops, geo, .. } => {
            let (c, up, _) = geo.frame(w, h);
            let len2 = up.length_sq().max(1e-6);
            gradient_mesh(rc, n, t, opacity, 16, |p| sample(stops, 0.5 + (p - c).dot(up) / (2.0 * len2)));
        }
        Paint::Radial { stops, geo, .. } => {
            let (c, up, side) = geo.frame(w, h);
            let det = side.x * up.y - side.y * up.x;
            gradient_mesh(rc, n, t, opacity, 48, |p| {
                if det.abs() < 1e-6 {
                    return sample(stops, 1.0);
                }
                let d = p - c;
                let a = (d.x * up.y - d.y * up.x) / det;
                let b = (side.x * d.y - side.y * d.x) / det;
                sample(stops, (a * a + b * b).sqrt())
            });
        }
        Paint::Angular { stops, geo, .. } => {
            let (c, _, _) = geo.frame(w, h);
            gradient_mesh(rc, n, t, opacity, 48, |p| {
                let d = p - c;
                let a = d.x.atan2(-d.y).to_degrees() + geo.rotation;
                sample(stops, a.rem_euclid(360.0) / 360.0)
            });
        }
        Paint::Image { url, opacity: io } => {
            let rect = screen_rect(t, w, h);
            let tex = rc.images.get(&rc.egui_ctx, url);
            match tex {
                Some(tex) if t.is_axis_aligned() => {
                    // Cover: fill the box, crop the overflow.
                    let ts = tex.size_vec2();
                    let (bw, bh) = (rect.width(), rect.height());
                    let scale = (bw / ts.x).max(bh / ts.y);
                    let (uw, uh) = ((bw / (ts.x * scale)).min(1.0), (bh / (ts.y * scale)).min(1.0));
                    let uv = Rect::from_center_size(pos2(0.5, 0.5), vec2(uw, uh));
                    let tint = Color32::WHITE.gamma_multiply(opacity * io);
                    rc.painter.image(tex.id(), rect, uv, tint);
                }
                _ => {
                    let c = mul_alpha(Color32::from_rgb(214, 218, 224), opacity * io);
                    fill_outline(rc, n, t, c);
                    // A simple picture placeholder: a sun and a hill.
                    let m = rect.width().min(rect.height());
                    if m > 24.0 {
                        let ink = mul_alpha(Color32::from_rgb(176, 183, 194), opacity * io);
                        rc.painter.circle_filled(rect.center() + vec2(m * 0.18, -m * 0.14), m * 0.08, ink);
                        let base = rect.center().y + m * 0.22;
                        let pts = vec![
                            pos2(rect.center().x - m * 0.32, base),
                            pos2(rect.center().x - m * 0.08, rect.center().y - m * 0.04),
                            pos2(rect.center().x + m * 0.08, rect.center().y + m * 0.1),
                            pos2(rect.center().x + m * 0.32, base),
                        ];
                        rc.painter.add(Shape::convex_polygon(pts, ink, Stroke::NONE));
                    }
                }
            }
        }
    }
}

fn sample(stops: &[(f32, Color32)], t: f32) -> Color32 {
    if stops.is_empty() {
        return Color32::GRAY;
    }
    let t = t.clamp(0.0, 1.0);
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for w in stops.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t <= b.0 {
            let span = (b.0 - a.0).max(1e-6);
            return lerp_color(a.1, b.1, (t - a.0) / span);
        }
    }
    stops.last().unwrap().1
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()), l(a.a(), b.a()))
}

/// Fill the node's outline with colours given per point (a grid, so multi-stop gradients look right).
fn gradient_mesh(rc: &mut RenderCtx, n: &RNode, t: &Affine, opacity: f32, g: usize, color_at: impl Fn(Pos2) -> Color32) {
    let (w, h) = (n.size.x, n.size.y);
    let mut mesh = Mesh::default();
    if is_plain_box(n) && n.radius.iter().all(|r| *r < 0.5) {
        for j in 0..=g {
            for i in 0..=g {
                let p = pos2(w * i as f32 / g as f32, h * j as f32 / g as f32);
                mesh.colored_vertex(t.apply(p), mul_alpha(color_at(p), opacity));
            }
        }
        for j in 0..g {
            for i in 0..g {
                let a = (j * (g + 1) + i) as u32;
                let b = a + 1;
                let c = a + (g + 1) as u32;
                let d = c + 1;
                mesh.add_triangle(a, b, d);
                mesh.add_triangle(a, d, c);
            }
        }
    } else {
        let outline = local_outline(n);
        let center = pos2(w / 2.0, h / 2.0);
        mesh.colored_vertex(t.apply(center), mul_alpha(color_at(center), opacity));
        for p in &outline {
            mesh.colored_vertex(t.apply(*p), mul_alpha(color_at(*p), opacity));
        }
        let m = outline.len() as u32;
        for i in 0..m {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % m);
        }
    }
    rc.painter.add(Shape::mesh(mesh));
}

fn fill_outline(rc: &mut RenderCtx, n: &RNode, t: &Affine, c: Color32) {
    let (w, h) = (n.size.x, n.size.y);
    if n.kind == Kind::Ellipse && (n.inner_radius > 0.0 || n.sweep_angle.abs() < 359.9) {
        // Arc or ring: outer arc then inner arc reversed, triangulated.
        let outer = geom::ellipse_points(w, h, n.start_angle, n.sweep_angle, 64);
        let ir = n.inner_radius.clamp(0.0, 0.999);
        let mut poly = outer.clone();
        if ir > 0.0 {
            let inner: Vec<Pos2> = geom::ellipse_points(w * ir, h * ir, n.start_angle, n.sweep_angle, 64)
                .into_iter()
                .map(|p| p + vec2(w * (1.0 - ir) / 2.0, h * (1.0 - ir) / 2.0))
                .rev()
                .collect();
            poly.extend(inner);
        } else {
            poly.push(pos2(w / 2.0, h / 2.0));
        }
        fill_polygon(rc, &poly, t, c);
        return;
    }
    let pts: Vec<Pos2> = local_outline(n).into_iter().map(|p| t.apply(p)).collect();
    rc.painter.add(Shape::convex_polygon(pts, c, Stroke::NONE));
}

fn fill_polygon(rc: &mut RenderCtx, poly: &[Pos2], t: &Affine, c: Color32) {
    if poly.len() < 3 {
        return;
    }
    let tris = geom::triangulate(poly);
    let mut mesh = Mesh::default();
    for p in poly {
        mesh.colored_vertex(t.apply(*p), c);
    }
    for tri in tris {
        mesh.add_triangle(tri[0], tri[1], tri[2]);
    }
    rc.painter.add(Shape::mesh(mesh));
}

fn paint_stroke(rc: &mut RenderCtx, n: &RNode, t: &Affine, opacity: f32) {
    let Some(st) = &n.stroke else { return };
    let (w, h) = (n.size.x, n.size.y);
    let s = t.scale_factor();
    let color = mul_alpha(st.color, opacity);
    let uniform = st.widths.iter().all(|x| (x - st.widths[0]).abs() < 0.01);
    if is_plain_box(n) && t.is_axis_aligned() {
        let rect = screen_rect(t, w, h);
        if uniform {
            if let Some(cr) = corner(n.radius, s) {
                let kind = match st.align {
                    StrokeAlign::Inner => StrokeKind::Inside,
                    StrokeAlign::Center => StrokeKind::Middle,
                    StrokeAlign::Outer => StrokeKind::Outside,
                };
                rc.painter.rect_stroke(rect, cr, Stroke::new(st.widths[0] * s, color), kind);
                return;
            }
        } else {
            // Per-side strokes, drawn inside the box.
            let [top, right, bottom, left] = st.widths.map(|x| x * s);
            if top > 0.0 {
                rc.painter.rect_filled(Rect::from_min_size(rect.min, vec2(rect.width(), top)), 0.0, color);
            }
            if bottom > 0.0 {
                rc.painter.rect_filled(Rect::from_min_max(pos2(rect.min.x, rect.max.y - bottom), rect.max), 0.0, color);
            }
            if left > 0.0 {
                rc.painter.rect_filled(Rect::from_min_size(rect.min, vec2(left, rect.height())), 0.0, color);
            }
            if right > 0.0 {
                rc.painter.rect_filled(Rect::from_min_max(pos2(rect.max.x - right, rect.min.y), rect.max), 0.0, color);
            }
            return;
        }
    }
    let mut pts = local_outline(n);
    if n.kind == Kind::Ellipse && n.sweep_angle.abs() < 359.9 {
        pts.push(pos2(w / 2.0, h / 2.0));
    }
    let pts: Vec<Pos2> = pts.into_iter().map(|p| t.apply(p)).collect();
    rc.painter.add(Shape::closed_line(pts, Stroke::new(st.widths[0] * s, color)));
}

/// Contours of a path node mapped into its box (viewBox or the geometry's own bounds -> 0..w, 0..h).
pub fn path_contours(n: &RNode) -> Vec<geom::Contour> {
    let Some(g) = &n.geometry else {
        if n.kind == Kind::Line {
            return vec![geom::Contour { points: vec![Pos2::ZERO, pos2(n.size.x, n.size.y)], closed: false }];
        }
        return vec![];
    };
    let mut cs = geom::parse_svg_path(g);
    let vb = n
        .view_box
        .map(|v| Rect::from_min_size(pos2(v[0], v[1]), vec2(v[2], v[3])))
        .or_else(|| geom::contours_bounds(&cs));
    if let Some(vb) = vb {
        let sx = if vb.width() > 1e-6 { n.size.x / vb.width() } else { 1.0 };
        let sy = if vb.height() > 1e-6 { n.size.y / vb.height() } else { 1.0 };
        for c in &mut cs {
            for p in &mut c.points {
                *p = pos2((p.x - vb.min.x) * sx, (p.y - vb.min.y) * sy);
            }
        }
    }
    cs
}

fn paint_path(rc: &mut RenderCtx, n: &RNode, t: &Affine, opacity: f32) {
    let cs = path_contours(n);
    let s = t.scale_factor();
    for p in &n.fills {
        let c = mul_alpha(p.representative(), opacity);
        for con in cs.iter() {
            if con.points.len() >= 3 && (con.closed || n.stroke.is_none()) {
                fill_polygon(rc, &con.points, t, c);
            }
        }
    }
    if let Some(st) = &n.stroke {
        let color = mul_alpha(st.color, opacity);
        let width = st.widths[0] * s;
        for con in &cs {
            let pts: Vec<Pos2> = con.points.iter().map(|p| t.apply(*p)).collect();
            if con.closed {
                rc.painter.add(Shape::closed_line(pts, Stroke::new(width, color)));
            } else {
                if st.round && width > 2.0 {
                    if let (Some(a), Some(b)) = (pts.first(), pts.last()) {
                        rc.painter.circle_filled(*a, width / 2.0, color);
                        rc.painter.circle_filled(*b, width / 2.0, color);
                    }
                }
                if st.round && width > 2.0 {
                    for p in pts.iter().skip(1).take(pts.len().saturating_sub(2)) {
                        rc.painter.circle_filled(*p, width / 2.0, color);
                    }
                }
                rc.painter.add(Shape::line(pts, Stroke::new(width, color)));
            }
        }
    }
}

fn paint_icon(rc: &mut RenderCtx, n: &RNode, t: &Affine, opacity: f32) {
    let (w, h) = (n.size.x, n.size.y);
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let color = mul_alpha(n.fills.first().map(|p| p.representative()).unwrap_or(Color32::from_gray(90)), opacity);
    let s = t.scale_factor();
    if let Some(ic) = &n.icon {
        // The mask is made at the size the glyph's shorter side takes on screen (in pixels).
        let ppp = rc.egui_ctx.pixels_per_point();
        let px = crate::icons::mask_size(w.min(h) * s * ppp);
        match crate::icons::look(&rc.egui_ctx, &ic.family, &ic.name, ic.weight, px) {
            crate::icons::Look::Mask(tex, aspect) => {
                if color.a() == 0 {
                    return;
                }
                let (size, off) = crate::icons::placement(w, h, aspect);
                let corners = [pos2(off.x, off.y), pos2(off.x + size.x, off.y), pos2(off.x + size.x, off.y + size.y), pos2(off.x, off.y + size.y)];
                let uvs = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
                let mut mesh = Mesh::with_texture(tex.id());
                for (p, uv) in corners.iter().zip(uvs) {
                    mesh.vertices.push(epaint::Vertex { pos: t.apply(*p), uv, color });
                }
                mesh.add_triangle(0, 1, 2);
                mesh.add_triangle(0, 2, 3);
                rc.painter.add(Shape::mesh(mesh));
                return;
            }
            crate::icons::Look::Loading => return,
            crate::icons::Look::Missing => {}
        }
    }
    // An unknown icon: a small neutral glyph in the icon's colour.
    let r = screen_rect(t, w, h).shrink(w.min(h) * s * 0.18);
    if r.width() < 1.0 {
        return;
    }
    let sw = (w.min(h) * s * 0.09).max(1.0);
    rc.painter.rect_stroke(r, (r.width() * 0.25).min(255.0) as u8, Stroke::new(sw, color), StrokeKind::Middle);
    rc.painter.circle_filled(r.center(), sw * 0.9, color);
}

fn paint_placeholder(rc: &mut RenderCtx, n: &RNode, t: &Affine, opacity: f32) {
    let s = t.scale_factor();
    let r = screen_rect(t, n.size.x, n.size.y);
    if n.fills.is_empty() {
        rc.painter.rect_filled(r, 0.0, mul_alpha(Color32::from_rgba_unmultiplied(120, 120, 140, 30), opacity));
    }
    rc.painter.rect_stroke(r, 0.0, Stroke::new(1.0, mul_alpha(Color32::from_gray(150), opacity)), StrokeKind::Inside);
    let size = (12.0 * s).clamp(6.0, 28.0);
    if r.width() > size * 4.0 {
        rc.painter.text(
            r.center(),
            egui::Align2::CENTER_CENTER,
            format!("{} (not shown)", n.type_name),
            FontId::proportional(size),
            mul_alpha(Color32::from_gray(110), opacity),
        );
    }
}

fn paint_text(rc: &mut RenderCtx, n: &RNode, t: &Affine, opacity: f32, inset: f32) {
    let Some(ts) = &n.text else { return };
    if ts.content.is_empty() {
        return;
    }
    let s = t.scale_factor();
    let px = ts.size * s;
    let color = if n.kind == Kind::Note {
        mul_alpha(Color32::from_rgb(0x3a, 0x33, 0x1c), opacity)
    } else {
        mul_alpha(n.fills.first().map(|p| p.representative()).unwrap_or(Color32::BLACK), opacity)
    };
    let (w, h) = (n.size.x - inset * 2.0, n.size.y - inset * 2.0);
    if px < 1.2 {
        return;
    }
    if px < 3.5 {
        // Too small to read: a faint bar stands in for the line.
        let r = screen_rect(t, n.size.x, n.size.y).shrink2(vec2(0.0, (n.size.y * s * 0.3).min(px)));
        rc.painter.rect_filled(r, 0.0, color.gamma_multiply(0.25));
        return;
    }
    let wrap = match ts.growth {
        Growth::Auto => None,
        _ => Some(w),
    };
    let job = text_job(ts, color, s, wrap);
    let galley = rc.painter.layout_job(job);
    let gh = galley.size().y / s;
    let ax = match ts.align {
        TextAlign::Left => 0.0,
        TextAlign::Center => w / 2.0,
        TextAlign::Right => w,
    };
    let ay = match ts.valign {
        VAlign::Top => 0.0,
        VAlign::Middle => (h - gh) / 2.0,
        VAlign::Bottom => h - gh,
    };
    let anchor = pos2(ax + inset, ay + inset);
    let pos = t.apply(anchor);
    let angle = t.b.atan2(t.a);
    // In egui a centred galley is laid out around x = 0, so the anchor is its centre line.
    let mut shape = epaint::TextShape::new(pos, galley, color);
    if angle.abs() > 1e-4 {
        shape = shape.with_angle(angle);
    }
    rc.painter.add(shape);
}

/// Measure a text style in document units (used by layout).
pub fn measure_text(ctx: &egui::Context, t: &TextSpec, wrap: Option<f32>) -> Vec2 {
    let job = text_job(t, Color32::BLACK, 1.0, wrap);
    let g = ctx.fonts_mut(|f| f.layout_job(job));
    let mut s = g.size();
    if t.content.is_empty() {
        s.x = 1.0;
    }
    if let Some(lh) = t.line_height {
        let lines = g.rows.len().max(1) as f32;
        s.y = s.y.max(lines * lh * t.size);
    }
    s
}

/// Rectangle helper for overlay code.
pub fn node_screen_quad(cam: &Affine, n: &RNode) -> [Pos2; 4] {
    let t = cam.mul(&n.xf);
    let (w, h) = (n.size.x, n.size.y);
    [t.apply(Pos2::ZERO), t.apply(pos2(w, 0.0)), t.apply(pos2(w, h)), t.apply(pos2(0.0, h))]
}

#[allow(dead_code)]
pub fn unused(_: Vec2) {}

/// A rounded rectangle's outline in `0..w, 0..h` with `segs` pieces per corner.
fn rounded_outline(w: f32, h: f32, r: [f32; 4], segs: usize) -> Vec<Pos2> {
    use std::f32::consts::{FRAC_PI_2, PI};
    let maxr = (w.min(h) / 2.0).max(0.0);
    let r = r.map(|x| x.clamp(0.0, maxr));
    let corners = [(pos2(r[0], r[0]), r[0], PI), (pos2(w - r[1], r[1]), r[1], 1.5 * PI), (pos2(w - r[2], h - r[2]), r[2], 0.0), (pos2(r[3], h - r[3]), r[3], 0.5 * PI)];
    let mut pts = Vec::new();
    for (c, rad, a0) in corners {
        if rad <= 0.01 {
            pts.push(c);
            continue;
        }
        for i in 0..=segs {
            let a = a0 + FRAC_PI_2 * i as f32 / segs as f32;
            pts.push(pos2(c.x + rad * a.cos(), c.y + rad * a.sin()));
        }
    }
    pts
}

/// Whether a point is inside a convex polygon (either winding).
fn inside_convex(poly: &[Pos2], p: Pos2) -> bool {
    let mut sign = 0.0f32;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let c = (b - a).x * (p - a).y - (b - a).y * (p - a).x;
        if c.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = c.signum();
        } else if c.signum() != sign {
            return false;
        }
    }
    true
}

/// Cut every shape painted on `layer` since `start` to a convex polygon (screen points): each
/// shape is tessellated to triangles and every triangle clipped to the polygon. Shapes already
/// wholly inside are left as they are.
fn clip_shapes_to_polygon(rc: &mut RenderCtx, layer: egui::LayerId, start: egui::layers::ShapeIdx, poly: &[Pos2]) {
    if poly.len() < 3 {
        return;
    }
    // The polygon's winding, so "inside" is on the same side of every edge.
    let area: f32 = (0..poly.len()).map(|i| {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        a.x * b.y - b.x * a.y
    }).sum();
    let wind = area.signum();
    let ppp = rc.egui_ctx.pixels_per_point();
    let options = rc.egui_ctx.tessellation_options(|o| *o);
    // Prepared discs only speed up small circles; an empty list is allowed.
    let tex_size = rc.egui_ctx.fonts(|f| f.font_image_size());
    let mut tess = epaint::Tessellator::new(ppp, options, tex_size, Vec::new());
    let end = rc.egui_ctx.graphics_mut(|g| g.entry(layer).next_idx());
    for idx in start.0..end.0 {
        rc.egui_ctx.graphics_mut(|g| {
            g.entry(layer).mutate_shape(egui::layers::ShapeIdx(idx), |cs| {
                if matches!(cs.shape, Shape::Noop | Shape::Callback(_)) {
                    return;
                }
                let b = cs.shape.visual_bounding_rect();
                if !b.is_finite() || [b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom()].iter().all(|p| inside_convex(poly, *p)) {
                    return;
                }
                let mut leaves = Vec::new();
                flatten(std::mem::replace(&mut cs.shape, Shape::Noop), &mut leaves);
                tess.set_clip_rect(cs.clip_rect);
                let mut out = Vec::new();
                for leaf in leaves {
                    if matches!(leaf, Shape::Callback(_)) {
                        out.push(leaf);
                        continue;
                    }
                    let mut mesh = Mesh::default();
                    tess.tessellate_shape(leaf, &mut mesh);
                    let clipped = clip_mesh(&mesh, poly, wind);
                    if !clipped.is_empty() {
                        out.push(Shape::mesh(clipped));
                    }
                }
                cs.shape = Shape::Vec(out);
            });
        });
    }
}

fn flatten(shape: Shape, out: &mut Vec<Shape>) {
    match shape {
        Shape::Vec(v) => v.into_iter().for_each(|s| flatten(s, out)),
        Shape::Noop => {}
        s => out.push(s),
    }
}

/// The triangles of `mesh` cut to a convex polygon (Sutherland–Hodgman per triangle), with
/// positions, texture coordinates and colours interpolated along the cut edges.
fn clip_mesh(mesh: &Mesh, poly: &[Pos2], wind: f32) -> Mesh {
    use epaint::Vertex;
    let mut out = Mesh::with_texture(mesh.texture_id);
    let lerp = |a: &Vertex, b: &Vertex, k: f32| Vertex {
        pos: a.pos + (b.pos - a.pos) * k,
        uv: a.uv + (b.uv - a.uv) * k,
        color: lerp_color(a.color, b.color, k),
    };
    let side = |a: Pos2, b: Pos2, p: Pos2| wind * ((b - a).x * (p - a).y - (b - a).y * (p - a).x);
    for tri in mesh.indices.as_chunks::<3>().0 {
        let mut pts: Vec<Vertex> = tri.iter().map(|i| mesh.vertices[*i as usize]).collect();
        if pts.iter().all(|v| inside_convex(poly, v.pos)) {
            let base = out.vertices.len() as u32;
            out.vertices.extend(pts);
            out.indices.extend([base, base + 1, base + 2]);
            continue;
        }
        for i in 0..poly.len() {
            if pts.is_empty() {
                break;
            }
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let input = std::mem::take(&mut pts);
            for j in 0..input.len() {
                let (cur, prev) = (&input[j], &input[(j + input.len() - 1) % input.len()]);
                let (dc, dp) = (side(a, b, cur.pos), side(a, b, prev.pos));
                if dc >= 0.0 {
                    if dp < 0.0 {
                        pts.push(lerp(prev, cur, dp / (dp - dc)));
                    }
                    pts.push(*cur);
                } else if dp >= 0.0 {
                    pts.push(lerp(prev, cur, dp / (dp - dc)));
                }
            }
        }
        if pts.len() >= 3 {
            let base = out.vertices.len() as u32;
            for k in 1..pts.len() as u32 - 1 {
                out.indices.extend([base, base + k, base + k + 1]);
            }
            out.vertices.extend(pts);
        }
    }
    out
}
