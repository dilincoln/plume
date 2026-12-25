//! Play: the prototype running. It draws one screen of the open document at a time and carries
//! out the `interactions` of its layers (see `flow`). Nothing it does changes the document: what
//! is open, shown or scrolled lives here and is gone when Play ends. The document can change
//! meanwhile (an agent at work, another person in the browser client) and the screen follows.

use crate::app::{hit_layers, App};
use crate::flow::{self, Action, Interaction, Place, Transition, Trigger};
use crate::geom::Affine;
use crate::model::RNode;
use crate::render::{self, RenderCtx};
use crate::theme::{self, SELECTION};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

const BAR_H: f32 = 44.0;
/// Room left around the screen, except in full screen.
const MARGIN: f32 = 24.0;
/// How long the clickable places stay lit after a click that hit none of them.
const HINT_SECS: f64 = 0.7;
/// A screen more than this many times taller than the window is a page to scroll, not to shrink.
const PAGE_RATIO: f32 = 1.4;

#[derive(Clone, PartialEq)]
struct Overlay {
    id: String,
    place: Place,
    how: Transition,
    ms: u32,
}

/// Where the prototype is: what Back returns to.
#[derive(Clone, Default)]
struct State {
    screen: String,
    overlays: Vec<Overlay>,
    /// Layers shown or hidden by an interaction, by path id.
    shown: BTreeMap<String, bool>,
    scroll: Vec2,
}

/// The current state laid out: its screen and overlays, cut out of the document's tree.
struct Scene {
    screen: RNode,
    overlays: Vec<(Overlay, RNode)>,
    /// Every layer of the document by path id: whether it is on, and the component it shows.
    layers: HashMap<String, (bool, Option<String>)>,
}

impl Scene {
    fn resolve(&self, from: &str, target: &str) -> Option<String> {
        flow::resolve(from, target, |id| self.layers.contains_key(id), |id| self.layers.get(id)?.1.as_deref())
    }

    /// What takes the clicks: the overlay on top, or the screen.
    fn top(&self) -> &RNode {
        self.overlays.last().map(|o| &o.1).unwrap_or(&self.screen)
    }
}

/// The scene being left, drawn while the next one comes in.
struct Leaving {
    scene: Rc<Scene>,
    scroll: Vec2,
    how: Transition,
    start: f64,
    secs: f64,
}

/// The layer under the pointer that has a hover, and what to put back when the pointer leaves.
struct Hover {
    layer: String,
    undo: Vec<(String, Option<bool>)>,
}

struct Visit {
    state: State,
    /// How the next screen came in, for going back the other way.
    how: Transition,
    ms: u32,
}

pub struct Player {
    start: String,
    state: State,
    history: Vec<Visit>,
    scene: Option<(String, Rc<Scene>)>,
    leaving: Option<Leaving>,
    hover: Option<Hover>,
    /// Delays by layer and index: when the layer came on screen, and whether it has fired.
    timers: HashMap<(String, usize), (f64, bool)>,
    hint_at: Option<f64>,
    /// 100% instead of fitted to the window.
    actual_size: bool,
    fullscreen: bool,
}

impl Player {
    fn new(start: String) -> Player {
        Player {
            state: State { screen: start.clone(), ..Default::default() },
            start,
            history: vec![],
            scene: None,
            leaving: None,
            hover: None,
            timers: HashMap::new(),
            hint_at: None,
            actual_size: false,
            fullscreen: false,
        }
    }

    /// Lay the current state out, when it or the document changed. None when its screen is gone.
    fn lay_out(&mut self, app: &App, ctx: &egui::Context) -> Option<Rc<Scene>> {
        let mut theme: Vec<String> = app.theme_sel.iter().map(|(k, v)| format!("{k}={v}")).collect();
        theme.sort();
        let open: Vec<&str> = self.state.overlays.iter().map(|o| o.id.as_str()).collect();
        let key = format!("{} {} {theme:?} {} {open:?} {:?}", app.revision, crate::fonts::generation(), self.state.screen, self.state.shown);
        if let Some((k, s)) = &self.scene {
            if *k == key {
                return Some(s.clone());
            }
        }
        fn adjust(list: &mut [RNode], state: &State) {
            for n in list {
                if let Some(on) = state.shown.get(&n.path_id) {
                    n.visible = *on;
                } else if n.path_id == state.screen || state.overlays.iter().any(|o| o.id == n.path_id) {
                    // A screen turned off on the canvas still opens.
                    n.visible = true;
                }
                adjust(&mut n.children, state);
            }
        }
        let tree = app.lay_out(ctx, |t| adjust(t, &self.state));
        let mut layers = HashMap::new();
        fn list_all(list: &[RNode], out: &mut HashMap<String, (bool, Option<String>)>) {
            for n in list {
                out.insert(n.path_id.clone(), (n.visible, n.component.clone()));
                list_all(&n.children, out);
            }
        }
        list_all(&tree, &mut layers);
        fn find<'a>(list: &'a [RNode], id: &str) -> Option<&'a RNode> {
            list.iter().find_map(|n| if n.path_id == id { Some(n) } else { find(&n.children, id) })
        }
        let screen = find(&tree, &self.state.screen)?.clone();
        // An overlay deleted while it is open closes.
        self.state.overlays.retain(|o| layers.contains_key(&o.id));
        let overlays = self.state.overlays.iter().filter_map(|o| Some((o.clone(), find(&tree, &o.id)?.clone()))).collect();
        let scene = Rc::new(Scene { screen, overlays, layers });
        self.scene = Some((key, scene.clone()));
        Some(scene)
    }

    /// Leave the scene on screen for the state just set, with a transition.
    fn change(&mut self, from: &Rc<Scene>, scroll: Vec2, how: Transition, ms: u32, now: f64) {
        self.leaving = (how != Transition::Instant && ms > 0).then(|| Leaving { scene: from.clone(), scroll, how, start: now, secs: ms as f64 / 1000.0 });
    }

    fn go_to(&mut self, scene: &Rc<Scene>, screen: String, how: Transition, ms: u32, now: f64) {
        let mut left = std::mem::replace(&mut self.state, State { screen, ..Default::default() });
        let scroll = left.scroll;
        // Back returns to the screen as it was, without the menu or dialog that led away.
        left.overlays.clear();
        self.history.push(Visit { state: left, how, ms });
        self.hover = None;
        self.timers.clear();
        self.change(scene, scroll, how, ms, now);
    }

    fn back(&mut self, scene: &Rc<Scene>, now: f64) {
        let Some(v) = self.history.pop() else { return };
        let scroll = std::mem::replace(&mut self.state, v.state).scroll;
        self.hover = None;
        self.timers.clear();
        self.change(scene, scroll, v.how.reversed(), v.ms, now);
    }

    /// Close the overlay on top the way it came in.
    fn close(&mut self, scene: &Rc<Scene>, now: f64) {
        let Some(o) = self.state.overlays.pop() else { return };
        self.hover = None;
        self.change(scene, self.state.scroll, o.how, o.ms, now);
    }

    fn restart(&mut self) {
        let (actual_size, fullscreen) = (self.actual_size, self.fullscreen);
        *self = Player { actual_size, fullscreen, ..Player::new(std::mem::take(&mut self.start)) };
    }

    /// Carry out one interaction of the layer `from`. True when it left the screen or overlay
    /// it was on, so the rest of that layer's list no longer applies.
    fn run(&mut self, scene: &Rc<Scene>, from: &str, i: &Interaction, now: f64, ctx: &egui::Context) -> bool {
        let target = i.target.as_deref().and_then(|t| scene.resolve(from, t));
        match (i.action, target) {
            (Action::Navigate, Some(t)) => {
                self.go_to(scene, t, i.transition, i.ms, now);
                true
            }
            (Action::Overlay, Some(id)) => {
                if self.state.overlays.iter().any(|o| o.id == id) {
                    return false;
                }
                self.state.overlays.push(Overlay { id, place: i.place, how: i.transition, ms: i.ms });
                self.hover = None;
                self.change(scene, self.state.scroll, i.transition, i.ms, now);
                true
            }
            (Action::Close, _) => {
                let open = !self.state.overlays.is_empty();
                self.close(scene, now);
                open
            }
            (Action::Back, _) => {
                let can = !self.history.is_empty();
                self.back(scene, now);
                can
            }
            (Action::Show | Action::Hide | Action::Toggle, Some(t)) => {
                let on = self.state.shown.get(&t).copied().or_else(|| scene.layers.get(&t).map(|l| l.0)).unwrap_or(true);
                let next = match i.action {
                    Action::Show => true,
                    Action::Hide => false,
                    _ => !on,
                };
                self.state.shown.insert(t, next);
                false
            }
            // Only the person's own click or key opens something outside Plume.
            (Action::Url, _) if matches!(i.trigger, Trigger::Click | Trigger::Key(_)) => {
                if let Some(u) = i.url.as_deref().filter(|u| flow::safe_url(u)) {
                    ctx.open_url(egui::OpenUrl::new_tab(u.trim()));
                }
                false
            }
            _ => false,
        }
    }

    /// Run every interaction of `n` that `on` picks, in order.
    fn run_all(&mut self, scene: &Rc<Scene>, n: &RNode, on: impl Fn(&Trigger) -> bool, now: f64, ctx: &egui::Context) {
        for i in n.interactions.iter().filter(|i| on(&i.trigger)) {
            if self.run(scene, &n.path_id, i, now, ctx) {
                break;
            }
        }
    }

    /// Start, leave or keep the hover for the layers under the pointer (outermost first).
    fn hover_over(&mut self, scene: &Rc<Scene>, chain: &[&RNode], now: f64, ctx: &egui::Context) {
        let over = chain.iter().rev().find(|n| n.interactions.iter().any(|i| i.trigger == Trigger::Hover)).copied();
        if self.hover.as_ref().map(|h| h.layer.as_str()) == over.map(|n| n.path_id.as_str()) {
            return;
        }
        for (id, was) in self.hover.take().map(|h| h.undo).unwrap_or_default() {
            match was {
                Some(on) => drop(self.state.shown.insert(id, on)),
                None => drop(self.state.shown.remove(&id)),
            }
        }
        let Some(n) = over else { return };
        let undo = n
            .interactions
            .iter()
            .filter(|i| i.trigger == Trigger::Hover && i.action.to_layer())
            .filter_map(|i| scene.resolve(&n.path_id, i.target.as_deref()?))
            .map(|t| (t.clone(), self.state.shown.get(&t).copied()))
            .collect();
        self.hover = Some(Hover { layer: n.path_id.clone(), undo });
        self.run_all(scene, n, |t| *t == Trigger::Hover, now, ctx);
    }

    /// Fire the delays that are due. A layer's delay counts from when it comes on screen, so a
    /// notice shown by a click can hide itself; under an overlay the screen's delays wait.
    fn tick(&mut self, scene: &Rc<Scene>, now: f64, ctx: &egui::Context) {
        fn walk<'a>(n: &'a RNode, top: bool, out: &mut Vec<(&'a RNode, usize, u32, bool)>) {
            if !n.visible {
                return;
            }
            for (k, i) in n.interactions.iter().enumerate() {
                if let Trigger::Delay(ms) = i.trigger {
                    out.push((n, k, ms, top));
                }
            }
            n.children.iter().for_each(|c| walk(c, top, out));
        }
        let mut found = vec![];
        walk(&scene.screen, scene.overlays.is_empty(), &mut found);
        for (k, (_, n)) in scene.overlays.iter().enumerate() {
            walk(n, k + 1 == scene.overlays.len(), &mut found);
        }
        self.timers.retain(|(id, k), _| found.iter().any(|(n, i, ..)| n.path_id == *id && i == k));
        for (n, k, ms, top) in found {
            let (since, fired) = self.timers.entry((n.path_id.clone(), k)).or_insert((now, false));
            let left = *since + ms as f64 / 1000.0 - now;
            if *fired || !top {
                continue;
            }
            if left > 0.0 {
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
                continue;
            }
            *fired = true;
            if self.run(scene, &n.path_id, &n.interactions[k], now, ctx) {
                return;
            }
        }
    }

    /// A key the prototype answers to. True when it did.
    fn key(&mut self, scene: &Rc<Scene>, key: Key, now: f64, ctx: &egui::Context) -> bool {
        fn find(n: &RNode, key: Key) -> Option<&RNode> {
            if !n.visible {
                return None;
            }
            if n.interactions.iter().any(|i| i.trigger == Trigger::Key(key)) {
                return Some(n);
            }
            n.children.iter().find_map(|c| find(c, key))
        }
        let Some(n) = find(scene.top(), key) else { return false };
        self.run_all(scene, n, |t| *t == Trigger::Key(key), now, ctx);
        true
    }
}

fn own_box(n: &RNode) -> Rect {
    n.xf.bounds_of(n.size.x, n.size.y)
}

/// The camera that draws `n` at `scale` with its top left corner at `at`, and the box it fills.
fn camera(n: &RNode, scale: f32, at: Pos2) -> (Affine, Rect) {
    let b = own_box(n);
    let cam = Affine::translate(at.x - b.min.x * scale, at.y - b.min.y * scale).mul(&Affine::scale(scale, scale));
    (cam, Rect::from_min_size(at, b.size() * scale))
}

/// How large a screen is drawn in `room`: whole, or at the window's width when it is a page.
fn fit(size: Vec2, room: Vec2, actual: bool) -> f32 {
    if actual || size.x <= 0.0 || size.y <= 0.0 {
        return 1.0;
    }
    let wide = room.x / size.x;
    let page = wide.min(1.0);
    if size.y * page > room.y * PAGE_RATIO {
        page
    } else {
        wide.min(room.y / size.y)
    }
    .max(0.01)
}

/// Where the screen goes: centred, or held by `scroll` on a side that doesn't fit. Also how far
/// it can scroll.
fn place_screen(n: &RNode, stage: Rect, margin: f32, actual: bool, scroll: Vec2) -> (Affine, Rect, Vec2) {
    let room = stage.shrink(margin);
    let size = own_box(n).size();
    let scale = fit(size, room.size(), actual);
    let drawn = size * scale;
    let most = (drawn - room.size()).max(Vec2::ZERO);
    let side = |k: usize| if most[k] > 0.0 { room.min[k] - scroll[k].clamp(0.0, most[k]) } else { room.center()[k] - drawn[k] / 2.0 };
    let (cam, rect) = camera(n, scale, pos2(side(0), side(1)));
    (cam, rect, most)
}

/// Where an overlay goes over the part of the screen in view, shrunk when it is larger.
fn place_overlay(n: &RNode, place: Place, view: Rect, scale: f32) -> (Affine, Rect) {
    let size = own_box(n).size();
    let scale = scale.min(view.width() / size.x.max(1.0)).min(view.height() / size.y.max(1.0)).max(0.01);
    let align = match place {
        Place::Center => Align2::CENTER_CENTER,
        Place::Top => Align2::CENTER_TOP,
        Place::Bottom => Align2::CENTER_BOTTOM,
        Place::Left => Align2::LEFT_CENTER,
        Place::Right => Align2::RIGHT_CENTER,
    };
    camera(n, scale, align.align_size_within_rect(size * scale, view).min)
}

/// The way something `how` brings in is still from its place, as a share of the window, when it
/// is `t` (0..1) of the way there.
fn slide(how: Transition, t: f32) -> Vec2 {
    let left = 1.0 - t;
    match how {
        Transition::SlideLeft => vec2(left, 0.0),
        Transition::SlideRight => vec2(-left, 0.0),
        Transition::SlideUp => vec2(0.0, left),
        Transition::SlideDown => vec2(0.0, -left),
        Transition::Instant | Transition::Dissolve => Vec2::ZERO,
    }
}

struct Stage<'a> {
    painter: egui::Painter,
    images: &'a mut render::ImageCache,
    ctx: egui::Context,
    rect: Rect,
    margin: f32,
    actual: bool,
}

impl Stage<'_> {
    fn paint(&mut self, n: &RNode, cam: Affine, clip: Rect, opacity: f32) {
        let clip = clip.intersect(self.rect);
        if !clip.is_positive() {
            return;
        }
        let mut rc = RenderCtx { painter: self.painter.with_clip_rect(clip), cam, images: self.images, egui_ctx: self.ctx.clone(), view: clip };
        render::paint_nodes(&mut rc, std::slice::from_ref(n), opacity);
    }

    /// A screen with the overlays open over it, moved by `shift` and faded to `opacity`. `shown`
    /// is how far in (0..1) each overlay is.
    fn scene(&mut self, screen: &RNode, overlays: &[(&Overlay, &RNode, f32)], scroll: Vec2, shift: Vec2, opacity: f32) {
        let (cam, rect, _) = place_screen(screen, self.rect, self.margin, self.actual, scroll);
        let moved = |c: Affine| Affine::translate(shift.x, shift.y).mul(&c);
        self.paint(screen, moved(cam), rect.translate(shift), opacity);
        let view = rect.intersect(self.rect);
        // The dimming has the screen's own round corners.
        let r = screen.radius.map(|r| (r * cam.scale_factor()).round().clamp(0.0, 255.0) as u8);
        let corners = egui::CornerRadius { nw: r[0], ne: r[1], se: r[2], sw: r[3] };
        for (o, n, t) in overlays {
            let clip = view.translate(shift).intersect(self.rect);
            self.painter.with_clip_rect(clip).rect_filled(rect.translate(shift), corners, Color32::from_black_alpha((110.0 * t * opacity) as u8));
            let (cam, _) = place_overlay(n, o.place, view, cam.scale_factor());
            let off = slide(o.how, *t) * view.size();
            let fade = if o.how == Transition::Dissolve { *t } else { 1.0 };
            self.paint(n, Affine::translate(off.x, off.y).mul(&moved(cam)), clip, opacity * fade);
        }
    }
}

fn bar_button(ui: &mut egui::Ui, icon: &str, tip: &str, enabled: bool) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), if enabled { Sense::click() } else { Sense::hover() });
    let c = ui.visuals().text_color();
    if enabled && resp.hovered() {
        ui.painter().rect_filled(r, 7.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    crate::icons::paint_ui(ui.painter(), Rect::from_center_size(r.center(), vec2(16.0, 16.0)), "lucide", icon, if enabled { c } else { c.gamma_multiply(0.35) });
    resp.on_hover_text(tip).clicked()
}

impl App {
    /// Play the prototype from the selected screen, or from where its flow starts.
    pub fn start_play(&mut self, ctx: &egui::Context) {
        self.ensure_tree(ctx);
        let Some(start) = self.play_from() else {
            return self.notify(ctx, "There is no screen to play yet: draw a frame first");
        };
        self.play_screen(ctx, start);
    }

    pub fn play_screen(&mut self, ctx: &egui::Context, start: String) {
        self.commit_text(App::now(ctx));
        self.title_edit = None;
        self.renaming = None;
        self.link_pick = None;
        self.drag = crate::app::Drag::None;
        ctx.memory_mut(|m| m.stop_text_input());
        self.play = Some(Player::new(start));
        ctx.request_repaint();
    }

    fn stop_play(&mut self, ctx: &egui::Context, p: &Player) {
        if p.fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        // The canvas picks up on the screen Play was showing.
        let top = self.index.get(&p.state.screen).and_then(|path| self.tree.get(*path.first()?)).and_then(|n| n.doc_id.clone());
        if let Some(id) = top {
            self.selection = vec![id];
        }
        ctx.request_repaint();
    }

    /// Play's whole window: the bar and the screen under it.
    pub fn play_view(&mut self, ui: &mut egui::Ui) {
        let Some(mut p) = self.play.take() else { return };
        let ctx = ui.ctx().clone();
        let now = App::now(&ctx);
        let full = ui.max_rect();
        self.canvas_rect = full;
        let pal = self.palette();

        // In full screen the bar only comes while the pointer is at the top.
        let bar = Rect::from_min_size(full.min, vec2(full.width(), BAR_H));
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        let show_bar = !p.fullscreen || pointer.is_some_and(|p| bar.contains(p));
        let stage = if p.fullscreen { full } else { Rect::from_min_max(bar.left_bottom(), full.max) };
        let margin = if p.fullscreen { 0.0 } else { MARGIN };

        let Some(mut scene) = p.lay_out(self, &ctx) else {
            self.stop_play(&ctx, &p);
            return self.notify(&ctx, "The screen being played was deleted");
        };
        if p.leaving.as_ref().is_some_and(|l| now >= l.start + l.secs) {
            p.leaving = None;
        }
        let still = p.leaving.is_none();
        let resp = ui.interact(stage, ui.scope_id().with("play-stage"), Sense::click());

        // ---- keys: the prototype's own first
        let mut exit = false;
        let keys: Vec<(Key, bool)> = ctx.input(|i| {
            let press = |e: &egui::Event| match e {
                egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } if !modifiers.command && !modifiers.ctrl && !modifiers.alt => Some((*key, modifiers.shift)),
                _ => None,
            };
            i.events.iter().filter_map(press).collect()
        });
        for (key, shift) in keys {
            if still && p.key(&scene, key, now, &ctx) {
                break;
            }
            match key {
                Key::Escape | Key::F5 => exit = true,
                Key::ArrowRight | Key::PageDown | Key::Space if !shift => p.step(self, &scene, 1, now),
                Key::ArrowLeft | Key::PageUp | Key::Space => p.step(self, &scene, -1, now),
                Key::Backspace => p.back(&scene, now),
                Key::R => p.restart(),
                Key::Z => p.actual_size = !p.actual_size,
                Key::F => p.set_fullscreen(&ctx, !p.fullscreen),
                _ => {}
            }
        }

        // ---- pointer
        let (cam, rect, most) = place_screen(&scene.screen, stage, margin, p.actual_size, p.state.scroll);
        let view = rect.intersect(stage);
        if still {
            if resp.hovered() && scene.overlays.is_empty() {
                p.state.scroll -= ctx.input(|i| i.smooth_scroll_delta);
            }
            p.state.scroll = p.state.scroll.clamp(Vec2::ZERO, most);
            let (cam, area) = match scene.overlays.last() {
                Some((o, n)) => place_overlay(n, o.place, view, cam.scale_factor()),
                None => (cam, rect),
            };
            let under = |at: Pos2| if view.contains(at) && area.contains(at) { hit_layers(std::slice::from_ref(scene.top()), cam.inverse().apply(at), 0.0) } else { vec![] };
            let chain = resp.hover_pos().map(under).unwrap_or_default();
            let on_click = |c: &[&RNode]| c.iter().rposition(|n| n.interactions.iter().any(|i| i.trigger == Trigger::Click));
            if on_click(&chain).is_some() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            // (A finger has no hover: a tap is only a click.)
            p.hover_over(&scene, &chain, now, &ctx);
            if let Some(at) = resp.clicked().then(|| resp.interact_pointer_pos()).flatten() {
                let chain = under(at);
                match on_click(&chain) {
                    Some(k) => p.run_all(&scene, chain[k], |t| *t == Trigger::Click, now, &ctx),
                    None if !scene.overlays.is_empty() && !area.contains(at) => p.close(&scene, now),
                    None => p.hint_at = Some(now),
                }
            }
            p.tick(&scene, now, &ctx);
        }
        if let Some(s) = p.lay_out(self, &ctx) {
            if !Rc::ptr_eq(&s, &scene) {
                ctx.request_repaint();
            }
            scene = s;
        }

        // ---- picture
        let painter = ui.painter_at(full);
        painter.rect_filled(full, 0.0, if p.fullscreen { Color32::BLACK } else { pal.canvas });
        {
            let mut st = Stage { painter: ui.painter_at(stage), images: &mut self.images, ctx: ctx.clone(), rect: stage, margin, actual: p.actual_size };
            let scroll = p.state.scroll;
            fn all(s: &Scene) -> Vec<(&Overlay, &RNode, f32)> {
                s.overlays.iter().map(|(o, n)| (o, n, 1.0)).collect()
            }
            match &p.leaving {
                None => st.scene(&scene.screen, &all(&scene), scroll, Vec2::ZERO, 1.0),
                Some(l) => {
                    let k = ((now - l.start) / l.secs).clamp(0.0, 1.0) as f32;
                    let t = 1.0 - (1.0 - k).powi(3);
                    if l.scene.screen.path_id == scene.screen.path_id {
                        // Only overlays come and go.
                        let has = |s: &Scene, o: &Overlay| s.overlays.iter().any(|x| x.0.id == o.id);
                        let mut list: Vec<(&Overlay, &RNode, f32)> = scene.overlays.iter().map(|(o, n)| (o, n, if has(&l.scene, o) { 1.0 } else { t })).collect();
                        list.extend(l.scene.overlays.iter().filter(|(o, _)| !has(&scene, o)).map(|(o, n)| (o, n, 1.0 - t)));
                        st.scene(&scene.screen, &list, scroll, Vec2::ZERO, 1.0);
                    } else {
                        let come = slide(l.how, t) * stage.size();
                        let gone = -slide(l.how, 1.0 - t) * stage.size();
                        st.scene(&l.scene.screen, &all(&l.scene), l.scroll, gone, 1.0);
                        st.scene(&scene.screen, &all(&scene), scroll, come, if l.how == Transition::Dissolve { t } else { 1.0 });
                    }
                    ctx.request_repaint();
                }
            }
        }
        // A click that hit nothing lights up what can be clicked.
        if let Some(t0) = p.hint_at {
            let k = ((now - t0) / HINT_SECS) as f32;
            if k >= 1.0 || p.leaving.is_some() {
                p.hint_at = None;
            } else {
                let (cam, rect, _) = place_screen(&scene.screen, stage, margin, p.actual_size, p.state.scroll);
                let view = rect.intersect(stage);
                let cam = scene.overlays.last().map(|(o, n)| place_overlay(n, o.place, view, cam.scale_factor()).0).unwrap_or(cam);
                fn walk(n: &RNode, f: &mut impl FnMut(&RNode)) {
                    if n.visible {
                        if n.interactions.iter().any(|i| i.trigger == Trigger::Click) {
                            f(n);
                        }
                        n.children.iter().for_each(|c| walk(c, f));
                    }
                }
                let painter = ui.painter_at(view);
                walk(scene.top(), &mut |n| {
                    let b = own_box(n);
                    let r = Rect::from_two_pos(cam.apply(b.min), cam.apply(b.max));
                    painter.rect_filled(r, 4.0, SELECTION.gamma_multiply(0.22 * (1.0 - k)));
                    painter.rect_stroke(r, 4.0, Stroke::new(1.5, SELECTION.gamma_multiply(1.0 - k)), StrokeKind::Inside);
                });
                ctx.request_repaint();
            }
        }
        if show_bar {
            exit |= self.play_bar(ui, bar, &pal, &mut p, &scene, now);
        }

        if exit {
            self.stop_play(&ctx, &p);
        } else {
            self.play = Some(p);
        }
    }

    /// The bar over the screen. True when Exit was pressed.
    fn play_bar(&mut self, ui: &mut egui::Ui, bar: Rect, pal: &theme::Palette, p: &mut Player, scene: &Rc<Scene>, now: f64) -> bool {
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(bar, 0.0, pal.panel);
        ui.painter().hline(bar.x_range(), bar.max.y, Stroke::new(1.0, pal.border));
        let screens = self.screens();
        let at = screens.iter().position(|s| *s == p.state.screen);
        let side = |ui: &mut egui::Ui, layout, f: &mut dyn FnMut(&mut egui::Ui)| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar.shrink2(vec2(8.0, 0.0))).layout(layout), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                f(ui);
            });
        };
        let mut exit = false;
        side(ui, egui::Layout::left_to_right(egui::Align::Center), &mut |ui| {
            if bar_button(ui, "undo-2", "Go back (Backspace)", !p.history.is_empty()) {
                p.back(scene, now);
            }
            if bar_button(ui, "rotate-ccw", "Start again (R)", true) {
                p.restart();
            }
            ui.add_space(8.0);
            if bar_button(ui, "chevron-left", "Previous screen (←)", at.is_some_and(|i| i > 0)) {
                p.step(self, scene, -1, now);
            }
            if let Some(i) = at {
                ui.label(egui::RichText::new(format!("{} / {}", i + 1, screens.len())).size(12.0).color(pal.muted));
            }
            if bar_button(ui, "chevron-right", "Next screen (→)", at.is_some_and(|i| i + 1 < screens.len())) {
                p.step(self, scene, 1, now);
            }
        });
        let painter = ui.painter_at(bar.shrink2(vec2(190.0, 0.0)));
        painter.text(bar.center(), Align2::CENTER_CENTER, &scene.screen.name, FontId::new(13.0, egui::FontFamily::Name("w500".into())), pal.text);
        side(ui, egui::Layout::right_to_left(egui::Align::Center), &mut |ui| {
            exit |= bar_button(ui, "x", "Stop playing (Esc)", true);
            // A page in a browser can't make its own window full screen from here.
            if self.client.is_none() && bar_button(ui, if p.fullscreen { "minimize" } else { "maximize" }, "Full screen (F)", true) {
                p.set_fullscreen(&ctx, !p.fullscreen);
            }
            let label = if p.actual_size { "100%" } else { "Fit" };
            if ui.add(egui::Button::new(label).frame(false).min_size(vec2(44.0, 30.0))).on_hover_text("Fit the window, or actual size (Z)").clicked() {
                p.actual_size = !p.actual_size;
            }
        });
        exit
    }
}

impl Player {
    /// The next or previous screen in reading order, like slides.
    fn step(&mut self, app: &App, scene: &Rc<Scene>, by: isize, now: f64) {
        let screens = app.screens();
        let next = screens.iter().position(|s| *s == self.state.screen).and_then(|i| i.checked_add_signed(by)).and_then(|i| screens.get(i));
        if let Some(s) = next {
            self.go_to(scene, s.clone(), Transition::Instant, 0, now);
        }
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, on: bool) {
        self.fullscreen = on;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Document;

    struct Run {
        app: App,
        ctx: egui::Context,
        t: f64,
    }

    /// The window is 1000 x 744, so the stage is 1000 x 700 and every test screen fits it.
    impl Run {
        fn new(doc: &str) -> Run {
            let mut app = App::for_test(Document::from_str(doc).unwrap());
            let ctx = app.egui_ctx.clone().unwrap();
            app.start_play(&ctx);
            let mut r = Run { app, ctx, t: 1.0 };
            r.frame(vec![]);
            r
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.t += 0.05;
            let raw = egui::RawInput { time: Some(self.t), events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 744.0))), ..Default::default() };
            let mut frame = eframe::Frame::_new_kittest();
            self.ctx.clone().run_ui(raw, |ui| eframe::App::ui(&mut self.app, ui, &mut frame)).textures_delta.clear();
        }

        fn wait(&mut self, secs: f64) {
            self.t += secs;
            self.frame(vec![]);
            self.frame(vec![]);
        }

        /// Where a layer is drawn, by its path id.
        fn at(&self, id: &str) -> Pos2 {
            let p = self.player();
            let scene = &p.scene.as_ref().unwrap().1;
            let stage = Rect::from_min_max(pos2(0.0, BAR_H), pos2(1000.0, 744.0));
            let (cam, rect, _) = place_screen(&scene.screen, stage, MARGIN, false, p.state.scroll);
            let cam = scene.overlays.last().map(|(o, n)| place_overlay(n, o.place, rect.intersect(stage), cam.scale_factor()).0).unwrap_or(cam);
            fn find<'a>(n: &'a RNode, id: &str) -> Option<&'a RNode> {
                if n.path_id == id { Some(n) } else { n.children.iter().find_map(|c| find(c, id)) }
            }
            cam.apply(own_box(find(scene.top(), id).unwrap()).center())
        }

        fn point(&mut self, p: Pos2) {
            self.frame(vec![egui::Event::PointerMoved(p)]);
            self.frame(vec![]);
        }

        fn click(&mut self, p: Pos2) {
            self.point(p);
            let press = |pressed| egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            self.frame(vec![press(true)]);
            self.frame(vec![press(false)]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key) {
            for pressed in [true, false] {
                self.frame(vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Default::default() }]);
            }
        }

        fn player(&self) -> &Player {
            self.app.play.as_ref().expect("still playing")
        }

        fn screen(&self) -> &str {
            &self.player().state.screen
        }

        fn shows(&self, id: &str) -> bool {
            self.player().scene.as_ref().unwrap().1.layers[id].0
        }
    }

    #[test]
    fn a_click_goes_to_the_next_screen_and_back_returns() {
        let mut r = Run::new(flow::tests::SHOP);
        assert_eq!(r.screen(), "cart");
        let before = r.app.doc.json.clone();
        r.click(r.at("pay"));
        assert_eq!(r.screen(), "done");
        assert!(r.player().leaving.is_some(), "it slides in");
        r.wait(0.5);
        assert!(r.player().leaving.is_none());
        r.click(r.at("again"));
        assert_eq!(r.screen(), "cart");
        assert!(r.player().leaving.as_ref().unwrap().how == Transition::SlideRight, "back slides the other way");
        assert_eq!(r.app.doc.json, before, "playing changes nothing in the document");
    }

    #[test]
    fn an_overlay_takes_the_clicks_and_closes_from_inside_or_outside() {
        let mut r = Run::new(flow::tests::SHOP);
        let (pay, del) = (r.at("pay"), r.at("del"));
        r.click(del);
        assert_eq!(r.player().state.overlays.len(), 1);
        r.click(r.at("no"));
        assert!(r.player().state.overlays.is_empty());
        r.click(del);
        r.click(pay);
        assert_eq!((r.screen(), r.player().state.overlays.len()), ("cart", 0), "a click outside closes it and does nothing else");
    }

    #[test]
    fn an_instance_shows_its_own_layer_and_the_component_stays_as_it_is() {
        let mut r = Run::new(flow::tests::SHOP);
        assert!(!r.shows("help1/tip"));
        r.click(r.at("help1/q"));
        assert!(r.shows("help1/tip") && !r.shows("tip"));
        r.click(r.at("help1/q"));
        assert!(!r.shows("help1/tip"));
    }

    #[test]
    fn a_click_on_nothing_lights_up_what_can_be_clicked() {
        let mut r = Run::new(flow::tests::SHOP);
        r.click(r.at("cart"));
        assert!(r.player().hint_at.is_some());
        r.wait(1.0);
        assert!(r.player().hint_at.is_none());
    }

    #[test]
    fn arrows_step_through_the_screens_and_escape_ends_on_the_one_shown() {
        let mut r = Run::new(flow::tests::SHOP);
        r.key(Key::ArrowRight);
        r.key(Key::ArrowRight);
        r.key(Key::ArrowRight);
        assert_eq!(r.screen(), "lost", "there is nothing after the last one");
        r.key(Key::ArrowLeft);
        assert_eq!(r.screen(), "done");
        r.key(Key::Escape);
        assert!(r.app.play.is_none());
        assert_eq!(r.app.selection, ["done"]);
    }

    const TIMED: &str = r##"{"version": "2.22", "children": [
      {"type": "frame", "id": "splash", "name": "Splash", "x": 0, "y": 0, "width": 400, "height": 300, "layout": "none", "interactions": [{"trigger": "delay", "delay": 2000, "target": "home"}]},
      {"type": "frame", "id": "home", "name": "Home", "x": 500, "y": 0, "width": 400, "height": 300, "layout": "none", "children": [
        {"type": "rectangle", "id": "save", "x": 0, "y": 0, "width": 50, "height": 50, "interactions": [{"action": "show", "target": "toast"}, {"trigger": "key", "key": "Escape", "action": "hide", "target": "save"}]},
        {"type": "rectangle", "id": "menu", "x": 100, "y": 0, "width": 50, "height": 50, "interactions": [{"trigger": "hover", "action": "show", "target": "list"}]},
        {"type": "rectangle", "id": "list", "x": 100, "y": 100, "width": 50, "height": 50, "enabled": false},
        {"type": "rectangle", "id": "toast", "x": 200, "y": 200, "width": 50, "height": 50, "enabled": false, "interactions": [{"trigger": "delay", "delay": 1000, "action": "hide", "target": "toast"}]}
      ]}
    ]}"##;

    #[test]
    fn delays_count_from_when_the_layer_comes_on_screen() {
        let mut r = Run::new(TIMED);
        r.wait(1.0);
        assert_eq!(r.screen(), "splash");
        r.wait(1.2);
        assert_eq!(r.screen(), "home");
        // Long after the screen opened, a notice still stays its own second.
        r.wait(5.0);
        r.click(r.at("save"));
        assert!(r.shows("toast"));
        r.wait(1.2);
        assert!(!r.shows("toast"));
    }

    #[test]
    fn what_a_hover_shows_goes_when_the_pointer_leaves() {
        let mut r = Run::new(TIMED);
        r.wait(2.2);
        r.point(r.at("menu"));
        assert!(r.shows("list"));
        r.point(pos2(5.0, 700.0));
        assert!(!r.shows("list"));
    }

    #[test]
    fn the_prototypes_own_key_comes_before_plays() {
        let mut r = Run::new(TIMED);
        r.wait(2.2);
        r.key(Key::Escape);
        assert!(!r.shows("save"), "Escape did what the design says");
        r.key(Key::Escape);
        assert!(r.app.play.is_none(), "with nothing left to answer it, it ends Play");
    }

    #[test]
    fn the_screen_follows_the_document_and_play_ends_with_its_screen() {
        let mut r = Run::new(TIMED);
        r.wait(2.2);
        r.app.edit_node("home", |o| drop(o.insert("name".into(), serde_json::json!("Start"))));
        r.frame(vec![]);
        assert_eq!(r.player().scene.as_ref().unwrap().1.screen.name, "Start");
        let path = r.app.doc.find_path("home").unwrap();
        r.app.doc.remove(&path);
        r.app.touch();
        r.frame(vec![]);
        assert!(r.app.play.is_none());
    }

    #[test]
    fn a_long_page_scrolls_and_a_slide_is_shown_whole() {
        let room = vec2(1200.0, 800.0);
        assert_eq!(fit(vec2(1920.0, 1080.0), room, false), 0.625);
        assert_eq!(fit(vec2(1440.0, 4000.0), room, false), 1200.0 / 1440.0);
        assert!((fit(vec2(390.0, 844.0), room, false) - 800.0 / 844.0).abs() < 1e-6, "a phone screen fits its height");
        assert_eq!(fit(vec2(1920.0, 1080.0), room, true), 1.0);
    }
}
