//! Snapping a moved layer to the layers around it, and the guide lines that show it.
//!
//! While a layer is dragged, five points of its box (the four corners and the centre) are
//! compared with eight points of each nearby layer's box (corners and edge midpoints), and with
//! the parent frame's. On each axis the closest pair within 5 screen pixels wins and the layer
//! jumps by that much. Every point that ends up on the winning line is marked with a small ×,
//! and one line is drawn through them.

use eframe::egui::{Color32, Rect};

/// How close (screen pixels) a point has to come before it snaps.
pub const THRESHOLD_PX: f32 = 5.0;
/// Guide line width in screen pixels.
pub const LINE_PX: f32 = 1.0;
/// Size of the × marks in screen pixels.
pub const MARK_PX: f32 = 4.0;
/// The guide colour (#F24518).
pub const COLOR: Color32 = Color32::from_rgb(0xf2, 0x45, 0x18);

/// Two coordinates on the same line count as equal within this.
const SAME: f32 = 1e-3;

pub type Pt = [f32; 2];

/// One guide: on `axis` 0 a vertical line at x = `pos` from y = `from` to `to`; on axis 1 a
/// horizontal line at y = `pos` from x = `from` to `to`. `marks` are the points on it (the other
/// coordinate) that get a ×.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub axis: usize,
    pub pos: f32,
    pub from: f32,
    pub to: f32,
    pub marks: Vec<f32>,
}

/// The points of the moved box that snap: corners and centre.
pub fn moving_points(r: Rect) -> Vec<Pt> {
    let c = r.center();
    round(vec![[r.min.x, r.min.y], [r.max.x, r.min.y], [c.x, c.y], [r.min.x, r.max.y], [r.max.x, r.max.y]])
}

/// The points another layer offers: corners and edge midpoints.
pub fn target_points(r: Rect) -> Vec<Pt> {
    let c = r.center();
    round(vec![
        [r.min.x, r.min.y],
        [r.max.x, r.min.y],
        [c.x, r.min.y],
        [c.x, r.max.y],
        [r.min.x, c.y],
        [r.max.x, c.y],
        [r.min.x, r.max.y],
        [r.max.x, r.max.y],
    ])
}

/// Positions are whole pixels in this app, so the points are too.
fn round(mut p: Vec<Pt>) -> Vec<Pt> {
    for q in &mut p {
        q[0] = q[0].round();
        q[1] = q[1].round();
    }
    p
}

struct Record<'a> {
    anchors: &'a [Pt],
    pos: f32,
}

/// How far the moved points jump on each axis to line up with `targets` (each a layer's points),
/// and the guides to draw. `threshold` is in the same units as the points (world units: 5 screen
/// pixels divided by the zoom). An axis with nothing close enough doesn't move.
pub fn snap(moving: &[Pt], targets: &[Vec<Pt>], threshold: f32) -> ([f32; 2], Vec<Line>) {
    snap_axes(moving, targets, threshold, [true, true], true)
}

/// [`snap`] on the axes allowed (a side handle only moves one), drawing the moved points on the
/// guides only when `show_moving` (set for corner handles and whole moves).
pub fn snap_axes(moving: &[Pt], targets: &[Vec<Pt>], threshold: f32, axes: [bool; 2], show_moving: bool) -> ([f32; 2], Vec<Line>) {
    let mut best = [f32::INFINITY; 2];
    let mut records: [Vec<Record>; 2] = [Vec::new(), Vec::new()];
    // A closer pair replaces what was recorded; an equally close
    // one (the same distance) is kept beside it, so every line at that distance is drawn.
    for t in targets {
        for a in moving {
            for i in t {
                for o in 0..2 {
                    if !axes[o] {
                        continue;
                    }
                    let l = i[o] - a[o];
                    let c = best[o];
                    if l.abs() < threshold && l.abs() <= c.abs() {
                        if c != l {
                            records[o].clear();
                        }
                        records[o].push(Record { anchors: t, pos: i[o] });
                        best[o] = l;
                    }
                }
            }
        }
    }
    let delta = [if best[0].is_finite() { best[0] } else { 0.0 }, if best[1].is_finite() { best[1] } else { 0.0 }];
    // The line runs over the moved points and the layer's points that sit on
    // it, with a × on the outermost of each.
    let mut lines: Vec<Line> = Vec::new();
    for s in 0..2 {
        let a = 1 - s;
        for r in &records[s] {
            let (mut c, mut u) = (f32::INFINITY, f32::NEG_INFINITY);
            for g in moving.iter().filter(|_| show_moving) {
                if (delta[s] + g[s] - r.pos).abs() < SAME {
                    let b = delta[a] + g[a];
                    c = c.min(b);
                    u = u.max(b);
                }
            }
            let (mut d, mut h) = (f32::INFINITY, f32::NEG_INFINITY);
            for g in r.anchors {
                if (g[s] - r.pos).abs() < SAME {
                    d = d.min(g[a]);
                    h = h.max(g[a]);
                }
            }
            let (f, m) = (d.min(c), h.max(u));
            if !(f.is_finite() && m.is_finite()) {
                continue;
            }
            let mut marks = Vec::new();
            for v in [c, u, d, h] {
                if v.is_finite() && !marks.iter().any(|x: &f32| (x - v).abs() < SAME) {
                    marks.push(v);
                }
            }
            let line = Line { axis: s, pos: r.pos, from: f, to: m, marks };
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
    }
    (delta, lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, Rect};

    fn r(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), eframe::egui::vec2(w, h))
    }

    #[test]
    fn a_box_near_an_edge_jumps_onto_it_and_shows_one_line() {
        // A box whose left edge is 3 px right of the other's right edge snaps left by 3.
        let other = target_points(r(0.0, 0.0, 100.0, 80.0));
        let moving = moving_points(r(103.0, 120.0, 60.0, 40.0));
        let (d, lines) = snap(&moving, &[other], 5.0);
        assert_eq!(d, [-3.0, 0.0]);
        assert_eq!(lines.len(), 1);
        let l = &lines[0];
        assert_eq!((l.axis, l.pos, l.from, l.to), (0, 100.0, 0.0, 160.0));
        // The other box's two right corners and the moved box's two left corners.
        assert_eq!(l.marks.len(), 4);
    }

    #[test]
    fn centres_line_up_and_far_boxes_stay_put() {
        let other = target_points(r(0.0, 0.0, 100.0, 80.0));
        // The moved box's centre is 2 px right of the other's middle: it snaps there; its top
        // is far from every point, so y doesn't move.
        let moving = moving_points(r(22.0, 200.0, 60.0, 40.0));
        let (d, lines) = snap(&moving, &[other.clone()], 5.0);
        assert_eq!(d, [-2.0, 0.0]);
        assert!(lines.iter().any(|l| l.axis == 0 && l.pos == 50.0 && l.from == 0.0 && l.to == 220.0));
        let far = moving_points(r(300.0, 300.0, 60.0, 40.0));
        let (d, lines) = snap(&far, &[other], 5.0);
        assert_eq!(d, [0.0, 0.0]);
        assert!(lines.is_empty());
    }
}
