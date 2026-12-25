//! The prototype's links on the canvas: an arrow from each layer to the screen it opens, the
//! mark of a frame a flow starts on, and picking a link's target by clicking it.

use crate::app::App;
use crate::doc;
use crate::flow::{self, Action};
use crate::model::RNode;
use crate::theme::SELECTION;
use eframe::egui::{self, epaint::CubicBezierShape, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};
use serde_json::json;

/// The interaction waiting for its target to be clicked: `interactions[index]` of `node`.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkPick {
    pub node: String,
    pub index: usize,
}

/// Where an arrow leaves one box and enters another, with the way it points at each end.
fn ends(from: Rect, to: Rect) -> (Pos2, Vec2, Pos2) {
    if to.min.x >= from.max.x {
        (from.right_center(), vec2(1.0, 0.0), to.left_center())
    } else if to.max.x <= from.min.x {
        (from.left_center(), vec2(-1.0, 0.0), to.right_center())
    } else if to.min.y >= from.max.y {
        (from.center_bottom(), vec2(0.0, 1.0), to.center_top())
    } else {
        (from.center_top(), vec2(0.0, -1.0), to.center_bottom())
    }
}

fn arrow(p: &egui::Painter, from: Rect, to: Rect, color: Color32) {
    let (a, dir, b) = ends(from, to);
    let s = Stroke::new(1.5, color);
    let tip = b - dir * 7.0;
    let pull = dir * ((tip - a).length() * 0.4).clamp(16.0, 160.0);
    p.add(CubicBezierShape::from_points_stroke([a, a + pull, tip - pull, tip], false, Color32::TRANSPARENT, s));
    p.circle_filled(a, 3.5, color);
    let side = vec2(-dir.y, dir.x) * 4.5;
    p.add(Shape::convex_polygon(vec![b, tip + side, tip - side], color, Stroke::NONE));
}

impl App {
    fn screen_rect(&self, n: &RNode) -> Rect {
        let (cam, b) = (self.cam(), n.xf.bounds_of(n.size.x, n.size.y));
        Rect::from_two_pos(cam.apply(b.min), cam.apply(b.max))
    }

    /// The arrows of every link, the selection's own (and those that lead to it) in full colour
    /// and the rest faint. What shows or hides a layer is a dashed line, for the selection only.
    pub fn paint_links(&self, painter: &egui::Painter) {
        fn walk(app: &App, p: &egui::Painter, n: &RNode, strong: bool) {
            if !n.visible {
                return;
            }
            let picked = |n: &RNode| n.doc_id.as_ref().is_some_and(|id| app.selection.contains(id));
            let strong = strong || picked(n);
            for i in &n.interactions {
                let Some(t) = i.target.as_deref().and_then(|t| app.link_target(&n.path_id, t)) else { continue };
                if i.action.to_screen() && app.show_links {
                    let c = if strong || picked(t) { SELECTION } else { SELECTION.gamma_multiply(0.35) };
                    let (from, to) = (app.screen_rect(n), app.screen_rect(t));
                    if !to.contains_rect(from) {
                        arrow(p, from, to, c);
                    }
                } else if i.action.to_layer() && strong && t.visible && t.path_id != n.path_id {
                    let (a, dir, b) = ends(app.screen_rect(n), app.screen_rect(t));
                    p.extend(Shape::dashed_line(&[a, b], Stroke::new(1.25, SELECTION), 4.0, 3.0));
                    p.circle_filled(b - dir * 1.0, 2.5, SELECTION);
                }
            }
            n.children.iter().for_each(|c| walk(app, p, c, strong));
        }
        self.tree.iter().for_each(|n| walk(self, painter, n, false));
        // The link being made follows the pointer.
        if let Some(pick) = &self.link_pick {
            if let Some(n) = self.rnode(&pick.node) {
                let from = self.screen_rect(n);
                let to = match self.hover.as_deref().and_then(|h| self.rnode(h)) {
                    Some(t) => {
                        let r = self.screen_rect(t);
                        painter.rect_filled(r, 0.0, SELECTION.gamma_multiply(0.08));
                        painter.rect_stroke(r, 0.0, Stroke::new(2.0, SELECTION), StrokeKind::Outside);
                        r
                    }
                    None => Rect::from_center_size(self.to_screen(self.last_world_pointer), Vec2::ZERO),
                };
                if !to.contains_rect(from) {
                    arrow(painter, from, to, SELECTION);
                }
            }
            let text = if self.pick_action(pick).is_some_and(|a| a.to_layer()) { "Click the layer it changes, here or in the Layers list (a hidden one) · Esc cancels" } else { "Click the screen it opens · Esc cancels" };
            let g = painter.layout_no_wrap(text.into(), FontId::proportional(12.0), Color32::WHITE);
            let r = Align2::CENTER_TOP.align_size_within_rect(g.size() + vec2(20.0, 12.0), self.canvas_rect.shrink(12.0));
            painter.rect_filled(r, 8.0, SELECTION);
            painter.galley(r.min + vec2(10.0, 6.0), g, Color32::WHITE);
        }
    }

    /// The mark over a frame's top right corner when a flow starts on it: "▶ Checkout". Returns
    /// the room it takes from the frame's title; a click on it plays (see `flow_mark_at`).
    pub fn paint_flow_mark(&self, painter: &egui::Painter, n: &RNode, corner: Pos2, width: f32) -> f32 {
        let Some(name) = n.doc_id.as_deref().and_then(|id| self.doc.node_by_id(id)).and_then(flow::flow_name) else { return 0.0 };
        if width < 60.0 {
            return 0.0;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), FontId::proportional(11.0), Color32::WHITE);
        job.wrap = egui::text::TextWrapping::truncate_at_width((width * 0.5 - 24.0).max(8.0));
        let g = painter.layout_job(job);
        let size = vec2(g.size().x + 23.0, 17.0);
        let r = Rect::from_min_size(pos2(corner.x + width - size.x, corner.y - size.y - 3.0), size);
        painter.rect_filled(r, 5.0, SELECTION);
        let c = pos2(r.min.x + 9.5, r.center().y);
        painter.add(Shape::convex_polygon(vec![c + vec2(-3.0, -4.0), c + vec2(4.0, 0.0), c + vec2(-3.0, 4.0)], Color32::WHITE, Stroke::NONE));
        painter.galley(pos2(r.min.x + 17.0, r.center().y - g.size().y / 2.0), g, Color32::WHITE);
        if let Some(id) = &n.doc_id {
            self.flow_marks.borrow_mut().push((r, id.clone()));
        }
        size.x + 6.0
    }

    /// The frame whose flow mark is under a screen point.
    pub fn flow_mark_at(&self, screen: Pos2) -> Option<String> {
        if self.hide_overlays {
            return None;
        }
        self.flow_marks.borrow().iter().find(|(r, _)| r.contains(screen)).map(|(_, id)| id.clone())
    }

    fn pick_action(&self, pick: &LinkPick) -> Option<Action> {
        flow::parse(crate::sidebar::interactions_of(&self.doc, &pick.node).get(pick.index)?).ok().map(|i| i.action)
    }

    /// What the link being made would point at for a click on `id`: the whole screen for one
    /// that opens a screen, the layer itself for one that shows or hides it.
    fn link_end(&self, pick: &LinkPick, id: &str) -> Option<String> {
        if !self.pick_action(pick)?.to_screen() {
            return Some(id.to_string());
        }
        let top = |id: &str| self.tree.get(*self.index.get(id)?.first()?);
        let screen = top(id).filter(|n| n.kind == crate::model::Kind::Frame)?;
        // A screen doesn't open itself.
        (top(&pick.node).map(|n| &n.path_id) != Some(&screen.path_id)).then(|| screen.doc_id.clone()).flatten()
    }

    /// What a click at a world point would link to.
    pub fn link_end_at(&self, pick: &LinkPick, at: Pos2) -> Option<String> {
        let id = self.pick(at, true)?;
        self.link_end(pick, &id)
    }

    /// Point the link being made at the layer `id`, and stop picking.
    pub fn finish_link(&mut self, id: &str, now: f64) {
        let Some(pick) = self.link_pick.take() else { return };
        let Some(target) = self.link_end(&pick, id) else { return };
        let mut list = crate::sidebar::interactions_of(&self.doc, &pick.node);
        if let Some(i) = list.get_mut(pick.index).filter(|i| i.is_object()) {
            i["target"] = json!(target);
            self.checkpoint("", now);
            self.edit_node(&pick.node, |o| drop(o.insert("interactions".into(), json!(list))));
        }
    }

    /// A layer's name for the sidebar's target field, from the layer that carries the link.
    pub fn link_name(&self, from: &str, target: &str) -> Option<String> {
        self.link_target(from, target).map(|n| n.name.clone()).or_else(|| self.doc.node_by_id(target).map(doc::display_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Document;

    fn shop() -> App {
        App::for_test(Document::from_str(flow::tests::SHOP).unwrap())
    }

    fn target(a: &App, id: &str, n: usize) -> serde_json::Value {
        a.doc.node_by_id(id).unwrap()["interactions"][n]["target"].clone()
    }

    #[test]
    fn a_link_to_a_screen_takes_the_whole_screen_and_never_its_own() {
        let mut a = shop();
        a.link_pick = Some(LinkPick { node: "pay".into(), index: 0 });
        a.finish_link("no", 0.0);
        assert_eq!(target(&a, "pay", 0), "sure", "a click on a button inside means its screen");
        a.link_pick = Some(LinkPick { node: "pay".into(), index: 0 });
        a.finish_link("del", 0.0);
        assert_eq!(target(&a, "pay", 0), "sure", "its own screen changes nothing");
        assert!(a.link_pick.is_none());
        a.undo();
        assert_eq!(target(&a, "pay", 0), "done");
    }

    #[test]
    fn a_link_that_hides_a_layer_takes_the_layer() {
        let mut a = shop();
        a.edit_node("pay", |o| drop(o.insert("interactions".into(), json!([{"action": "hide"}]))));
        a.link_pick = Some(LinkPick { node: "pay".into(), index: 0 });
        a.finish_link("del", 0.0);
        assert_eq!(target(&a, "pay", 0), "del");
    }

    #[test]
    fn arrows_leave_on_the_side_that_faces_the_target() {
        let r = |x: f32, y: f32| Rect::from_min_size(pos2(x, y), vec2(10.0, 10.0));
        assert_eq!(ends(r(0.0, 0.0), r(50.0, 0.0)), (pos2(10.0, 5.0), vec2(1.0, 0.0), pos2(50.0, 5.0)));
        assert_eq!(ends(r(50.0, 0.0), r(0.0, 0.0)), (pos2(50.0, 5.0), vec2(-1.0, 0.0), pos2(10.0, 5.0)));
        assert_eq!(ends(r(0.0, 0.0), r(5.0, 50.0)), (pos2(5.0, 10.0), vec2(0.0, 1.0), pos2(10.0, 50.0)));
    }
}
