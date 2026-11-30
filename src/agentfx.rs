//! Showing the person what an AI agent does on the canvas, in the app's own chat or through MCP:
//!
//! - **Working frame**: the frame an agent is building gets a 2 px
//!   outline in #607dff with rounded corners (5 px on screen), and inside it two soft blue glows
//!   (rgba(96,125,255,0.5)) circle its centre on opposite sides: glow radius 0.4 × the frame's
//!   longer side, orbit 0.5 ×, blur 0.2 ×, one turn every 2000·2π ms from a random start angle.
//!   It shows on frames with `placeholder: true`, and on every top-level frame an agent writes
//!   into while that agent is still working.
//! - **Flash**: every node an agent reads or changes gets an outline
//!   that closes in from 35 px to 5 px around it (attack 200 ms), holds (400 ms; 1500 ms for reads
//!   and other long holds), then fades (300 ms), in the agent's colour; a light band sweeps down
//!   it (after 40 ms, 300 ms per sweep, or height/350 s within 0.3..2 s for long holds). Inserts use
//!   a 1 px outline, everything else 2 px.
//! - **Agent cursor**: a pointer with the agent's name in a pill
//!   of its colour glides to what it touches and fades out once the agent is idle.

use crate::app::App;
use eframe::egui::{self, pos2, vec2, Color32, Mesh, Pos2, Rect, Shape, Stroke};
use std::collections::HashMap;

/// #607dff: the default agent colour.
pub const AGENT_BLUE: Color32 = Color32::from_rgb(0x60, 0x7d, 0xff);
/// Colours for other agents, in order of first appearance.
const OTHER_COLORS: [Color32; 6] = [
    Color32::from_rgb(0x30, 0xd1, 0x58),
    Color32::from_rgb(0xff, 0x9f, 0x0a),
    Color32::from_rgb(0xbf, 0x5a, 0xf2),
    Color32::from_rgb(0xff, 0x45, 0x3a),
    Color32::from_rgb(0x32, 0xad, 0xe6),
    Color32::from_rgb(0xff, 0x37, 0x5f),
];
/// How long an outside agent's frame keeps glowing after its last change, with no run to end it.
const IDLE_SECS: f64 = 6.0;
/// How long a cursor stays after its agent's last action once the agent isn't running.
const CURSOR_LINGER: f64 = 3.0;

struct Flash {
    node: String,
    start: f64,
    long: bool,
    stroke: f32,
    color: Color32,
}

struct Cursor {
    label: String,
    color: Color32,
    pos: Pos2,
    target: Pos2,
    appear: f64,
    last: f64,
}

struct Working {
    agent: String,
    last: f64,
    angle: f32,
}

#[derive(Default)]
pub struct AgentFx {
    flashes: Vec<Flash>,
    cursors: HashMap<String, Cursor>,
    working: HashMap<String, Working>,
    colors: HashMap<String, Color32>,
    last_paint: f64,
}

/// What an agent did to a node.
#[derive(Clone, Copy, PartialEq)]
pub enum Touch {
    Insert,
    Change,
    Read,
}

fn rand01() -> f32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(0);
    (h.finish() % 10_000) as f32 / 10_000.0
}

/// Text colour that reads on the agent colour.
fn text_on(c: Color32) -> Color32 {
    let l = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    if l > 160.0 { Color32::from_rgb(0x18, 0x18, 0x1b) } else { Color32::WHITE }
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t) * (1.0 - t)
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 { 2.0 * t * t } else { 1.0 - (-2.0 * t + 2.0).powi(2) / 2.0 }
}

impl App {
    fn agent_color(&mut self, agent: &str) -> Color32 {
        if agent == "main" {
            return AGENT_BLUE;
        }
        let n = self.fx.colors.len();
        *self.fx.colors.entry(agent.to_string()).or_insert(OTHER_COLORS[n % OTHER_COLORS.len()])
    }

    fn agent_label(&self, agent: &str) -> String {
        if agent == "main" { crate::ai::model_name(&self.ai.settings.model) } else { agent.to_string() }
    }

    /// The top-level frame holding a node (the node itself when it is top-level).
    fn top_frame(&self, id: &str) -> Option<String> {
        let path = self.doc.find_path(id)?;
        let first = *path.first()?;
        self.doc.children().get(first).map(|n| crate::doc::node_id(n).to_string())
    }

    /// An agent touched these nodes: flash them, move its cursor there and, for changes, mark
    /// their frames as being worked on.
    pub fn agent_touched(&mut self, agent: &str, ids: &[String], touch: Touch, now: f64) {
        if ids.is_empty() {
            return;
        }
        let color = self.agent_color(agent);
        for (i, id) in ids.iter().enumerate().take(64) {
            if self.doc.node_by_id(id).is_none() {
                continue;
            }
            self.fx.flashes.retain(|f| &f.node != id);
            self.fx.flashes.push(Flash {
                node: id.clone(),
                start: now + rand01() as f64 * 0.05 + i as f64 * 0.03,
                long: touch == Touch::Read,
                stroke: if touch == Touch::Insert { 1.0 } else { 2.0 },
                color,
            });
            if touch != Touch::Read {
                self.mark_working(agent, id, now);
            }
        }
        if let Some(b) = ids.iter().find_map(|id| self.node_world_bounds(id)) {
            self.move_cursor(agent, b, now);
        }
    }

    /// The frame holding this node is being built by `agent`.
    pub fn mark_working(&mut self, agent: &str, id: &str, now: f64) {
        let Some(top) = self.top_frame(id) else { return };
        let w = self.fx.working.entry(top).or_insert_with(|| Working { agent: agent.to_string(), last: now, angle: rand01() * std::f32::consts::TAU });
        w.agent = agent.to_string();
        w.last = now;
    }

    /// An agent did something without a node to show (looked at the canvas, read a guide).
    pub fn agent_poke(&mut self, agent: &str, now: f64) {
        if let Some(c) = self.fx.cursors.get_mut(agent) {
            c.last = now;
            return;
        }
        let at = self.to_world(self.canvas_rect.center());
        self.place_cursor(agent, at, now);
    }

    fn move_cursor(&mut self, agent: &str, b: Rect, now: f64) {
        // A point a little inside the top-left corner, so the pointer sits on what it touches.
        let at = pos2(b.min.x + (b.width() * 0.5).min(24.0 / self.zoom), b.min.y + (b.height() * 0.5).min(24.0 / self.zoom));
        if let Some(c) = self.fx.cursors.get_mut(agent) {
            c.target = at;
            c.last = now;
        } else {
            self.place_cursor(agent, at, now);
        }
    }

    fn place_cursor(&mut self, agent: &str, at: Pos2, now: f64) {
        let color = self.agent_color(agent);
        let label = self.agent_label(agent);
        self.fx.cursors.insert(agent.to_string(), Cursor { label, color, pos: at, target: at, appear: now, last: now });
    }

    /// An in-app agent finished: its frames stop glowing.
    pub fn agent_finished(&mut self, agent: &str, now: f64) {
        self.fx.working.retain(|_, w| w.agent != agent);
        if let Some(c) = self.fx.cursors.get_mut(agent) {
            c.last = now;
        }
    }

    fn node_world_bounds(&self, id: &str) -> Option<Rect> {
        let n = self.rnode(id)?;
        Some(n.xf.bounds_of(n.size.x, n.size.y))
    }

    fn agent_running(&self, agent: &str) -> bool {
        self.ai.active.contains(agent)
    }

    /// Draw the working frames, flashes and cursors over the canvas.
    pub fn paint_agent_fx(&mut self, painter: &egui::Painter, now: f64) {
        let dt = (now - self.fx.last_paint).clamp(0.0, 0.1) as f32;
        self.fx.last_paint = now;
        let zoom = self.zoom;
        let clip = painter.clip_rect();
        let mut animating = false;

        // Working frames: the ones agents are writing into, and `placeholder: true` frames.
        let running: Vec<String> = self.fx.working.keys().cloned().collect();
        for id in running {
            let w = &self.fx.working[&id];
            let alive = self.doc.node_by_id(&id).is_some() && (self.agent_running(&w.agent) || now - w.last < IDLE_SECS);
            if !alive {
                self.fx.working.remove(&id);
            }
        }
        let mut frames: Vec<(String, f32)> = self.fx.working.iter().map(|(id, w)| (id.clone(), w.angle)).collect();
        for n in self.doc.children() {
            if n.get("placeholder").and_then(|p| p.as_bool()) == Some(true) {
                let id = crate::doc::node_id(n).to_string();
                if !frames.iter().any(|(f, _)| f == &id) {
                    let a = (id.bytes().map(|b| b as u32).sum::<u32>() % 628) as f32 / 100.0;
                    frames.push((id, a));
                }
            }
        }
        for (id, angle) in frames {
            let Some(b) = self.node_world_bounds(&id) else { continue };
            let r = Rect::from_min_max(self.to_screen(b.min), self.to_screen(b.max));
            if !r.intersects(clip) {
                continue;
            }
            animating = true;
            let p = painter.with_clip_rect(r.intersect(clip));
            let c = r.width().max(r.height());
            let (radius, orbit, blur) = (c * 0.4, c * 0.5, c * 0.2);
            let g = angle + (now / 2.0) as f32;
            let center = r.center();
            let off = vec2(g.cos(), g.sin()) * orbit;
            glow(&p, center + off, radius, blur);
            glow(&p, center - off, radius, blur);
            painter.rect_stroke(r, 5.0, Stroke::new(2.0, AGENT_BLUE), egui::StrokeKind::Middle);
        }

        // Flashes.
        let mut keep = Vec::new();
        for f in std::mem::take(&mut self.fx.flashes) {
            let Some(b) = self.node_world_bounds(&f.node) else { continue };
            if b.width() <= 1.0 || b.height() <= 1.0 {
                continue;
            }
            let (attack, hold, release) = (0.2, if f.long { 1.5 } else { 0.4 }, 0.3);
            let t = now - f.start;
            if t >= attack + hold + release {
                continue;
            }
            animating = true;
            keep.push(f);
            let f = keep.last().unwrap();
            if t < 0.0 {
                continue;
            }
            let (alpha, grow) = if t < attack {
                let i = ease_out((t / attack) as f32);
                (i, 1.0 - i)
            } else if t < attack + hold {
                (1.0, 0.0)
            } else {
                let a = ease_in_out(((t - attack - hold) / release) as f32);
                (1.0 - a, a * 0.1)
            };
            // World units: 5 plus 30 screen pixels shrinking to nothing.
            let g = 5.0 + 30.0 * grow / zoom;
            let w = b.width() + g;
            let h = b.height() + g;
            let wr = Rect::from_center_size(b.center(), vec2(w, h));
            let sr = Rect::from_min_max(self.to_screen(wr.min), self.to_screen(wr.max));
            let corner = if b.width().min(b.height()) < 20.0 { 0.0 } else { 3.0 * zoom };
            let col = f.color.gamma_multiply(alpha);
            painter.rect_stroke(sr, corner, Stroke::new(f.stroke, col), egui::StrokeKind::Middle);
            let scan_ms = if f.long { (sr.height() as f64 / 350.0).clamp(0.3, 2.0) } else { 0.3 };
            let repeat = if f.long { 1.5 } else { 3.0 };
            if t > 0.04 {
                let a = (((t - 0.04) / scan_ms) % repeat).clamp(0.0, 1.0) as f32;
                let band = sr.height();
                let n = -band / 2.0 + (sr.height() + band) * a;
                let top = sr.top() + n - band / 2.0;
                let bottom = sr.top() + n + band / 2.0;
                let p = painter.with_clip_rect(sr.intersect(clip));
                let mut m = Mesh::default();
                let clear = Color32::TRANSPARENT;
                let tint = f.color.gamma_multiply(0.4 * alpha);
                m.colored_vertex(pos2(sr.left(), top), clear);
                m.colored_vertex(pos2(sr.right(), top), clear);
                m.colored_vertex(pos2(sr.right(), bottom), tint);
                m.colored_vertex(pos2(sr.left(), bottom), tint);
                m.add_triangle(0, 1, 2);
                m.add_triangle(0, 2, 3);
                p.add(Shape::mesh(m));
            }
        }
        self.fx.flashes = keep;

        // Cursors.
        let agents: Vec<String> = self.fx.cursors.keys().cloned().collect();
        for a in agents {
            let running = self.agent_running(&a);
            let c = self.fx.cursors.get_mut(&a).unwrap();
            let idle = now - c.last;
            if !running && idle > CURSOR_LINGER + 0.4 {
                self.fx.cursors.remove(&a);
                continue;
            }
            animating = true;
            let k = 1.0 - (-dt * 9.0).exp();
            c.pos += (c.target - c.pos) * k;
            let fade_in = ((now - c.appear) / 0.2).clamp(0.0, 1.0) as f32;
            let fade_out = if running { 1.0 } else { (1.0 - ((idle - CURSOR_LINGER) / 0.4).clamp(0.0, 1.0)) as f32 };
            let opacity = fade_in * fade_out;
            let wobble = vec2((now * 1.7).sin() as f32, (now * 2.3).cos() as f32) * 1.5;
            let (pos, color, label) = (c.pos, c.color, c.label.clone());
            let tip = self.to_screen(pos) + wobble;
            if clip.expand(40.0).contains(tip) {
                paint_cursor(painter, tip, color, &label, opacity);
            }
        }
        if animating {
            painter.ctx().request_repaint();
        }
    }
}

/// A soft round glow in rgba(96,125,255,0.5): full strength inside `radius - blur`, fading out by
/// `radius + 1.5 blur`.
fn glow(p: &egui::Painter, c: Pos2, radius: f32, blur: f32) {
    let col = Color32::from_rgba_unmultiplied(96, 125, 255, 128);
    let rings = [((radius - blur).max(0.0), col), (radius, col.gamma_multiply(0.5)), (radius + blur * 1.5, Color32::TRANSPARENT)];
    let seg = 48;
    let mut m = Mesh::default();
    m.colored_vertex(c, col);
    for (r, color) in rings {
        for i in 0..seg {
            let a = i as f32 / seg as f32 * std::f32::consts::TAU;
            m.colored_vertex(c + vec2(a.cos(), a.sin()) * r, color);
        }
    }
    for i in 0..seg as u32 {
        let j = (i + 1) % seg as u32;
        m.add_triangle(0, 1 + i, 1 + j);
        for ring in 0..2u32 {
            let a = 1 + ring * seg as u32;
            let b = a + seg as u32;
            m.add_triangle(a + i, a + j, b + j);
            m.add_triangle(a + i, b + j, b + i);
        }
    }
    p.add(Shape::mesh(m));
}

/// A pointer with the agent's name in a pill beside it.
fn paint_cursor(p: &egui::Painter, tip: Pos2, color: Color32, label: &str, opacity: f32) {
    let s = 16.0;
    let pts = vec![tip, tip + vec2(0.0, s), tip + vec2(s * 0.28, s * 0.74), tip + vec2(s * 0.72, s * 0.72)];
    let fill = color.gamma_multiply(opacity);
    p.add(Shape::convex_polygon(pts.iter().map(|q| *q + vec2(0.0, 1.0)).collect(), Color32::from_black_alpha((60.0 * opacity) as u8), Stroke::NONE));
    p.add(Shape::convex_polygon(pts, fill, Stroke::new(1.5, Color32::WHITE.gamma_multiply(opacity))));
    let font = egui::FontId::proportional(11.5);
    let galley = p.layout_no_wrap(label.to_string(), font, text_on(color).gamma_multiply(opacity));
    let at = tip + vec2(s * 0.75, s * 0.85);
    let pill = Rect::from_min_size(at, galley.size() + vec2(12.0, 6.0));
    p.rect_filled(pill.translate(vec2(0.0, 1.0)), 6.0, Color32::from_black_alpha((40.0 * opacity) as u8));
    p.rect_filled(pill, 6.0, fill);
    p.galley(at + vec2(6.0, 3.0), galley, Color32::WHITE);
}
