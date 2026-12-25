//! The properties sidebar: the selected layers' sections, in this order: Header, Component,
//! Context, Interactions, Alignment, Position, Layout, Appearance, Fill, Stroke, Typography, Note, Effects,
//! Theme, Code, Export.
//!
//! Look: each section is `pt-2 pb-2 (15px with content) pl-4 pr-3.5` under a
//! hairline of the foreground at 6%; its title row is 22 px with 11 px medium text and its icons
//! on the right; controls are 24 px tall, filled with `--control` (the foreground at 10% in dark,
//! 4.5% in light) and 4 px rounded, two to a row with 6 px between; sub-labels are 9 px muted.

use crate::actions::{self, AlignKind};
use crate::app::{App, ExportKind};
use crate::doc;
use crate::model::{color_to_hex, parse_color};
use crate::prompt_ui::{self as pu, Icon, Tone};
use crate::theme;
use crate::varpanel::{balloon, Pick};
use eframe::egui::{self, pos2, vec2, Align, Align2, Color32, FontId, Layout, Margin, Rect, RichText, Sense, Shape, Stroke, StrokeKind, UiBuilder};
use serde_json::{json, Value};
use std::ops::RangeInclusive;

mod interactions;
pub use interactions::interactions_of;

pub(crate) const ROW: f32 = 24.0;
pub(crate) const TXT: f32 = 11.0;

// ------------------------------------------------------------------ look

#[derive(Clone, Copy)]
pub(crate) struct Look {
    pub(crate) t: Tone,
    pub(crate) control: Color32,
    pub(crate) control_hover: Color32,
    pub(crate) hair: Color32,
    pub(crate) seg_on: Color32,
}

pub(crate) fn look(ui: &egui::Ui) -> Look {
    let t = pu::tone(&theme::palette(ui.visuals().dark_mode));
    if t.dark {
        Look { t, control: t.fg.gamma_multiply(0.10), control_hover: t.fg.gamma_multiply(0.14), hair: t.fg.gamma_multiply(0.06), seg_on: t.fg.gamma_multiply(0.16) }
    } else {
        Look { t, control: t.fg.gamma_multiply(0.045), control_hover: t.fg.gamma_multiply(0.085), hair: t.fg.gamma_multiply(0.06), seg_on: Color32::WHITE }
    }
}

pub(crate) fn medium(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("w500".into()))
}

/// How far to move a line of text down (negative: up) so its capitals and digits sit on the
/// middle of the box it's centred in. egui centres the whole line box, which keeps room below the
/// baseline for descenders, so a centred number reads about a pixel low beside a centred icon.
/// Measured from the drawn glyphs of "H0" and kept per font and screen scale.
pub(crate) fn ink_dy(ctx: &egui::Context, font: &FontId) -> f32 {
    let ppp = ctx.pixels_per_point();
    let key = egui::Id::unique(("ink-dy", font.size.to_bits(), format!("{:?}", font.family), ppp.to_bits(), crate::fonts::generation()));
    if let Some(v) = ctx.data(|d| d.get_temp::<f32>(key)) {
        return v;
    }
    let g = ctx.fonts_mut(|f| f.layout_no_wrap("H0".into(), font.clone(), Color32::WHITE));
    let (mut top, mut bot) = (f32::MAX, f32::MIN);
    for row in &g.rows {
        for gl in &row.row.glyphs {
            let t = row.pos.y + gl.pos.y + gl.uv_rect.offset.y;
            top = top.min(t);
            bot = bot.max(t + gl.uv_rect.size.y);
        }
    }
    let v = if top < bot { ((g.size().y - top - bot) / 2.0 * ppp).round() / ppp } else { 0.0 };
    ctx.data_mut(|d| d.insert_temp(key, v));
    v
}

/// How long the pointer rests on a field before its name shows (seconds).
pub(crate) const TIP_DELAY: f64 = 1.5;

/// The name of a field (an icon or a letter and a value) under it, once the pointer has rested on
/// `rect` for [`TIP_DELAY`]. A press, a drag or typing in it starts the wait again, so the name
/// never covers a value being changed.
pub(crate) fn slow_tip(ui: &egui::Ui, rect: Rect, id: egui::Id, text: &str) {
    if text.is_empty() {
        return;
    }
    let key = id.with("slow-tip");
    let ctx = ui.ctx();
    let (now, busy) = ui.input(|i| (i.time, i.pointer.any_down() || i.pointer.any_released()));
    let focused = ctx.memory(|m| m.focused());
    let editing = focused.and_then(|f| ctx.read_response(f)).is_some_and(|r| rect.intersects(r.rect));
    if !ui.rect_contains_pointer(rect) || busy || editing {
        ctx.data_mut(|d| d.remove::<f64>(key));
        return;
    }
    let start = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(key, || now));
    let wait = TIP_DELAY - (now - start);
    if wait > 0.0 {
        ctx.request_repaint_after_secs(wait as f32);
        return;
    }
    egui::Tooltip::always_open(ctx.clone(), ui.layer_id(), key, rect).show(|ui| {
        ui.label(text);
    });
}

/// `painter.text` with the line moved by [`ink_dy`], for text centred beside icons in a field.
pub(crate) fn text_mid(p: &egui::Painter, pos: egui::Pos2, align: Align2, text: &str, font: FontId, color: Color32) -> Rect {
    let dy = ink_dy(p.ctx(), &font);
    p.text(pos + vec2(0.0, dy), align, text, font, color)
}

/// Where a single-line text editor (or label) goes so its text lines up with [`text_mid`]:
/// `rect` moved by [`ink_dy`] for the given font.
/// It is one text line tall, so an editor placed with `ui.put` (which stretches to the rect) and
/// given no margin keeps its text in the middle.
pub(crate) fn mid_rect(ctx: &egui::Context, rect: Rect, font: &FontId) -> Rect {
    let h = ctx.fonts_mut(|f| f.row_height(font));
    Rect::from_center_size(rect.center() + vec2(0.0, ink_dy(ctx, font)), vec2(rect.width(), h))
}

/// A number without trailing zeros (at most two decimals).
fn short(n: f64) -> String {
    let s = format!("{n:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn round2(v: f32) -> f64 {
    ((v as f64) * 100.0).round() / 100.0
}

fn num_of(v: Option<&Value>) -> Option<f32> {
    v.and_then(|x| x.as_f64()).map(|x| x as f32)
}

// ------------------------------------------------------------------ icons

fn arrow(p: &egui::Painter, a: egui::Pos2, b: egui::Pos2, s: Stroke) {
    p.line_segment([a, b], s);
    let d = (b - a).normalized() * 3.2;
    let n = vec2(-d.y, d.x);
    p.line_segment([b, b - d + n], s);
    p.line_segment([b, b - d - n], s);
}

fn arc(c: egui::Pos2, r: f32, a0: f32, a1: f32) -> Vec<egui::Pos2> {
    (0..=16).map(|i| {
        let a = a0 + (a1 - a0) * i as f32 / 16.0;
        c + vec2(a.cos(), a.sin()) * r
    }).collect()
}

/// The sidebar's small line icons, drawn into `r` (16 px usually); anything else falls back to
/// the layer and tool glyphs.
pub(crate) fn ico(p: &egui::Painter, r: Rect, kind: &str, c: Color32) {
    use std::f32::consts::PI;
    let s = Stroke::new(1.3, c);
    let b = r.shrink(r.width() * 0.16);
    let cx = b.center();
    let bar = |x0: f32, x1: f32, y: f32| Rect::from_min_max(pos2(x0, y - 1.6), pos2(x1, y + 1.6));
    let vbar = |y0: f32, y1: f32, x: f32| Rect::from_min_max(pos2(x - 1.6, y0), pos2(x + 1.6, y1));
    match kind {
        "upload" => {
            p.line_segment([pos2(cx.x, b.min.y), pos2(cx.x, b.max.y - 4.0)], s);
            p.line_segment([pos2(cx.x, b.min.y), pos2(cx.x - 3.5, b.min.y + 3.5)], s);
            p.line_segment([pos2(cx.x, b.min.y), pos2(cx.x + 3.5, b.min.y + 3.5)], s);
            p.add(Shape::line(vec![pos2(b.min.x, b.max.y - 4.0), pos2(b.min.x, b.max.y), pos2(b.max.x, b.max.y), pos2(b.max.x, b.max.y - 4.0)], s));
        }
        "al-left" | "al-hcenter" | "al-right" => {
            let x = match kind { "al-left" => b.min.x, "al-right" => b.max.x, _ => cx.x };
            p.line_segment([pos2(x, b.min.y), pos2(x, b.max.y)], s);
            for (w, y) in [(b.width() * 0.75, cx.y - 2.8), (b.width() * 0.45, cx.y + 2.8)] {
                let (x0, x1) = match kind { "al-left" => (x + 2.0, x + 2.0 + w), "al-right" => (x - 2.0 - w, x - 2.0), _ => (x - w / 2.0, x + w / 2.0) };
                p.rect_stroke(bar(x0, x1, y), 1.0, Stroke::new(1.1, c), StrokeKind::Middle);
            }
        }
        "al-top" | "al-vmiddle" | "al-bottom" => {
            let y = match kind { "al-top" => b.min.y, "al-bottom" => b.max.y, _ => cx.y };
            p.line_segment([pos2(b.min.x, y), pos2(b.max.x, y)], s);
            for (h, x) in [(b.height() * 0.75, cx.x - 2.8), (b.height() * 0.45, cx.x + 2.8)] {
                let (y0, y1) = match kind { "al-top" => (y + 2.0, y + 2.0 + h), "al-bottom" => (y - 2.0 - h, y - 2.0), _ => (y - h / 2.0, y + h / 2.0) };
                p.rect_stroke(vbar(y0, y1, x), 1.0, Stroke::new(1.1, c), StrokeKind::Middle);
            }
        }
        "rotate90" => {
            let rad = b.width() * 0.42;
            let pts = arc(cx, rad, -PI * 0.5, PI);
            let end = *pts.last().unwrap();
            p.add(Shape::line(pts, s));
            p.line_segment([end, end + vec2(-2.5, -3.0)], s);
            p.line_segment([end, end + vec2(2.5, -3.0)], s);
        }
        "flip-h" => {
            p.add(Shape::dashed_line(&[pos2(cx.x, b.min.y), pos2(cx.x, b.max.y)], Stroke::new(1.0, c), 1.5, 1.5));
            p.add(Shape::closed_line(vec![pos2(cx.x - 2.0, b.min.y + 2.0), pos2(cx.x - 2.0, b.max.y - 2.0), pos2(b.min.x, b.max.y - 2.0)], s));
            p.add(Shape::convex_polygon(vec![pos2(cx.x + 2.0, b.min.y + 2.0), pos2(b.max.x, b.max.y - 2.0), pos2(cx.x + 2.0, b.max.y - 2.0)], c.gamma_multiply(0.5), s));
        }
        "flip-v" => {
            p.add(Shape::dashed_line(&[pos2(b.min.x, cx.y), pos2(b.max.x, cx.y)], Stroke::new(1.0, c), 1.5, 1.5));
            p.add(Shape::closed_line(vec![pos2(b.min.x + 2.0, cx.y - 2.0), pos2(b.max.x - 2.0, cx.y - 2.0), pos2(b.max.x - 2.0, b.min.y)], s));
            p.add(Shape::convex_polygon(vec![pos2(b.min.x + 2.0, cx.y + 2.0), pos2(b.max.x - 2.0, cx.y + 2.0), pos2(b.max.x - 2.0, b.max.y)], c.gamma_multiply(0.5), s));
        }
        "angle" => {
            p.add(Shape::line(vec![pos2(b.min.x + 1.0, b.min.y), pos2(b.min.x + 1.0, b.max.y), pos2(b.max.x, b.max.y)], s));
            p.add(Shape::line(arc(pos2(b.min.x + 1.0, b.max.y), b.width() * 0.45, -PI * 0.5, 0.0), Stroke::new(1.0, c)));
        }
        "opacity" => {
            let rad = b.width() * 0.48;
            p.circle_stroke(cx, rad, s);
            let mut pts = vec![cx + vec2(0.0, -rad)];
            pts.extend(arc(cx, rad, -PI * 0.5, PI * 0.5));
            p.add(Shape::convex_polygon(pts, c.gamma_multiply(0.55), Stroke::NONE));
        }
        "radius" => {
            let k = b.width() * 0.55;
            let mut pts = vec![pos2(b.min.x, b.max.y)];
            pts.extend(arc(pos2(b.min.x + k, b.min.y + k), k, PI, PI * 1.5));
            pts.push(pos2(b.max.x, b.min.y));
            p.add(Shape::line(pts, s));
        }
        "corners" => {
            let k = 4.0;
            for (o, dx, dy) in [(b.left_top(), 1.0, 1.0), (b.right_top(), -1.0, 1.0), (b.right_bottom(), -1.0, -1.0), (b.left_bottom(), 1.0, -1.0)] {
                p.add(Shape::line(vec![o + vec2(0.0, dy * k), o, o + vec2(dx * k, 0.0)], s));
            }
        }
        "plus" => {
            p.line_segment([pos2(cx.x, b.min.y + 1.0), pos2(cx.x, b.max.y - 1.0)], s);
            p.line_segment([pos2(b.min.x + 1.0, cx.y), pos2(b.max.x - 1.0, cx.y)], s);
        }
        "minus" => {
            p.line_segment([pos2(b.min.x + 1.0, cx.y), pos2(b.max.x - 1.0, cx.y)], s);
        }
        "eye" | "eye-off" => {
            let w = b.width() / 2.0;
            let mut top = arc(cx + vec2(0.0, w * 0.9), w * 1.35, -PI * 0.5 - 0.84, -PI * 0.5 + 0.84);
            let bottom = arc(cx - vec2(0.0, w * 0.9), w * 1.35, PI * 0.5 - 0.84, PI * 0.5 + 0.84);
            top.extend(bottom);
            p.add(Shape::closed_line(top, s));
            p.circle_stroke(cx, 1.9, s);
            if kind == "eye-off" {
                p.line_segment([b.left_top() + vec2(1.0, 1.0), b.right_bottom() - vec2(1.0, 1.0)], s);
            }
        }
        "component-outline" => {
            let k = b.width() * 0.45;
            p.add(Shape::closed_line(vec![cx + vec2(0.0, -k), cx + vec2(k, 0.0), cx + vec2(0.0, k), cx + vec2(-k, 0.0)], s));
            p.add(Shape::closed_line(vec![cx + vec2(0.0, -k * 0.4), cx + vec2(k * 0.4, 0.0), cx + vec2(0.0, k * 0.4), cx + vec2(-k * 0.4, 0.0)], Stroke::new(1.0, c)));
        }
        "chevron-down" => {
            p.add(Shape::line(vec![pos2(cx.x - 3.5, cx.y - 1.8), pos2(cx.x, cx.y + 1.8), pos2(cx.x + 3.5, cx.y - 1.8)], s));
        }
        "chevron-up" => {
            p.add(Shape::line(vec![pos2(cx.x - 3.5, cx.y + 1.8), pos2(cx.x, cx.y - 1.8), pos2(cx.x + 3.5, cx.y + 1.8)], s));
        }
        "chevron-right" => {
            p.add(Shape::line(vec![pos2(cx.x - 1.8, cx.y - 3.5), pos2(cx.x + 1.8, cx.y), pos2(cx.x - 1.8, cx.y + 3.5)], s));
        }
        "panel" => {
            p.rect_stroke(b, 2.5, s, StrokeKind::Middle);
            let x = b.max.x - b.width() * 0.36;
            p.line_segment([pos2(x, b.min.y), pos2(x, b.max.y)], s);
        }
        "flex" => {
            p.rect_stroke(b, 2.5, s, StrokeKind::Middle);
            let w = (b.width() - 6.0) / 2.0;
            for i in 0..2 {
                let x = b.min.x + 2.0 + i as f32 * (w + 2.0);
                p.rect_filled(Rect::from_min_size(pos2(x, b.min.y + 2.5), vec2(w, b.height() - 5.0)), 1.0, c.gamma_multiply(0.7));
            }
        }
        "lay-free" => {
            let k = (b.width() - 2.5) / 2.0;
            for (i, j) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                p.rect_stroke(Rect::from_min_size(b.min + vec2(i * (k + 2.5), j * (k + 2.5)), vec2(k, k)), 1.0, Stroke::new(1.1, c), StrokeKind::Middle);
            }
        }
        "lay-vert" => arrow(p, pos2(cx.x, b.min.y), pos2(cx.x, b.max.y), s),
        "lay-horz" => arrow(p, pos2(b.min.x, cx.y), pos2(b.max.x, cx.y), s),
        "gap" => {
            p.line_segment([pos2(b.min.x, b.min.y), pos2(b.min.x, b.max.y)], s);
            p.line_segment([pos2(b.max.x, b.min.y), pos2(b.max.x, b.max.y)], s);
            p.rect_filled(Rect::from_center_size(cx, vec2(2.2, b.height() * 0.6)), 1.0, c);
        }
        "pad-v" | "pad-h" | "pad-t" | "pad-r" | "pad-b" | "pad-l" => {
            p.rect_stroke(b.shrink(1.5), 1.5, Stroke::new(1.0, c.gamma_multiply(0.55)), StrokeKind::Middle);
            let ss = Stroke::new(1.8, c);
            let (t, rr, bb, l) = (b.min.y + 0.5, b.max.x - 0.5, b.max.y - 0.5, b.min.x + 0.5);
            let sides: &[u8] = match kind { "pad-v" => &[0, 2], "pad-h" => &[1, 3], "pad-t" => &[0], "pad-r" => &[1], "pad-b" => &[2], _ => &[3] };
            for side in sides {
                match side {
                    0 => p.line_segment([pos2(l + 2.0, t), pos2(rr - 2.0, t)], ss),
                    1 => p.line_segment([pos2(rr, t + 2.0), pos2(rr, bb - 2.0)], ss),
                    2 => p.line_segment([pos2(l + 2.0, bb), pos2(rr - 2.0, bb)], ss),
                    _ => p.line_segment([pos2(l, t + 2.0), pos2(l, bb - 2.0)], ss),
                };
            }
        }
        "sides" => {
            p.rect_stroke(b.shrink(0.5), 2.5, s, StrokeKind::Middle);
        }
        "gear" => {
            let rad = b.width() * 0.3;
            p.circle_stroke(cx, rad, s);
            p.circle_stroke(cx, 1.3, Stroke::new(1.0, c));
            for i in 0..8 {
                let a = i as f32 * PI / 4.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([cx + d * rad, cx + d * (b.width() * 0.5)], Stroke::new(1.8, c));
            }
        }
        "goto" | "detach" | "instance-add" => {
            let k = b.width() * 0.36;
            let o = pos2(b.min.x + k, b.max.y - k);
            let col = theme::INSTANCE;
            p.add(Shape::closed_line(vec![o + vec2(0.0, -k), o + vec2(k, 0.0), o + vec2(0.0, k), o + vec2(-k, 0.0)], Stroke::new(1.3, col)));
            match kind {
                "goto" => arrow(p, pos2(cx.x + 0.5, cx.y - 0.5), b.right_top(), s),
                "detach" => {
                    p.line_segment([pos2(cx.x + 1.0, b.min.y + 1.0), b.right_top() + vec2(-1.0, 5.0)], s);
                    p.line_segment([pos2(cx.x + 2.0, b.min.y + 5.0), pos2(b.max.x - 4.0, b.min.y)], s);
                }
                _ => {
                    let q = b.right_top() + vec2(-3.0, 3.0);
                    p.line_segment([q - vec2(3.0, 0.0), q + vec2(3.0, 0.0)], s);
                    p.line_segment([q - vec2(0.0, 3.0), q + vec2(0.0, 3.0)], s);
                }
            }
        }
        "ta-left" | "ta-center" | "ta-right" => {
            for (i, w) in [1.0, 0.62, 0.85].iter().enumerate() {
                let y = b.min.y + 2.0 + i as f32 * (b.height() - 4.0) / 2.0;
                let len = b.width() * w;
                let x0 = match kind { "ta-left" => b.min.x, "ta-right" => b.max.x - len, _ => cx.x - len / 2.0 };
                p.line_segment([pos2(x0, y), pos2(x0 + len, y)], s);
            }
        }
        "grow-auto" => {
            arrow(p, pos2(cx.x, cx.y), pos2(b.min.x, cx.y), s);
            arrow(p, pos2(cx.x, cx.y), pos2(b.max.x, cx.y), s);
        }
        "grow-height" => {
            p.line_segment([pos2(b.min.x, b.min.y), pos2(b.max.x, b.min.y)], s);
            arrow(p, pos2(cx.x, b.min.y + 2.0), pos2(cx.x, b.max.y), s);
        }
        "grow-fixed" => {
            p.rect_stroke(b.shrink(1.0), 1.5, s, StrokeKind::Middle);
        }
        "font-size" => {
            p.text(cx, Align2::CENTER_CENTER, "Aa", FontId::proportional(r.height() * 0.62), c);
        }
        "line-height" => {
            p.line_segment([pos2(b.min.x, b.min.y), pos2(b.max.x, b.min.y)], s);
            p.line_segment([pos2(b.min.x, b.max.y), pos2(b.max.x, b.max.y)], s);
            p.text(cx, Align2::CENTER_CENTER, "A", FontId::proportional(r.height() * 0.5), c);
        }
        "letters" => {
            // The letter above, the arrows below, the pair centred on the icon's middle.
            let ay = cx.y + r.height() * 0.25;
            text_mid(p, cx - vec2(0.0, r.height() * 0.18), Align2::CENTER_CENTER, "A", FontId::proportional(r.height() * 0.5), c);
            arrow(p, pos2(cx.x, ay), pos2(b.min.x, ay), Stroke::new(1.0, c));
            arrow(p, pos2(cx.x, ay), pos2(b.max.x, ay), Stroke::new(1.0, c));
        }
        "blur" => {
            for (i, a) in [1.0f32, 0.6, 0.3].iter().enumerate() {
                p.circle_stroke(cx, b.width() * 0.18 + i as f32 * 2.0, Stroke::new(1.1, c.gamma_multiply(*a)));
            }
        }
        other => crate::panels::glyph(p, r, other, c),
    }
}

// ------------------------------------------------------------------ controls

/// Open a section: the hairline above it, then its padded body.
fn sec_open(ui: &mut egui::Ui) -> egui::frame::Prepared {
    let lk = look(ui);
    let y = ui.cursor().min.y;
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, lk.hair));
    let mut prep = egui::Frame::new().inner_margin(Margin { left: 16, right: 14, top: 8, bottom: 8 }).begin(ui);
    let c = &mut prep.content_ui;
    c.set_width(c.available_width());
    c.spacing_mut().item_spacing = vec2(6.0, 6.0);
    prep
}

/// Close a section, with 15 px under its controls when it has any (`has-[>:nth-child(2)]:pb-[15px]`).
fn sec_close(mut prep: egui::frame::Prepared, ui: &mut egui::Ui) {
    if prep.content_ui.min_rect().height() > 23.0 {
        prep.content_ui.add_space(1.0);
    }
    prep.end(ui);
}

/// A section's title row: the title and, on the right, icon buttons (glyph, tooltip,
/// active). Returns their responses, left to right.
fn head(ui: &mut egui::Ui, title: &str, icons: &[(&str, &str, bool)]) -> Vec<egui::Response> {
    let lk = look(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let room = rect.width() - icons.len() as f32 * 24.0;
    let mut job = egui::text::LayoutJob::simple_singleline(title.to_string(), medium(TXT), lk.t.fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(20.0));
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(rect.min.x, rect.center().y - g.size().y / 2.0), g, lk.t.fg);
    let mut out = Vec::new();
    let mut x = rect.max.x - icons.len() as f32 * 24.0 + 2.0;
    for (g, tip, active) in icons {
        let r = Rect::from_min_size(pos2(x, rect.min.y), vec2(22.0, 22.0));
        out.push(ibtn_at(ui, r, g, *active, tip));
        x += 24.0;
    }
    out
}

fn ibtn_at(ui: &mut egui::Ui, r: Rect, glyph: &str, active: bool, tip: &str) -> egui::Response {
    let lk = look(ui);
    let resp = ui.interact(r, ui.auto_id_with(("ibtn", glyph, tip)), Sense::click());
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Id::unique(("sb-menu", tip)));
    if active {
        ui.painter().rect_filled(r, 4.0, theme::SELECTION.gamma_multiply(0.22));
    } else if resp.hovered() || open {
        ui.painter().rect_filled(r, 4.0, lk.control);
    }
    let c = if active { theme::SELECTION } else if resp.hovered() { lk.t.fg } else { lk.t.fg.gamma_multiply(0.8) };
    ico(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), glyph, c);
    resp.on_hover_text(tip)
}

/// A 22 px icon button.
fn ibtn(ui: &mut egui::Ui, glyph: &str, active: bool, tip: &str) -> egui::Response {
    let (r, _) = ui.allocate_exact_size(vec2(22.0, ROW), Sense::hover());
    ibtn_at(ui, Rect::from_center_size(r.center(), vec2(22.0, 22.0)), glyph, active, tip)
}

/// A 9 px muted label over a control.
fn sub(ui: &mut egui::Ui, text: &str) {
    let lk = look(ui);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 11.0), Sense::hover());
    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, text, FontId::proportional(9.0), lk.t.muted_fg);
    ui.add_space(-2.0);
}

/// `n` equal columns 6 px apart (`grid grid-cols-2 gap-1.5`); `f` fills column `i`.
fn cols(ui: &mut egui::Ui, n: usize, mut f: impl FnMut(&mut egui::Ui, usize)) {
    ui.columns(n, |c| {
        for (i, col) in c.iter_mut().enumerate() {
            col.spacing_mut().item_spacing = vec2(6.0, 6.0);
            f(col, i);
        }
    });
}

/// Controls with an action icon on their right: the body gets the width minus 28 px.
fn with_action<R>(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui), action: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let w = ui.available_width() - 28.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            body(ui);
        });
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            action(ui)
        })
        .inner
    })
    .inner
}

/// A number you can drag sideways or click to type, drawn left-aligned (egui's DragValue centres
/// its text). Returns its response (hovered, focused
/// while typing) and the new value. Typing commits on Enter or when it loses focus; Esc cancels.
#[allow(clippy::too_many_arguments)]
fn num_input(ui: &mut egui::Ui, size: egui::Vec2, value: f32, speed: f32, range: RangeInclusive<f32>, shown: &str, color: Color32, align_right: bool) -> (egui::Response, Option<f32>) {
    let id = ui.auto_id_with("sb-num");
    let font = FontId::proportional(TXT);
    let mut out = None;
    let editing: Option<String> = ui.data(|d| d.get_temp::<String>(id));
    if let Some(mut buf) = editing {
        let te_id = id.with("te");
        let fresh = !ui.memory(|m| m.has_focus(te_id)) && ui.data(|d| d.get_temp::<bool>(id.with("fresh")).unwrap_or(false));
        let (slot, _) = ui.allocate_exact_size(size, Sense::hover());
        let r = ui.put(mid_rect(ui.ctx(), slot, &font), egui::TextEdit::singleline(&mut buf).id(te_id).frame(egui::Frame::NONE).margin(Margin::ZERO).font(font).text_color(color).align(if align_right { egui::Align2::RIGHT_TOP } else { egui::Align2::LEFT_TOP }));
        if fresh {
            r.request_focus();
            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), te_id) {
                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(buf.chars().count()))));
                st.store(ui.ctx(), te_id);
            }
            ui.data_mut(|d| d.insert_temp(id.with("fresh"), false));
        }
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if esc || (r.lost_focus() && !fresh) {
            if !esc {
                let t: String = buf.chars().filter(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | ',')).collect();
                if let Ok(v) = t.replace(',', ".").parse::<f32>() {
                    out = Some(v.clamp(*range.start(), *range.end()));
                }
            }
            ui.data_mut(|d| d.remove::<String>(id));
        } else {
            ui.data_mut(|d| d.insert_temp(id, buf));
        }
        return (r, out);
    }
    let (rect, r) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let pos = if align_right { rect.right_center() } else { rect.left_center() };
    text_mid(ui.painter(), pos, if align_right { Align2::RIGHT_CENTER } else { Align2::LEFT_CENTER }, shown, font, if ui.is_enabled() { color } else { color.gamma_multiply(0.45) });
    if !ui.is_enabled() {
        return (r, None);
    }
    let r = r.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    if r.drag_started() {
        ui.data_mut(|d| d.insert_temp(id.with("drag"), (value, 0.0f32)));
    }
    if r.dragged() {
        let (start, acc) = ui.data(|d| d.get_temp::<(f32, f32)>(id.with("drag"))).unwrap_or((value, 0.0));
        let acc = acc + r.drag_delta().x;
        ui.data_mut(|d| d.insert_temp(id.with("drag"), (start, acc)));
        let v = (start + acc * speed).clamp(*range.start(), *range.end());
        if (v - value).abs() > f32::EPSILON {
            out = Some(v);
        }
    }
    if r.clicked() {
        let raw = if (value - value.round()).abs() < 1e-4 { format!("{}", value.round() as i64) } else { short(value as f64) };
        ui.data_mut(|d| {
            d.insert_temp(id, raw);
            d.insert_temp(id.with("fresh"), true);
        });
        ui.ctx().request_repaint();
    }
    (r, out)
}

/// What a number field shows at its left: a letter, an icon, or nothing.
#[derive(Clone, Copy)]
enum Pre<'a> {
    L(&'a str),
    G(&'a str),
}

/// What a number field (or the variable picker beside it) changed.
enum NumEdit {
    Num(f32),
    Bind(String),
    /// Back to a plain number: the value it shows now.
    Unbind(f32),
}

/// A field that can be bound to a number variable: its picker id, the document's number
/// variables, and the variable it's bound to now.
type Bind<'a> = Option<(&'a str, &'a [(String, Value)], Option<&'a str>)>;

/// The number field: a 24 px filled box with a letter or icon, the number (drag it
/// or click to type) and an optional suffix; with `bind`, the variable picker at its right end
/// (on hover, or always while bound; a bound number is the variable's value in the instance
/// purple, and typing a number replaces the variable). `tip` names it under the field after the
/// pointer rests on it ([`slow_tip`]).
#[allow(clippy::too_many_arguments)]
fn field(ui: &mut egui::Ui, tip: &str, pre: Pre, value: f32, speed: f32, range: RangeInclusive<f32>, suffix: &str, bind: Bind, enabled: bool, mixed: bool) -> Option<NumEdit> {
    let lk = look(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let hov = enabled && ui.rect_contains_pointer(rect);
    ui.painter().rect_filled(rect, 4.0, if hov { lk.control_hover } else { lk.control });
    let mut c = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(6.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
    if !enabled {
        c.disable();
    }
    c.spacing_mut().item_spacing.x = 4.0;
    let muted = lk.t.muted_fg;
    match pre {
        Pre::L(l) => {
            let (r, _) = c.allocate_exact_size(vec2(9.0, ROW), Sense::hover());
            text_mid(c.painter(), r.center(), Align2::CENTER_CENTER, l, FontId::proportional(10.0), muted);
        }
        Pre::G(g) => {
            let (r, _) = c.allocate_exact_size(vec2(14.0, ROW), Sense::hover());
            ico(c.painter(), Rect::from_center_size(r.center(), vec2(14.0, 14.0)), g, muted);
        }
    }
    let bound = bind.and_then(|b| b.2);
    let room = c.available_width() - if bind.is_some() { 22.0 } else { 0.0 };
    let mut out = None;
    let shown = if mixed { "Mixed".to_string() } else { format!("{}{suffix}", short(value as f64)) };
    let (r, nv) = num_input(&mut c, vec2(room.max(10.0), ROW), value, speed, range, &shown, if bound.is_some() { theme::INSTANCE } else { lk.t.fg }, false);
    if let Some(v) = nv {
        out = Some(NumEdit::Num(v));
    }
    if let Some(n) = bound {
        let _ = r.clone().on_hover_text(format!("Variable: {n} (type a number to replace it)"));
    }
    if let Some((id, list, bound)) = bind {
        match balloon(&mut c, id, "number", list, bound, ROW) {
            Some(Pick::Bind(n)) => out = Some(NumEdit::Bind(n)),
            Some(Pick::Unbind) if bound.is_some() => out = Some(NumEdit::Unbind(value)),
            _ => {}
        }
    }
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, theme::SELECTION), StrokeKind::Inside);
    }
    slow_tip(ui, rect, ui.auto_id_with(("field-tip", tip)), tip);
    out
}

/// A number field's edit as the JSON value to store (rounded number or `"$name"`).
fn num_json(e: NumEdit) -> Value {
    match e {
        NumEdit::Num(v) | NumEdit::Unbind(v) => json!(round2(v)),
        NumEdit::Bind(n) => json!(format!("${n}")),
    }
}

/// A small checkbox with a 10 px label.
fn check(ui: &mut egui::Ui, label: &str, on: bool, tint: Option<Color32>) -> Option<bool> {
    let lk = look(ui);
    let g = ui.painter().layout_no_wrap(label.to_string(), FontId::proportional(10.0), lk.t.fg);
    let w = (16.0 + 5.0 + g.size().x).min(ui.available_width());
    let (rect, r) = ui.allocate_exact_size(vec2(w, 18.0), Sense::click());
    let b = Rect::from_min_size(pos2(rect.min.x, rect.center().y - 8.0), vec2(16.0, 16.0));
    let p = ui.painter();
    if on {
        p.rect_filled(b, 4.0, lk.t.primary);
        pu::icon(p, Icon::Check, b.shrink(2.5), lk.t.primary_fg);
    } else {
        p.rect_filled(b, 4.0, if r.hovered() { lk.control_hover } else { lk.control });
        p.rect_stroke(b, 4.0, Stroke::new(1.0, lk.t.border), StrokeKind::Inside);
    }
    p.galley(pos2(b.max.x + 5.0, rect.center().y - g.size().y / 2.0 + ink_dy(ui.ctx(), &FontId::proportional(10.0))), g, tint.unwrap_or(lk.t.fg));
    r.clicked().then_some(!on)
}

/// A radio dot; true when clicked.
fn radio(ui: &mut egui::Ui, on: bool) -> bool {
    let lk = look(ui);
    let (rect, r) = ui.allocate_exact_size(vec2(14.0, ROW), Sense::click());
    let c = rect.center();
    let p = ui.painter();
    if on {
        p.circle_filled(c, 6.5, lk.t.primary);
        p.circle_filled(c, 2.5, lk.t.primary_fg);
    } else {
        p.circle_filled(c, 6.5, if r.hovered() { lk.control_hover } else { lk.control });
        p.circle_stroke(c, 6.0, Stroke::new(1.0, lk.t.border));
    }
    r.clicked()
}

/// Icon buttons sharing one 24 px filled track; returns the one clicked.
fn bgroup(ui: &mut egui::Ui, items: &[(&str, &str)]) -> Option<usize> {
    let lk = look(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, lk.control);
    let w = rect.width() / items.len().max(1) as f32;
    let mut hit = None;
    for (i, (g, tip)) in items.iter().enumerate() {
        let r = Rect::from_min_size(pos2(rect.min.x + i as f32 * w, rect.min.y), vec2(w, ROW));
        let resp = ui.interact(r, ui.auto_id_with(("bgroup", g, i)), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(r, 4.0, lk.control_hover);
        }
        ico(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), g, lk.t.fg);
        if resp.on_hover_text(*tip).clicked() {
            hit = Some(i);
        }
    }
    hit
}

/// Segmented icon toggles in a filled track; returns the one clicked.
fn seg(ui: &mut egui::Ui, items: &[(&str, &str)], active: Option<usize>) -> Option<usize> {
    let lk = look(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, lk.control);
    let inner = rect.shrink(1.0);
    let n = items.len().max(1) as f32;
    let w = (inner.width() - (n - 1.0)) / n;
    let mut hit = None;
    for (i, (g, tip)) in items.iter().enumerate() {
        let r = Rect::from_min_size(pos2(inner.min.x + i as f32 * (w + 1.0), inner.min.y), vec2(w, inner.height()));
        let resp = ui.interact(r, ui.auto_id_with(("seg", g, i)), Sense::click());
        let on = active == Some(i);
        if on {
            ui.painter().rect_filled(r, 3.5, lk.seg_on);
        }
        let c = if on || resp.hovered() { lk.t.fg } else { lk.t.fg.gamma_multiply(0.7) };
        ico(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), g, c);
        if resp.on_hover_text(*tip).clicked() {
            hit = Some(i);
        }
    }
    hit
}

/// A filled dropdown: the current choice and a chevron; returns the option picked.
fn dropdown(ui: &mut egui::Ui, id: &str, current: &str, options: &[&str], selected: Option<usize>, enabled: bool) -> Option<usize> {
    dropdown_tip(ui, id, "", current, options, selected, enabled)
}

/// [`dropdown`] with a name shown under it after the pointer rests on it ([`slow_tip`]), for
/// dropdowns without a label above.
/// The icon field: the icon's name and a chevron; a click opens the icon list of `family` (a
/// search box, how many icons match, and a grid of them, the current one checked).
fn icon_picker(ui: &mut egui::Ui, family: &str, current: &str) -> Option<String> {
    const COLS: usize = 6;
    const CELL: f32 = 44.0;
    let lk = look(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let pid = egui::Id::unique("sb-icon-picker");
    let qid = pid.with("query");
    let open = egui::Popup::is_id_open(ui.ctx(), pid);
    let p = ui.painter();
    p.rect_filled(rect, 4.0, if resp.hovered() || open { lk.control_hover } else { lk.control });
    let shown = if current.is_empty() { "None" } else { current };
    let mut job = egui::text::LayoutJob::simple_singleline(shown.to_string(), FontId::proportional(TXT), lk.t.fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 30.0).max(10.0));
    let g = p.layout_job(job);
    p.galley(pos2(rect.min.x + 8.0, rect.center().y - g.size().y / 2.0 + ink_dy(ui.ctx(), &FontId::proportional(TXT))), g, lk.t.fg);
    ico(p, Rect::from_center_size(pos2(rect.max.x - 11.0, rect.center().y), vec2(14.0, 14.0)), "chevron-down", lk.t.muted_fg);
    if !open {
        slow_tip(ui, rect, pid, "Icon");
    }
    if resp.clicked() && !open {
        ui.data_mut(|d| d.insert_temp(qid, String::new()));
    }
    let mut out = None;
    let width = COLS as f32 * CELL + 16.0;
    egui::Popup::menu(&resp)
        .id(pid)
        .frame(pu::menu_frame(&lk.t).inner_margin(egui::Margin::same(0)))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(egui::RectAlign::LEFT_START)
        .gap(12.0)
        .width(width)
        .show(|ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let mut q: String = ui.data_mut(|d| d.get_temp(qid)).unwrap_or_default();
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut q).hint_text("Search icons...").frame(egui::Frame::NONE).font(FontId::proportional(12.0)).desired_width(f32::INFINITY));
                if !r.has_focus() && q.is_empty() {
                    r.request_focus();
                }
            });
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, lk.t.border));
            let list = crate::icons::search(family, &q);
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 6, bottom: 4 }).show(ui, |ui| {
                ui.label(egui::RichText::new(format!("{} icons", list.len())).size(11.0).color(lk.t.muted_fg));
            });
            let rows = list.len().div_ceil(COLS);
            egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 0, bottom: 8 }).show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show_rows(ui, CELL, rows, |ui, range| {
                    for row in range {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            for name in list.iter().skip(row * COLS).take(COLS) {
                                let (r, cr) = ui.allocate_exact_size(vec2(CELL, CELL), Sense::click());
                                let on = *name == current;
                                if cr.hovered() || on {
                                    ui.painter().rect_filled(r.shrink(2.0), 4.0, lk.control_hover);
                                }
                                crate::icons::paint_ui(ui.painter(), Rect::from_center_size(r.center(), vec2(20.0, 20.0)), family, name, lk.t.fg);
                                if on {
                                    ico(ui.painter(), Rect::from_center_size(r.right_top() + vec2(-8.0, 8.0), vec2(10.0, 10.0)), "check", crate::theme::SELECTION);
                                }
                                if cr.on_hover_text(*name).clicked() {
                                    out = Some(name.to_string());
                                    ui.close();
                                }
                            }
                        });
                    }
                });
            });
            ui.data_mut(|d| d.insert_temp(qid, q));
        });
    out
}

fn dropdown_tip(ui: &mut egui::Ui, id: &str, tip: &str, current: &str, options: &[&str], selected: Option<usize>, enabled: bool) -> Option<usize> {
    let lk = look(ui);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
    let pid = egui::Id::unique(("sb-dropdown", id));
    let open = egui::Popup::is_id_open(ui.ctx(), pid);
    let p = ui.painter();
    p.rect_filled(rect, 4.0, if enabled && (resp.hovered() || open) { lk.control_hover } else { lk.control });
    let fg = if enabled { lk.t.fg } else { lk.t.muted_fg.gamma_multiply(0.7) };
    let mut job = egui::text::LayoutJob::simple_singleline(current.to_string(), FontId::proportional(TXT), fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 30.0).max(10.0));
    let g = p.layout_job(job);
    p.galley(pos2(rect.min.x + 8.0, rect.center().y - g.size().y / 2.0 + ink_dy(ui.ctx(), &FontId::proportional(TXT))), g, fg);
    ico(p, Rect::from_center_size(pos2(rect.max.x - 11.0, rect.center().y), vec2(14.0, 14.0)), "chevron-down", lk.t.muted_fg);
    if !open {
        slow_tip(ui, rect, pid, tip);
    }
    let mut out = None;
    if enabled {
        egui::Popup::menu(&resp).id(pid).frame(pu::menu_frame(&lk.t)).align(egui::RectAlign::BOTTOM_START).gap(4.0).width(rect.width().max(150.0)).show(|ui| {
            ui.set_min_width(rect.width().max(150.0));
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, o) in options.iter().enumerate() {
                if pu::menu_item(ui, &lk.t, None, o, None, None, Some(i) == selected, true).clicked() {
                    out = Some(i);
                    ui.close();
                }
            }
        });
    }
    out
}

/// A full-width filled button.
pub(crate) fn wbtn(ui: &mut egui::Ui, label: &str, enabled: bool) -> egui::Response {
    wbtn_icon(ui, None, label, enabled)
}

pub(crate) fn wbtn_icon(ui: &mut egui::Ui, glyph: Option<&str>, label: &str, enabled: bool) -> egui::Response {
    let lk = look(ui);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
    ui.painter().rect_filled(rect, 4.0, if enabled && resp.hovered() { lk.control_hover } else { lk.control });
    let fg = if enabled { lk.t.fg } else { lk.t.muted_fg.gamma_multiply(0.7) };
    let g = ui.painter().layout_no_wrap(label.to_string(), medium(TXT), fg);
    let iw = if glyph.is_some() { 18.0 } else { 0.0 };
    let x = rect.center().x - (g.size().x + iw) / 2.0;
    if let Some(gl) = glyph {
        ico(ui.painter(), Rect::from_center_size(pos2(x + 7.0, rect.center().y), vec2(14.0, 14.0)), gl, fg);
    }
    ui.painter().galley(pos2(x + iw, rect.center().y - g.size().y / 2.0 + ink_dy(ui.ctx(), &medium(TXT))), g, fg);
    resp
}

/// A filled single-line text box; returns the new text when it changed.
fn text_box(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, text: &str, hint: &str, color: Option<Color32>, right_room: f32) -> Option<String> {
    let lk = look(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width() - right_room, ROW), Sense::hover());
    let hov = ui.rect_contains_pointer(rect);
    ui.painter().rect_filled(rect, 4.0, if hov { lk.control_hover } else { lk.control });
    let mut s = text.to_string();
    let mut c = ui.new_child(UiBuilder::new().max_rect(mid_rect(ui.ctx(), rect.shrink2(vec2(8.0, 0.0)), &FontId::proportional(TXT))).layout(Layout::left_to_right(Align::Center)));
    let r = c.add(
        egui::TextEdit::singleline(&mut s)
            .id(egui::Id::unique(("sb-text", id)))
            .frame(egui::Frame::NONE)
            .font(FontId::proportional(TXT))
            .text_color(color.unwrap_or(lk.t.fg))
            .hint_text(RichText::new(hint).color(lk.t.muted_fg))
            .desired_width(f32::INFINITY),
    );
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, theme::SELECTION), StrokeKind::Inside);
    }
    r.changed().then_some(s)
}

/// A filled multi-line text area (the Context box: 56 to 80 px tall, then it scrolls).
fn text_area(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, text: &str, hint: &str) -> Option<String> {
    let lk = look(ui);
    let edit_id = egui::Id::unique(("sb-area", &id));
    let mut s = text.to_string();
    let mut changed = false;
    let fr = egui::Frame::new().fill(lk.control).corner_radius(4).inner_margin(Margin::symmetric(8, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt(edit_id.with("scroll")).max_height(68.0).min_scrolled_height(44.0).show(ui, |ui| {
            let r = ui.add(
                egui::TextEdit::multiline(&mut s)
                    .id(edit_id)
                    .frame(egui::Frame::NONE)
                    .font(FontId::proportional(TXT))
                    .text_color(lk.t.fg)
                    .hint_text(RichText::new(hint).color(lk.t.muted_fg))
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            changed = r.changed();
            r.has_focus()
        })
        .inner
    });
    if fr.inner {
        ui.painter().rect_stroke(fr.response.rect, 4.0, Stroke::new(1.0, theme::SELECTION), StrokeKind::Inside);
    }
    changed.then_some(s)
}

/// A popup menu of plain choices under an icon button's response; returns the one picked.
fn icon_menu(resp: &egui::Response, ui: &egui::Ui, id: &str, options: &[&str]) -> Option<usize> {
    let lk = look(ui);
    let mut out = None;
    egui::Popup::menu(resp).id(egui::Id::unique(("sb-menu", id))).frame(pu::menu_frame(&lk.t)).align(egui::RectAlign::BOTTOM_END).gap(4.0).width(170.0).show(|ui| {
        ui.set_min_width(170.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, o) in options.iter().enumerate() {
            if pu::menu_item(ui, &lk.t, None, o, None, None, false, true).clicked() {
                out = Some(i);
                ui.close();
            }
        }
    });
    out
}

// ------------------------------------------------------------------ colour rows

/// What a colour row changed.
enum ColorEdit {
    Color(Color32),
    Bind(String),
    /// Back to a plain colour: the one it shows now.
    Unbind(Color32),
}

impl ColorEdit {
    fn json(&self) -> Value {
        match self {
            ColorEdit::Color(c) | ColorEdit::Unbind(c) => json!(color_to_hex(*c)),
            ColorEdit::Bind(n) => json!(format!("${n}")),
        }
    }
}

/// The label part of a paint row.
enum PaintLabel<'a> {
    /// A plain colour (its hex is editable) or a variable (its name in purple).
    Color { var: Option<&'a str>, vars: &'a [(String, Value)] },
    /// Any other paint, by name; clicking it offers these kinds.
    Kind { name: &'a str, options: &'a [&'a str], selected: usize },
}

#[derive(Default)]
struct RowOut {
    color: Option<ColorEdit>,
    kind: Option<usize>,
    opacity: Option<f32>,
    eye: bool,
    remove: bool,
}

/// One paint row (fills, stroke, effect colours): a filled box with the swatch, the hex or the
/// variable's name (or the paint's kind), the variable picker and the opacity; then, outside the
/// box, the eye and the remove buttons when asked for.
#[allow(clippy::too_many_arguments)]
fn paint_row(ui: &mut egui::Ui, salt: &str, tip: &str, color: Color32, label: PaintLabel, opacity: Option<f32>, eye: Option<bool>, removable: bool) -> RowOut {
    let lk = look(ui);
    let mut out = RowOut::default();
    let extra = eye.map(|_| 24.0).unwrap_or(0.0) + if removable { 24.0 } else { 0.0 };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width() - extra, ROW), Sense::hover());
        let hov = ui.rect_contains_pointer(rect);
        ui.painter().rect_filled(rect, 4.0, if hov { lk.control_hover } else { lk.control });
        let mut c = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(5.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
        c.spacing_mut().item_spacing.x = 6.0;
        c.spacing_mut().interact_size = vec2(14.0, 14.0);
        let mut col = color;
        if egui::widgets::color_picker::color_edit_button_srgba(&mut c, &mut col, egui::color_picker::Alpha::OnlyBlend).changed() {
            out.color = Some(ColorEdit::Color(col));
        }
        let pct_w = if opacity.is_some() { 40.0 } else { 0.0 };
        // The name of the row over the swatch and its label; the opacity has its own.
        let main = Rect::from_min_max(rect.min, pos2(rect.max.x - if opacity.is_some() { pct_w + 6.0 } else { 0.0 }, rect.max.y));
        slow_tip(&c, main, egui::Id::unique(("paint-tip", salt)), tip);
        match label {
            PaintLabel::Color { var, vars } => {
                let room = c.available_width() - pct_w - 24.0;
                match var {
                    Some(v) => {
                        let (slot, _) = c.allocate_exact_size(vec2(room.max(10.0), ROW), Sense::hover());
                        let mut lu = c.new_child(UiBuilder::new().max_rect(mid_rect(c.ctx(), slot, &FontId::proportional(TXT))).layout(Layout::left_to_right(Align::Center)));
                        lu.add(egui::Label::new(RichText::new(v).size(TXT).color(theme::INSTANCE)).truncate()).on_hover_text(format!("Variable: {v} (picking a colour replaces it)"));
                    }
                    None => {
                        // While typing, the text lives in memory so half-typed hex isn't reset.
                        let hid = egui::Id::unique(("sb-hex", salt));
                        let focused = c.memory(|m| m.has_focus(hid));
                        let mut hex = match focused.then(|| c.data(|d| d.get_temp::<String>(hid.with("buf")))).flatten() {
                            Some(b) => b,
                            None => {
                                let mut h = color_to_hex(col).trim_start_matches('#').to_uppercase();
                                if h.len() == 8 && h.ends_with("FF") {
                                    h.truncate(6);
                                }
                                h
                            }
                        };
                        let font = FontId::proportional(TXT);
                        let (slot, _) = c.allocate_exact_size(vec2(room.max(10.0), ROW), Sense::hover());
                        let r = c.put(mid_rect(c.ctx(), slot, &font), egui::TextEdit::singleline(&mut hex).id(hid).frame(egui::Frame::NONE).margin(Margin::symmetric(4, 0)).font(font).text_color(lk.t.fg).desired_width(room.max(10.0)));
                        c.data_mut(|d| d.insert_temp(hid.with("buf"), hex.clone()));
                        if r.changed() {
                            if let Some(nc) = parse_color(&format!("#{}", hex.trim_start_matches('#'))) {
                                out.color = Some(ColorEdit::Color(nc));
                            }
                        }
                    }
                }
                match balloon(&mut c, ("color", salt), "color", vars, var, ROW) {
                    Some(Pick::Bind(n)) => out.color = Some(ColorEdit::Bind(n)),
                    Some(Pick::Unbind) if var.is_some() => out.color = Some(ColorEdit::Unbind(color)),
                    _ => {}
                }
            }
            PaintLabel::Kind { name, options, selected } => {
                let room = c.available_width() - pct_w;
                let (r, resp) = c.allocate_exact_size(vec2(room.max(10.0), ROW), Sense::click());
                text_mid(c.painter(), r.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(TXT), lk.t.fg);
                let pid = egui::Id::unique(("sb-kind", salt));
                egui::Popup::menu(&resp).id(pid).frame(pu::menu_frame(&lk.t)).align(egui::RectAlign::BOTTOM_START).gap(4.0).width(150.0).show(|ui| {
                    ui.set_min_width(150.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, o) in options.iter().enumerate() {
                        if pu::menu_item(ui, &lk.t, None, o, None, None, i == selected, true).clicked() {
                            out.kind = Some(i);
                            ui.close();
                        }
                    }
                });
            }
        }
        if let Some(op) = opacity {
            let v = (op * 100.0).round();
            let (sep, _) = c.allocate_exact_size(vec2(1.0, ROW), Sense::hover());
            c.painter().vline(sep.center().x, sep.y_range().shrink(5.0), Stroke::new(1.0, lk.t.fg.gamma_multiply(0.12)));
            if let (_, Some(nv)) = num_input(&mut c, vec2(pct_w - 11.0, ROW), v, 0.5, 0.0..=100.0, &format!("{} %", short(v as f64)), lk.t.fg, true) {
                out.opacity = Some((nv / 100.0).clamp(0.0, 1.0));
            }
            let op_rect = Rect::from_min_max(pos2(sep.min.x, rect.min.y), rect.max);
            slow_tip(&c, op_rect, egui::Id::unique(("paint-tip-op", salt)), "Opacity");
        }
        if let Some(on) = eye {
            out.eye = ibtn(ui, if on { "eye" } else { "eye-off" }, false, if on { "Hide" } else { "Show" }).clicked();
        }
        if removable {
            out.remove = ibtn(ui, "minus", false, "Remove").clicked();
        }
    });
    out
}

// ------------------------------------------------------------------ fills and padding helpers

/// Every side of a `padding` value, keeping variable references per side.
fn padding_sides(v: Option<&Value>) -> [Value; 4] {
    match v {
        Some(Value::Array(a)) if a.len() == 2 => [a[0].clone(), a[1].clone(), a[0].clone(), a[1].clone()],
        Some(Value::Array(a)) if a.len() >= 4 => [a[0].clone(), a[1].clone(), a[2].clone(), a[3].clone()],
        Some(Value::Array(a)) if !a.is_empty() => [a[0].clone(), a[0].clone(), a[0].clone(), a[0].clone()],
        Some(v @ (Value::Number(_) | Value::String(_))) => [v.clone(), v.clone(), v.clone(), v.clone()],
        _ => [json!(0), json!(0), json!(0), json!(0)],
    }
}

/// The shortest `padding` value for four sides.
fn padding_json(p: [Value; 4]) -> Value {
    if p.iter().all(|x| *x == p[0]) {
        p[0].clone()
    } else if p[0] == p[2] && p[1] == p[3] {
        json!([p[0], p[1]])
    } else {
        Value::Array(p.to_vec())
    }
}

fn list_of(v: Option<&Value>) -> Vec<Value> {
    match v {
        None | Some(Value::Null) => vec![],
        Some(Value::Array(a)) => a.clone(),
        Some(other) => vec![other.clone()],
    }
}

fn list_value(list: Vec<Value>) -> Option<Value> {
    match list.len() {
        0 => None,
        1 => Some(list.into_iter().next().unwrap()),
        _ => Some(Value::Array(list)),
    }
}

/// A paint as an object, so it can carry `enabled` and `opacity`.
fn paint_object(f: &Value) -> Value {
    match f {
        Value::String(s) => json!({"type": "color", "color": s}),
        other => other.clone(),
    }
}

fn weight_name(w: u32) -> &'static str {
    match w {
        0..=149 => "Thin",
        150..=249 => "Extra Light",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "Semibold",
        650..=749 => "Bold",
        750..=849 => "Extra Bold",
        _ => "Black",
    }
}

/// A property change to apply to every selected node.
enum Set {
    Key(&'static str, Value),
    Remove(&'static str),
}

/// The export scales on offer.
pub const SCALES: [f32; 9] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 10.0];

fn scale_label(s: f32) -> String {
    format!("{}x", short(s as f64))
}

// ------------------------------------------------------------------ the panel

pub fn properties_panel(app: &mut App, ui: &mut egui::Ui) {
    let pal = app.palette();
    let now = App::now(ui.ctx());
    pu::style_panel(ui, &pu::tone(&pal));
    let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
    // Screenshot hook: PLUME_SHOT_SIDEBAR_SCROLL=<points> scrolls the sidebar down.
    if let Some(y) = std::env::var("PLUME_SHOT_SIDEBAR_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
        area = area.vertical_scroll_offset(y);
    }
    area.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        // The sidebar only shows with a selection (app.rs); the document-wide sections live in
        // the floating Variables / Theme panels and the top bar's Export menu.
        if !app.selection.is_empty() {
            selection_props(app, ui, now);
        }
        ui.add_space(12.0);
    });
}

/// With the panel hidden from its header, a small button at the canvas's top right brings it back.
pub fn show_panel_button(app: &mut App, ui: &mut egui::Ui) {
    if !app.props_hidden || app.selection.is_empty() {
        return;
    }
    let pal = app.palette();
    let pos = pos2(app.canvas_rect.max.x - 10.0, app.canvas_rect.min.y + 10.0);
    egui::Area::new(egui::Id::unique("show-props")).order(egui::Order::Middle).pivot(Align2::RIGHT_TOP).fixed_pos(pos).show(ui.ctx(), |ui| {
        egui::Frame::new().fill(pal.island).stroke(Stroke::new(1.0, pal.border)).corner_radius(10).inner_margin(Margin::same(3)).show(ui, |ui| {
            if ibtn(ui, "panel", false, "Show panel").clicked() {
                app.props_hidden = false;
            }
        });
    });
}

/// What an instance shows: its component's properties with the instance's own on top (a `ref`
/// of a `ref` goes down to the component). Edits are written on the instance, as overrides.
fn effective(doc: &doc::Document, node: &Value) -> Value {
    let mut layers = vec![node];
    let mut cur = node;
    while doc::node_type(cur) == "ref" && layers.len() < 16 {
        let Some(t) = doc::get_str(cur, "ref").and_then(|r| doc.node_by_id(r)) else { break };
        layers.push(t);
        cur = t;
    }
    if layers.len() == 1 || doc::node_type(cur) == "ref" {
        return node.clone();
    }
    let mut base = cur.clone();
    if let Some(o) = base.as_object_mut() {
        o.remove("reusable");
        for l in layers[..layers.len() - 1].iter().rev() {
            for (k, v) in l.as_object().into_iter().flatten() {
                if !matches!(k.as_str(), "type" | "ref" | "descendants" | "children") {
                    o.insert(k.clone(), v.clone());
                }
            }
        }
    }
    base
}

fn selection_props(app: &mut App, ui: &mut egui::Ui, now: f64) {
    let first = app.selection[0].clone();
    let Some(raw) = app.node_json(&first).cloned() else { return };
    let rn = app.rnode(&first).cloned();
    let is_ref = doc::node_type(&raw) == "ref";
    let reusable = raw.get("reusable").and_then(|v| v.as_bool()).unwrap_or(false);
    let json = effective(&app.doc, &raw);
    let t = doc::node_type(&json).to_string();
    let n_sel = app.selection.len();
    let mut sets: Vec<Set> = Vec::new();
    let mut key_hint = String::new();
    let in_flex = app.in_flex(&first);
    // Variables a field can bind to, by type, with their values under the shown theme.
    let vc = crate::vars::choices(&app.doc, &app.theme_sel);
    let (cvars, nvars, svars) = (vc["color"].clone(), vc["number"].clone(), vc["string"].clone());
    let theme_now = app.theme_sel.clone();
    let rnum = |d: &doc::Document, v: Option<&Value>| crate::vars::num(d, &theme_now, v);
    let rcolor = |d: &doc::Document, v: Option<&Value>| v.map(|v| crate::vars::resolve(d, &theme_now, v)).and_then(|v| v.as_str().and_then(parse_color));
    use crate::vars::bound;
    let lk = look(ui);
    let size = rn.as_ref().map(|n| n.size).unwrap_or(vec2(0.0, 0.0));

    // ---------------------------------------------------------- header
    egui::Frame::new().inner_margin(Margin { left: 12, right: 10, top: 8, bottom: 8 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width() - 26.0, 28.0), Sense::hover());
            let purple = is_ref || reusable;
            let p = ui.painter();
            if reusable {
                p.rect_filled(rect, 5.0, theme::INSTANCE.gamma_multiply(0.12));
            } else if ui.rect_contains_pointer(rect) {
                p.rect_filled(rect, 5.0, lk.control);
            }
            if is_ref {
                let r = rect.shrink(0.5);
                let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
                p.add(Shape::dashed_line(&pts, Stroke::new(1.0, theme::INSTANCE.gamma_multiply(0.6)), 3.0, 2.0));
            }
            let icon_r = Rect::from_center_size(pos2(rect.min.x + 14.0, rect.center().y), vec2(16.0, 16.0));
            let icon_resp = ui.interact(icon_r.expand(3.0), ui.scope_id().with("hdr-icon"), Sense::click());
            let fg = if purple { theme::INSTANCE } else { lk.t.fg };
            let kind = if reusable { "component" } else if is_ref { "ref" } else { t.as_str() };
            ico(ui.painter(), icon_r, kind, fg);
            let name = doc::display_name(&json);
            if icon_resp.on_hover_text("Copy name").clicked() {
                ui.ctx().copy_text(name.clone());
                let ctx = ui.ctx().clone();
                app.notify(&ctx, "Copied the layer's name");
            }
            let mut c = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(rect.min.x + 28.0, rect.center().y - 9.0), pos2(rect.max.x - 6.0, rect.center().y + 9.0))).layout(Layout::left_to_right(Align::Center)));
            if n_sel > 1 {
                c.label(RichText::new(format!("{n_sel} selected")).size(12.0).font(medium(12.0)).color(lk.t.fg));
            } else {
                let mut s = doc::get_str(&json, "name").unwrap_or("").to_string();
                let r = c.add(
                    egui::TextEdit::singleline(&mut s)
                        .id(egui::Id::unique(("sb-name", &first)))
                        .frame(egui::Frame::NONE)
                        .font(medium(12.0))
                        .text_color(fg)
                        .hint_text(RichText::new(&name).color(if purple { theme::INSTANCE } else { lk.t.fg }))
                        .desired_width(f32::INFINITY),
                );
                if r.changed() {
                    sets.push(if s.trim().is_empty() { Set::Remove("name") } else { Set::Key("name", json!(s)) });
                    key_hint = "name".into();
                }
                if r.has_focus() {
                    ui.painter().rect_stroke(rect, 5.0, Stroke::new(1.0, theme::SELECTION), StrokeKind::Inside);
                }
            }
            if ibtn(ui, "panel", false, "Hide panel").clicked() {
                app.props_hidden = true;
            }
        });
    });

    // ---------------------------------------------------------- component
    if n_sel == 1 {
        egui::Frame::new().inner_margin(Margin { left: 12, right: 14, top: 0, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if is_ref {
                    if ibtn(ui, "goto", false, "Go to component").clicked() {
                        if let Some(r) = doc::get_str(&raw, "ref") {
                            app.selection = vec![r.to_string()];
                            app.reveal_in_layers(r);
                            app.zoom_to_selection();
                        }
                    }
                    if ibtn(ui, "detach", false, "Detach instance").clicked() {
                        app.checkpoint("", now);
                        actions::detach_instance(app, &first);
                    }
                } else if reusable && ibtn(ui, "instance-add", false, "Create an instance").clicked() {
                    actions::create_instance(app, now);
                }
                let label = if reusable { "Detach Component" } else { "Create Component" };
                if wbtn_icon(ui, Some("component-outline"), label, true).on_hover_text(if is_ref { "Detach this instance and make it a component of its own" } else { label }).clicked() {
                    if is_ref {
                        app.checkpoint("", now);
                        actions::detach_instance(app, &first);
                        app.edit_node(&first, |o| {
                            o.insert("reusable".into(), json!(true));
                        });
                    } else {
                        actions::toggle_component(app, now);
                    }
                }
            });
        });
    }

    // ---------------------------------------------------------- context
    {
        let ctx_text = doc::get_str(&json, "context").unwrap_or("").to_string();
        let open_id = egui::Id::unique(("sb-ctx-open", &first));
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(!ctx_text.is_empty());
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, "Context", medium(TXT), lk.t.fg);
            ico(ui.painter(), Rect::from_center_size(pos2(rect.max.x - 11.0, rect.center().y), vec2(16.0, 16.0)), if open { "chevron-up" } else { "chevron-down" }, lk.t.muted_fg);
            if r.on_hover_text("Notes for people and AI agents about what this layer is for (not drawn)").clicked() {
                open = !open;
            }
            if open {
                if let Some(v) = text_area(ui, ("ctx", &first), &ctx_text, "Context information") {
                    sets.push(if v.trim().is_empty() { Set::Remove("context") } else { Set::Key("context", json!(v)) });
                    key_hint = "context".into();
                }
                if n_sel > 1 {
                    ui.label(RichText::new("Shows the first layer's; typing sets it on every selected layer.").size(10.0).color(lk.t.muted_fg));
                }
            }
        }
        ui.data_mut(|d| d.insert_temp(open_id, open));
        sec_close(s, ui);
    }

    // ---------------------------------------------------------- interactions
    if n_sel == 1 {
        interactions::section(app, ui, &first, &mut sets, &mut key_hint);
    }

    // ---------------------------------------------------------- alignment
    {
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            head(ui, "Alignment", &[]);
            cols(ui, 2, |ui, i| {
                let items: [(&str, &str, AlignKind); 3] = if i == 0 {
                    [("al-left", "Align left (Alt A)", AlignKind::Left), ("al-hcenter", "Align center (Alt H)", AlignKind::HCenter), ("al-right", "Align right (Alt D)", AlignKind::Right)]
                } else {
                    [("al-top", "Align top (Alt W)", AlignKind::Top), ("al-vmiddle", "Align middle (Alt V)", AlignKind::VMiddle), ("al-bottom", "Align bottom (Alt S)", AlignKind::Bottom)]
                };
                let list: Vec<(&str, &str)> = items.iter().map(|(g, tip, _)| (*g, *tip)).collect();
                if let Some(k) = bgroup(ui, &list) {
                    actions::align(app, items[k].2, now);
                }
            });
        }
        sec_close(s, ui);
    }

    // ---------------------------------------------------------- position
    {
        let (lx, ly) = match app.local_pos_of(&first) {
            Some(p) => (p.x, p.y),
            None => (num_of(json.get("x")).unwrap_or(0.0), num_of(json.get("y")).unwrap_or(0.0)),
        };
        let rot = num_of(json.get("rotation")).unwrap_or(0.0);
        let parent_has_layout = app.rparent(&first).map(|p| p.layout.is_some()).unwrap_or(false);
        let abs = json.get("layoutPosition").and_then(|v| v.as_str()) == Some("absolute");
        let mut action: Option<usize> = None;
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            head(ui, "Position", &[]);
            cols(ui, 2, |ui, i| {
                let (l, v, k) = if i == 0 { ("X", lx, "x") } else { ("Y", ly, "y") };
                if let Some(NumEdit::Num(nv)) = field(ui, &format!("{l} position"), Pre::L(l), v, 1.0, -1e6..=1e6, "", None, !in_flex, false) {
                    sets.push(Set::Key(k, json!(round2(nv))));
                    key_hint = k.into();
                }
            });
            cols(ui, 2, |ui, i| {
                if i == 0 {
                    if let Some(NumEdit::Num(v)) = field(ui, "Rotation", Pre::G("angle"), rot, 1.0, -360.0..=360.0, "°", None, true, false) {
                        sets.push(Set::Key("rotation", json!(round2(v))));
                        key_hint = "rot".into();
                    }
                } else {
                    action = bgroup(ui, &[("rotate90", "Rotate 90°"), ("flip-v", "Flip vertical (Shift V)"), ("flip-h", "Flip horizontal (Shift H)")]);
                }
            });
            if parent_has_layout {
                if let Some(on) = check(ui, "Absolute Position", abs, None) {
                    sets.push(if on { Set::Key("layoutPosition", json!("absolute")) } else { Set::Remove("layoutPosition") });
                }
            }
        }
        sec_close(s, ui);
        match action {
            Some(0) => actions::rotate90(app, true, now),
            Some(1) => actions::flip(app, false, now),
            Some(2) => actions::flip(app, true, now),
            _ => {}
        }
    }

    // ---------------------------------------------------------- layout
    {
        let is_frame = t == "frame";
        let layout = if is_frame { json.get("layout").and_then(|v| v.as_str()).unwrap_or("horizontal").to_string() } else { "none".into() };
        let flex = layout == "horizontal" || layout == "vertical";
        let mut remove_layout = false;
        let mut add_layout = false;
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let icons: Vec<(&str, &str, bool)> = if t == "note" { vec![] } else { vec![("flex", if flex { "Remove flex layout (Shift A)" } else { "Add flex layout (Shift A)" }, flex)] };
            let hr = head(ui, if flex { "Flex Layout" } else { "Layout" }, &icons);
            if hr.first().map(|r| r.clicked()).unwrap_or(false) {
                if flex { remove_layout = true } else { add_layout = true }
            }
            if is_frame {
                let active = match layout.as_str() { "none" => 0, "vertical" => 1, _ => 2 };
                match seg(ui, &[("lay-free", "Freeform"), ("lay-vert", "Vertical"), ("lay-horz", "Horizontal")], Some(active)) {
                    Some(0) if active != 0 => remove_layout = true,
                    Some(1) if active != 1 => sets.push(Set::Key("layout", json!("vertical"))),
                    Some(2) if active != 2 => sets.push(Set::Key("layout", json!("horizontal"))),
                    _ => {}
                }
            }
            if flex {
                let j = json.get("justifyContent").and_then(|v| v.as_str()).unwrap_or("start").to_string();
                let a = json.get("alignItems").and_then(|v| v.as_str()).unwrap_or("start").to_string();
                let spaced = j == "space_between" || j == "space_around";
                let gap = rnum(&app.doc, json.get("gap")).unwrap_or(0.0);
                cols(ui, 2, |ui, i| {
                    if i == 0 {
                        sub(ui, "Alignment");
                        if let Some((nj, na)) = align_grid(ui, layout == "horizontal", &j, &a, spaced) {
                            if let Some(nj) = nj {
                                sets.push(Set::Key("justifyContent", json!(nj)));
                            }
                            sets.push(Set::Key("alignItems", json!(na)));
                        }
                    } else {
                        sub(ui, "Gap");
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if radio(ui, !spaced) && spaced {
                                sets.push(Set::Key("justifyContent", json!("start")));
                            }
                            if let Some(e) = field(ui, "Gap", Pre::G("gap"), gap, 1.0, -1000.0..=10000.0, "", Some(("gap", &nvars, bound(json.get("gap")))), !spaced, false) {
                                sets.push(Set::Key("gap", num_json(e)));
                                key_hint = "gap".into();
                            }
                        });
                        for (v, label) in [("space_between", "Space Between"), ("space_around", "Space Around")] {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let on = j == v;
                                let mut hit = radio(ui, on);
                                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, label, FontId::proportional(10.0), lk.t.fg);
                                hit |= resp.clicked();
                                if hit && !on {
                                    sets.push(Set::Key("justifyContent", json!(v)));
                                }
                            });
                        }
                    }
                });
                // Padding: in pairs (vertical, horizontal) or each side.
                let pad = rn.as_ref().map(|n| n.padding).unwrap_or([0.0; 4]);
                let raw = padding_sides(json.get("padding"));
                let quad_id = egui::Id::unique(("sb-pad-quad", &first));
                let mut quad = ui.data(|d| d.get_temp::<bool>(quad_id)).unwrap_or(raw[0] != raw[2] || raw[1] != raw[3]);
                sub(ui, "Padding");
                let mut p = raw.clone();
                let mut changed = false;
                let toggle = with_action(
                    ui,
                    |ui| {
                        if quad {
                            for row in [[0usize, 1], [2, 3]] {
                                cols(ui, 2, |ui, c| {
                                    let i = row[c];
                                    let g = ["pad-t", "pad-r", "pad-b", "pad-l"][i];
                                    if let Some(e) = field(ui, ["Top padding", "Right padding", "Bottom padding", "Left padding"][i], Pre::G(g), pad[i], 1.0, 0.0..=10000.0, "", Some((g, &nvars, bound(Some(&raw[i])))), true, false) {
                                        p[i] = num_json(e);
                                        changed = true;
                                    }
                                });
                            }
                        } else {
                            cols(ui, 2, |ui, c| {
                                let (g, i) = if c == 0 { ("pad-v", 0) } else { ("pad-h", 1) };
                                if let Some(e) = field(ui, if c == 0 { "Vertical padding" } else { "Horizontal padding" }, Pre::G(g), pad[i], 1.0, 0.0..=10000.0, "", Some((g, &nvars, bound(Some(&raw[i])))), true, false) {
                                    let v = num_json(e);
                                    p[i] = v.clone();
                                    p[i + 2] = v;
                                    changed = true;
                                }
                            });
                        }
                    },
                    |ui| ibtn(ui, "sides", quad, if quad { "Edit sides in pairs" } else { "Edit sides individually" }).clicked(),
                );
                if toggle {
                    quad = !quad;
                }
                ui.data_mut(|d| d.insert_temp(quad_id, quad));
                if changed {
                    sets.push(Set::Key("padding", padding_json(p)));
                    key_hint = "pad".into();
                }
            }
            // Dimensions.
            let growth = json.get("textGrowth").and_then(|v| v.as_str()).unwrap_or("auto").to_string();
            let is_text = t == "text";
            sub(ui, "Dimensions");
            cols(ui, 2, |ui, i| {
                let (l, v, k, on) = if i == 0 { ("W", size.x, "width", !(is_text && growth == "auto")) } else { ("H", size.y, "height", !(is_text && (growth == "auto" || growth == "fixed-width"))) };
                if let Some(NumEdit::Num(nv)) = field(ui, if i == 0 { "Width" } else { "Height" }, Pre::L(l), v, 1.0, 0.0..=1e6, "", None, on && t != "group", false) {
                    sets.push(Set::Key(k, json!(round2(nv))));
                    key_hint = k.into();
                }
            });
            if t != "group" {
                let sizing = |k: &str| match json.get(k) {
                    Some(Value::String(s)) if s.starts_with("fit_content") => "hug",
                    Some(Value::String(s)) if s.starts_with("fill_container") => "fill",
                    None if t == "frame" => "hug",
                    _ => "fixed",
                };
                let (sw, sh) = (sizing("width"), sizing("height"));
                cols(ui, 2, |ui, i| {
                    let (k, label, cur, v) = if i == 0 { ("width", "Fill Width", sw, size.x) } else { ("height", "Fill Height", sh, size.y) };
                    if let Some(on) = check(ui, label, cur == "fill", None) {
                        sets.push(Set::Key(k, if on { json!("fill_container") } else { json!(round2(v)) }));
                    }
                });
                if flex {
                    cols(ui, 2, |ui, i| {
                        let (k, label, cur, v) = if i == 0 { ("width", "Hug Width", sw, size.x) } else { ("height", "Hug Height", sh, size.y) };
                        if let Some(on) = check(ui, label, cur == "hug", None) {
                            sets.push(Set::Key(k, if on { json!("fit_content") } else { json!(round2(v)) }));
                        }
                    });
                }
            }
            if is_text {
                // Resizing: Auto width grows without wrapping; Auto height wraps at a fixed
                // width and grows down; Fixed size keeps both.
                sub(ui, "Resizing");
                let opts = ["auto", "fixed-width", "fixed-width-height"];
                let active = opts.iter().position(|o| *o == growth).unwrap_or(0);
                if let Some(i) = seg(ui, &[("grow-auto", "Auto width"), ("grow-height", "Auto height"), ("grow-fixed", "Fixed size")], Some(active)) {
                    if i != active {
                        sets.push(Set::Key("textGrowth", json!(opts[i])));
                        if i >= 1 {
                            sets.push(Set::Key("width", json!(round2(size.x))));
                        }
                        if i == 2 {
                            sets.push(Set::Key("height", json!(round2(size.y))));
                        }
                    }
                }
            }
        }
        sec_close(s, ui);
        if remove_layout {
            actions::remove_layout(app, now);
        } else if add_layout {
            actions::add_layout(app, now);
        }
    }

    // ---------------------------------------------------------- appearance
    {
        let enabled = json.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        let has_radius = matches!(t.as_str(), "frame" | "rectangle" | "polygon");
        let corners_id = egui::Id::unique(("sb-corners", &first));
        let r = rn.as_ref().map(|n| n.radius).unwrap_or([0.0; 4]);
        let rad_raw: [Value; 4] = match json.get("cornerRadius") {
            Some(Value::Array(a)) if a.len() >= 4 => [a[0].clone(), a[1].clone(), a[2].clone(), a[3].clone()],
            Some(v) => [v.clone(), v.clone(), v.clone(), v.clone()],
            None => [json!(0), json!(0), json!(0), json!(0)],
        };
        let mut corners = ui.data(|d| d.get_temp::<bool>(corners_id)).unwrap_or(rad_raw.iter().any(|x| *x != rad_raw[0]));
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let hr = head(ui, "Appearance", &[(if enabled { "eye" } else { "eye-off" }, if enabled { "Hide (Ctrl Shift H)" } else { "Show (Ctrl Shift H)" }, !enabled)]);
            if hr[0].clicked() {
                sets.push(if enabled { Set::Key("enabled", json!(false)) } else { Set::Remove("enabled") });
            }
            let op = rnum(&app.doc, json.get("opacity")).unwrap_or(1.0) * 100.0;
            let ob = bound(json.get("opacity"));
            let corner_action = has_radius && t != "polygon";
            let toggle = with_action(
                ui,
                |ui| {
                    cols(ui, 2, |ui, i| {
                        if i == 0 {
                            // The variable holds opacity as 0..1, like the property.
                            match field(ui, "Opacity", Pre::G("opacity"), op, 0.5, 0.0..=100.0, "", Some(("opacity", &nvars, ob)), true, false) {
                                Some(NumEdit::Num(v)) => {
                                    sets.push(Set::Key("opacity", json!(round2(v / 100.0))));
                                    key_hint = "opacity".into();
                                }
                                Some(NumEdit::Bind(n)) => sets.push(Set::Key("opacity", json!(format!("${n}")))),
                                Some(NumEdit::Unbind(v)) => sets.push(Set::Key("opacity", json!(round2(v / 100.0)))),
                                None => {}
                            }
                        } else if !(corners && corner_action) {
                            let mixed = has_radius && r.iter().any(|x| (*x - r[0]).abs() > 0.01);
                            if let Some(e) = field(ui, "Corner radius", Pre::G("radius"), r[0], 0.5, 0.0..=10000.0, "", if has_radius { Some(("radius", &nvars, bound(json.get("cornerRadius")))) } else { None }, has_radius, mixed) {
                                sets.push(Set::Key("cornerRadius", num_json(e)));
                                key_hint = "radius".into();
                            }
                        }
                    });
                    if corners && corner_action {
                        let mut rr = rad_raw.clone();
                        let mut changed = false;
                        for row in [[0usize, 1], [3, 2]] {
                            cols(ui, 2, |ui, c| {
                                let i = row[c];
                                let id = ["radius-tl", "radius-tr", "radius-br", "radius-bl"][i];
                                if let Some(e) = field(ui, ["Top left radius", "Top right radius", "Bottom right radius", "Bottom left radius"][i], Pre::G("radius"), r[i], 0.5, 0.0..=10000.0, "", Some((id, &nvars, bound(Some(&rad_raw[i])))), true, false) {
                                    rr[i] = num_json(e);
                                    changed = true;
                                }
                            });
                        }
                        if changed {
                            sets.push(Set::Key("cornerRadius", if rr.iter().all(|x| *x == rr[0]) { rr[0].clone() } else { Value::Array(rr.to_vec()) }));
                            key_hint = "radius".into();
                        }
                    }
                },
                |ui| corner_action && ibtn(ui, "corners", corners, "Edit corners individually").clicked(),
            );
            if toggle {
                corners = !corners;
            }
            if t == "ellipse" {
                sub(ui, "Ellipse");
                let st = rnum(&app.doc, json.get("startAngle")).unwrap_or(0.0);
                let sw = rnum(&app.doc, json.get("sweepAngle")).unwrap_or(360.0);
                let ir = rnum(&app.doc, json.get("innerRadius")).unwrap_or(0.0);
                cols(ui, 2, |ui, i| {
                    if i == 0 {
                        if let Some(e) = field(ui, "Start angle", Pre::G("angle"), st, 1.0, -360.0..=360.0, "°", Some(("start", &nvars, bound(json.get("startAngle")))), true, false) {
                            sets.push(Set::Key("startAngle", num_json(e)));
                        }
                        // The ring's inner radius shows as a percentage, stored as 0..1.
                        match field(ui, "Inner radius", Pre::G("ellipse"), ir * 100.0, 0.5, 0.0..=99.0, "%", Some(("ring", &nvars, bound(json.get("innerRadius")))), true, false) {
                            Some(NumEdit::Num(v)) => sets.push(Set::Key("innerRadius", json!(round2(v / 100.0)))),
                            Some(NumEdit::Unbind(v)) => sets.push(Set::Key("innerRadius", json!(round2(v / 100.0)))),
                            Some(NumEdit::Bind(n)) => sets.push(Set::Key("innerRadius", json!(format!("${n}")))),
                            None => {}
                        }
                    } else if let Some(e) = field(ui, "Sweep angle", Pre::G("rotate90"), sw, 1.0, -360.0..=360.0, "°", Some(("sweep", &nvars, bound(json.get("sweepAngle")))), true, false) {
                        sets.push(Set::Key("sweepAngle", num_json(e)));
                    }
                });
            }
            if t == "polygon" {
                sub(ui, "Polygon");
                let c = rnum(&app.doc, json.get("polygonCount")).unwrap_or(3.0);
                cols(ui, 2, |ui, i| {
                    if i == 0 {
                        match field(ui, "Sides", Pre::G("polygon"), c, 0.1, 3.0..=60.0, "", Some(("sides", &nvars, bound(json.get("polygonCount")))), true, false) {
                            Some(NumEdit::Num(v)) => sets.push(Set::Key("polygonCount", json!(v.floor()))),
                            Some(e) => sets.push(Set::Key("polygonCount", num_json(e))),
                            None => {}
                        }
                    }
                });
            }
            if t == "frame" {
                let clip = json.get("clip").and_then(|v| v.as_bool()).unwrap_or(false);
                if let Some(on) = check(ui, "Clip Content", clip, None) {
                    sets.push(Set::Key("clip", json!(on)));
                }
            }
        }
        ui.data_mut(|d| d.insert_temp(corners_id, corners));
        sec_close(s, ui);
    }

    // ---------------------------------------------------------- fill
    if t != "group" && t != "note" {
        let fills = list_of(json.get("fill"));
        let bc = crate::model::BuildCtx::new(&app.doc);
        let mut list = fills.clone();
        let mut changed = false;
        let mut remove = None;
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let hr = head(ui, "Fill", &[("plus", "Add fill", false)]);
            match icon_menu(&hr[0], ui, "Add fill", &["Solid", "Gradient", "Image"]) {
                Some(0) => {
                    list.push(json!(if list.is_empty() { crate::app::DEFAULT_FILL } else { "#00000033" }));
                    changed = true;
                }
                Some(1) => {
                    list.push(json!({"type": "gradient", "gradientType": "linear", "rotation": 180, "colors": [{"color": "#000000FF", "position": 0}, {"color": "#FFFFFFFF", "position": 1}]}));
                    changed = true;
                }
                Some(2) => {
                    list.push(json!({"type": "image", "url": "", "mode": "cover"}));
                    changed = true;
                }
                _ => {}
            }
            for (i, f) in fills.iter().enumerate() {
                ui.push_id(("fill", i), |ui| {
                    let kind = f.get("type").and_then(|t| t.as_str()).unwrap_or("color").to_string();
                    let on = f.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                    let salt = format!("fill{i}");
                    let out = match (f, kind.as_str()) {
                        (Value::String(_), _) | (_, "color") => {
                            let cv = match f { Value::String(_) => f.clone(), _ => f.get("color").cloned().unwrap_or(Value::Null) };
                            let var = bound(Some(&cv)).map(String::from);
                            let c = bc.resolve(&cv, &app.theme_sel).as_str().and_then(parse_color).unwrap_or(Color32::GRAY);
                            let out = paint_row(ui, &salt, "Fill colour", c, PaintLabel::Color { var: var.as_deref(), vars: &cvars }, var.is_none().then(|| c.a() as f32 / 255.0), Some(on), true);
                            if let Some(e) = &out.color {
                                match f {
                                    Value::String(_) => list[i] = e.json(),
                                    _ => list[i]["color"] = e.json(),
                                }
                                changed = true;
                            }
                            if let Some(a) = out.opacity {
                                let [r, g, b, _] = c.to_srgba_unmultiplied();
                                let nc = Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0).round() as u8);
                                match f {
                                    Value::String(_) => list[i] = json!(color_to_hex(nc)),
                                    _ => list[i]["color"] = json!(color_to_hex(nc)),
                                }
                                changed = true;
                            }
                            out
                        }
                        (_, "gradient") => {
                            let gt = f.get("gradientType").and_then(|v| v.as_str()).unwrap_or("linear");
                            let gi = match gt { "radial" => 1, "angular" => 2, _ => 0 };
                            let names = ["Linear", "Radial", "Angular"];
                            let c0 = f.get("colors").and_then(|c| c.as_array()).and_then(|a| a.first()).and_then(|s| s.get("color")).map(|cv| bc.resolve(cv, &app.theme_sel)).and_then(|v| v.as_str().and_then(parse_color)).unwrap_or(Color32::GRAY);
                            let op = f.get("opacity").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                            let out = paint_row(ui, &salt, "Fill type", c0, PaintLabel::Kind { name: names[gi], options: &names, selected: gi }, Some(op), Some(on), true);
                            if let Some(k) = out.kind {
                                list[i]["gradientType"] = json!(["linear", "radial", "angular"][k]);
                                changed = true;
                            }
                            if let Some(a) = out.opacity {
                                list[i]["opacity"] = json!(round2(a));
                                changed = true;
                            }
                            if let Some(stops) = f.get("colors").and_then(|c| c.as_array()) {
                                // One row per stop, indented, each with its own variable picker.
                                egui::Frame::new().inner_margin(Margin { left: 12, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 6.0;
                                    for (si, st) in stops.iter().enumerate() {
                                        let cv = st.get("color").cloned().unwrap_or(Value::Null);
                                        let c = bc.resolve(&cv, &app.theme_sel).as_str().and_then(parse_color).unwrap_or(Color32::GRAY);
                                        let o = paint_row(ui, &format!("fill{i}-stop{si}"), "Gradient stop colour", c, PaintLabel::Color { var: bound(Some(&cv)), vars: &cvars }, None, None, false);
                                        if let Some(e) = o.color {
                                            list[i]["colors"][si]["color"] = e.json();
                                            changed = true;
                                        }
                                    }
                                    if gt == "linear" {
                                        let rot = f.get("rotation").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                                        cols(ui, 2, |ui, c| {
                                            if c == 0 {
                                                if let Some(NumEdit::Num(v)) = field(ui, "Gradient angle", Pre::G("angle"), rot, 1.0, -360.0..=360.0, "°", None, true, false) {
                                                    list[i]["rotation"] = json!(round2(v));
                                                    changed = true;
                                                }
                                            }
                                        });
                                    }
                                });
                            }
                            out
                        }
                        (_, "image") => {
                            let op = f.get("opacity").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32;
                            let out = paint_row(ui, &salt, "Fill type", Color32::from_gray(140), PaintLabel::Kind { name: "Image", options: &["Image"], selected: 0 }, Some(op), Some(on), true);
                            if let Some(a) = out.opacity {
                                list[i]["opacity"] = json!(round2(a));
                                changed = true;
                            }
                            let url = f.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
                            egui::Frame::new().inner_margin(Margin { left: 12, right: 0, top: 0, bottom: 0 }).show(ui, |ui| {
                                if let Some(v) = text_box(ui, ("img-url", &first, i), &url, "Image path or address", None, 0.0) {
                                    list[i]["url"] = json!(v);
                                    changed = true;
                                }
                            });
                            out
                        }
                        (_, other) => {
                            let label = format!("{} (shown simplified)", other.replace('_', " "));
                            paint_row(ui, &salt, "Fill type", Color32::from_gray(120), PaintLabel::Kind { name: &label, options: &[], selected: 0 }, None, Some(on), true)
                        }
                    };
                    if out.eye {
                        let mut o = paint_object(f);
                        if on {
                            o["enabled"] = json!(false);
                        } else if let Some(m) = o.as_object_mut() {
                            m.remove("enabled");
                        }
                        list[i] = o;
                        changed = true;
                    }
                    if out.remove {
                        remove = Some(i);
                    }
                });
            }
        }
        sec_close(s, ui);
        if let Some(i) = remove {
            list.remove(i);
            changed = true;
        }
        if changed {
            match list_value(list) {
                Some(v) => sets.push(Set::Key("fill", v)),
                None => sets.push(Set::Remove("fill")),
            }
            key_hint = "fill".into();
        }
    }

    // ---------------------------------------------------------- stroke
    if t != "group" && t != "note" {
        let sides_id = egui::Id::unique(("sb-stroke-sides", &first));
        let st = rn.as_ref().and_then(|n| n.stroke.clone());
        let mut sides = ui.data(|d| d.get_temp::<bool>(sides_id)).unwrap_or(false);
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let hr = head(ui, "Stroke", &[("plus", "Add stroke", false)]);
            if hr[0].clicked() && st.is_none() {
                sets.push(Set::Key("stroke", json!("#000000")));
                sets.push(Set::Key("strokeWidth", json!(1)));
            }
            if let Some(st) = st {
                // The stroke's colour and width as written (plain value or variable), in either
                // form: `stroke` + `strokeWidth`, or the older `{fill, thickness}` object.
                let sj = json.get("stroke");
                let old = sj.map(|s| s.get("thickness").is_some()).unwrap_or(false);
                let paint_raw = match sj {
                    Some(Value::Object(o)) if old || !o.contains_key("type") => o.get("fill").cloned(),
                    other => other.cloned(),
                };
                let width_raw = json.get("strokeWidth").cloned().or_else(|| sj.and_then(|s| s.get("thickness")).cloned()).unwrap_or(json!(round2(st.widths[0])));
                let var = bound(paint_raw.as_ref()).map(String::from);
                let out = paint_row(ui, "stroke", "Stroke colour", st.color, PaintLabel::Color { var: var.as_deref(), vars: &cvars }, None, None, true);
                if let Some(e) = out.color {
                    sets.push(Set::Key("stroke", e.json()));
                    sets.push(Set::Key("strokeWidth", width_raw.clone()));
                    key_hint = "stroke".into();
                }
                if out.remove {
                    sets.push(Set::Remove("stroke"));
                    sets.push(Set::Remove("strokeWidth"));
                }
                let keep_paint = |sets: &mut Vec<Set>| {
                    if old {
                        sets.push(Set::Key("stroke", paint_raw.clone().unwrap_or(json!(color_to_hex(st.color)))));
                    }
                };
                let mixed = st.widths.iter().any(|w| (*w - st.widths[0]).abs() > 0.01);
                let align = json.get("strokeAlignment").and_then(|v| v.as_str()).or_else(|| sj.and_then(|s| s.get("align")).and_then(|a| a.as_str())).unwrap_or("center");
                let ai = match align { "inner" | "inside" => 0, "outer" | "outside" => 2, _ => 1 };
                let join = json.get("strokeLinejoin").and_then(|v| v.as_str()).unwrap_or("miter");
                let ji = match join { "round" => 1, "bevel" => 2, _ => 0 };
                let cap = json.get("strokeLinecap").and_then(|v| v.as_str()).unwrap_or("butt");
                let ci = match cap { "round" => 1, "square" => 2, _ => 0 };
                let toggle = with_action(
                    ui,
                    |ui| {
                        cols(ui, 2, |ui, i| {
                            if i == 0 {
                                sub(ui, "Position");
                                if let Some(k) = dropdown(ui, "stroke-align", ["Inside", "Center", "Outside"][ai], &["Inside", "Center", "Outside"], Some(ai), true) {
                                    sets.push(Set::Key("strokeAlignment", json!(["inner", "center", "outer"][k])));
                                }
                            } else {
                                sub(ui, "Weight");
                                let b = if mixed { None } else { Some(("stroke-width", nvars.as_slice(), bound(Some(&width_raw)))) };
                                if let Some(e) = field(ui, "Stroke weight", Pre::L("W"), st.widths[0], 0.1, 0.0..=1000.0, "", b, true, mixed) {
                                    keep_paint(&mut sets);
                                    sets.push(Set::Key("strokeWidth", num_json(e)));
                                    key_hint = "sw".into();
                                }
                            }
                        });
                        if sides {
                            let raw_side = |k: &str, i: usize| match &width_raw {
                                Value::Object(o) => o.get(k).cloned().unwrap_or(json!(0)),
                                _ => json!(round2(st.widths[i])),
                            };
                            let mut w = [raw_side("top", 0), raw_side("right", 1), raw_side("bottom", 2), raw_side("left", 3)];
                            let before = w.clone();
                            for row in [[0usize, 1], [2, 3]] {
                                cols(ui, 2, |ui, c| {
                                    let i = row[c];
                                    let g = ["pad-t", "pad-r", "pad-b", "pad-l"][i];
                                    let id = ["stroke-t", "stroke-r", "stroke-b", "stroke-l"][i];
                                    if let Some(e) = field(ui, ["Top stroke weight", "Right stroke weight", "Bottom stroke weight", "Left stroke weight"][i], Pre::G(g), st.widths[i], 0.1, 0.0..=1000.0, "", Some((id, &nvars, bound(Some(&before[i])))), true, false) {
                                        w[i] = num_json(e);
                                    }
                                });
                            }
                            if w != before {
                                keep_paint(&mut sets);
                                let v = if w.iter().all(|x| *x == w[0]) { w[0].clone() } else { json!({"top": w[0], "right": w[1], "bottom": w[2], "left": w[3]}) };
                                sets.push(Set::Key("strokeWidth", v));
                                key_hint = "sw".into();
                            }
                        }
                        cols(ui, 2, |ui, i| {
                            if i == 0 {
                                sub(ui, "Join");
                                if let Some(k) = dropdown(ui, "stroke-join", ["Miter", "Round", "Bevel"][ji], &["Miter", "Round", "Bevel"], Some(ji), true) {
                                    sets.push(if k == 0 { Set::Remove("strokeLinejoin") } else { Set::Key("strokeLinejoin", json!(["miter", "round", "bevel"][k])) });
                                }
                            } else {
                                sub(ui, "Cap");
                                if let Some(k) = dropdown(ui, "stroke-cap", ["None", "Round", "Square"][ci], &["None", "Round", "Square"], Some(ci), true) {
                                    sets.push(if k == 0 { Set::Remove("strokeLinecap") } else { Set::Key("strokeLinecap", json!(["butt", "round", "square"][k])) });
                                }
                            }
                        });
                    },
                    |ui| {
                        // Level with the Weight field: below its 11 px label, the label's -2 and the 6 px gap.
                        ui.add_space(11.0 - 2.0 + 6.0);
                        t != "text" && ibtn(ui, "sides", sides, "Edit sides individually").clicked()
                    },
                );
                if toggle {
                    sides = !sides;
                }
            }
        }
        ui.data_mut(|d| d.insert_temp(sides_id, sides));
        sec_close(s, ui);
    }

    // ---------------------------------------------------------- typography / note
    if t == "text" {
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            head(ui, "Typography", &[]);
            // Font family: picked from the font list (Google, this computer, the document's
            // own) or a string variable.
            let fb = bound(json.get("fontFamily"));
            let resolved_family = rn.as_ref().and_then(|n| n.text.as_ref()).map(|t| t.family.clone()).unwrap_or_default();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let (shown, col) = match fb {
                    Some(n) => (n.to_string(), Some(theme::INSTANCE)),
                    None => (doc::get_str(&json, "fontFamily").unwrap_or("").to_string(), None),
                };
                let current = if fb.is_some() { resolved_family.clone() } else { shown.clone() };
                match crate::fontui::picker(ui, &shown, &current, col, 22.0) {
                    Some(crate::fontui::PickOut::Family(f)) => {
                        sets.push(Set::Key("fontFamily", json!(f)));
                        key_hint = "family".into();
                    }
                    // The list itself asks the app to open the Custom Fonts window.
                    Some(crate::fontui::PickOut::AddCustom) => {}
                    None => {}
                }
                match balloon(ui, "font-family", "string", &svars, fb, ROW) {
                    Some(Pick::Bind(n)) => sets.push(Set::Key("fontFamily", json!(format!("${n}")))),
                    Some(Pick::Unbind) if fb.is_some() => {
                        let val = crate::vars::resolve(&app.doc, &theme_now, json.get("fontFamily").unwrap_or(&Value::Null));
                        sets.push(Set::Key("fontFamily", json!(val.as_str().unwrap_or(""))));
                    }
                    _ => {}
                }
            });
            let fs = rn.as_ref().and_then(|n| n.text.as_ref()).map(|t| t.size).unwrap_or(14.0);
            let w = rn.as_ref().and_then(|n| n.text.as_ref()).map(|t| t.weight).unwrap_or(400);
            let lh = rnum(&app.doc, json.get("lineHeight")).unwrap_or(1.2);
            let ls = rnum(&app.doc, json.get("letterSpacing")).unwrap_or(0.0);
            cols(ui, 2, |ui, i| {
                if i == 0 {
                    let weights = crate::fontui::weights(&resolved_family);
                    let names: Vec<&str> = weights.iter().map(|w| weight_name(*w)).collect();
                    let sel = weights.iter().position(|x| weight_name(*x) == weight_name(w));
                    if let Some(k) = dropdown_tip(ui, "font-weight", "Font weight", weight_name(w), &names, sel, true) {
                        sets.push(Set::Key("fontWeight", json!(weights[k].to_string())));
                    }
                } else if let Some(e) = field(ui, "Font size", Pre::G("font-size"), fs, 0.5, 1.0..=2000.0, "", Some(("font-size", &nvars, bound(json.get("fontSize")))), true, false) {
                    sets.push(Set::Key("fontSize", num_json(e)));
                    key_hint = "fs".into();
                }
            });
            cols(ui, 2, |ui, i| {
                if i == 0 {
                    if let Some(e) = field(ui, "Line height", Pre::G("line-height"), lh, 0.01, 0.5..=5.0, "", Some(("line-height", &nvars, bound(json.get("lineHeight")))), true, false) {
                        sets.push(Set::Key("lineHeight", num_json(e)));
                        key_hint = "lh".into();
                    }
                } else if let Some(e) = field(ui, "Letter spacing", Pre::G("letters"), ls, 0.1, -50.0..=100.0, "", Some(("letters", &nvars, bound(json.get("letterSpacing")))), true, false) {
                    sets.push(Set::Key("letterSpacing", num_json(e)));
                    key_hint = "ls".into();
                }
            });
            let al = json.get("textAlign").and_then(|v| v.as_str()).unwrap_or("left");
            let opts = ["left", "center", "right"];
            let active = opts.iter().position(|o| *o == al);
            cols(ui, 2, |ui, i| {
                if i == 0 {
                    if let Some(k) = seg(ui, &[("ta-left", "Align left"), ("ta-center", "Align center"), ("ta-right", "Align right")], active) {
                        sets.push(Set::Key("textAlign", json!(opts[k])));
                    }
                }
            });
            sub(ui, "Content");
            let content = doc::get_str(&json, "content").unwrap_or("").to_string();
            if let Some(v) = text_area(ui, ("content", &first), &content, "Text") {
                sets.push(Set::Key("content", json!(v)));
                key_hint = "content".into();
            }
        }
        sec_close(s, ui);
    }
    // ---------------------------------------------------------- icon
    if t == "icon" || t == "icon_font" {
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            head(ui, "Icon", &[]);
            // The file's own spelling is kept: `icon`/`library` (`type: icon`) or
            // `iconFontName`/`iconFontFamily` (`icon_font`).
            let (name_key, fam_key) = if json.get("iconFontName").is_some() || json.get("iconFontFamily").is_some() { ("iconFontName", "iconFontFamily") } else { ("icon", "library") };
            let spec = rn.as_ref().and_then(|n| n.icon.clone());
            let family = spec.as_ref().map(|s| s.family.clone()).unwrap_or_else(|| crate::icons::DEFAULT_FAMILY.into());
            let name = spec.as_ref().map(|s| s.name.clone()).unwrap_or_default();
            if let Some(n) = icon_picker(ui, &family, &name) {
                sets.push(Set::Key(name_key, json!(n)));
                key_hint = "icon".into();
            }
            ui.add_space(6.0);
            let fams = crate::icons::FAMILIES;
            let shown = crate::icons::canonical(&family).unwrap_or(family.as_str());
            let sel = fams.iter().position(|f| *f == shown);
            if let Some(k) = dropdown_tip(ui, "icon-family", "Icon set", shown, &fams, sel, true) {
                sets.push(Set::Key(fam_key, json!(fams[k])));
                key_hint = "icon-family".into();
            }
        }
        sec_close(s, ui);
    }
    if t == "note" {
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            head(ui, "Note", &[]);
            let content = doc::get_str(&json, "content").unwrap_or("").to_string();
            if let Some(v) = text_area(ui, ("note", &first), &content, "Note") {
                sets.push(Set::Key("content", json!(v)));
                key_hint = "content".into();
            }
            let c = rcolor(&app.doc, json.get("color")).unwrap_or(Color32::from_rgb(0xFE, 0xE4, 0x84));
            let out = paint_row(ui, "note", "Note colour", c, PaintLabel::Color { var: bound(json.get("color")), vars: &cvars }, None, None, false);
            if let Some(e) = out.color {
                sets.push(Set::Key("color", e.json()));
                key_hint = "notecolor".into();
            }
        }
        sec_close(s, ui);
    }

    // ---------------------------------------------------------- effects
    if t != "note" {
        let effects = list_of(json.get("effect"));
        let mut list = effects.clone();
        let mut changed = false;
        let mut remove = None;
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let hr = head(ui, "Effects", &[("plus", "Add effect", false)]);
            let kinds = ["Drop Shadow", "Inner Shadow", "Layer Blur", "Background Blur"];
            let fresh = |k: usize| match k {
                0 => json!({"type": "shadow", "shadowType": "outer", "offset": {"x": 0, "y": 4}, "blur": 12, "color": "#00000033"}),
                1 => json!({"type": "shadow", "shadowType": "inner", "offset": {"x": 0, "y": 2}, "blur": 6, "color": "#00000033"}),
                2 => json!({"type": "blur", "radius": 8}),
                _ => json!({"type": "background_blur", "radius": 12}),
            };
            if let Some(k) = icon_menu(&hr[0], ui, "Add effect", &kinds) {
                list.push(fresh(k));
                changed = true;
            }
            for (i, e) in effects.iter().enumerate() {
                ui.push_id(("fx", i), |ui| {
                    let ty = e.get("type").and_then(|t| t.as_str()).unwrap_or("");
                    let inner = e.get("shadowType").and_then(|t| t.as_str()) == Some("inner");
                    let ki = match ty { "shadow" if inner => 1, "shadow" => 0, "blur" => 2, "background_blur" => 3, _ => 0 };
                    let on = e.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                    let lk = look(ui);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        ui.allocate_ui_with_layout(vec2(ui.available_width() - 48.0, ROW), Layout::left_to_right(Align::Center), |ui| {
                            let name = if ty == "shader" { "Shader (shown simplified)" } else { kinds[ki] };
                            if let Some(k) = dropdown(ui, &format!("fx-kind-{i}"), name, &kinds, Some(ki), ty != "shader") {
                                if k != ki {
                                    // Keep the colour and numbers that carry over between kinds.
                                    let mut n = fresh(k);
                                    for key in ["offset", "blur", "spread", "color", "radius", "enabled"] {
                                        if let (Some(v), Some(m)) = (e.get(key), n.as_object_mut()) {
                                            if m.contains_key(key) || key == "enabled" {
                                                m.insert(key.into(), v.clone());
                                            }
                                        }
                                    }
                                    list[i] = n;
                                    changed = true;
                                }
                            }
                        });
                        if ibtn(ui, if on { "eye" } else { "eye-off" }, false, if on { "Hide" } else { "Show" }).clicked() {
                            if on {
                                list[i]["enabled"] = json!(false);
                            } else if let Some(m) = list[i].as_object_mut() {
                                m.remove("enabled");
                            }
                            changed = true;
                        }
                        if ibtn(ui, "minus", false, "Remove effect").clicked() {
                            remove = Some(i);
                        }
                    });
                    if ty == "shadow" {
                        let rx = e.get("offset").and_then(|o| o.get("x"));
                        let ry = e.get("offset").and_then(|o| o.get("y"));
                        let ox = rnum(&app.doc, rx).unwrap_or(0.0);
                        let oy = rnum(&app.doc, ry).unwrap_or(0.0);
                        let bl = rnum(&app.doc, e.get("blur")).unwrap_or(4.0);
                        let sp = rnum(&app.doc, e.get("spread")).unwrap_or(0.0);
                        let ids = [format!("fx{i}-x"), format!("fx{i}-y"), format!("fx{i}-blur"), format!("fx{i}-spread")];
                        cols(ui, 2, |ui, c| {
                            let (l, v, raw, id, k) = if c == 0 { ("X", ox, rx, &ids[0], "x") } else { ("Y", oy, ry, &ids[1], "y") };
                            if let Some(ed) = field(ui, if c == 0 { "Shadow X offset" } else { "Shadow Y offset" }, Pre::L(l), v, 0.5, -500.0..=500.0, "", Some((id, &nvars, bound(raw))), true, false) {
                                list[i]["offset"][k] = num_json(ed);
                                changed = true;
                            }
                        });
                        cols(ui, 2, |ui, c| {
                            let (g, v, k, id) = if c == 0 { ("blur", bl, "blur", &ids[2]) } else { ("sides", sp, "spread", &ids[3]) };
                            if let Some(ed) = field(ui, if c == 0 { "Shadow blur" } else { "Shadow spread" }, Pre::G(g), v, 0.5, if c == 0 { 0.0..=500.0 } else { -500.0..=500.0 }, "", Some((id, &nvars, bound(e.get(k)))), true, false) {
                                list[i][k] = num_json(ed);
                                changed = true;
                            }
                        });
                        let c = rcolor(&app.doc, e.get("color")).unwrap_or(Color32::from_black_alpha(64));
                        let out = paint_row(ui, &format!("fx{i}"), "Shadow colour", c, PaintLabel::Color { var: bound(e.get("color")), vars: &cvars }, bound(e.get("color")).is_none().then(|| c.a() as f32 / 255.0), None, false);
                        if let Some(ed) = out.color {
                            list[i]["color"] = ed.json();
                            changed = true;
                        }
                        if let Some(a) = out.opacity {
                            let [r, g, b, _] = c.to_srgba_unmultiplied();
                            list[i]["color"] = json!(color_to_hex(Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0).round() as u8)));
                            changed = true;
                        }
                    } else if ty == "blur" || ty == "background_blur" {
                        let r = rnum(&app.doc, e.get("radius")).unwrap_or(0.0);
                        let id = format!("fx{i}-radius");
                        cols(ui, 2, |ui, c| {
                            if c == 0 {
                                if let Some(ed) = field(ui, "Blur", Pre::G("blur"), r, 0.5, 0.0..=500.0, "", Some((&id, &nvars, bound(e.get("radius")))), true, false) {
                                    list[i]["radius"] = num_json(ed);
                                    changed = true;
                                }
                            }
                        });
                        ui.label(RichText::new("Kept in the file and read by other tools; the canvas doesn't draw blurs yet.").size(10.0).color(lk.t.muted_fg));
                    }
                });
            }
        }
        sec_close(s, ui);
        if let Some(i) = remove {
            list.remove(i);
            changed = true;
        }
        if changed {
            match list_value(list) {
                Some(v) => sets.push(Set::Key("effect", v)),
                None => sets.push(Set::Remove("effect")),
            }
            key_hint = "fx".into();
        }
    }

    // ---------------------------------------------------------- theme: only with theme axes
    let axes = app.doc.themes();
    if !axes.is_empty() {
        let cur: serde_json::Map<String, Value> = json.get("theme").and_then(|v| v.as_object()).cloned().unwrap_or_default();
        let missing: Vec<&(String, Vec<String>)> = axes.iter().filter(|(a, _)| !cur.contains_key(a)).collect();
        let mut next = cur.clone();
        let mut changed = false;
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let icons: Vec<(&str, &str, bool)> = if missing.is_empty() { vec![] } else { vec![("plus", "Add theme", false)] };
            let hr = head(ui, "Theme", &icons);
            if let Some(r) = hr.first() {
                let names: Vec<&str> = missing.iter().map(|(a, _)| a.as_str()).collect();
                if let Some(k) = icon_menu(r, ui, "Add theme", &names) {
                    let (a, vals) = missing[k];
                    next.insert(a.clone(), json!(vals.first().cloned().unwrap_or_default()));
                    changed = true;
                }
            }
            let mut keys: Vec<String> = cur.keys().cloned().collect();
            keys.sort();
            for a in keys {
                let vals = axes.iter().find(|(n, _)| *n == a).map(|(_, v)| v.clone()).unwrap_or_default();
                let now_v = cur.get(&a).and_then(|v| v.as_str()).unwrap_or("").to_string();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    ui.allocate_ui_with_layout(vec2(ui.available_width() - 24.0, ROW), Layout::left_to_right(Align::Center), |ui| {
                        let opts: Vec<&str> = vals.iter().map(|s| s.as_str()).collect();
                        let sel = opts.iter().position(|o| *o == now_v);
                        if let Some(k) = dropdown(ui, &format!("theme-{a}"), &format!("{a}: {now_v}"), &opts, sel, true) {
                            next.insert(a.clone(), json!(vals[k]));
                            changed = true;
                        }
                    });
                    if ibtn(ui, "minus", false, "Remove theme").clicked() {
                        next.remove(&a);
                        changed = true;
                    }
                });
            }
        }
        sec_close(s, ui);
        if changed {
            sets.push(if next.is_empty() { Set::Remove("theme") } else { Set::Key("theme", Value::Object(next)) });
        }
    }

    // ---------------------------------------------------------- code
    {
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            let hr = head(ui, "Code", &[("gear", "Code export settings", false)]);
            let lk2 = lk;
            egui::Popup::menu(&hr[0]).id(egui::Id::unique(("sb-menu", "Code export settings"))).frame(pu::menu_frame(&lk2.t).inner_margin(Margin::same(12))).align(egui::RectAlign::BOTTOM_END).gap(4.0).width(240.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.set_min_width(240.0);
                ui.label(RichText::new("Export Settings").size(TXT).font(medium(TXT)).color(lk2.t.fg));
                ui.add_space(4.0);
                if let Some(v) = check(ui, "Wrap in a full HTML page", app.code_scaffold, None) {
                    app.code_scaffold = v;
                }
                if let Some(v) = check(ui, "Center the page content", app.code_center, None) {
                    app.code_center = v;
                }
                ui.label(RichText::new("Export HTML always writes a whole page.").size(10.0).color(lk2.t.muted_fg));
            });
            // The formatters, Tailwind first, then CSS and SVG.
            use crate::export::Flavor;
            let formats = [Flavor::Tailwind.label(), Flavor::Css.label(), "SVG"];
            let fi = if app.code_svg { 2 } else if app.code_flavor == Flavor::Css { 1 } else { 0 };
            if let Some(k) = dropdown(ui, "code-format", formats[fi], &formats, Some(fi), true) {
                app.code_svg = k == 2;
                if k < 2 {
                    app.code_flavor = if k == 0 { Flavor::Tailwind } else { Flavor::Css };
                }
            }
            let what = if app.code_svg { "SVG" } else { "HTML" };
            let mut copy = false;
            let mut export = false;
            cols(ui, 2, |ui, i| {
                if i == 0 {
                    copy = wbtn(ui, &format!("Copy {what}"), true).on_hover_text(format!("Copy the selected layers as {what}")).clicked();
                } else {
                    export = wbtn(ui, &format!("Export {what}"), true).on_hover_text(format!("Save the selected layers as an {what} file")).clicked();
                }
            });
            if wbtn(ui, "Copy JSON", true).on_hover_text("Copy the selected layers' document JSON").clicked() {
                if let Some(t) = actions::copy_text(app) {
                    ui.ctx().copy_text(t);
                    let ctx = ui.ctx().clone();
                    app.notify(&ctx, "Copied JSON");
                }
            }
            if copy {
                let text = if app.code_svg { crate::export::to_svg(&crate::files::export_nodes(app)) } else { crate::files::export_html(app, app.code_scaffold, app.code_flavor) };
                ui.ctx().copy_text(text);
                let ctx = ui.ctx().clone();
                app.notify(&ctx, format!("Copied {what}"));
            }
            if export {
                crate::files::open_export_dialog(app, if app.code_svg { ExportKind::Svg } else { ExportKind::Html });
            }
        }
        sec_close(s, ui);
    }

    // ---------------------------------------------------------- export
    {
        let mut s = sec_open(ui);
        {
            let ui = &mut s.content_ui;
            head(ui, "Export", &[]);
            let kinds = [ExportKind::Png, ExportKind::Jpeg, ExportKind::Svg, ExportKind::Html];
            let names = ["PNG", "JPEG", "SVG", "HTML"];
            let ki = kinds.iter().position(|k| *k == app.export_pick).unwrap_or(0);
            let raster = matches!(app.export_pick, ExportKind::Png | ExportKind::Jpeg);
            cols(ui, 2, |ui, i| {
                if i == 0 {
                    let labels: Vec<String> = SCALES.iter().map(|s| scale_label(*s)).collect();
                    let opts: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                    let si = SCALES.iter().position(|s| (*s - app.export_scale).abs() < 0.001);
                    let cur = if raster { scale_label(app.export_scale) } else { "1x".into() };
                    if let Some(k) = dropdown(ui, "export-scale", &cur, &opts, si, raster) {
                        app.export_scale = SCALES[k];
                    }
                } else if let Some(k) = dropdown(ui, "export-kind", names[ki], &names, Some(ki), true) {
                    app.export_pick = kinds[k];
                }
            });
            let label = if n_sel == 1 { "Export layer".to_string() } else { format!("Export layers ({n_sel})") };
            if wbtn(ui, &label, true).clicked() {
                let (kind, scale) = (app.export_pick, app.export_scale);
                crate::files::open_export_dialog(app, kind);
                app.shot_scale = if raster { scale } else { 0.0 };
            }
        }
        sec_close(s, ui);
    }

    // Apply collected changes to every selected layer.
    if !sets.is_empty() {
        let key = format!("{}:{}", key_hint, app.selection.join(","));
        app.checkpoint(if key_hint.is_empty() { "" } else { &key }, now);
        for id in app.selection.clone() {
            app.edit_node(&id, |o| {
                for s in &sets {
                    match s {
                        Set::Key(k, v) => {
                            o.insert((*k).to_string(), v.clone());
                        }
                        Set::Remove(k) => {
                            o.remove(*k);
                        }
                    }
                }
            });
        }
    }
}

/// The 3×3 alignment picker: columns and rows are the main and cross axes (swapped for a
/// vertical layout). With Space Between / Around, only the cross axis can be picked. Returns the
/// new `justifyContent` (None while spaced) and `alignItems`.
fn align_grid(ui: &mut egui::Ui, horizontal: bool, justify: &str, align: &str, spaced: bool) -> Option<(Option<&'static str>, &'static str)> {
    let lk = look(ui);
    let vals = ["start", "center", "end"];
    let ji = vals.iter().position(|v| *v == justify);
    let ai = vals.iter().position(|v| *v == align).unwrap_or(0);
    let h = ROW * 3.0;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, lk.control);
    let inner = rect.shrink2(vec2(2.0, 2.0));
    let cw = inner.width() / 3.0;
    let ch = inner.height() / 3.0;
    let mut out = None;
    for row in 0..3 {
        for col in 0..3 {
            let cell = Rect::from_min_size(pos2(inner.min.x + col as f32 * cw, inner.min.y + row as f32 * ch), vec2(cw, ch));
            let (main, cross) = if horizontal { (col, row) } else { (row, col) };
            let resp = ui.interact(cell, ui.scope_id().with(("align-cell", row, col)), Sense::click());
            let selected = cross == ai && (spaced || ji == Some(main));
            let p = ui.painter();
            if selected {
                p.rect_filled(Rect::from_center_size(cell.center(), vec2(6.0, 6.0)), 1.5, theme::SELECTION);
            } else {
                let c = if resp.hovered() { lk.t.fg } else { lk.t.muted_fg.gamma_multiply(0.6) };
                p.circle_filled(cell.center(), if resp.hovered() { 2.0 } else { 1.4 }, c);
            }
            let tip = format!("{} / {}", ["Start", "Center", "End"][main], ["Start", "Center", "End"][cross]);
            if resp.on_hover_text(if spaced { format!("Cross axis: {}", ["Start", "Center", "End"][cross]) } else { tip }).clicked() {
                out = Some(((!spaced).then_some(vals[main]), vals[cross]));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_numbers() {
        assert_eq!(short(14.0), "14");
        assert_eq!(short(1.25), "1.25");
        assert_eq!(short(0.5), "0.5");
        assert_eq!(short(-0.001), "0");
    }

    #[test]
    fn instance_shows_component_with_overrides() {
        let d = doc::Document::from_str(r##"{"version": "2.6", "children": [
            {"type": "frame", "id": "c", "name": "Card", "reusable": true, "layout": "vertical", "gap": 8, "fill": "#FFFFFF"},
            {"type": "ref", "id": "i", "ref": "c", "fill": "#000000", "name": "Dark card"}
        ]}"##)
        .unwrap();
        let inst = d.node_by_id("i").unwrap().clone();
        let e = effective(&d, &inst);
        assert_eq!(doc::node_type(&e), "frame");
        assert_eq!(e["layout"], json!("vertical"));
        assert_eq!(e["gap"], json!(8));
        assert_eq!(e["fill"], json!("#000000"));
        assert_eq!(e["name"], json!("Dark card"));
        assert!(e.get("reusable").is_none());
    }

    #[test]
    fn padding_round_trip() {
        let p = padding_sides(Some(&json!([10, 16])));
        assert_eq!(padding_json(p), json!([10, 16]));
        let p = padding_sides(Some(&json!(8)));
        assert_eq!(padding_json(p), json!(8));
        let p = [json!(1), json!(2), json!(3), json!(4)];
        assert_eq!(padding_json(p), json!([1, 2, 3, 4]));
    }
}
