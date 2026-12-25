//! Editor state, the canvas (camera, tools, selection, dragging) and the frame loop.

use crate::doc::{self, Document};
use crate::geom::Affine;
use crate::layout::Layouter;
use crate::model::{self, BuildCtx, Kind, RNode};
use crate::render::{self, ImageCache, RenderCtx};
use crate::theme::{self, Palette, SELECTION};
use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Zoom limits: 2% to 25600%.
pub const MIN_ZOOM: f32 = 0.02;
pub const MAX_ZOOM: f32 = 256.0;
pub const SMALL_NUDGE: f32 = 1.0;
pub const BIG_NUDGE: f32 = 10.0;
pub const NOTE_W: f32 = 250.0;
pub const NOTE_H: f32 = 219.0;
pub const FIT_PADDING: f32 = 40.0;
pub const DEFAULT_FILL: &str = "#D9D9D9";
/// The pixel grid starts to show above this zoom.
pub const PIXEL_GRID_ZOOM: f32 = 4.0;
/// ...and reaches full strength this much later.
pub const PIXEL_GRID_FADE: f32 = 1.5;
/// A press turns into a drag after this many screen pixels.
pub const DRAG_THRESHOLD: f32 = 4.0;
/// Selection handle geometry in screen pixels: handle size, handle, edge and rotation hit zones.
pub const HANDLE_SIZE: f32 = 8.0;
pub const HANDLE_HIT: f32 = 15.0;
pub const EDGE_HIT: f32 = 15.0;
pub const ROTATE_HIT: f32 = 35.0;
/// Shift-rotation step in degrees.
pub const ROTATE_STEP: f32 = 15.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Move,
    Scale,
    Hand,
    Rect,
    Ellipse,
    Polygon,
    Pen,
    Text,
    Frame,
    Note,
    Icon,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Move => "Move",
            Tool::Scale => "Scale",
            Tool::Hand => "Hand",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Polygon => "Polygon",
            Tool::Pen => "Pen",
            Tool::Text => "Text",
            Tool::Frame => "Frame",
            Tool::Note => "Sticky note",
            Tool::Icon => "Icon",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Tool::Move => "V",
            Tool::Scale => "K",
            Tool::Hand => "H",
            Tool::Rect => "R",
            Tool::Ellipse => "O",
            Tool::Polygon => "",
            Tool::Pen => "P",
            Tool::Text => "T",
            Tool::Frame => "F",
            Tool::Note => "N",
            Tool::Icon => "",
        }
    }
    fn creates(self) -> bool {
        matches!(self, Tool::Rect | Tool::Ellipse | Tool::Polygon | Tool::Text | Tool::Frame | Tool::Note | Tool::Icon)
    }
}

#[derive(Clone)]
pub struct Snapshot {
    pub json: serde_json::Map<String, Value>,
    pub selection: Vec<String>,
}

pub enum Drag {
    None,
    Pan { last: Pos2 },
    /// `bounds`: the moved layers' box when the drag began (world), for snapping.
    /// `shift`: the moved layers can be moved on the drawn tree directly, without building it
    /// again (see `App::can_shift`).
    Move { start: Pos2, items: Vec<MoveItem>, reorder: Option<String>, moved: bool, bounds: Option<Rect>, shift: bool },
    Resize { id: String, handle: (i8, i8), start: Pos2, orig: Rect, parent_inv: Affine, orig_json: Value, scale_mode: bool },
    BoxSelect { start: Pos2, additive: Vec<String> },
    /// Rotating the selection around its centre.
    Rotate { center: Pos2, start_angle: f32, items: Vec<RotateItem> },
    Create { tool: Tool, start: Pos2, id: String, parent_inv: Affine },
}

#[derive(Clone)]
pub struct RotateItem {
    pub id: String,
    pub rotation: f32,
    pub origin: Pos2,
    pub parent_inv: Affine,
}

pub enum HandleHit {
    Resize(i8, i8),
    Rotate,
}

/// A layer drawn away from where its layout puts it, gliding back (eased every frame):
/// `offset` is in world units; `pinned` holds it still (a layer being
/// dragged in a flex layout follows the pointer this way).
#[derive(Clone, Copy, Debug)]
pub struct Anim {
    pub offset: Vec2,
    pub pinned: bool,
}

/// How fast offsets ease back, per second: offset * e^(-20 dt).
pub const ANIM_RATE: f32 = 20.0;
/// An offset this small (world units) ends.
pub const ANIM_DONE: f32 = 0.5;

pub struct MoveItem {
    pub id: String,
    pub orig: Pos2,
    pub parent_inv: Affine,
}

pub enum DialogKind {
    Open,
    /// Attach a file to the next chat message.
    Attach,
    SaveDoc,
    Export(ExportKind),
    /// A font file for row n of the Custom Fonts window.
    FontFile(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExportKind {
    Png,
    Jpeg,
    Svg,
    Html,
}

impl ExportKind {
    pub fn ext(self) -> &'static str {
        match self {
            ExportKind::Png => "png",
            ExportKind::Jpeg => "jpg",
            ExportKind::Svg => "svg",
            ExportKind::Html => "html",
        }
    }
}

pub struct FileDialog {
    pub kind: DialogKind,
    pub dir: PathBuf,
    pub name: String,
    pub error: Option<String>,
}

pub struct PendingShot {
    pub path: PathBuf,
    pub kind: ExportKind,
    pub stage: u8,
    pub saved_cam: (Vec2, f32),
    /// Copy the picture to the clipboard instead of saving it to `path`.
    pub clip: Option<Arc<Mutex<Option<egui::ColorImage>>>>,
    /// What to photograph (canvas units); the selection when None.
    pub target: Option<Rect>,
    /// An agent's view_nodes call waiting for this picture.
    pub reply: Option<AgentShot>,
    /// Output pixels per canvas unit (0 = as drawn on the canvas).
    pub scale: f32,
}

/// A view_nodes picture an agent asked for: taken from the canvas a few frames later, then sent
/// back on `reply`.
pub struct ViewJob {
    pub ids: Vec<String>,
    pub jpeg: bool,
    /// The tab it was asked in (`Ai::route`): a picture of another tab's design would be wrong.
    pub route: u64,
    pub reply: std::sync::mpsc::Sender<Result<serde_json::Value, String>>,
}

/// One picture of an agent's view_nodes answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    /// The nodes asked for that it shows (empty for the whole canvas).
    pub ids: Vec<String>,
    /// The top-level layers drawn in it: the ones these nodes are in, and none of their
    /// neighbours on the canvas. Everything when empty.
    pub roots: Vec<String>,
    pub rect: Rect,
    /// The nodes are too far apart, and too many, for pictures of their own.
    pub overview: bool,
}

/// A view_nodes call being photographed: the picture being taken, the ones after it, and the
/// answer so far.
pub struct AgentShot {
    pub job: ViewJob,
    pub picture: Picture,
    pub rest: std::collections::VecDeque<Picture>,
    pub blocks: Vec<serde_json::Value>,
}

/// The most pictures one view_nodes answer holds.
const MAX_PICTURES: usize = 8;

/// How long the view takes to fly to a layer picked in the chat.
pub const CAM_FLY_SECS: f64 = 0.45;
/// The closest a fly to a layer zooms in (person's request: small layers zoomed in far too much).
pub const GO_TO_MAX_ZOOM: f32 = 2.0;

/// A camera flight: from `(zoom, world point at the middle of the view)` to framing the world
/// rect `to`, when it started, and the `(zoom, offset)` it last set.
#[derive(Clone, Copy)]
pub struct CamFly {
    pub from: (f32, Vec2),
    pub to: Rect,
    pub start: f64,
    pub last: (f32, Vec2),
}

pub struct App {
    pub doc: Document,
    pub revision: u64,
    pub(crate) built: Option<(u64, String)>,
    pub tree: Vec<RNode>,
    pub index: HashMap<String, Vec<usize>>,
    pub undo: Vec<Snapshot>,
    pub redo: Vec<Snapshot>,
    pub saved_revision: u64,
    pub(crate) last_checkpoint: (String, f64),
    pub selection: Vec<String>,
    pub tool: Tool,
    pub offset: Vec2,
    pub zoom: f32,
    pub drag: Drag,
    pub hover: Option<String>,
    pub editing_text: Option<(String, String, bool)>,
    pub pen_points: Vec<Pos2>,
    pub theme_sel: HashMap<String, String>,
    /// The floating Variables or Theme panel beside the tool island, when open.
    pub floating: Option<crate::varpanel::Floating>,
    /// The theme axis whose values are the Variables table's columns.
    pub var_axis: Option<String>,
    pub dark: bool,
    applied_dark: Option<bool>,
    pub show_ui: bool,
    /// The left sidebar (layers); closed by default.
    pub show_layers: bool,
    /// `--select <name>`: a layer to select once the document is laid out (for screenshots).
    pub select_at_start: Option<String>,
    pub show_pixel_grid: bool,
    /// Moving layers snap to the layers around them (on by default).
    pub snap_to_objects: bool,
    /// The guides of the current move's snap, in world coordinates (drawn while moving).
    pub snap_lines: Vec<crate::snap::Line>,
    /// While moving layers over a frame with a flex layout: that frame and the place among its
    /// children they would go.
    pub drop_hint: Option<(String, usize)>,
    /// Layers gliding to their place (see [`Anim`]) and how much of each offset the drawn tree
    /// carries right now (cleared whenever the tree is built again).
    pub anims: HashMap<String, Anim>,
    /// A camera flight to a layer in progress (`go_to_node`).
    pub cam_fly: Option<CamFly>,
    pub anim_applied: HashMap<String, Vec2>,
    /// A layer drawn above everything else while dragged in a flex layout.
    pub on_top: Option<String>,
    pub images: ImageCache,
    pub dialog: Option<FileDialog>,
    /// The Custom Fonts window, while open.
    pub custom_fonts: Option<crate::fontui::CustomFonts>,
    pub show_shortcuts: bool,
    pub code_view: Option<String>,
    pub toast: Option<(String, f64)>,
    pub canvas_rect: Rect,
    pub fit_pending: bool,
    pub screenshot_path: Option<PathBuf>,
    pub frame_count: u64,
    pub shot_done: Arc<Mutex<Option<Result<(), String>>>>,
    shot_requested: bool,
    pub pending_shot: Option<PendingShot>,
    /// The properties panel was hidden from its header (a button on the canvas brings it back).
    pub props_hidden: bool,
    /// The canvas shows "Fetching fonts" until the open document's text has its fonts:
    /// (when it started, frames in a row with nothing waiting, whether anything waited). None
    /// once done.
    pub font_gate: Option<(f64, u32, bool)>,
    /// When the loading cover started fading out.
    pub font_fade: Option<f64>,
    /// The sidebar Export section's scale and format.
    pub export_scale: f32,
    pub export_pick: ExportKind,
    /// The scale of the next PNG/JPEG export: output pixels per canvas unit (0 = as drawn on
    /// the canvas, which fits the layers to the window).
    pub shot_scale: f32,
    /// The sidebar Code section: SVG instead of HTML, and whether Copy HTML writes a whole page.
    pub code_svg: bool,
    pub code_scaffold: bool,
    /// Code export setting "Center the page content" (on by default).
    pub code_center: bool,
    /// How HTML carries its styles in the Code section, Export HTML and Show code: Tailwind
    /// classes (the default) or CSS rules.
    pub code_flavor: crate::export::Flavor,
    pub expanded: HashSet<String>,
    pub renaming: Option<(String, String)>,
    /// A top-level frame's title being renamed on the canvas (double click on it): its id, the
    /// text so far, and whether the field has had focus yet.
    pub title_edit: Option<(String, String, bool)>,
    pub recent: Vec<PathBuf>,
    pub last_world_pointer: Pos2,
    pub hide_overlays: bool,
    pub egui_ctx: Option<egui::Context>,
    /// The AI chat, its settings and the MCP bridge.
    pub ai: crate::ai::Ai,
    /// What agents are doing on the canvas, drawn over it.
    pub fx: crate::agentfx::AgentFx,
    /// The open designs, one tab each, and the session kept across restarts.
    pub tabs: crate::tabs::Tabs,
    /// view_nodes pictures waiting their turn (one photo at a time).
    pub view_queue: std::collections::VecDeque<ViewJob>,
    /// Set while `pump_background` runs a tab that isn't on screen.
    pub(crate) in_background: bool,
    /// Where each top-level frame's title was drawn last frame (screen rect, frame id), so a
    /// click on a title selects (and drags) its frame.
    title_rects: std::cell::RefCell<Vec<(Rect, String)>>,
    /// Where each flow's mark was drawn last frame, by the frame it starts on.
    pub(crate) flow_marks: std::cell::RefCell<Vec<(Rect, String)>>,
    /// The prototype running (see `play`): it takes the whole window while it does.
    pub play: Option<crate::play::Player>,
    /// The interaction whose target the next click picks (see `links`).
    pub link_pick: Option<crate::links::LinkPick>,
    /// The canvas shows where the prototype's links lead.
    pub show_links: bool,
    /// The zoom the last picture was taken at (for view_nodes' caption).
    shot_zoom: f32,
    /// The web mirror (Settings › Web), when it is on.
    #[cfg(not(target_arch = "wasm32"))]
    pub mirror: crate::mirror::Mirror,
    /// Set when this Plume runs in a browser as a client of the desktop app (see `client`):
    /// it works on the desktop's document, and what it changes goes back there.
    pub client: Option<crate::client::Client>,
}

impl App {
    /// The app's state around a document, before any tab, bridge or window is set up.
    fn from_parts(doc: Document, ctx: &egui::Context, screenshot: Option<PathBuf>, toast: Option<(String, f64)>) -> Self {
    App {
        images: ImageCache { base_dir: doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())), textures: HashMap::new() },
        doc,
        revision: 1,
        built: None,
        tree: vec![],
        index: HashMap::new(),
        undo: vec![],
        redo: vec![],
        saved_revision: 1,
        last_checkpoint: (String::new(), -10.0),
        selection: vec![],
        tool: Tool::Move,
        offset: vec2(0.0, 0.0),
        zoom: 1.0,
        drag: Drag::None,
        hover: None,
        editing_text: None,
        pen_points: vec![],
        theme_sel: HashMap::new(),
        floating: None,
        var_axis: None,
        dark: false,
        applied_dark: None,
        show_ui: true,
        show_layers: false,
        select_at_start: None,
        show_pixel_grid: true,
        snap_to_objects: true,
        snap_lines: Vec::new(),
        drop_hint: None,
        anims: HashMap::new(),
        cam_fly: None,
        anim_applied: HashMap::new(),
        on_top: None,
        dialog: None,
        custom_fonts: None,
        show_shortcuts: false,
        code_view: None,
        toast,
        canvas_rect: Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0)),
        fit_pending: true,
        screenshot_path: screenshot,
        frame_count: 0,
        shot_done: Arc::new(Mutex::new(None)),
        shot_requested: false,
        pending_shot: None,
        props_hidden: false,
        font_gate: Some((-1.0, 0, false)),
        font_fade: None,
        export_scale: 1.0,
        export_pick: ExportKind::Png,
        shot_scale: 0.0,
        code_svg: false,
        code_scaffold: true,
        code_center: true,
        code_flavor: crate::export::Flavor::Tailwind,
        expanded: HashSet::new(),
        renaming: None,
        title_edit: None,
        recent: crate::files::load_recent(),
        last_world_pointer: Pos2::ZERO,
        hide_overlays: false,
        view_queue: Default::default(),
        in_background: false,
        title_rects: Default::default(),
        flow_marks: Default::default(),
        play: None,
        link_pick: None,
        show_links: true,
        shot_zoom: 1.0,
        #[cfg(not(target_arch = "wasm32"))]
        mirror: Default::default(),
        client: None,
        egui_ctx: Some(ctx.clone()),
        ai: crate::ai::Ai::new(),
        fx: Default::default(),
        tabs: Default::default(),
    }
    }

    /// An app around a document for unit tests: fonts installed, the tree built and laid out.
    #[cfg(test)]
    pub fn for_test(doc: Document) -> Self {
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        // Nothing draws these frames: the font texture they made is let go on purpose (egui
        // otherwise takes a dropped, unapplied texture change for a mistake).
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let mut app = App::from_parts(doc, &ctx, None, None);
        app.reset_theme_selection();
        app.ensure_tree(&ctx);
        app
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(cc: &eframe::CreationContext<'_>, file: Option<PathBuf>, screenshot: Option<PathBuf>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let mut toast = None;
        let doc = match &file {
            Some(p) => match Document::load(p) {
                Ok(d) => d,
                Err(e) => {
                    toast = Some((e, 0.0));
                    Document::from_str(crate::sample::WELCOME).unwrap_or_else(|_| Document::empty())
                }
            },
            None => Document::from_str(crate::sample::WELCOME).unwrap_or_else(|_| Document::empty()),
        };
        let mut app = App::from_parts(doc, &cc.egui_ctx, screenshot, toast);
        app.reset_theme_selection();
        app.start_tabs(file.as_deref(), &cc.egui_ctx);
        app.ensure_bridge(&cc.egui_ctx);
        app.follow_theme(&cc.egui_ctx);
        #[cfg(not(target_arch = "wasm32"))]
        app.apply_mirror(&cc.egui_ctx);
        if !app.ai.settings.onboarded && app.screenshot_path.is_none() {
            app.open_onboarding();
        }
        if app.screenshot_path.is_some() {
            match std::env::var("PLUME_SHOT_POPUP").as_deref() {
                Ok(p) if p.starts_with("settings") => {
                    app.ai.draft = Some(app.ai.settings.clone());
                    let n = p.strip_prefix("settings").and_then(|n| n.parse::<u8>().ok()).unwrap_or(0);
                    cc.egui_ctx.data_mut(|m| m.insert_temp(crate::chat::settings_tab_id(), n));
                }
                Ok(p) if p.starts_with("onboarding") => {
                    app.open_onboarding();
                    if let (Some(o), Some(n)) = (app.ai.onboarding.as_mut(), p.strip_prefix("onboarding").and_then(|n| n.parse::<u8>().ok())) {
                        o.step = n;
                    }
                }
                Ok("skills") => app.ai.input = "A pricing page /".into(),
                Ok("variables") => app.floating = Some(crate::varpanel::Floating::Variables),
                // The Variables title being renamed in place.
                Ok("variables-rename") => {
                    app.floating = Some(crate::varpanel::Floating::Variables);
                    cc.egui_ctx.data_mut(|d| d.insert_temp(egui::Id::unique("axis-rename-edit"), "Mode".to_string()));
                }
                Ok("theme") => app.floating = Some(crate::varpanel::Floating::Theme),
                // Three tabs: the start document, an edited one never saved, and a blank one.
                Ok("tabs") => {
                    if let Ok(d) = crate::doc::Document::from_str(crate::sample::WELCOME) {
                        app.add_tab(&cc.egui_ctx, d, true);
                    }
                    app.add_tab(&cc.egui_ctx, crate::doc::Document::empty(), false);
                    app.switch_tab(&cc.egui_ctx, 1);
                }
                // Three conversations in this project, the list open.
                Ok("chats") => {
                    use crate::ai::ChatItem;
                    for (q, a) in [
                        ("A pricing page with three tiers and a FAQ", "Added the Pricing frame with three plans and six questions."),
                        ("Make the hero section darker and round the buttons", "Done: dark hero surface, 10 px button corners."),
                    ] {
                        app.ai.push(None, ChatItem::User(q.into()));
                        app.ai.push(Some("main".into()), ChatItem::Assistant(a.into()));
                        app.ai.new_chat();
                    }
                    app.ai.push(None, ChatItem::User("Add a mobile version of the landing page".into()));
                }
                // Tabs keep apart: a chat and a draft message in the first tab, a long-named
                // second tab, a short one; the run opens the third (PLUME_SHOT_SWITCH=<n> goes to
                // another tab later, to see that tab's own chat come back).
                Ok("isolate") => {
                    app.ai.push(None, crate::ai::ChatItem::User("Make the hero section darker".into()));
                    app.ai.push(Some("main".into()), crate::ai::ChatItem::Assistant("Done: the hero now uses the dark surface colour.".into()));
                    app.ai.input = "Also round the buttons".into();
                    if let Ok(mut d) = crate::doc::Document::from_str(crate::sample::WELCOME) {
                        d.path = Some(std::path::PathBuf::from("/tmp/plume-e2e-scratch/Spring launch landing page with pricing.pen"));
                        app.add_tab(&cc.egui_ctx, d, false);
                    }
                    app.add_tab(&cc.egui_ctx, App::new_tab_document(), false);
                }
                // The prompt box with text, a skill badge and focus; `running` shows the stop button.
                Ok("composer") | Ok("running") => {
                    app.ai.input = "A pricing page with three tiers and a FAQ".into();
                    app.ai.skills.push("landing-page".into());
                    cc.egui_ctx.memory_mut(|m| m.request_focus(egui::Id::unique("chat-input")));
                    if std::env::var("PLUME_SHOT_POPUP").as_deref() == Ok("running") {
                        app.ai.running = 1;
                    }
                }
                _ => {}
            }
        }
        if let Some(p) = &file {
            if app.doc.path.is_some() {
                crate::files::push_recent(&mut app.recent, p);
            }
        }
        app
    }

    /// Plume in a browser: an empty canvas until the desktop app's document arrives, and a
    /// chat that asks the desktop app for everything it does.
    #[cfg(target_arch = "wasm32")]
    pub fn new_client(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install_fonts(&cc.egui_ctx);
        let mut app = App::from_parts(Document::empty(), &cc.egui_ctx, None, None);
        app.reset_theme_selection();
        app.ai.asks = Some(Vec::new());
        app.client = Some(crate::client::Client::connect(&cc.egui_ctx));
        app
    }

    /// Make the web mirror match the settings: start it, stop it, or move it between this
    /// computer only and the network. The link's key is made the first time it is needed.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn apply_mirror(&mut self, ctx: &egui::Context) {
        // A screenshot run leaves the port to the Plume the person has open; PLUME_SHOT_MIRROR=1
        // starts it anyway (to try the mirror against a window that never takes the focus).
        if self.screenshot_path.is_some() && std::env::var_os("PLUME_SHOT_MIRROR").is_none() {
            return;
        }
        let s = &mut self.ai.settings;
        if s.mirror && s.mirror_key.is_empty() {
            s.mirror_key = crate::mirror::new_token();
            if let Err(e) = s.save() {
                self.mirror.stop();
                self.mirror.error = Some(format!("Couldn't save the link's key: {e}"));
                return;
            }
        }
        let s = &self.ai.settings;
        self.mirror.apply(ctx, s.mirror, s.mirror_local_only, s.mirror_port, &s.mirror_key);
    }

    pub fn reset_theme_selection(&mut self) {
        self.theme_sel.clear();
        for (axis, vals) in self.doc.themes() {
            if let Some(v) = vals.first() {
                self.theme_sel.insert(axis, v.clone());
            }
        }
        // The interface's own dark mode picks the document's dark theme when there is one.
        if self.dark {
            for (axis, vals) in self.doc.themes() {
                if let Some(v) = vals.iter().find(|v| v.eq_ignore_ascii_case("dark")) {
                    self.theme_sel.insert(axis, v.clone());
                }
            }
        }
    }

    pub fn palette(&self) -> Palette {
        theme::palette(self.dark)
    }

    pub fn now(ctx: &egui::Context) -> f64 {
        ctx.input(|i| i.time)
    }

    pub fn notify(&mut self, ctx: &egui::Context, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Self::now(ctx)));
    }

    // ---------------- history ----------------

    /// Save an undo step before a change. Calls with the same key within a second merge into one step.
    pub fn checkpoint(&mut self, key: &str, now: f64) {
        let merge = !key.is_empty() && self.last_checkpoint.0 == key && now - self.last_checkpoint.1 < 1.0;
        self.last_checkpoint = (key.to_string(), now);
        if !merge {
            if let Some(c) = self.client.as_mut() {
                // In a browser client the history is the desktop's: it is told a step begins.
                c.begin_step();
            } else {
                self.undo.push(Snapshot { json: self.doc.json.clone(), selection: self.selection.clone() });
                if self.undo.len() > 300 {
                    self.undo.remove(0);
                }
                self.redo.clear();
            }
        }
        self.touch();
    }

    /// In a browser client, say that this needs the desktop app and answer true: the few
    /// things that can't be asked of it from a browser (a picture for the clipboard, font
    /// files to bring into the design).
    pub fn desktop_only(&mut self) -> bool {
        if self.client.is_none() {
            return false;
        }
        if let Some(ctx) = self.egui_ctx.clone() {
            self.notify(&ctx, "That's done in the desktop app for now");
        }
        true
    }

    pub fn can_undo(&self) -> bool {
        self.client.as_ref().map_or(!self.undo.is_empty(), |c| c.can_undo)
    }

    pub fn can_redo(&self) -> bool {
        self.client.as_ref().map_or(!self.redo.is_empty(), |c| c.can_redo)
    }

    /// Whether the pointer is busy moving, sizing or drawing something on the canvas.
    pub(crate) fn dragging(&self) -> bool {
        !matches!(self.drag, Drag::None)
    }

    pub fn touch(&mut self) {
        self.revision += 1;
    }

    pub fn undo(&mut self) {
        if let Some(c) = self.client.as_mut() {
            return c.ask(serde_json::json!({"cmd": "undo"}));
        }
        if let Some(s) = self.undo.pop() {
            self.redo.push(Snapshot { json: self.doc.json.clone(), selection: self.selection.clone() });
            self.doc.json = s.json;
            self.selection = s.selection;
            self.last_checkpoint = (String::new(), -10.0);
            self.touch();
        }
    }

    pub fn redo(&mut self) {
        if let Some(c) = self.client.as_mut() {
            return c.ask(serde_json::json!({"cmd": "redo"}));
        }
        if let Some(s) = self.redo.pop() {
            self.undo.push(Snapshot { json: self.doc.json.clone(), selection: self.selection.clone() });
            self.doc.json = s.json;
            self.selection = s.selection;
            self.last_checkpoint = (String::new(), -10.0);
            self.touch();
        }
    }

    pub fn is_modified(&self) -> bool {
        self.revision != self.saved_revision
    }

    pub fn replace_document(&mut self, doc: Document) {
        self.font_gate = Some((-1.0, 0, false));
        self.font_fade = None;
        self.images = ImageCache { base_dir: doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())), textures: HashMap::new() };
        self.doc = doc;
        self.undo.clear();
        self.redo.clear();
        self.selection.clear();
        self.editing_text = None;
        self.title_edit = None;
        self.pen_points.clear();
        self.expanded.clear();
        self.revision += 1;
        self.saved_revision = self.revision;
        self.built = None;
        self.fit_pending = true;
        self.reset_theme_selection();
    }

    // ---------------- render tree ----------------

    pub fn ensure_tree(&mut self, ctx: &egui::Context) {
        let mut theme_key: Vec<String> = self.theme_sel.iter().map(|(k, v)| format!("{k}={v}")).collect();
        theme_key.sort();
        // Text is measured again when a font finishes loading.
        theme_key.push(format!("fonts#{}", crate::fonts::generation()));
        let key = (self.revision, theme_key.join(";"));
        if self.built.as_ref() == Some(&key) {
            return;
        }
        let tree = self.lay_out(ctx, |_| {});
        let mut index = HashMap::new();
        fn idx(nodes: &[RNode], path: &mut Vec<usize>, out: &mut HashMap<String, Vec<usize>>) {
            for (i, n) in nodes.iter().enumerate() {
                path.push(i);
                if let Some(id) = &n.doc_id {
                    out.insert(id.clone(), path.clone());
                }
                idx(&n.children, path, out);
                path.pop();
            }
        }
        idx(&tree, &mut vec![], &mut index);
        self.tree = tree;
        self.index = index;
        self.built = Some(key);
        // The new tree is drawn where the layout puts things; animations apply again on it.
        self.anim_applied.clear();
        // Drop selected ids that no longer exist.
        let index = &self.index;
        self.selection.retain(|id| index.contains_key(id));
    }

    /// The document as a laid-out tree; `adjust` changes the nodes before they get their places.
    pub fn lay_out(&self, ctx: &egui::Context, adjust: impl FnOnce(&mut Vec<RNode>)) -> Vec<RNode> {
        let mut tree = BuildCtx::new(&self.doc).build_list(self.doc.children(), &self.theme_sel, None, 0);
        adjust(&mut tree);
        let ctx = ctx.clone();
        let mut measure = move |t: &model::TextSpec, wrap: Option<f32>| render::measure_text(&ctx, t, wrap);
        Layouter::new(&mut measure).layout_roots(&mut tree);
        tree
    }

    pub fn rnode(&self, id: &str) -> Option<&RNode> {
        let path = self.index.get(id)?;
        let mut list = &self.tree;
        let mut node = None;
        for &i in path {
            let n = list.get(i)?;
            node = Some(n);
            list = &n.children;
        }
        node
    }

    /// The render node of a document id or of a path id into instances (`inst/layer`), with its
    /// parent render node (None at root level).
    pub fn rnode_path(&self, id: &str) -> Option<(&RNode, Option<&RNode>)> {
        let chain = self.rnode_chain(id)?;
        let n = *chain.last()?;
        let parent = chain.len().checked_sub(2).map(|i| chain[i]);
        Some((n, parent))
    }

    /// The render node of an id's parent (None for root level).
    pub fn rparent(&self, id: &str) -> Option<&RNode> {
        let path = self.index.get(id)?;
        if path.len() < 2 {
            return None;
        }
        let mut list = &self.tree;
        let mut node = None;
        for &i in &path[..path.len() - 1] {
            let n = list.get(i)?;
            node = Some(n);
            list = &n.children;
        }
        node
    }

    pub fn parent_xf(&self, id: &str) -> Affine {
        self.rparent(id).map(|p| p.xf).unwrap_or(Affine::IDENTITY)
    }

    pub fn in_flex(&self, id: &str) -> bool {
        let Some(n) = self.rnode(id) else { return false };
        !n.absolute && self.rparent(id).map(|p| p.layout.is_some()).unwrap_or(false)
    }

    pub fn selection_bounds(&self) -> Option<Rect> {
        let mut r = Rect::NOTHING;
        for id in &self.selection {
            if let Some(n) = self.rnode(id) {
                r = r.union(n.xf.bounds_of(n.size.x, n.size.y));
            }
        }
        if r.is_finite() && r.min.x <= r.max.x {
            Some(r)
        } else {
            None
        }
    }

    pub fn document_bounds(&self) -> Option<Rect> {
        let mut r = Rect::NOTHING;
        for n in &self.tree {
            if n.visible && n.bounds.is_finite() {
                r = r.union(n.bounds);
            }
        }
        if r.is_finite() && r.min.x <= r.max.x {
            Some(r)
        } else {
            None
        }
    }

    // ---------------- camera ----------------

    pub fn cam(&self) -> Affine {
        let o = self.canvas_rect.min.to_vec2() + self.offset;
        Affine::translate(o.x, o.y).mul(&Affine::scale(self.zoom, self.zoom))
    }

    pub fn to_world(&self, p: Pos2) -> Pos2 {
        let o = self.canvas_rect.min.to_vec2() + self.offset;
        pos2((p.x - o.x) / self.zoom, (p.y - o.y) / self.zoom)
    }

    pub fn to_screen(&self, p: Pos2) -> Pos2 {
        self.cam().apply(p)
    }

    pub fn set_zoom_at(&mut self, z: f32, screen_anchor: Pos2) {
        let z = z.clamp(MIN_ZOOM, MAX_ZOOM);
        let w = self.to_world(screen_anchor);
        self.zoom = z;
        let o = self.canvas_rect.min.to_vec2();
        self.offset = screen_anchor.to_vec2() - o - w.to_vec2() * z;
    }

    pub fn set_zoom_centered(&mut self, z: f32) {
        let c = self.canvas_rect.center();
        self.set_zoom_at(z, c);
    }

    pub fn zoom_in(&mut self) {
        let e = self.zoom.log2().floor() + 1.0;
        self.set_zoom_centered(2f32.powf(e));
    }

    pub fn zoom_out(&mut self) {
        let e = self.zoom.log2().ceil() - 1.0;
        self.set_zoom_centered(2f32.powf(e));
    }

    pub fn zoom_to(&mut self, r: Rect, padding: f32) {
        if let Some((z, o)) = self.zoom_target(r, padding) {
            self.zoom = z;
            self.offset = o;
        }
    }

    /// The zoom and offset that frame `r` with `padding` around it.
    fn zoom_target(&self, r: Rect, padding: f32) -> Option<(f32, Vec2)> {
        // Keep the floating tool bar on the left from covering what we zoom to.
        let inset = if self.show_ui && !self.hide_overlays { 52.0 } else { 0.0 };
        let avail = self.canvas_rect.size() - vec2(padding * 2.0 + inset, padding * 2.0);
        if r.width() <= 0.0 && r.height() <= 0.0 {
            return None;
        }
        let z = (avail.x / r.width().max(1e-3)).min(avail.y / r.height().max(1e-3)).clamp(MIN_ZOOM, MAX_ZOOM);
        Some((z, self.canvas_rect.size() / 2.0 + vec2(inset / 2.0, 0.0) - r.center().to_vec2() * z))
    }

    /// Select a layer and fly the view to it, framed on screen (a chip in the chat).
    pub fn go_to_node(&mut self, id: &str, now: f64) {
        if self.doc.node_by_id(id).is_none() {
            return;
        }
        self.selection = vec![id.to_string()];
        self.reveal_in_layers(id);
        if let Some(ctx) = self.egui_ctx.clone() {
            self.ensure_tree(&ctx);
        }
        let Some(b) = self.selection_bounds() else { return };
        // The world point at the middle of the view now, kept so the flight starts from what is
        // on screen even when panels open or close around the canvas on the way.
        let from = (self.canvas_rect.center() - self.canvas_rect.min - self.offset) / self.zoom;
        self.cam_fly = Some(CamFly { from: (self.zoom, from), to: b, start: now, last: (self.zoom, self.offset) });
    }

    /// Move the camera one frame along a fly started by `go_to_node`: zoom eases in log scale
    /// and the point at the middle of the view glides, so the view travels rather than jumps.
    /// Any other camera change (wheel, pan, a tab switch) ends it.
    fn step_cam_fly(&mut self, ctx: &egui::Context) {
        let Some(f) = self.cam_fly else { return };
        if (self.zoom, self.offset) != f.last {
            self.cam_fly = None;
            return;
        }
        // The end is worked out again every frame from the canvas as it is now: selecting the
        // layer opens the properties panel, which narrows the canvas after the flight began.
        let Some((mut tz, mut to)) = self.zoom_target(f.to, FIT_PADDING) else {
            self.cam_fly = None;
            return;
        };
        // A tiny layer would fill the view at a huge zoom: stop at 200 %, still centred on it.
        if tz > GO_TO_MAX_ZOOM {
            let anchor = to + f.to.center().to_vec2() * tz;
            tz = GO_TO_MAX_ZOOM;
            to = anchor - f.to.center().to_vec2() * tz;
        }
        let k = ((Self::now(ctx) - f.start) / CAM_FLY_SECS).clamp(0.0, 1.0) as f32;
        let e = 1.0 - (1.0 - k).powi(3);
        let mid = self.canvas_rect.size() / 2.0;
        let c1 = (mid - to) / tz;
        let c0 = f.from.1;
        let z = (f.from.0.ln() + (tz.ln() - f.from.0.ln()) * e).exp();
        let c = c0 + (c1 - c0) * e;
        self.zoom = z;
        self.offset = mid - c * z;
        if k >= 1.0 {
            self.zoom = tz;
            self.offset = to;
            self.cam_fly = None;
        } else {
            self.cam_fly = Some(CamFly { last: (self.zoom, self.offset), ..f });
            ctx.request_repaint();
        }
    }

    pub fn zoom_to_fit(&mut self) {
        if let Some(b) = self.document_bounds() {
            self.zoom_to(b, FIT_PADDING);
        } else {
            self.zoom = 1.0;
            self.offset = self.canvas_rect.size() / 2.0;
        }
    }

    pub fn zoom_to_selection(&mut self) {
        if let Some(b) = self.selection_bounds() {
            self.zoom_to(b, FIT_PADDING);
        }
    }

    // ---------------- hit testing ----------------

    /// The chain of render nodes under a world point, outermost first.
    fn hit_chain(&self, p: Pos2) -> Vec<&RNode> {
        let mut chain = hit_layers(&self.tree, p, 3.0 / self.zoom);
        // Collapse instance contents into the instance itself.
        chain.dedup_by(|b, a| a.select_id == b.select_id);
        chain
    }

    /// Which node a click at `p` selects. `deep` (Ctrl) picks the innermost one.
    pub fn pick(&self, p: Pos2, deep: bool) -> Option<String> {
        // A top-level frame's title (drawn above it) stands for the frame.
        if let Some(id) = self.title_at(self.to_screen(p)) {
            return Some(id);
        }
        let chain = self.hit_chain(p);
        if chain.is_empty() {
            return None;
        }
        if deep {
            return chain.last().map(|n| n.select_id.clone());
        }
        // Stay at the depth of the current selection when clicking among its siblings or inside it.
        let mut level = if chain.len() > 1 && chain[0].kind == Kind::Frame && !chain[0].children.is_empty() { 1 } else { 0 };
        for sel in &self.selection {
            if let Some(path) = self.index.get(sel) {
                let depth = path.len() - 1;
                if depth < chain.len() {
                    let parent_matches = depth == 0 || chain.get(depth - 1).map(|n| Some(n.select_id.as_str()) == self.doc.parent_id(sel).as_deref()).unwrap_or(false);
                    if parent_matches {
                        level = level.max(depth);
                    }
                }
            }
        }
        chain.get(level.min(chain.len() - 1)).map(|n| n.select_id.clone())
    }

    /// The top-level frame whose title is under a screen point.
    pub fn title_at(&self, screen: Pos2) -> Option<String> {
        if self.hide_overlays {
            return None;
        }
        self.title_rects.borrow().iter().rev().find(|(r, _)| r.expand(2.0).contains(screen)).map(|(_, id)| id.clone())
    }

    /// One level deeper than the current selection along the chain under `p` (double click).
    pub fn pick_deeper(&self, p: Pos2) -> Option<String> {
        let chain = self.hit_chain(p);
        for (i, n) in chain.iter().enumerate() {
            if self.selection.contains(&n.select_id) {
                return chain.get(i + 1).map(|c| c.select_id.clone());
            }
        }
        None
    }

    /// The innermost frame under a point that can take new children.
    /// Only frames count, so a layer lying over the frame (the very one being dragged, or any
    /// other) doesn't hide it; `exclude` and everything inside them are skipped.
    pub fn frame_at(&self, p: Pos2, exclude: &[String]) -> Option<String> {
        fn inside(n: &RNode, p: Pos2) -> bool {
            let l = n.xf.inverse().apply(p);
            l.x >= 0.0 && l.y >= 0.0 && l.x <= n.size.x && l.y <= n.size.y
        }
        // The innermost frame under `p` among `list`, topmost first.
        fn find<'a>(list: &'a [RNode], p: Pos2, exclude: &[String]) -> Option<&'a RNode> {
            for n in list.iter().rev() {
                if !n.visible || n.doc_id.as_ref().is_some_and(|d| exclude.contains(d)) {
                    continue;
                }
                match n.kind {
                    Kind::Group => {
                        if let Some(f) = find(&n.children, p, exclude) {
                            return Some(f);
                        }
                    }
                    Kind::Frame if n.doc_id.is_some() && inside(n, p) => {
                        if n.is_instance {
                            // An instance's insides belong to its component; it takes no children.
                            continue;
                        }
                        return Some(find(&n.children, p, exclude).unwrap_or(n));
                    }
                    Kind::Frame if !n.clip => {
                        // Children drawn outside an unclipped frame can still hold the point.
                        if let Some(f) = find(&n.children, p, exclude) {
                            return Some(f);
                        }
                    }
                    _ => {}
                }
            }
            None
        }
        find(&self.tree, p, exclude)
            .and_then(|n| n.doc_id.clone())
            .filter(|id| !exclude.iter().any(|e| self.is_ancestor_or_self(e, id)))
    }

    pub fn is_ancestor_or_self(&self, ancestor: &str, id: &str) -> bool {
        let (Some(a), Some(b)) = (self.doc.find_path(ancestor), self.doc.find_path(id)) else { return false };
        b.starts_with(&a)
    }

    // ---------------- node helpers ----------------

    pub fn node_json(&self, id: &str) -> Option<&Value> {
        self.doc.node_by_id(id)
    }

    pub fn edit_node(&mut self, id: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>)) {
        if let Some(Value::Object(o)) = self.doc.node_by_id_mut(id) {
            f(o);
        }
        self.touch();
    }

    pub fn local_pos_of(&self, id: &str) -> Option<Pos2> {
        // Where the layout puts it, not where an animation draws it for a moment.
        let world = self.layout_origin(id)?;
        let mut pxf = self.parent_xf(id);
        if let Some(p) = self.doc.parent_id(id).and_then(|p| self.layout_origin(&p)) {
            let o = pxf.apply(Pos2::ZERO);
            pxf.tx += p.x - o.x;
            pxf.ty += p.y - o.y;
        }
        Some(pxf.inverse().apply(world))
    }

    /// Add a new node under `parent` (None = canvas) and select it.
    pub fn add_node(&mut self, parent: Option<&str>, node: Value) -> String {
        let id = doc::node_id(&node).to_string();
        let ppath = parent.and_then(|p| self.doc.find_path(p)).unwrap_or_default();
        let len = self.doc.list_len(&ppath);
        self.doc.insert(&ppath, len, node);
        if let Some(p) = parent {
            self.expanded.insert(p.to_string());
        }
        self.selection = vec![id.clone()];
        self.touch();
        id
    }

    /// "#000000" or "#ffffff", whichever contrasts more with what is drawn at `wp` (the fill of
    /// the frame under it, or the canvas).
    fn contrast_ink_at(&self, wp: Pos2) -> &'static str {
        let mut under = self.palette().canvas;
        let mut cur = self.frame_at(wp, &[]);
        while let Some(f) = cur {
            if let Some(c) = self.rnode(&f).and_then(|n| n.fills.last().map(|p| p.representative())).filter(|c| c.a() > 0) {
                under = c;
                break;
            }
            cur = self.doc.parent_id(&f);
        }
        let lin = |v: u8| {
            let c = v as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let l = 0.2126 * lin(under.r()) + 0.7152 * lin(under.g()) + 0.0722 * lin(under.b());
        // Contrast ratios against black and white.
        if (l + 0.05) / 0.05 > 1.05 / (l + 0.05) { "#000000" } else { "#ffffff" }
    }

    pub fn new_node_json(&self, tool: Tool, x: f32, y: f32, w: f32, h: f32) -> Value {
        let id = doc::new_id();
        let (x, y, w, h) = (x.round(), y.round(), w.round().max(1.0), h.round().max(1.0));
        match tool {
            Tool::Rect => json!({"type": "rectangle", "id": id, "name": "Rectangle", "x": x, "y": y, "width": w, "height": h, "fill": DEFAULT_FILL}),
            Tool::Ellipse => json!({"type": "ellipse", "id": id, "name": "Ellipse", "x": x, "y": y, "width": w, "height": h, "fill": DEFAULT_FILL}),
            Tool::Polygon => json!({"type": "polygon", "id": id, "name": "Polygon", "x": x, "y": y, "width": w, "height": h, "polygonCount": 3, "fill": DEFAULT_FILL}),
            Tool::Frame => json!({"type": "frame", "id": id, "name": "Frame", "x": x, "y": y, "width": w, "height": h, "layout": "none", "fill": "#FFFFFF", "clip": true, "children": []}),
            Tool::Note => json!({"type": "note", "id": id, "name": "Note", "x": x, "y": y, "width": w, "height": h, "content": ""}),
            Tool::Icon => json!({"type": "icon", "id": id, "name": "Icon", "x": x, "y": y, "width": w, "height": h, "icon": crate::icons::DEFAULT_NAME, "library": crate::icons::DEFAULT_FAMILY, "fill": "#000000"}),
            _ => json!({"type": "text", "id": id, "name": "Text", "x": x, "y": y, "content": "Text", "fill": "#000000", "fontSize": 16, "fontFamily": "Noto Sans", "fontWeight": "400"}),
        }
    }

    // ---------------- frame loop helpers ----------------

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.applied_dark != Some(self.dark) {
            ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
            theme::apply(ctx, &self.palette());
            self.applied_dark = Some(self.dark);
        }
    }

    pub fn set_dark(&mut self, dark: bool) {
        self.dark = dark;
        self.reset_theme_selection();
    }

    /// Follow the chosen theme; with System, follow the system's light/dark setting as it changes.
    pub fn follow_theme(&mut self, ctx: &egui::Context) {
        // Test hook: PLUME_SHOT_MODE=light|dark decides it for a screenshot run, whatever the
        // settings say.
        let forced = self.screenshot_path.as_ref().and_then(|_| std::env::var("PLUME_SHOT_MODE").ok());
        let dark = match self.ai.settings.theme {
            _ if forced.as_deref() == Some("light") => false,
            _ if forced.as_deref() == Some("dark") => true,
            crate::ai::ThemeMode::Light => false,
            crate::ai::ThemeMode::Dark => true,
            crate::ai::ThemeMode::System => match ctx.system_theme() {
                Some(t) => t == egui::Theme::Dark,
                None => self.ai.system_dark.unwrap_or(self.dark),
            },
        };
        if dark != self.dark {
            self.set_dark(dark);
        }
    }

    /// Choose the theme and keep it.
    pub fn set_theme_mode(&mut self, ctx: &egui::Context, mode: crate::ai::ThemeMode) {
        self.ai.settings.theme = mode;
        let _ = self.ai.settings.save();
        // (A browser client turns light or dark when the desktop app, told of the choice, does.)
        if self.client.is_none() {
            self.follow_theme(ctx);
        }
    }

    pub fn open_onboarding(&mut self) {
        self.ai.onboarding = Some(crate::ai::Onboarding { step: 0, draft: self.ai.settings.clone(), results: vec![] });
    }

    // ---------------- canvas ----------------

    pub fn canvas(&mut self, ui: &mut egui::Ui) {
        let rect = ui.max_rect();
        self.canvas_rect = rect;
        let ctx = ui.ctx().clone();
        let pal = self.palette();
        if self.fit_pending && rect.width() > 50.0 {
            self.ensure_tree(&ctx);
            self.zoom_to_fit();
            if self.zoom > 1.0 {
                self.set_zoom_centered(1.0);
            }
            self.fit_pending = false;
        }
        if let Some(name) = self.select_at_start.take() {
            fn find(list: &[RNode], name: &str) -> Option<String> {
                for n in list {
                    if n.name == name {
                        return n.doc_id.clone();
                    }
                    if let Some(f) = find(&n.children, name) {
                        return Some(f);
                    }
                }
                None
            }
            // Several names, comma-separated, select them all.
            self.selection = name.split(',').filter_map(|n| find(&self.tree, n.trim())).collect();
        }
        let resp = ui.interact(rect, ui.scope_id().with("canvas"), Sense::click_and_drag());
        self.ensure_tree(&ctx);
        if resp.secondary_clicked() {
            // Right-click acts on what is under the pointer: select it unless it's already part
            // of the selection.
            if let Some(p) = resp.interact_pointer_pos() {
                let wp = self.to_world(p);
                match self.pick(wp, false) {
                    Some(id) if !self.selection.contains(&id) => self.selection = vec![id],
                    Some(_) => {}
                    None => self.selection.clear(),
                }
            }
        }
        crate::panels::canvas_menu(self, &resp);
        self.handle_wheel(ui, &resp);
        self.handle_pointer(ui, &resp);
        self.ensure_tree(&ctx);
        self.step_animations(&ctx);
        self.step_cam_fly(&ctx);

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, pal.canvas);
        let cam = self.cam();
        {
            let mut rc = RenderCtx { painter: painter.clone(), cam, images: &mut self.images, egui_ctx: ctx.clone(), view: rect };
            let mut tree = std::mem::take(&mut self.tree);
            // A layer dragged in a flex layout is drawn last, over its neighbours.
            let top_path = self.on_top.as_ref().and_then(|id| self.index.get(id)).cloned();
            let top = top_path.as_ref().and_then(|p| node_at_mut(&mut tree, p)).filter(|n| n.visible).map(|n| {
                n.visible = false;
                n.clone()
            });
            let on_top = top.is_some();
            // The text being typed into is drawn by its editor on top; drawing the layer's own
            // words too would leave deleted letters showing until the edit is committed.
            let edit_path = self.editing_text.as_ref().and_then(|(id, _, _)| self.index.get(id)).cloned();
            let hidden_words = edit_path.as_ref().and_then(|p| node_at_mut(&mut tree, p)).and_then(|n| n.text.as_mut()).map(|t| std::mem::take(&mut t.content));
            // An agent's picture shows the layers it asked for without their neighbours.
            let roots = self.pending_shot.as_ref().and_then(|p| p.reply.as_ref()).map(|r| r.picture.roots.as_slice()).unwrap_or_default();
            let shown = |n: &RNode| roots.is_empty() || roots.contains(&n.path_id);
            let top = top.filter(|_| top_path.as_ref().and_then(|p| tree.get(*p.first()?)).is_some_and(shown));
            for n in tree.iter().filter(|n| shown(n)) {
                render::paint_nodes(&mut rc, std::slice::from_ref(n), 1.0);
            }
            if let (Some(words), Some(t)) = (hidden_words, edit_path.as_ref().and_then(|p| node_at_mut(&mut tree, p)).and_then(|n| n.text.as_mut())) {
                t.content = words;
            }
            if let Some(mut n) = top {
                n.visible = true;
                render::paint_nodes(&mut rc, std::slice::from_ref(&n), 1.0);
            }
            if let (true, Some(t)) = (on_top, top_path.as_ref().and_then(|p| node_at_mut(&mut tree, p))) {
                t.visible = true;
            }
            self.tree = tree;
        }
        let now = App::now(&ctx);
        // Pictures (exports, view_nodes) show the design only, not agents' glows and cursors.
        if !self.hide_overlays {
            self.paint_agent_fx(&painter, now);
        }
        // Hidden while the view is being panned.
        if self.show_pixel_grid && self.zoom > PIXEL_GRID_ZOOM && !matches!(self.drag, Drag::Pan { .. }) {
            let alpha = ((self.zoom - PIXEL_GRID_ZOOM) / PIXEL_GRID_FADE).clamp(0.0, 1.0);
            self.paint_pixel_grid(&painter, rect, alpha);
        }
        if !self.hide_overlays {
            self.paint_overlays(&painter, pal);
            self.paint_snaps(&painter);
            self.paint_drop_hint(&painter);
        }
        self.font_cover(&painter, rect, now, pal);
        self.text_editor(ui);
        self.title_editor(ui);
        // Cursor
        let cursor = match (&self.drag, self.tool) {
            (Drag::Pan { .. }, _) => CursorIcon::Grabbing,
            (_, Tool::Hand) => CursorIcon::Grab,
            (_, t) if t.creates() || t == Tool::Pen => CursorIcon::Crosshair,
            _ => CursorIcon::Default,
        };
        if resp.hovered() {
            if matches!(self.drag, Drag::Pan { .. }) {
                // A pan in progress shows the closed hand, whether it started with the hand
                // tool, Space held or the middle button.
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            } else if ui.input(|i| i.key_down(Key::Space)) && self.editing_text.is_none() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            } else if matches!(self.drag, Drag::Rotate { .. }) || matches!(self.handle_hit(ui.input(|i| i.pointer.hover_pos()).unwrap_or_default()), Some(HandleHit::Rotate)) {
                ui.ctx().set_cursor_icon(CursorIcon::Alias);
            } else if let Some(h) = self.handle_under(ui.input(|i| i.pointer.hover_pos()).unwrap_or_default()) {
                ui.ctx().set_cursor_icon(match h {
                    (0, _) | (2, _) if h.1 == 1 => CursorIcon::ResizeHorizontal,
                    (1, 0) | (1, 2) => CursorIcon::ResizeVertical,
                    (0, 0) | (2, 2) => CursorIcon::ResizeNwSe,
                    _ => CursorIcon::ResizeNeSw,
                });
            } else {
                ui.ctx().set_cursor_icon(cursor);
            }
        }
    }

    /// Until the open document's text has its fonts (or 8 s have gone by), the canvas is covered
    /// with a spinner, so the text never shows in the stand-in font first and then jumps. The
    /// cover fades out in 150 ms.
    fn font_cover(&mut self, painter: &egui::Painter, rect: Rect, now: f64, pal: theme::Palette) {
        const FADE: f64 = 0.15;
        let mut alpha = 0.0f32;
        if let Some((start, quiet, seen)) = self.font_gate {
            let start = if start < 0.0 { now } else { start };
            let waiting = crate::fonts::text_waiting();
            let seen = seen || waiting;
            let quiet = if waiting { 0 } else { quiet + 1 };
            let hold = std::env::var_os("PLUME_SHOT_FONTCOVER").is_some() && self.screenshot_path.is_some();
            // Three quiet frames: the faces are in egui and the text was laid out with them.
            if !hold && (quiet >= 3 || now - start > 8.0) {
                self.font_gate = None;
                // Nothing waited (fonts already loaded): no cover, no fade.
                self.font_fade = seen.then_some(now);
            } else {
                self.font_gate = Some((start, quiet, seen));
                if seen {
                    alpha = 1.0;
                }
            }
        }
        if let Some(t0) = self.font_fade {
            let k = (now - t0) / FADE;
            if k >= 1.0 {
                self.font_fade = None;
            } else {
                alpha = alpha.max(1.0 - k as f32);
            }
        }
        if alpha <= 0.0 {
            return;
        }
        painter.ctx().request_repaint();
        painter.rect_filled(rect, 0.0, pal.canvas.gamma_multiply(alpha));
        // A spinner: a quarter-turn arc going round, over a faint ring.
        let c = rect.center();
        let r = 11.0;
        let ring = pal.text.gamma_multiply(0.12 * alpha);
        painter.circle_stroke(c, r, Stroke::new(2.5, ring));
        let a0 = (now * 5.5) as f32;
        let pts: Vec<Pos2> = (0..=20).map(|i| {
            let a = a0 + i as f32 / 20.0 * std::f32::consts::FRAC_PI_2 * 1.4;
            c + vec2(a.cos(), a.sin()) * r
        }).collect();
        painter.add(egui::Shape::line(pts, Stroke::new(2.5, pal.text.gamma_multiply(0.75 * alpha))));
        painter.text(c + vec2(0.0, r + 16.0), egui::Align2::CENTER_CENTER, "Fetching fonts…", egui::FontId::proportional(12.0), pal.muted.gamma_multiply(alpha));
    }

    fn handle_wheel(&mut self, ui: &egui::Ui, resp: &egui::Response) {
        // `contains_pointer` too: the canvas still gets the wheel while something else is hovered
        // or held on top of it (a drag, a handle).
        if !(resp.hovered() || resp.contains_pointer()) {
            return;
        }
        let (events, mut mods, hover, focused) = ui.input(|i| (i.raw.events.clone(), i.modifiers, i.pointer.hover_pos(), i.focused));
        // Without keyboard focus the window system doesn't say which keys are held, so a wheel
        // turn with Ctrl or Shift would look plain: ask the keyboards (see held_keys).
        if !focused && events.iter().any(|e| matches!(e, egui::Event::MouseWheel { .. })) {
            if let Some(held) = crate::held_keys::held() {
                mods = mods | held;
            }
        }
        for e in events {
            match e {
                egui::Event::MouseWheel { unit, delta, modifiers, .. } => {
                    // The keys held when this notch arrived (stamped by the window system), plus the
                    // ones the frame knows about, so a modifier reported late still counts.
                    let m = modifiers | mods;
                    let px = match unit {
                        egui::MouseWheelUnit::Point => delta,
                        egui::MouseWheelUnit::Line => delta * 40.0,
                        egui::MouseWheelUnit::Page => delta * self.canvas_rect.height(),
                    };
                    // Browser-style deltas: positive y = scroll down.
                    let (dx, dy) = (-px.x, -px.y);
                    if m.command || m.ctrl || m.mac_cmd {
                        // Zoom step: clamp(deltaY, ±30) (±15 with Cmd on a Mac) × −0.012.
                        // A system that turned the notch sideways still zooms.
                        let a = if m.mac_cmd { 15.0 } else { 30.0 };
                        let d = if dy.abs() >= dx.abs() { dy } else { dx };
                        let o = d.clamp(-a, a) * -0.012;
                        let anchor = hover.unwrap_or(self.canvas_rect.center());
                        self.set_zoom_at(self.zoom + o * self.zoom, anchor);
                    } else {
                        let (mut x, mut y) = (dx * 1.5, dy * 1.5);
                        let len = (x * x + y * y).sqrt();
                        if len > 120.0 {
                            x *= 120.0 / len;
                            y *= 120.0 / len;
                        }
                        if m.shift {
                            // Shift scrolls sideways. Some systems already send a sideways delta
                            // with Shift (macOS, some Linux desktops), others don't: adding the two
                            // works for both, where a swap would turn the first kind back upright.
                            x += y;
                            y = 0.0;
                        }
                        self.offset -= vec2(x, y);
                    }
                }
                egui::Event::Zoom(f) => {
                    // Trackpad pinch. A browser also reports a wheel notch this way when Ctrl
                    // went down while the page wasn't looking (120 px in one event, a factor
                    // of 3.3): no single event may zoom by more than a notch does above.
                    let f = f.clamp(0.64, 1.36);
                    let anchor = hover.unwrap_or(self.canvas_rect.center());
                    self.set_zoom_at(self.zoom * f, anchor);
                }
                _ => {}
            }
        }
    }

    pub fn handle_under(&self, screen: Pos2) -> Option<(i8, i8)> {
        match self.handle_hit(screen) {
            Some(HandleHit::Resize(x, y)) => Some((x, y)),
            _ => None,
        }
    }

    /// What the pointer is over on the single selection's frame, in layers: rotation zones
    /// outside the corners at the bottom, then
    /// the box itself, edge bands, and corner squares on top. Nothing when the selection is
    /// smaller than 10 px on screen; no edge bands below 25 px.
    pub fn handle_hit(&self, screen: Pos2) -> Option<HandleHit> {
        if self.selection.len() != 1 || self.hide_overlays {
            return None;
        }
        if !matches!(self.tool, Tool::Move | Tool::Scale) {
            return None;
        }
        let n = self.rnode(&self.selection[0])?;
        let (sw, sh) = (n.size.x * self.zoom, n.size.y * self.zoom);
        if sw < 10.0 && sh < 10.0 {
            return None;
        }
        let q = render::node_screen_quad(&self.cam(), n);
        let corners = [(0i8, 0i8, q[0]), (2, 0, q[1]), (2, 2, q[2]), (0, 2, q[3])];
        for (hx, hy, p) in corners {
            let d = screen - p;
            if d.x.abs() <= HANDLE_HIT / 2.0 && d.y.abs() <= HANDLE_HIT / 2.0 {
                return Some(HandleHit::Resize(hx, hy));
            }
        }
        if sw >= 25.0 && sh >= 25.0 {
            let edges = [(1i8, 0i8, q[0], q[1]), (2, 1, q[1], q[2]), (1, 2, q[3], q[2]), (0, 1, q[0], q[3])];
            for (hx, hy, a, b) in edges {
                if dist_to_segment(screen, a, b) <= EDGE_HIT / 2.0 {
                    return Some(HandleHit::Resize(hx, hy));
                }
            }
        }
        if crate::geom::point_in_polygon(screen, &q) {
            return None;
        }
        for (_, _, p) in corners {
            let d = screen - p;
            if d.x.abs() <= ROTATE_HIT / 2.0 && d.y.abs() <= ROTATE_HIT / 2.0 {
                return Some(HandleHit::Rotate);
            }
        }
        None
    }

    fn handle_pointer(&mut self, ui: &egui::Ui, resp: &egui::Response) {
        let ctx = ui.ctx().clone();
        let now = Self::now(&ctx);
        let (mods, pointer, primary_pressed, middle_down, primary_released, space) = ui.input(|i| {
            (
                i.modifiers,
                i.pointer.interact_pos().or(i.pointer.hover_pos()),
                i.pointer.primary_pressed(),
                i.pointer.middle_down(),
                i.pointer.primary_released(),
                i.key_down(Key::Space),
            )
        });
        let Some(sp) = pointer else { return };
        let wp = self.to_world(sp);
        self.last_world_pointer = wp;
        let inside = self.canvas_rect.contains(sp) && resp.hovered();

        // Hover highlight.
        if inside && matches!(self.drag, Drag::None) && matches!(self.tool, Tool::Move | Tool::Scale) {
            self.hover = self.pick(wp, mods.command || mods.ctrl);
        } else if !matches!(self.drag, Drag::Move { .. }) {
            self.hover = None;
        }

        // Panning: hand tool, space + drag, or middle button.
        if matches!(self.drag, Drag::None) && inside && (middle_down || (primary_pressed && (self.tool == Tool::Hand || (space && self.editing_text.is_none())))) {
            self.drag = Drag::Pan { last: sp };
        }
        if let Drag::Pan { last } = self.drag {
            let still = ui.input(|i| i.pointer.any_down());
            if still {
                self.offset += sp - last;
                self.drag = Drag::Pan { last: sp };
            } else {
                self.drag = Drag::None;
            }
            return;
        }

        // Picking what an interaction opens or changes: the next click is the answer.
        if let Some(pick) = self.link_pick.clone() {
            self.hover = inside.then(|| self.link_end_at(&pick, wp)).flatten();
            if primary_pressed && inside {
                match self.hover.take() {
                    Some(id) => self.finish_link(&id, now),
                    None => self.link_pick = None,
                }
            }
            return;
        }
        if primary_pressed && inside {
            if let Some(id) = self.flow_mark_at(sp) {
                return self.play_screen(&ctx, id);
            }
        }

        if resp.double_clicked() && matches!(self.tool, Tool::Move | Tool::Scale) {
            // A double click on a frame's title renames it in place.
            if let Some(id) = self.title_at(sp) {
                let name = self.node_json(&id).and_then(|n| doc::get_str(n, "name")).unwrap_or("").to_string();
                self.selection = vec![id.clone()];
                self.title_edit = Some((id, name, false));
                return;
            }
            self.on_double_click(wp, now);
            return;
        }

        if primary_pressed && inside && matches!(self.drag, Drag::None) {
            if self.editing_text.is_some() {
                self.commit_text(now);
            }
            match self.tool {
                Tool::Pen => {
                    if let (Some(first), true) = (self.pen_points.first(), self.pen_points.len() > 2) {
                        if (self.to_screen(*first) - sp).length() < 8.0 {
                            self.finish_pen(true, now);
                            return;
                        }
                    }
                    self.pen_points.push(wp);
                }
                t if t.creates() => {
                    let parent = self.frame_at(wp, &[]);
                    let parent_xf = parent.as_deref().and_then(|p| self.rnode(p)).map(|n| n.xf).unwrap_or(Affine::IDENTITY);
                    let inv = parent_xf.inverse();
                    let lp = inv.apply(wp);
                    self.checkpoint("", now);
                    let node = if t == Tool::Note {
                        self.new_node_json(t, lp.x - NOTE_W / 2.0, lp.y - NOTE_H / 2.0, NOTE_W, NOTE_H)
                    } else if t == Tool::Icon {
                        // The icon tool: a 24 px heart centred on the click, black or white,
                        // whichever stands out more against what is under the pointer.
                        let sz = crate::icons::DEFAULT_SIZE;
                        let mut node = self.new_node_json(t, lp.x - sz / 2.0, lp.y - sz / 2.0, sz, sz);
                        node["fill"] = json!(self.contrast_ink_at(wp));
                        node
                    } else {
                        self.new_node_json(t, lp.x, lp.y, 1.0, 1.0)
                    };
                    let id = self.add_node(parent.as_deref(), node);
                    self.drag = Drag::Create { tool: t, start: wp, id, parent_inv: inv };
                }
                _ => {
                    // Move / Scale tool.
                    if let Some(HandleHit::Rotate) = self.handle_hit(sp) {
                        if let Some(b) = self.selection_bounds() {
                            let center = b.center();
                            let items: Vec<RotateItem> = self
                                .selection
                                .iter()
                                .filter_map(|id| {
                                    let n = self.rnode(id)?;
                                    Some(RotateItem { id: id.clone(), rotation: n.rotation, origin: n.xf.apply(Pos2::ZERO), parent_inv: self.parent_xf(id).inverse() })
                                })
                                .collect();
                            self.checkpoint("", now);
                            self.drag = Drag::Rotate { center, start_angle: (wp.y - center.y).atan2(wp.x - center.x), items };
                        }
                        return;
                    }
                    if let Some(h) = self.handle_under(sp) {
                        let id = self.selection[0].clone();
                        if let Some(n) = self.rnode(&id) {
                            let parent_inv = self.parent_xf(&id).inverse();
                            let origin = parent_inv.apply(n.xf.apply(Pos2::ZERO));
                            let orig = Rect::from_min_size(origin, n.size);
                            let orig_json = self.node_json(&id).cloned().unwrap_or(Value::Null);
                            self.checkpoint("", now);
                            self.drag = Drag::Resize { id, handle: h, start: wp, orig, parent_inv, orig_json, scale_mode: self.tool == Tool::Scale };
                        }
                        return;
                    }
                    let picked = self.pick(wp, mods.command || mods.ctrl);
                    match picked {
                        Some(id) => {
                            if mods.shift {
                                if let Some(i) = self.selection.iter().position(|s| *s == id) {
                                    self.selection.remove(i);
                                } else {
                                    self.selection.push(id.clone());
                                }
                            } else if !self.selection.contains(&id) {
                                self.selection = vec![id.clone()];
                            }
                            self.reveal_in_layers(&id);
                            if self.selection.contains(&id) {
                                self.start_move(wp, mods.alt, now);
                            }
                        }
                        None => {
                            let additive = if mods.shift { self.selection.clone() } else { vec![] };
                            self.selection = additive.clone();
                            self.drag = Drag::BoxSelect { start: wp, additive };
                        }
                    }
                }
            }
            return;
        }

        let dragging = ui.input(|i| i.pointer.primary_down());
        match &mut self.drag {
            Drag::None | Drag::Pan { .. } => {}
            Drag::BoxSelect { start, additive } => {
                let r = Rect::from_two_pos(*start, wp);
                let mut sel = additive.clone();
                // Select root-level nodes, or the children of a root frame the box starts inside.
                let container = self.tree.iter().rev().find(|n| n.kind == Kind::Frame && n.visible && n.xf.bounds_of(n.size.x, n.size.y).contains(*start));
                let candidates: Vec<&RNode> = match container {
                    Some(c) => c.children.iter().collect(),
                    None => self.tree.iter().collect(),
                };
                for n in candidates {
                    if !n.visible {
                        continue;
                    }
                    let b = n.xf.bounds_of(n.size.x, n.size.y);
                    if r.intersects(b) && !sel.contains(&n.select_id) {
                        sel.push(n.select_id.clone());
                    }
                }
                if !dragging {
                    self.drag = Drag::None;
                }
                self.selection = sel;
            }
            Drag::Create { tool, start, id, parent_inv } => {
                let (tool, start, id, inv) = (*tool, *start, id.clone(), *parent_inv);
                if !matches!(tool, Tool::Note | Tool::Icon) {
                    let mut end = wp;
                    if mods.shift {
                        let d = end - start;
                        let m = d.x.abs().max(d.y.abs());
                        end = start + vec2(m * d.x.signum(), m * d.y.signum());
                    }
                    let (a, b) = (inv.apply(start), inv.apply(end));
                    let r = Rect::from_two_pos(a, b);
                    let moved = (end - start).length() * self.zoom > DRAG_THRESHOLD;
                    if tool == Tool::Text {
                        if moved {
                            self.edit_node(&id, |o| {
                                o.insert("x".into(), json!(r.min.x.round()));
                                o.insert("y".into(), json!(r.min.y.round()));
                                o.insert("width".into(), json!(r.width().round().max(1.0)));
                                o.insert("textGrowth".into(), json!("fixed-width"));
                            });
                        }
                    } else {
                        let (x, y, w, h) = if moved { (r.min.x, r.min.y, r.width(), r.height()) } else { (a.x, a.y, 100.0, 100.0) };
                        self.edit_node(&id, |o| {
                            o.insert("x".into(), json!(x.round()));
                            o.insert("y".into(), json!(y.round()));
                            o.insert("width".into(), json!(w.round().max(1.0)));
                            o.insert("height".into(), json!(h.round().max(1.0)));
                        });
                    }
                }
                if !dragging || primary_released {
                    self.drag = Drag::None;
                    if tool == Tool::Text {
                        let content = self.node_json(&id).and_then(|n| doc::get_str(n, "content")).unwrap_or("").to_string();
                        self.editing_text = Some((id.clone(), content, true));
                    }
                    if tool == Tool::Note {
                        self.editing_text = Some((id.clone(), String::new(), true));
                    }
                    if tool == Tool::Frame {
                        // Shapes that sit fully inside a new root frame move into it.
                        self.adopt_into_frame(&id);
                    }
                    self.tool = Tool::Move;
                }
            }
            Drag::Move { start, items, reorder, moved, bounds, shift } => {
                let shift = *shift;
                let start = *start;
                let mut delta = wp - start;
                if !*moved && delta.length() * self.zoom <= DRAG_THRESHOLD {
                    if !dragging {
                        self.drag = Drag::None;
                    }
                    return;
                }
                *moved = true;
                let reorder = reorder.clone();
                let bounds = *bounds;
                let items: Vec<(String, Pos2, Affine)> = items.iter().map(|it| (it.id.clone(), it.orig, it.parent_inv)).collect();
                // Snap to the layers around, unless Ctrl is held: the
                // box's own position is rounded first, then moved onto the closest guide.
                self.snap_lines.clear();
                self.drop_hint = None;
                if let (None, Some(b)) = (&reorder, bounds) {
                    let at = (b.min + delta).round();
                    delta = at - b.min;
                    let ids: Vec<String> = items.iter().map(|it| it.0.clone()).collect();
                    // The frame the move would land in (the parent changes to the drop frame as
                    // the pointer goes). Over a flex layout the layers go in
                    // among its children when let go, at the place shown, and don't snap.
                    let container = self.drop_frame(&ids, wp, b.size());
                    let flex = container.as_deref().and_then(|c| self.rnode(c)).is_some_and(|c| c.layout.is_some())
                        && ids.iter().all(|m| self.rnode(m).is_some_and(|n| !n.absolute));
                    if flex {
                        let c = container.clone().unwrap_or_default();
                        let at = self.insertion_index(&c, wp, &ids);
                        self.drop_hint = Some((c, at));
                    } else if self.snap_to_objects && !mods.ctrl {
                        let targets = self.snap_targets(&ids, container.as_deref());
                        let (d, lines) = crate::snap::snap(&crate::snap::moving_points(b.translate(delta)), &targets, crate::snap::THRESHOLD_PX / self.zoom);
                        delta += vec2(d[0], d[1]);
                        self.snap_lines = lines;
                    }
                }
                let updates: Vec<(String, Pos2)> = items
                    .iter()
                    .map(|(id, orig, parent_inv)| {
                        let d = parent_inv.apply_vec(delta);
                        (id.clone(), *orig + d)
                    })
                    .collect();
                if let Some(rid) = reorder.clone() {
                    let ctx = ui.ctx().clone();
                    let left = self.rparent(&rid).is_some_and(|p| !p.xf.bounds_of(p.size.x, p.size.y).contains(wp));
                    if left && dragging {
                        // Out of its frame: it leaves the layout and moves freely from here
                        // (once the pointer is outside the frame it started in).
                        self.pull_out_of_layout(&ctx, &rid, wp);
                        return;
                    }
                    // Reordering: the neighbours glide to their new places, the dragged
                    // layer stays under the pointer, drawn over them.
                    let kids = self.rparent(&rid).map(|p| p.children.iter().filter_map(|c| c.doc_id.clone()).filter(|d| *d != rid).collect::<Vec<_>>()).unwrap_or_default();
                    self.animate_change(&ctx, &kids, |app| app.reorder_in_layout(&rid, wp));
                    if let (Some(b), Some(at)) = (bounds, self.layout_origin(&rid)) {
                        let desired = b.min + (wp - start);
                        self.anims.insert(rid.clone(), Anim { offset: desired - at, pinned: true });
                    }
                    self.on_top = Some(rid.clone());
                    if !dragging {
                        // Let go: it glides into its place.
                        if let Some(a) = self.anims.get_mut(&rid) {
                            a.pinned = false;
                        }
                        self.on_top = None;
                    }
                } else {
                    // When the drawn tree is current and nothing else depends on where these
                    // layers sit, move them on the tree too and keep it, instead of building the
                    // whole document again on every pointer move.
                    let fresh = self.built.as_ref().map(|b| b.0) == Some(self.revision);
                    let mut moved_to = Vec::new();
                    for (id, p) in updates {
                        let p = pos2(p.x.round(), p.y.round());
                        self.edit_node(&id, |o| {
                            o.insert("x".into(), json!(p.x));
                            o.insert("y".into(), json!(p.y));
                        });
                        moved_to.push((id, p));
                    }
                    if shift && fresh && dragging {
                        for (id, p) in &moved_to {
                            self.shift_on_tree(id, *p);
                        }
                        if let Some(b) = &mut self.built {
                            b.0 = self.revision;
                        }
                    }
                }
                if !dragging {
                    self.drag = Drag::None;
                    self.snap_lines.clear();
                    // The tree is built again once, from the document, when the move ends.
                    self.touch();
                    match self.drop_hint.take() {
                        Some((frame, at)) => {
                            let ctx = ui.ctx().clone();
                            self.drop_into_layout(&ctx, &frame, at);
                        }
                        None => self.reparent_after_move(wp),
                    }
                }
            }
            Drag::Rotate { center, start_angle, items } => {
                // The angle change around the selection's
                // centre is added to each layer's rotation and its origin is turned with it.
                let (center, start_angle, items) = (*center, *start_angle, items.clone());
                let mut a = (wp.y - center.y).atan2(wp.x - center.x) - start_angle;
                if mods.shift {
                    if let Some(first) = items.first() {
                        // The file stores counter-clockwise degrees; screen angles grow clockwise.
                        let total = -first.rotation + a.to_degrees();
                        a = ((total / ROTATE_STEP).round() * ROTATE_STEP + first.rotation).to_radians();
                    }
                }
                let (sn, cs) = a.sin_cos();
                for it in &items {
                    let o = it.origin - center;
                    let p = center + vec2(o.x * cs - o.y * sn, o.x * sn + o.y * cs);
                    let lp = it.parent_inv.apply(p);
                    let mut rot = it.rotation - a.to_degrees();
                    rot = (rot + 180.0).rem_euclid(360.0) - 180.0;
                    let rot = (rot * 100.0).round() / 100.0;
                    self.edit_node(&it.id, |o| {
                        o.insert("x".into(), json!((lp.x * 100.0).round() / 100.0));
                        o.insert("y".into(), json!((lp.y * 100.0).round() / 100.0));
                        if rot.abs() < 1e-3 {
                            o.remove("rotation");
                        } else {
                            o.insert("rotation".into(), json!(rot));
                        }
                    });
                }
                if !dragging {
                    self.drag = Drag::None;
                }
            }
            Drag::Resize { id, handle, start, orig, parent_inv, orig_json, scale_mode } => {
                let d = parent_inv.apply_vec(wp - *start);
                let parent_inv_copy = *parent_inv;
                let (hx, hy) = *handle;
                let mut r = *orig;
                if hx == 0 {
                    r.min.x = (orig.min.x + d.x).min(orig.max.x - 1.0);
                }
                if hx == 2 {
                    r.max.x = (orig.max.x + d.x).max(orig.min.x + 1.0);
                }
                if hy == 0 {
                    r.min.y = (orig.min.y + d.y).min(orig.max.y - 1.0);
                }
                if hy == 2 {
                    r.max.y = (orig.max.y + d.y).max(orig.min.y + 1.0);
                }
                let keep_ratio = mods.shift || *scale_mode;
                let (id, orig_json, scale_mode, orig) = (id.clone(), orig_json.clone(), *scale_mode, *orig);
                // Snap the dragged handle to the layers around (the handle's point snaps on the
                // axes the handle moves). Only for an
                // unrotated layer in an unrotated parent, and not while keeping proportions.
                let (rid, pinv) = (id.clone(), parent_inv_copy);
                self.snap_lines.clear();
                let straight = pinv.b.abs() < 1e-6 && pinv.c.abs() < 1e-6 && self.rnode(&rid).is_some_and(|n| n.rotation.abs() < 1e-3);
                if self.snap_to_objects && !mods.ctrl && !keep_ratio && straight {
                    let px = if hx == 0 { r.min.x } else { r.max.x };
                    let py = if hy == 0 { r.min.y } else { r.max.y };
                    let pxf = pinv.inverse();
                    let wpnt = pxf.apply(pos2(px, py));
                    let pt = [wpnt.x.round(), wpnt.y.round()];
                    let axes = [hx != 1, hy != 1];
                    let parent = self.doc.parent_id(&rid);
                    let targets = self.snap_targets(std::slice::from_ref(&rid), parent.as_deref());
                    let (sd, lines) = crate::snap::snap_axes(&[pt], &targets, crate::snap::THRESHOLD_PX / self.zoom, axes, axes[0] && axes[1]);
                    let ld = pinv.apply_vec(vec2(pt[0] - wpnt.x + sd[0], pt[1] - wpnt.y + sd[1]));
                    if sd[0] != 0.0 || sd[1] != 0.0 {
                        if hx == 0 {
                            r.min.x = (r.min.x + ld.x).min(orig.max.x - 1.0);
                        } else if hx == 2 {
                            r.max.x = (r.max.x + ld.x).max(orig.min.x + 1.0);
                        }
                        if hy == 0 {
                            r.min.y = (r.min.y + ld.y).min(orig.max.y - 1.0);
                        } else if hy == 2 {
                            r.max.y = (r.max.y + ld.y).max(orig.min.y + 1.0);
                        }
                    }
                    self.snap_lines = lines;
                }
                if keep_ratio && orig.width() > 0.0 && orig.height() > 0.0 {
                    let fx = r.width() / orig.width();
                    let fy = r.height() / orig.height();
                    let f = if hx == 1 { fy } else if hy == 1 { fx } else { fx.max(fy) };
                    let (w, h) = (orig.width() * f, orig.height() * f);
                    if hx == 0 {
                        r.min.x = orig.max.x - w;
                    } else {
                        r.max.x = r.min.x + w;
                    }
                    if hy == 0 {
                        r.min.y = orig.max.y - h;
                    } else {
                        r.max.y = r.min.y + h;
                    }
                }
                let in_flex = self.in_flex(&id);
                if scale_mode {
                    let f = r.width() / orig.width().max(1e-3);
                    let mut scaled = orig_json.clone();
                    crate::actions::scale_json(&mut scaled, f, true);
                    if let Some(o) = scaled.as_object_mut() {
                        if !in_flex {
                            o.insert("x".into(), json!(r.min.x.round()));
                            o.insert("y".into(), json!(r.min.y.round()));
                        }
                    }
                    if let Some(n) = self.doc.node_by_id_mut(&id) {
                        *n = scaled;
                    }
                    self.touch();
                } else {
                    let is_text = doc::node_type(&orig_json) == "text";
                    self.edit_node(&id, |o| {
                        if !in_flex {
                            o.insert("x".into(), json!(r.min.x.round()));
                            o.insert("y".into(), json!(r.min.y.round()));
                        }
                        if hx != 1 {
                            o.insert("width".into(), json!(r.width().round().max(1.0)));
                        }
                        if hy != 1 {
                            o.insert("height".into(), json!(r.height().round().max(1.0)));
                        }
                        if is_text {
                            let g = if hy != 1 { "fixed-width-height" } else { "fixed-width" };
                            let cur = o.get("textGrowth").and_then(|v| v.as_str()).unwrap_or("auto").to_string();
                            if cur != "fixed-width-height" {
                                o.insert("textGrowth".into(), json!(g));
                            }
                            if g == "fixed-width" && cur != "fixed-width-height" {
                                o.remove("height");
                            }
                        }
                    });
                }
                if !dragging {
                    self.drag = Drag::None;
                    self.snap_lines.clear();
                }
            }
        }
    }

    fn start_move(&mut self, wp: Pos2, duplicate: bool, now: f64) {
        // The undo point doesn't change the document, so a drawn tree that was current stays
        // current (building it again here made the first frame of every drag stall).
        let fresh = self.built.as_ref().map(|b| b.0) == Some(self.revision);
        self.checkpoint("", now);
        if fresh {
            if let Some(b) = &mut self.built {
                b.0 = self.revision;
            }
        }
        if duplicate {
            crate::actions::duplicate_in_place(self);
            let ctx_rev = self.revision;
            let _ = ctx_rev;
        }
        let ids = self.selection.clone();
        // A single node inside a flex layout is reordered instead of moved.
        if ids.len() == 1 && self.in_flex(&ids[0]) && !duplicate {
            // `bounds` keeps where it started (its origin), for following the pointer.
            let bounds = self.rnode(&ids[0]).map(|n| Rect::from_min_size(n.xf.apply(Pos2::ZERO), n.size));
            self.drag = Drag::Move { start: wp, items: vec![], reorder: Some(ids[0].clone()), moved: false, bounds, shift: false };
            return;
        }
        let mut items = Vec::new();
        for id in ids {
            if self.in_flex(&id) && !duplicate {
                continue;
            }
            let (orig, parent_inv) = match self.doc.node_by_id(&id) {
                Some(n) => (
                    pos2(n.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32, n.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32),
                    self.parent_xf(&id).inverse(),
                ),
                None => continue,
            };
            items.push(MoveItem { id, orig, parent_inv });
        }
        let mut bounds = Rect::NOTHING;
        for it in &items {
            if let Some(n) = self.rnode(&it.id) {
                bounds = bounds.union(n.xf.bounds_of(n.size.x, n.size.y));
            }
        }
        let bounds = (bounds.is_finite() && bounds.min.x <= bounds.max.x).then_some(bounds);
        self.snap_lines.clear();
        let shift = self.can_shift(&items.iter().map(|it| it.id.clone()).collect::<Vec<_>>());
        self.drag = Drag::Move { start: wp, items, reorder: None, moved: false, bounds, shift };
    }

    /// The ids of a frame's children.
    fn layout_kids(&self, frame: &str) -> Vec<String> {
        self.rnode(frame).map(|f| f.children.iter().filter_map(|c| c.doc_id.clone()).collect()).unwrap_or_default()
    }

    /// Where the layout puts a layer (its world origin without any animation offsets on it or
    /// the layers above it).
    fn layout_origin(&self, id: &str) -> Option<Pos2> {
        let path = self.index.get(id)?;
        let mut list = &self.tree;
        let mut off = Vec2::ZERO;
        let mut node = None;
        for &i in path {
            let n = list.get(i)?;
            if let Some(a) = n.doc_id.as_ref().and_then(|d| self.anim_applied.get(d)) {
                off += *a;
            }
            node = Some(n);
            list = &n.children;
        }
        node.map(|n| n.xf.apply(Pos2::ZERO) - off)
    }

    /// Run `change` (which edits the document) and let `ids` glide from where they are drawn now
    /// to their new places.
    fn animate_change(&mut self, ctx: &egui::Context, ids: &[String], change: impl FnOnce(&mut Self)) {
        let before: Vec<(String, Pos2)> = ids.iter().filter_map(|id| Some((id.clone(), self.rnode(id)?.xf.apply(Pos2::ZERO)))).collect();
        change(self);
        self.ensure_tree(ctx);
        for (id, old) in before {
            let Some(new) = self.layout_origin(&id) else {
                self.anims.remove(&id);
                continue;
            };
            let d = old - new;
            if d.x.abs() < ANIM_DONE && d.y.abs() < ANIM_DONE {
                self.anims.remove(&id);
            } else {
                self.anims.insert(id, Anim { offset: d, pinned: false });
            }
        }
    }

    /// Ease the offsets toward zero and move the drawn layers by what changed
    /// (`offset = offset * e^(-20 dt)`, done under half a unit).
    fn step_animations(&mut self, ctx: &egui::Context) {
        if self.anims.is_empty() && self.anim_applied.is_empty() {
            return;
        }
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        let k = (-ANIM_RATE * dt).exp();
        let mut done = Vec::new();
        for (id, a) in self.anims.iter_mut() {
            if !a.pinned {
                a.offset *= k;
                if a.offset.x.abs() < ANIM_DONE && a.offset.y.abs() < ANIM_DONE {
                    done.push(id.clone());
                }
            }
        }
        for id in done {
            self.anims.remove(&id);
        }
        // Move each drawn layer from the offset it carries to the one it should.
        let mut ids: Vec<String> = self.anims.keys().chain(self.anim_applied.keys()).cloned().collect();
        ids.sort();
        ids.dedup();
        for id in ids {
            let want = self.anims.get(&id).map(|a| a.offset).unwrap_or(Vec2::ZERO);
            let has = self.anim_applied.get(&id).copied().unwrap_or(Vec2::ZERO);
            if want != has {
                self.translate_on_tree(&id, want - has);
            }
            if want == Vec2::ZERO {
                self.anim_applied.remove(&id);
            } else {
                self.anim_applied.insert(id, want);
            }
        }
        if !self.anims.is_empty() {
            ctx.request_repaint();
        }
    }

    /// Move a layer's drawn subtree by `d` (world units) and work out again the boxes of the
    /// layers above it. The document doesn't change.
    fn translate_on_tree(&mut self, id: &str, d: Vec2) {
        let Some(path) = self.index.get(id).cloned() else { return };
        let Some(n) = node_at_mut(&mut self.tree, &path) else { return };
        fn move_by(n: &mut RNode, d: Vec2) {
            n.xf.tx += d.x;
            n.xf.ty += d.y;
            if n.bounds.is_finite() {
                n.bounds = n.bounds.translate(d);
            }
            for c in &mut n.children {
                move_by(c, d);
            }
        }
        move_by(n, d);
        for depth in (1..path.len()).rev() {
            if let Some(a) = node_at_mut(&mut self.tree, &path[..depth]) {
                a.bounds = crate::layout::subtree_bounds(a);
            }
        }
    }

    /// Take a layer dragged in a flex layout out of it, into the frame under the pointer (or onto
    /// the canvas, also when that frame has a layout of its own: it goes in when let go), where
    /// it is drawn, and carry on as an ordinary move.
    fn pull_out_of_layout(&mut self, ctx: &egui::Context, id: &str, wp: Pos2) {
        let Some(n) = self.rnode(id) else { return };
        let world = n.xf.apply(Pos2::ZERO);
        let size = n.size;
        let bsize = n.xf.bounds_of(size.x, size.y).size();
        let Some(parent) = self.doc.parent_id(id) else { return };
        let target = self.drop_frame(&[id.to_string()], wp, bsize).filter(|t| self.rnode(t).is_some_and(|t| t.layout.is_none()));
        let target_xf = target.as_deref().and_then(|t| self.rnode(t)).map(|t| t.xf).unwrap_or(Affine::IDENTITY);
        let local = target_xf.inverse().apply(world).round();
        let kids: Vec<String> = self.layout_kids(&parent).into_iter().filter(|k| k != id).collect();
        let idc = id.to_string();
        self.animate_change(ctx, &kids, |app| {
            let Some(path) = app.doc.find_path(&idc) else { return };
            let Some(mut node) = app.doc.remove(&path) else { return };
            if let Some(o) = node.as_object_mut() {
                o.insert("x".into(), json!(local.x));
                o.insert("y".into(), json!(local.y));
                // Filling its layout means nothing outside one: keep today's size as the
                // fallback, so it keeps its size here and fills again if dropped into a layout.
                for (k, v) in [("width", size.x), ("height", size.y)] {
                    if o.get(k).and_then(|x| x.as_str()).is_some_and(|s| s.trim() == "fill_container") {
                        o.insert(k.into(), json!(format!("fill_container({})", v.round())));
                    }
                }
            }
            let tpath = target.as_deref().and_then(|t| app.doc.find_path(t)).unwrap_or_default();
            let len = app.doc.list_len(&tpath);
            app.doc.insert(&tpath, len, node);
            app.touch();
        });
        self.anims.remove(id);
        self.on_top = None;
        let bounds = self.rnode(id).map(|n| n.xf.bounds_of(n.size.x, n.size.y));
        let items = vec![MoveItem { id: id.to_string(), orig: local, parent_inv: target_xf.inverse() }];
        let shift = self.can_shift(&[id.to_string()]);
        self.drag = Drag::Move { start: wp, items, reorder: None, moved: true, bounds, shift };
    }

    fn reorder_in_layout(&mut self, id: &str, wp: Pos2) {
        let Some(parent) = self.rparent(id) else { return };
        let Some(axis) = parent.layout else { return };
        let pid = parent.doc_id.clone();
        // Index among siblings by comparing the pointer to each sibling's centre.
        let mut target = 0usize;
        let mut count = 0usize;
        for c in parent.children.iter() {
            count += 1;
            if c.doc_id.as_deref() == Some(id) {
                continue;
            }
            let center = c.xf.apply(pos2(c.size.x / 2.0, c.size.y / 2.0));
            let local_p = parent.xf.inverse().apply(wp);
            let local_c = parent.xf.inverse().apply(center);
            let after = match axis {
                model::Axis::Horizontal => local_p.x > local_c.x,
                model::Axis::Vertical => local_p.y > local_c.y,
            };
            if after {
                target += 1;
            }
        }
        let _ = count;
        let Some(path) = self.doc.find_path(id) else { return };
        let cur = *path.last().unwrap();
        if cur == target {
            return;
        }
        let ppath = path[..path.len() - 1].to_vec();
        if let Some(node) = self.doc.remove(&path) {
            self.doc.insert(&ppath, target, node);
            self.touch();
        }
        let _ = pid;
    }

    /// After a move, put a single dragged node into the frame under the pointer (or onto the canvas).
    /// Whether moving these layers changes nothing but their own place, so the drawn tree can be
    /// moved directly: each is a document layer whose parent is the canvas, or a plain frame
    /// with a fixed size and no layout (so the parent doesn't grow or rearrange), with no
    /// component above it and nothing else using it or a layer above it (instances copy what
    /// they point at).
    fn can_shift(&self, ids: &[String]) -> bool {
        let mut used = std::collections::HashSet::new();
        fn refs<'v>(list: &'v [Value], out: &mut std::collections::HashSet<&'v str>) {
            for n in list {
                if let Some(r) = n.get("ref").and_then(|v| v.as_str()) {
                    out.insert(r);
                }
                if let Some(c) = n.get("children").and_then(|c| c.as_array()) {
                    refs(c, out);
                }
            }
        }
        refs(self.doc.children(), &mut used);
        ids.iter().all(|id| {
            let Some(path) = self.index.get(id) else { return false };
            if used.contains(id.as_str()) && path.len() > 1 {
                return false;
            }
            let mut list = &self.tree;
            for (depth, &i) in path.iter().enumerate() {
                let Some(n) = list.get(i) else { return false };
                let last = depth + 1 == path.len();
                if n.doc_id.is_none() {
                    return false;
                }
                if !last {
                    if n.reusable || n.doc_id.as_deref().is_some_and(|d| used.contains(d)) {
                        return false;
                    }
                    if depth + 2 == path.len() {
                        // The direct parent.
                        let fit = matches!(n.w, model::Dim::Fit(_)) || matches!(n.h, model::Dim::Fit(_));
                        if n.layout.is_some() || n.kind == Kind::Group || fit {
                            return false;
                        }
                    }
                }
                list = &n.children;
            }
            true
        })
    }

    /// Put a layer at local position `p` on the drawn tree: its whole subtree moves by the
    /// difference, then the boxes of the layers above it (which take in overflowing children)
    /// are worked out again.
    fn shift_on_tree(&mut self, id: &str, p: Pos2) {
        let Some(path) = self.index.get(id).cloned() else { return };
        let pxf = self.parent_xf(id);
        let Some(n) = node_at_mut(&mut self.tree, &path) else { return };
        let d = pxf.apply_vec(vec2(p.x - n.x, p.y - n.y));
        n.x = p.x;
        n.y = p.y;
        fn move_by(n: &mut RNode, d: Vec2) {
            n.xf.tx += d.x;
            n.xf.ty += d.y;
            if n.bounds.is_finite() {
                n.bounds = n.bounds.translate(d);
            }
            for c in &mut n.children {
                move_by(c, d);
            }
        }
        move_by(n, d);
        for depth in (1..path.len()).rev() {
            if let Some(a) = node_at_mut(&mut self.tree, &path[..depth]) {
                a.bounds = crate::layout::subtree_bounds(a);
            }
        }
    }

    fn reparent_after_move(&mut self, wp: Pos2) {
        if self.selection.len() != 1 {
            return;
        }
        let id = self.selection[0].clone();
        if self.in_flex(&id) {
            return;
        }
        let size = self.rnode(&id).map(|n| n.xf.bounds_of(n.size.x, n.size.y).size()).unwrap_or_default();
        let target = self.drop_frame(std::slice::from_ref(&id), wp, size);
        let current = self.doc.parent_id(&id);
        if target == current {
            return;
        }
        // Root frames only move into another frame when dropped fully inside it.
        let Some(n) = self.rnode(&id) else { return };
        let world_origin = n.xf.apply(Pos2::ZERO);
        let nb = n.xf.bounds_of(n.size.x, n.size.y);
        let target_xf = target.as_deref().and_then(|t| self.rnode(t)).map(|t| t.xf).unwrap_or(Affine::IDENTITY);
        if let Some(t) = target.as_deref().and_then(|t| self.rnode(t)) {
            if !t.xf.bounds_of(t.size.x, t.size.y).contains_rect(nb) && n.kind == Kind::Frame {
                return;
            }
        }
        let local = target_xf.inverse().apply(world_origin);
        let Some(path) = self.doc.find_path(&id) else { return };
        let Some(mut node) = self.doc.remove(&path) else { return };
        if let Some(o) = node.as_object_mut() {
            o.insert("x".into(), json!(local.x.round()));
            o.insert("y".into(), json!(local.y.round()));
        }
        let tpath = target.as_deref().and_then(|t| self.doc.find_path(t)).unwrap_or_default();
        let len = self.doc.list_len(&tpath);
        self.doc.insert(&tpath, len, node);
        self.touch();
    }

    /// Move root-level siblings that sit fully inside a newly drawn root frame into it.
    fn adopt_into_frame(&mut self, frame_id: &str) {
        if self.doc.parent_id(frame_id).is_some() {
            return;
        }
        let Some(f) = self.rnode(frame_id) else { return };
        let fb = f.xf.bounds_of(f.size.x, f.size.y);
        let fxf = f.xf;
        let inside: Vec<(String, Pos2)> = self
            .tree
            .iter()
            .filter(|n| n.doc_id.as_deref() != Some(frame_id) && n.visible)
            .filter(|n| fb.contains_rect(n.xf.bounds_of(n.size.x, n.size.y)))
            .filter_map(|n| Some((n.doc_id.clone()?, fxf.inverse().apply(n.xf.apply(Pos2::ZERO)))))
            .collect();
        if inside.is_empty() {
            return;
        }
        let Some(fpath) = self.doc.find_path(frame_id) else { return };
        let mut moved = Vec::new();
        for (id, _) in &inside {
            if let Some(p) = self.doc.find_path(id) {
                if let Some(n) = self.doc.remove(&p) {
                    moved.push((id.clone(), n));
                }
            }
        }
        let Some(fpath) = self.doc.find_path(frame_id).or(Some(fpath)) else { return };
        for (id, mut n) in moved {
            if let Some((_, lp)) = inside.iter().find(|(i, _)| *i == id) {
                if let Some(o) = n.as_object_mut() {
                    o.insert("x".into(), json!(lp.x.round()));
                    o.insert("y".into(), json!(lp.y.round()));
                }
            }
            let len = self.doc.list_len(&fpath);
            self.doc.insert(&fpath, len, n);
        }
        self.touch();
    }

    fn on_double_click(&mut self, wp: Pos2, now: f64) {
        // Edit text in place, or step into a container.
        let target = self.pick_deeper(wp).or_else(|| self.pick(wp, false));
        let Some(id) = target else { return };
        let t = self.node_json(&id).map(|n| doc::node_type(n).to_string()).unwrap_or_default();
        if t == "text" || t == "note" {
            let content = self.node_json(&id).and_then(|n| doc::get_str(n, "content")).unwrap_or("").to_string();
            self.selection = vec![id.clone()];
            self.editing_text = Some((id, content, false));
            let _ = now;
        } else {
            self.selection = vec![id.clone()];
            self.reveal_in_layers(&id);
        }
    }

    pub fn reveal_in_layers(&mut self, id: &str) {
        let mut cur = self.doc.parent_id(id);
        while let Some(p) = cur {
            self.expanded.insert(p.clone());
            cur = self.doc.parent_id(&p);
        }
    }

    pub fn finish_pen(&mut self, closed: bool, now: f64) {
        let pts = std::mem::take(&mut self.pen_points);
        if pts.len() < 2 {
            return;
        }
        let parent = self.frame_at(pts[0], &[]);
        let inv = parent.as_deref().and_then(|p| self.rnode(p)).map(|n| n.xf.inverse()).unwrap_or(Affine::IDENTITY);
        let local: Vec<Pos2> = pts.iter().map(|p| inv.apply(*p)).collect();
        let b = Rect::from_points(&local);
        let mut d = String::new();
        for (i, p) in local.iter().enumerate() {
            let q = *p - b.min;
            d.push_str(&format!("{}{:.2} {:.2} ", if i == 0 { "M" } else { "L" }, q.x, q.y));
        }
        if closed {
            d.push('Z');
        }
        let id = doc::new_id();
        let mut node = json!({
            "type": "path", "id": id, "name": "Path",
            "x": b.min.x.round(), "y": b.min.y.round(),
            "width": b.width().max(1.0), "height": b.height().max(1.0),
            "geometry": d.trim(), "viewBox": [0, 0, b.width().max(1.0), b.height().max(1.0)],
            "stroke": "#18181B", "strokeWidth": 2, "strokeLinecap": "round", "strokeLinejoin": "round"
        });
        if closed {
            node["fill"] = json!(DEFAULT_FILL);
        }
        self.checkpoint("", now);
        self.add_node(parent.as_deref(), node);
        self.tool = Tool::Move;
    }

    pub fn commit_text(&mut self, now: f64) {
        let Some((id, buf, fresh)) = self.editing_text.take() else { return };
        let t = self.node_json(&id).map(|n| doc::node_type(n).to_string()).unwrap_or_default();
        if t == "text" && buf.trim().is_empty() {
            // An empty new text disappears.
            if let Some(p) = self.doc.find_path(&id) {
                if !fresh {
                    self.checkpoint("", now);
                }
                self.doc.remove(&p);
                self.selection.retain(|s| *s != id);
                self.touch();
            }
            return;
        }
        let old = self.node_json(&id).and_then(|n| doc::get_str(n, "content")).unwrap_or("").to_string();
        if old != buf {
            if !fresh {
                self.checkpoint("", now);
            }
            self.edit_node(&id, |o| {
                o.insert("content".into(), json!(buf));
            });
        }
    }

    /// The field over a frame's title while it's renamed: white, with a 1 px selection-blue
    /// border, at the title's place and size. Enter or a click elsewhere
    /// keeps the name (an empty one is ignored), Escape leaves it as it was.
    fn title_editor(&mut self, ui: &mut egui::Ui) {
        let Some((id, mut buf, focused)) = self.title_edit.clone() else { return };
        let Some(n) = self.rnode(&id) else {
            self.title_edit = None;
            return;
        };
        let p = self.cam().apply(n.xf.apply(Pos2::ZERO));
        let font = egui::FontId::proportional(11.5);
        let text_w = ui.painter().layout_no_wrap(if buf.is_empty() { " ".into() } else { buf.clone() }, font.clone(), Color32::BLACK).size().x;
        let h = ui.painter().layout_no_wrap("Ag".into(), font.clone(), Color32::BLACK).size().y;
        let width = (text_w + 10.0).clamp(40.0, (n.size.x * self.zoom).max(120.0));
        let rect = Rect::from_min_size(p + vec2(-3.0, -h - 4.0 - 2.0), vec2(width, h + 4.0));
        ui.painter().rect_filled(rect, 3.0, Color32::WHITE);
        ui.painter().rect_stroke(rect, 3.0, Stroke::new(1.0, SELECTION), StrokeKind::Inside);
        let edit_id = ui.scope_id().with(("title-edit", &id));
        let resp = ui.put(
            rect.shrink2(vec2(3.0, 2.0)),
            egui::TextEdit::singleline(&mut buf).id(edit_id).font(font).text_color(Color32::from_rgb(0x1a, 0x1a, 0x1a)).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).desired_width(f32::INFINITY),
        );
        if !focused {
            resp.request_focus();
            // Start with the whole name selected, ready to be typed over.
            let mut state = egui::text_edit::TextEditState::load(ui.ctx(), edit_id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(buf.chars().count()))));
            state.store(ui.ctx(), edit_id);
        }
        let esc = ui.input(|i| i.key_pressed(Key::Escape));
        if esc {
            self.title_edit = None;
            return;
        }
        if focused && (resp.lost_focus() || !resp.has_focus()) {
            self.title_edit = None;
            let name = buf.trim().to_string();
            let old = self.node_json(&id).and_then(|n| doc::get_str(n, "name")).unwrap_or("").to_string();
            if !name.is_empty() && name != old {
                let now = Self::now(ui.ctx());
                self.checkpoint("", now);
                self.edit_node(&id, |o| {
                    o.insert("name".into(), serde_json::json!(name));
                });
            }
            return;
        }
        self.title_edit = Some((id, buf, focused || resp.has_focus()));
    }

    fn text_editor(&mut self, ui: &mut egui::Ui) {
        let Some((id, _, _)) = self.editing_text.clone() else { return };
        let Some(n) = self.rnode(&id) else {
            self.editing_text = None;
            return;
        };
        let Some(ts) = n.text.clone() else {
            self.editing_text = None;
            return;
        };
        let is_note = n.kind == Kind::Note;
        let inset = if is_note { 16.0 } else { 0.0 };
        let t = self.cam().mul(&n.xf);
        let min = t.apply(pos2(inset, inset));
        let size = vec2((n.size.x - inset * 2.0).max(4.0), (n.size.y - inset * 2.0).max(ts.size * 1.3)) * self.zoom;
        let rect = Rect::from_min_size(min, vec2(size.x.max(60.0), size.y));
        let color = if is_note { Color32::from_rgb(0x3a, 0x33, 0x1c) } else { n.fills.first().map(|p| p.representative()).unwrap_or(Color32::BLACK) };
        let font = egui::FontId::new((ts.size * self.zoom).max(4.0), render::family_for(&ts));
        let mut buf = self.editing_text.as_ref().unwrap().1.clone();
        let edit_id = ui.scope_id().with(("text-edit", &id));
        let resp = ui.put(
            rect,
            egui::TextEdit::multiline(&mut buf)
                .id(edit_id)
                .font(font)
                .text_color(color)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .desired_width(rect.width())
                .background_color(Color32::TRANSPARENT),
        );
        if !resp.has_focus() && !resp.lost_focus() {
            resp.request_focus();
        }
        ui.painter().rect_stroke(rect.expand(2.0), 2.0, Stroke::new(1.0, SELECTION), StrokeKind::Outside);
        if let Some(e) = self.editing_text.as_mut() {
            e.1 = buf;
        }
        let esc = ui.input(|i| i.key_pressed(Key::Escape));
        if esc || resp.lost_focus() {
            let now = Self::now(ui.ctx());
            self.commit_text(now);
        }
    }

    /// One-pixel grid drawn only over content: over light
    /// colours the line is the colour darkened by 15 %, over dark ones lightened 15 % towards
    /// white. Here the colour under each root layer is taken from its first solid fill.
    fn paint_pixel_grid(&self, painter: &egui::Painter, rect: Rect, alpha: f32) {
        for n in self.tree.iter().filter(|n| n.visible) {
            let b = n.xf.bounds_of(n.size.x, n.size.y);
            let screen = Rect::from_two_pos(self.to_screen(b.min), self.to_screen(b.max)).intersect(rect);
            if screen.width() <= 0.0 || screen.height() <= 0.0 {
                continue;
            }
            let base = n.fills.iter().find_map(|f| match f {
                crate::model::Paint::Solid(c) if c.a() > 0 => Some(*c),
                _ => None,
            });
            let Some(base) = base else { continue };
            let lin = |v: u8| {
                let c = v as f32 / 255.0;
                if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
            };
            let lum = 0.2126 * lin(base.r()) + 0.7152 * lin(base.g()) + 0.0722 * lin(base.b());
            let line = if lum > 0.179_128_78 { Color32::from_black_alpha((0.15 * 255.0 * alpha) as u8) } else { Color32::from_white_alpha((0.15 * 255.0 * alpha) as u8) };
            let p = painter.with_clip_rect(screen);
            let wa = self.to_world(screen.min);
            let wb = self.to_world(screen.max);
            let px = 1.0 / p.ctx().pixels_per_point();
            let mut x = wa.x.ceil();
            while x <= wb.x {
                let sx = self.to_screen(pos2(x, 0.0)).x;
                p.line_segment([pos2(sx, screen.min.y), pos2(sx, screen.max.y)], Stroke::new(px, line));
                x += 1.0;
            }
            let mut y = wa.y.ceil();
            while y <= wb.y {
                let sy = self.to_screen(pos2(0.0, y)).y;
                p.line_segment([pos2(screen.min.x, sy), pos2(screen.max.x, sy)], Stroke::new(px, line));
                y += 1.0;
            }
        }
    }

    /// The snap guides of the move in progress: a 1 px line in the snap
    /// colour through the points that line up, with a 4 px × on each end point.
    fn paint_snaps(&self, painter: &egui::Painter) {
        if !matches!(self.drag, Drag::Move { moved: true, .. } | Drag::Resize { .. }) {
            return;
        }
        let cam = self.cam();
        let s = Stroke::new(crate::snap::LINE_PX, crate::snap::COLOR);
        let half = crate::snap::MARK_PX / 2.0;
        let at = |axis: usize, pos: f32, along: f32| cam.apply(if axis == 0 { pos2(pos, along) } else { pos2(along, pos) });
        for l in &self.snap_lines {
            painter.line_segment([at(l.axis, l.pos, l.from), at(l.axis, l.pos, l.to)], s);
            for m in &l.marks {
                let c = at(l.axis, l.pos, *m);
                painter.line_segment([c + vec2(-half, -half), c + vec2(half, half)], s);
                painter.line_segment([c + vec2(half, -half), c + vec2(-half, half)], s);
            }
        }
    }

    /// Where among a flex frame's children layers dropped at `wp` go: before
    /// the first child (not moved, laid out in the flow) whose middle along the layout's
    /// direction is past the pointer, else at the end. An index into the frame's children.
    fn insertion_index(&self, frame: &str, wp: Pos2, moving: &[String]) -> usize {
        let Some(f) = self.rnode(frame) else { return 0 };
        let horizontal = f.layout == Some(crate::model::Axis::Horizontal);
        let inv = f.xf.inverse();
        let p = inv.apply(wp);
        let at = if horizontal { p.x } else { p.y };
        for (i, c) in f.children.iter().enumerate() {
            if !c.visible || c.absolute || c.doc_id.as_ref().is_some_and(|d| moving.contains(d)) {
                continue;
            }
            let o = inv.apply(c.xf.apply(Pos2::ZERO));
            let mid = if horizontal { o.x + c.size.x / 2.0 } else { o.y + c.size.y / 2.0 };
            if at < mid {
                return i;
            }
        }
        f.children.len()
    }

    /// Put the selected layers into a flex frame at `at` among its children, keeping their
    /// order along the layout.
    fn drop_into_layout(&mut self, ctx: &egui::Context, frame: &str, at: usize) {
        // The dropped layers glide from where they were
        // let go into their places, and the frame's children (and those of the layouts they
        // left) glide aside.
        let mut ids = self.layout_kids(frame);
        for id in self.selection.clone() {
            if let Some(p) = self.doc.parent_id(&id) {
                if self.rnode(&p).is_some_and(|p| p.layout.is_some()) {
                    ids.extend(self.layout_kids(&p));
                }
            }
            ids.push(id);
        }
        ids.sort();
        ids.dedup();
        let frame = frame.to_string();
        self.animate_change(ctx, &ids, |app| app.drop_into_layout_now(&frame, at));
    }

    fn drop_into_layout_now(&mut self, frame: &str, mut at: usize) {
        let horizontal = self.rnode(frame).is_some_and(|f| f.layout == Some(crate::model::Axis::Horizontal));
        let mut ids: Vec<String> = self.selection.iter().filter(|id| !self.is_ancestor_or_self(id, frame)).cloned().collect();
        let key = |app: &Self, id: &String| app.rnode(id).map(|n| { let b = n.xf.bounds_of(n.size.x, n.size.y); if horizontal { b.min.x } else { b.min.y } }).unwrap_or(0.0);
        ids.sort_by(|a, b| key(self, a).total_cmp(&key(self, b)));
        // Layers already in the frame before the place shown leave a gap when taken out.
        for id in &ids {
            if self.doc.parent_id(id).as_deref() == Some(frame) {
                if let Some(i) = self.doc.find_path(id).and_then(|p| p.last().copied()) {
                    if i < at {
                        at -= 1;
                    }
                }
            }
        }
        let frame_xf = self.rnode(frame).map(|f| f.xf).unwrap_or(Affine::IDENTITY);
        for id in ids {
            let world = self.rnode(&id).map(|n| n.xf.apply(Pos2::ZERO));
            let Some(path) = self.doc.find_path(&id) else { continue };
            let Some(mut node) = self.doc.remove(&path) else { continue };
            if let (Some(o), Some(w)) = (node.as_object_mut(), world) {
                let local = frame_xf.inverse().apply(w);
                o.insert("x".into(), json!(local.x.round()));
                o.insert("y".into(), json!(local.y.round()));
            }
            let Some(fpath) = self.doc.find_path(frame) else { break };
            let len = self.doc.list_len(&fpath);
            self.doc.insert(&fpath, at.min(len), node);
            at += 1;
        }
        self.touch();
    }

    /// The flex frame a move would drop into, outlined, with a dashed line where the layers go
    /// (selection blue #3D99FF, a 3 px outline, a 2 px line dashed
    /// 8 px on, 8 px off, halfway between the children around the place).
    fn paint_drop_hint(&self, painter: &egui::Painter) {
        if !matches!(self.drag, Drag::Move { moved: true, .. }) {
            return;
        }
        let Some((frame, at)) = &self.drop_hint else { return };
        let Some(f) = self.rnode(frame) else { return };
        let cam = self.cam();
        let color = Color32::from_rgb(0x3d, 0x99, 0xff);
        let to_screen = |p: Pos2| cam.apply(f.xf.apply(p));
        // The outline sits just outside the frame, half a width out.
        let (w, h) = (f.size.x, f.size.y);
        let out = 1.5 / (self.zoom * f.xf.scale_factor().max(1e-6));
        let quad = [pos2(-out, -out), pos2(w + out, -out), pos2(w + out, h + out), pos2(-out, h + out)].map(to_screen);
        painter.add(egui::Shape::closed_line(quad.to_vec(), Stroke::new(3.0, color)));
        let kids = &f.children;
        if kids.is_empty() || *at > kids.len() {
            return;
        }
        let horizontal = f.layout == Some(crate::model::Axis::Horizontal);
        let inv = f.xf.inverse();
        let span = |c: &RNode| {
            let o = inv.apply(c.xf.apply(Pos2::ZERO));
            if horizontal { (o.x, o.x + c.size.x) } else { (o.y, o.y + c.size.y) }
        };
        let (a, b) = if *at == 0 {
            (0.0, span(&kids[0]).0)
        } else if *at >= kids.len() {
            (span(&kids[kids.len() - 1]).1, if horizontal { w } else { h })
        } else {
            (span(&kids[*at - 1]).1, span(&kids[*at]).0)
        };
        let m = (a + b) / 2.0;
        let (p0, p1) = if horizontal { (pos2(m, 0.0), pos2(m, h)) } else { (pos2(0.0, m), pos2(w, m)) };
        let dash = egui::Shape::dashed_line(&[to_screen(p0), to_screen(p1)], Stroke::new(2.0, color), 8.0, 8.0);
        painter.extend(dash);
    }

    /// The frame (None: the canvas) layers moved with the pointer at `wp` land in: the layers'
    /// own frame while the pointer stays inside it, otherwise
    /// the frame under the pointer (a frame nested deeper than the top level
    /// only when it is at least as big as what is moved, else the next one up that is).
    fn drop_frame(&self, moving: &[String], wp: Pos2, size: Vec2) -> Option<String> {
        let Some(first) = moving.first() else { return None };
        let start = self.doc.parent_id(first);
        let inside = |id: &str| self.rnode(id).is_some_and(|n| n.xf.bounds_of(n.size.x, n.size.y).contains(wp));
        let container = match start.as_deref() {
            // Inside its own frame it stays there, unless the pointer is
            // over a flex layout nested in that frame: it goes in among its children, as from the
            // canvas, so a layer taken out of a layout can be put back.
            Some(s) if inside(s) => Some(self.nested_layout_at(moving, wp, size, s).unwrap_or_else(|| s.to_string())),
            _ => {
                let mut found = self.frame_at(wp, moving);
                let top_level = |id: &str| self.doc.parent_id(id).is_none();
                if let Some(f) = found.clone() {
                    if !top_level(&f) {
                        // Walk up to a frame big enough to hold what is moved.
                        let mut cur = Some(f);
                        found = None;
                        while let Some(c) = cur {
                            if let Some(n) = self.rnode(&c) {
                                if n.kind == Kind::Frame && n.size.x >= size.x && n.size.y >= size.y {
                                    found = Some(c);
                                    break;
                                }
                            }
                            cur = self.doc.parent_id(&c);
                        }
                    }
                }
                found
            }
        };
        container
    }

    /// The innermost frame with a layout under the pointer that sits inside `within` (not
    /// `within` itself) and is big enough to hold what is moved.
    fn nested_layout_at(&self, moving: &[String], wp: Pos2, size: Vec2, within: &str) -> Option<String> {
        let mut cur = self.frame_at(wp, moving);
        while let Some(c) = cur {
            if c == within {
                return None;
            }
            if let Some(n) = self.rnode(&c) {
                if n.kind == Kind::Frame && n.layout.is_some() && n.size.x >= size.x && n.size.y >= size.y {
                    return Some(c);
                }
            }
            cur = self.doc.parent_id(&c);
        }
        None
    }

    /// The points layers moving inside `container` (None: the canvas) can snap to: the container
    /// frame's own box and every visible layer in it on screen (a group's layers instead of the
    /// group), leaving out the moved ones.
    fn snap_targets(&self, moving: &[String], container: Option<&str>) -> Vec<Vec<crate::snap::Pt>> {
        let mut out = Vec::new();
        let parent = container.and_then(|c| self.rnode(c));
        if let Some(p) = parent {
            if p.kind == Kind::Frame {
                out.push(crate::snap::target_points(p.xf.bounds_of(p.size.x, p.size.y)));
            }
        }
        let view = Rect::from_min_max(self.to_world(self.canvas_rect.min), self.to_world(self.canvas_rect.max));
        fn walk(list: &[RNode], moving: &[String], view: Rect, out: &mut Vec<Vec<crate::snap::Pt>>) {
            for c in list {
                if !c.visible || c.doc_id.as_ref().is_some_and(|d| moving.contains(d)) {
                    continue;
                }
                let b = c.xf.bounds_of(c.size.x, c.size.y);
                if !b.intersects(view) {
                    continue;
                }
                if c.kind == Kind::Group {
                    walk(&c.children, moving, view, out);
                } else {
                    out.push(crate::snap::target_points(b));
                }
            }
        }
        walk(parent.map(|p| p.children.as_slice()).unwrap_or(&self.tree), moving, view, &mut out);
        out
    }

    fn paint_overlays(&self, painter: &egui::Painter, pal: Palette) {
        let cam = self.cam();
        // Root frame titles (remembered for clicks: see `title_at`).
        let mut rects = self.title_rects.borrow_mut();
        rects.clear();
        self.flow_marks.borrow_mut().clear();
        for n in &self.tree {
            if n.kind != Kind::Frame || !n.visible {
                continue;
            }
            let p = cam.apply(n.xf.apply(Pos2::ZERO));
            let selected = self.selection.iter().any(|s| Some(s) == n.doc_id.as_ref());
            let color = if n.reusable || n.is_instance { ui_color(n) } else if selected { SELECTION } else { pal.muted };
            let width = n.size.x * self.zoom;
            if width < 24.0 {
                continue;
            }
            let mark = self.paint_flow_mark(painter, n, p, width);
            let galley = painter.layout(n.name.clone(), egui::FontId::proportional(11.5), color, (width - mark).max(10.0));
            let at = p + vec2(0.0, -galley.size().y - 4.0);
            rects.push((Rect::from_min_size(at, galley.size()), n.select_id.clone()));
            // The title being renamed shows as its field instead (see `title_editor`).
            if self.title_edit.as_ref().is_some_and(|e| Some(&e.0) == n.doc_id.as_ref()) {
                continue;
            }
            painter.galley(at, galley, color);
        }
        drop(rects);
        self.paint_links(painter);
        // Hover outline.
        if let Some(h) = &self.hover {
            if !self.selection.contains(h) {
                if let Some(n) = self.rnode(h) {
                    // Hover outline: 2 px; an instance's
                    // outline is dashed 4 on, 2 off.
                    let q = render::node_screen_quad(&cam, n);
                    outline(painter, &q, 2.0, ui_color(n), n.is_instance);
                }
            }
        }
        // Selection.
        for id in &self.selection {
            if let Some(n) = self.rnode(id) {
                // Every selected layer gets a 1 px outline.
                let q = render::node_screen_quad(&cam, n);
                outline(painter, &q, 1.0, ui_color(n), n.is_instance);
            }
        }
        if self.selection.len() == 1 && self.editing_text.is_none() {
            if let Some(n) = self.rnode(&self.selection[0]) {
                let q = render::node_screen_quad(&cam, n);
                let col = ui_color(n);
                // A 1.25 px frame outside the box (not for instances),
                // and four white 8 px corner squares with a 1 px outline once the box is 10 px.
                if !n.is_instance {
                    let c = q.iter().fold(Vec2::ZERO, |a, p| a + p.to_vec2()) / 4.0;
                    let grown: Vec<Pos2> = q.iter().map(|p| *p + (*p - c.to_pos2()).normalized() * 0.625).collect();
                    painter.add(egui::Shape::closed_line(grown, Stroke::new(1.25, col)));
                }
                let (sw, sh) = (n.size.x * self.zoom, n.size.y * self.zoom);
                if matches!(self.tool, Tool::Move | Tool::Scale) && (sw >= 10.0 || sh >= 10.0) {
                    for p in q {
                        let r = Rect::from_center_size(p, vec2(HANDLE_SIZE, HANDLE_SIZE));
                        painter.rect_filled(r, 0.0, Color32::WHITE);
                        painter.rect_stroke(r, 0.0, Stroke::new(1.0, col), StrokeKind::Inside);
                    }
                }
                // Size label 6 px under the selection: 12 px white text on the layer's UI colour,
                // padding 2/4, corner radius 4.
                let label = format!("{} × {}", fmt_num(n.size.x), fmt_num(n.size.y));
                let bottom = q.iter().fold(f32::MIN, |m, p| m.max(p.y));
                let cx = q.iter().map(|p| p.x).sum::<f32>() / 4.0;
                let galley = painter.layout_no_wrap(label, egui::FontId::proportional(12.0), Color32::WHITE);
                let size = galley.size() + vec2(8.0, 4.0);
                let r = Rect::from_min_size(pos2(cx - size.x / 2.0, bottom + 6.0), size);
                painter.rect_filled(r, 4.0, col);
                painter.galley(r.min + vec2(4.0, 2.0), galley, Color32::WHITE);
            }
        } else if self.selection.len() > 1 {
            if let Some(b) = self.selection_bounds() {
                let r = Rect::from_two_pos(cam.apply(b.min), cam.apply(b.max));
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, SELECTION.gamma_multiply(0.7)), StrokeKind::Middle);
            }
        }
        // Box selection.
        if let Drag::BoxSelect { start, .. } = &self.drag {
            let r = Rect::from_two_pos(cam.apply(*start), cam.apply(self.last_world_pointer));
            painter.rect_filled(r, 0.0, SELECTION.gamma_multiply(0.1));
            painter.rect_stroke(r, 0.0, Stroke::new(1.0, SELECTION), StrokeKind::Middle);
        }
        // Pen preview.
        if self.tool == Tool::Pen && !self.pen_points.is_empty() {
            let mut pts: Vec<Pos2> = self.pen_points.iter().map(|p| cam.apply(*p)).collect();
            pts.push(cam.apply(self.last_world_pointer));
            painter.add(egui::Shape::line(pts.clone(), Stroke::new(1.5, SELECTION)));
            for p in &pts[..pts.len() - 1] {
                // Point preview: radius 4, white with a 1 px outline.
                painter.circle(*p, 4.0, Color32::WHITE, Stroke::new(1.0, SELECTION));
            }
        }
    }

    // ---------------- main frame ----------------

    pub fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // In a browser, as a client of the desktop app (see `client`): the same canvas, tools
        // and panels on the document the desktop app sent. Its tabs, chat and settings are
        // shown here and changed by asking it; the agents and the files stay there.
        let client = self.client.is_some();
        if client {
            self.pump_client(&ctx);
        }
        self.apply_theme(&ctx);
        self.frame_count += 1;
        crate::fonts::frame(&ctx, &self.doc);
        self.ensure_tree(&ctx);
        if !client {
            #[cfg(not(target_arch = "wasm32"))]
            self.apply_client_edits(&ctx);
            self.route_mcp_calls();
            self.pump_background(&ctx);
            self.pump_ai(&ctx);
            self.ensure_tree(&ctx);
        }
        if self.play.is_none() {
            crate::shortcuts::handle(self, &ctx);
        }
        self.ensure_tree(&ctx);
        self.update_pending_shot(&ctx);

        let pal = self.palette();
        // An agent's picture is taken of the canvas, which comes back for it in the middle of Play.
        let playing = self.play.is_some() && self.pending_shot.is_none();
        let chrome = self.show_ui && !self.hide_overlays && !playing;
        if chrome {
            egui::Panel::top("top-bar")
                .frame(egui::Frame::new().fill(pal.panel).inner_margin(egui::Margin::symmetric(8, 4)).stroke(Stroke::new(1.0, pal.border)))
                .show(ui, |ui| crate::panels::top_bar(self, ui));
            if self.ai.open {
                // The AI chat sidebar, 378 px wide by default.
                egui::Panel::left("ai-chat")
                    .default_size(crate::ai::SIDEBAR_WIDTH)
                    .size_range(300.0..=560.0)
                    .frame(egui::Frame::new().fill(pal.panel).stroke(Stroke::new(1.0, pal.border)).inner_margin(egui::Margin::same(0)))
                    .show(ui, |ui| crate::chat::chat_panel(self, ui));
            }
            if self.show_layers {
                egui::Panel::left("layers")
                    .default_size(240.0)
                    .size_range(180.0..=420.0)
                    .frame(egui::Frame::new().fill(pal.panel).stroke(Stroke::new(1.0, pal.border)).inner_margin(egui::Margin::same(0)))
                    .show(ui, |ui| crate::panels::layers_panel(self, ui));
            }
            // Only with a selection: the document-wide sections moved to the tool island
            // (Variables, Theme) and the top bar (Export).
            if !self.selection.is_empty() && !self.props_hidden {
            egui::Panel::right("properties")
                .default_size(260.0)
                .size_range(220.0..=420.0)
                .frame(egui::Frame::new().fill(pal.panel).stroke(Stroke::new(1.0, pal.border)).inner_margin(egui::Margin::same(0)))
                .show(ui, |ui| crate::panels::properties_panel(self, ui));
            }
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            if playing {
                return self.play_view(ui);
            }
            self.canvas(ui);
            if !self.hide_overlays {
                crate::panels::tool_island(self, ui);
                crate::varpanel::floating_panels(self, ui);
                crate::panels::zoom_island(self, ui);
                crate::sidebar::show_panel_button(self, ui);
            }
            if client {
                self.client_status(ui);
            }
        });
        if crate::fontui::custom_requested(&ctx) {
            crate::fontui::open_custom(self);
        }
        crate::panels::dialogs(self, &ctx);
        if client {
            // The settings are the desktop's, changed from here; it also decides light or
            // dark, and keeps the session and the conversations.
            crate::chat::settings_window(self, &ctx);
            crate::panels::toast(self, &ctx);
            return self.flush_client(&ctx);
        }
        self.follow_theme(&ctx);
        crate::chat::settings_window(self, &ctx);
        crate::chat::onboarding_window(self, &ctx);
        crate::panels::toast(self, &ctx);

        let title = format!("{}{} — Plume", self.active_label(), if self.is_modified() { " •" } else { "" });
        // Keep the open tabs and unsaved work for the next start (see tabs.rs).
        let closing = ctx.input(|i| i.viewport().close_requested());
        self.persist_session(Self::now(&ctx), closing);
        self.persist_chats(Self::now(&ctx), closing);
        if self.tabs.persist {
            // Keeps the once-a-second session write going while nothing else repaints.
            ctx.request_repaint_after(std::time::Duration::from_millis(1200));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.mirror.note_cursor(&ctx);
            self.publish_to_clients();
        }

        self.screenshot_tick(&ctx);
    }

    /// The pictures that show `ids` (the whole canvas when empty). Nodes of one top-level layer
    /// stay together. Layers close enough to be read in one picture share it; the others get
    /// their own, as one picture of far-apart screens would be mostly the space between them.
    pub fn pictures(&self, ids: &[String]) -> Vec<Picture> {
        let sized = |r: &Rect| r.is_finite() && r.width() > 0.0 && r.height() > 0.0;
        if ids.is_empty() {
            let r = self.tree.iter().filter(|n| n.visible).filter_map(|n| self.world_bounds(n.doc_id.as_deref()?)).fold(Rect::NOTHING, |r, b| r.union(b));
            return if sized(&r) { vec![Picture { ids: vec![], roots: vec![], rect: r, overview: false }] } else { vec![] };
        }
        let mut layers: Vec<Picture> = vec![];
        for id in ids {
            let Some(rect) = self.world_bounds(id).filter(sized) else { continue };
            // A path id's first part is the instance it goes into.
            let top = self.index.get(id.split('/').next().unwrap_or(id)).and_then(|p| self.tree.get(*p.first()?));
            let Some(root) = top.map(|n| n.path_id.clone()) else { continue };
            match layers.iter_mut().find(|l| l.roots[0] == root) {
                Some(l) => {
                    l.ids.push(id.clone());
                    l.rect = l.rect.union(rect);
                }
                None => layers.push(Picture { ids: vec![id.clone()], roots: vec![root], rect, overview: false }),
            }
        }
        // Each picture with the area its layers cover.
        let mut out: Vec<(Picture, f32)> = vec![];
        for l in layers {
            let area = l.rect.area();
            let near = out.iter_mut().find(|(p, covered)| {
                let all = p.rect.union(l.rect);
                all.size().max_elem() <= crate::tools::PICTURE_MAX as f32 && *covered + area >= all.area() * 0.5
            });
            match near {
                Some((p, covered)) => {
                    p.rect = p.rect.union(l.rect);
                    p.ids.extend(l.ids);
                    p.roots.extend(l.roots);
                    *covered += area;
                }
                None => out.push((l, area)),
            }
        }
        let mut out: Vec<Picture> = out.into_iter().map(|(p, _)| p).collect();
        if out.len() > MAX_PICTURES {
            let mut all = out.remove(0);
            for p in out.drain(..) {
                all.rect = all.rect.union(p.rect);
                all.ids.extend(p.ids);
                all.roots.extend(p.roots);
            }
            all.overview = true;
            out.push(all);
        }
        out
    }

    /// Start the next view_nodes picture when no other picture is being taken.
    fn start_view_job(&mut self, ctx: &egui::Context) {
        while self.pending_shot.is_none() {
            let Some(job) = self.view_queue.pop_front() else { return };
            if job.route != self.ai.route {
                let _ = job.reply.send(Err("the person switched to another tab before the picture was taken; ask again, or use svg or html".into()));
                continue;
            }
            let mut rest: std::collections::VecDeque<Picture> = self.pictures(&job.ids).into();
            let Some(picture) = rest.pop_front() else {
                let _ = job.reply.send(Err("those nodes have no size on the canvas (hidden or empty)".into()));
                continue;
            };
            let clip = Arc::new(Mutex::new(None));
            self.pending_shot = Some(PendingShot { path: PathBuf::new(), kind: if job.jpeg { ExportKind::Jpeg } else { ExportKind::Png }, stage: 0, saved_cam: (self.offset, self.zoom), clip: Some(clip), target: Some(picture.rect), reply: Some(AgentShot { job, picture, rest, blocks: vec![] }), scale: 0.0 });
            ctx.request_repaint();
        }
    }

    /// Fit the camera on what a picture shows. An agent's picture isn't blown up past 2x, so
    /// small things keep their real proportions to the text around them.
    fn frame_shot(&mut self, b: Rect, agent: bool) {
        self.zoom_to(b, FIT_PADDING);
        if agent && self.zoom > 2.0 {
            self.zoom = 2.0;
            self.offset = self.canvas_rect.size() / 2.0 - b.center().to_vec2() * self.zoom;
        }
    }

    fn update_pending_shot(&mut self, ctx: &egui::Context) {
        self.start_view_job(ctx);
        let Some(ps) = self.pending_shot.as_ref() else {
            self.hide_overlays = false;
            return;
        };
        let target = ps.target;
        let agent = ps.reply.is_some();
        let stage = ps.stage;
        let path = ps.path.clone();
        let kind = ps.kind;
        let saved_cam = ps.saved_cam;
        let clip = ps.clip.clone();
        let scale = ps.scale;
        let set_stage = |app: &mut Self, s: u8| {
            if let Some(ps) = app.pending_shot.as_mut() {
                ps.stage = s;
            }
        };
        match stage {
            0 => {
                // Show the selection on its own, then take the picture a frame later.
                set_stage(self, 1);
                self.hide_overlays = true;
                if let Some(b) = target.or_else(|| self.selection_bounds()) {
                    self.frame_shot(b, agent);
                }
                ctx.request_repaint();
            }
            1 => {
                // Fit again: hiding the panels made the canvas larger since the last frame.
                set_stage(self, 2);
                self.hide_overlays = true;
                if let Some(b) = target.or_else(|| self.selection_bounds()) {
                    self.frame_shot(b, agent);
                }
                ctx.request_repaint();
            }
            2 => {
                let Some(b) = target.or_else(|| self.selection_bounds()) else {
                    if let Some(job) = self.pending_shot.take().and_then(|p| p.reply) {
                        let _ = job.job.reply.send(Err("nothing to photograph".into()));
                    }
                    return;
                };
                let screen = Rect::from_two_pos(self.to_screen(b.min), self.to_screen(b.max)).intersect(self.canvas_rect);
                let ppp = ctx.pixels_per_point();
                // At a chosen scale the picture is resized to the layers' size times the scale.
                let out_px = (scale > 0.0).then(|| (((b.width() * scale).round() as u32).max(1), ((b.height() * scale).round() as u32).max(1)));
                self.shot_zoom = self.zoom;
                let done = self.shot_done.clone();
                let clip2 = clip.clone();
                ctx.request_screenshot(move |img| {
                    let res = match &clip2 {
                        Some(slot) => crate::files::crop_image(&img, screen, ppp).map(|c| {
                            *slot.lock().unwrap() = Some(c);
                        }),
                        None => crate::files::save_crop(&img, screen, ppp, &path, kind, out_px),
                    };
                    *done.lock().unwrap() = Some(res);
                });
                set_stage(self, 3);
                ctx.request_repaint();
            }
            _ => {
                let done = self.shot_done.lock().unwrap().take();
                if let Some(res) = done {
                    if let Some(shot) = self.pending_shot.as_mut().and_then(|p| p.reply.as_mut()) {
                        // An agent's picture goes back to it, not to the clipboard.
                        let img = clip.as_ref().and_then(|slot| slot.lock().unwrap().take());
                        let p = &shot.picture;
                        let what = if p.ids.is_empty() { "The whole canvas".to_string() } else { format!("Nodes {}", p.ids.join(", ")) };
                        let hint = if p.overview { "; they are far apart, so this is an overview: ask for a few at a time to see them larger" } else { "" };
                        let caption = format!("{what}, as drawn on the canvas at {:.0}% zoom{hint}", self.shot_zoom * 100.0);
                        let taken = match (res, img) {
                            (Ok(()), Some(img)) => crate::tools::picture_blocks(&img, shot.job.jpeg, &caption),
                            (Err(e), _) => Err(e),
                            (Ok(()), None) => Err("the picture came out empty".into()),
                        };
                        let answer = match taken {
                            Ok(blocks) => {
                                shot.blocks.extend(blocks);
                                match shot.rest.pop_front() {
                                    Some(_) if shot.job.route != self.ai.route => Err("the person switched to another tab before every picture was taken; ask again, or use svg or html".into()),
                                    Some(next) => {
                                        // The camera goes on to the next one, and back after the last.
                                        shot.picture = next.clone();
                                        if let Some(ps) = self.pending_shot.as_mut() {
                                            ps.target = Some(next.rect);
                                            ps.stage = 0;
                                        }
                                        ctx.request_repaint();
                                        return;
                                    }
                                    None => Ok(serde_json::json!({"__content": std::mem::take(&mut shot.blocks)})),
                                }
                            }
                            Err(e) => Err(e),
                        };
                        (self.offset, self.zoom) = saved_cam;
                        self.hide_overlays = false;
                        if let Some(shot) = self.pending_shot.take().and_then(|p| p.reply) {
                            let _ = shot.job.reply.send(answer);
                        }
                        ctx.request_repaint();
                        return;
                    }
                    (self.offset, self.zoom) = saved_cam;
                    self.pending_shot = None;
                    self.hide_overlays = false;
                    match (res, clip) {
                        (Ok(()), Some(slot)) => {
                            if let Some(img) = slot.lock().unwrap().take() {
                                ctx.copy_image(img);
                            }
                            self.notify(ctx, "Copied as PNG");
                        }
                        (Ok(()), None) => self.notify(ctx, format!("Exported {}", path.display())),
                        (Err(e), _) => self.notify(ctx, e),
                    }
                } else {
                    self.hide_overlays = true;
                    ctx.request_repaint();
                }
            }
        }
    }

    fn screenshot_tick(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot_path.clone() else { return };
        // Test hook: PLUME_SHOT_NEWTAB=1 makes a new tab (as + does) a moment after start.
        if std::env::var_os("PLUME_SHOT_NEWTAB").is_some() && self.frame_count == 40 {
            crate::files::new_document(self);
        }
        // Test hook: PLUME_SHOT_VIEW=<file> asks for a view_nodes picture of the first top-level
        // frame, as an agent would, and writes what the agent would get (decoded) to <file>.
        // PLUME_SHOT_VIEW_IDS=<id>,<id> asks for those nodes; pictures after the first go to
        // <file>.2, <file>.3...
        if let (Some(out), 30) = (std::env::var_os("PLUME_SHOT_VIEW"), self.frame_count) {
            let (tx, rx) = std::sync::mpsc::channel();
            let ids: Vec<String> = match std::env::var("PLUME_SHOT_VIEW_IDS") {
                Ok(v) => v.split(',').map(|i| i.trim().to_string()).collect(),
                Err(_) => self.doc.children().first().map(|n| vec![crate::doc::node_id(n).to_string()]).unwrap_or_default(),
            };
            self.view_queue.push_back(ViewJob { ids, jpeg: false, route: self.ai.route, reply: tx });
            std::thread::spawn(move || {
                use base64::Engine;
                let text = match rx.recv_timeout(std::time::Duration::from_secs(20)) {
                    Ok(Ok(v)) => {
                        let blocks = crate::tools::content_blocks(&v).cloned().unwrap_or_default();
                        for (i, data) in blocks.iter().filter_map(|b| b.get("data")?.as_str()).enumerate() {
                            let mut file = out.clone();
                            if i > 0 {
                                file.push(format!(".{}", i + 1));
                            }
                            let _ = std::fs::write(&file, base64::engine::general_purpose::STANDARD.decode(data).unwrap_or_default());
                        }
                        blocks.iter().filter_map(|b| b.get("text")?.as_str()).collect::<Vec<_>>().join("\nPLUME_SHOT_VIEW: ")
                    }
                    Ok(Err(e)) => format!("error: {e}"),
                    Err(_) => "error: no answer".into(),
                };
                eprintln!("PLUME_SHOT_VIEW: {text}");
            });
        }
        // Test hook: PLUME_SHOT_VIEWS=<folder> writes a view_nodes picture of every top-level
        // component to <folder>/<id>.png (once the fonts are in), and the run waits for them.
        // PLUME_SHOT_MODE=light|dark picks the interface's mode, and so the document's (see
        // `follow_theme`).
        if let Some(dir) = std::env::var_os("PLUME_SHOT_VIEWS") {
            use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
            static ASKED: AtomicBool = AtomicBool::new(false);
            static LEFT: AtomicUsize = AtomicUsize::new(0);
            if self.frame_count >= 90 && !crate::fonts::busy() && !crate::icons::busy() && !ASKED.swap(true, Ordering::Relaxed) {
                let ids: Vec<String> = self.doc.children().iter().filter(|n| n.get("reusable").and_then(|r| r.as_bool()) == Some(true)).map(|n| crate::doc::node_id(n).to_string()).collect();
                LEFT.store(ids.len(), Ordering::Relaxed);
                for id in ids {
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.view_queue.push_back(ViewJob { ids: vec![id.clone()], jpeg: false, route: self.ai.route, reply: tx });
                    let out = PathBuf::from(&dir).join(format!("{id}.png"));
                    std::thread::spawn(move || {
                        use base64::Engine;
                        if let Ok(Ok(v)) = rx.recv_timeout(std::time::Duration::from_secs(600)) {
                            let data = crate::tools::content_blocks(&v).and_then(|b| b.iter().find_map(|b| b.get("data").and_then(|d| d.as_str()).map(String::from))).unwrap_or_default();
                            let _ = std::fs::write(&out, base64::engine::general_purpose::STANDARD.decode(data).unwrap_or_default());
                        }
                        LEFT.fetch_sub(1, Ordering::Relaxed);
                    });
                }
            }
            if !ASKED.load(Ordering::Relaxed) || LEFT.load(Ordering::Relaxed) > 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
                ctx.request_repaint();
                return;
            }
        }
        // Test hook: PLUME_SHOT_TITLECLICK=<n> picks what a click on the n-th frame title selects.
        if let (Some(i), 60) = (std::env::var("PLUME_SHOT_TITLECLICK").ok().and_then(|v| v.parse::<usize>().ok()), self.frame_count) {
            let at = self.title_rects.borrow().get(i).map(|(r, _)| r.center());
            if let Some(sp) = at {
                let picked = self.pick(self.to_world(sp), false);
                eprintln!("PLUME_SHOT_TITLECLICK: {picked:?}");
                self.selection = picked.into_iter().collect();
            }
        }
        // Test hook: PLUME_SHOT_TITLEEDIT=<name> opens the title field of the frame with that name.
        if self.frame_count == 40 && self.screenshot_path.is_some() {
            if let Ok(name) = std::env::var("PLUME_SHOT_TITLEEDIT") {
                if let Some(n) = self.tree.iter().find(|n| n.name == name) {
                    if let Some(id) = n.doc_id.clone() {
                        self.selection = vec![id.clone()];
                        self.title_edit = Some((id, name, false));
                    }
                }
            }
        }
        // Test hooks: PLUME_SHOT_PLAY=1 plays the prototype (from what --select picked), and
        // PLUME_SHOT_CLICK=x,y clicks there at frame 60 (see `raw_input_hook`).
        if self.frame_count == 40 && std::env::var_os("PLUME_SHOT_PLAY").is_some() {
            self.start_play(ctx);
        }
        // Test hook: PLUME_SHOT_ZOOMSEL=1 zooms the picture onto what --select picked.
        if self.frame_count == 25 && std::env::var_os("PLUME_SHOT_ZOOMSEL").is_some() {
            self.zoom_to_selection();
        }
        // Test hooks: PLUME_SHOT_FONTS=picker opens the font list, =icons the icon list, =custom the Custom Fonts window.
        if self.frame_count == 30 {
            match std::env::var("PLUME_SHOT_FONTS").as_deref() {
                Ok("picker") => egui::Popup::open_id(ctx, egui::Id::unique("font-picker")),
                Ok("icons") => egui::Popup::open_id(ctx, egui::Id::unique("sb-icon-picker")),
                Ok("custom") => crate::fontui::open_custom(self),
                _ => {}
            }
        }
        // Test hook: PLUME_SHOT_EXPORT=<file> writes the selection's HTML export (Tailwind, or CSS
        // with PLUME_SHOT_EXPORT_CSS=1) there, as Copy HTML would with the default settings.
        if self.frame_count == 30 && self.screenshot_path.is_some() {
            if let Ok(out) = std::env::var("PLUME_SHOT_EXPORT") {
                let flavor = if std::env::var_os("PLUME_SHOT_EXPORT_CSS").is_some() { crate::export::Flavor::Css } else { crate::export::Flavor::Tailwind };
                let _ = std::fs::write(out, crate::files::export_html(self, self.code_scaffold, flavor));
            }
        }
        // Test hook: PLUME_SHOT_CODE=1 opens the code window (to check it sits above the islands).
        if std::env::var_os("PLUME_SHOT_CODE").is_some() && self.frame_count == 30 {
            crate::panels::show_code(self);
        }
        if self.frame_count == 40 {
            if let Some(i) = std::env::var("PLUME_SHOT_SWITCH").ok().and_then(|v| v.parse::<usize>().ok()) {
                self.switch_tab(ctx, i);
            }
        }
        // Test hook: PLUME_SHOT_FX=1 shows an agent at work (a glowing frame, a read flash and
        // the agent's cursor) so the picture catches the effects mid-way.
        if std::env::var_os("PLUME_SHOT_FX").is_some() && self.frame_count == 100 {
            let now = App::now(ctx);
            self.ai.active.insert("main".into());
            let tops: Vec<String> = self.doc.children().iter().map(|n| crate::doc::node_id(n).to_string()).collect();
            if let Some(first) = tops.first() {
                let kids: Vec<String> = self.doc.node_by_id(first).and_then(|n| n.get("children")).and_then(|c| c.as_array()).map(|a| a.iter().take(2).map(|n| crate::doc::node_id(n).to_string()).collect()).unwrap_or_default();
                self.agent_touched("main", &kids, crate::agentfx::Touch::Change, now - 0.25);
            }
            if let Some(last) = tops.last() {
                self.agent_touched("Designer 2", &[last.clone()], crate::agentfx::Touch::Read, now - 0.3);
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        ctx.request_repaint();
        // Test hook: PLUME_SHOT_PROMPT sends a chat message, and the picture waits until the agents
        // (and their images) are done.
        if let Ok(prompt) = std::env::var("PLUME_SHOT_PROMPT") {
            if self.frame_count == 30 && self.ai.items.is_empty() {
                self.send_chat(ctx, prompt);
            }
            if self.ai.running() || self.ai.pending_images > 0 {
                return;
            }
        }
        // Fonts still being found or downloaded hold the picture back (for up to 30 s), and it
        // waits a few more frames for the text to be laid out with them.
        {
            use std::sync::atomic::{AtomicU64, Ordering};
            static LAST_BUSY: AtomicU64 = AtomicU64::new(0);
            static WAIT: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
            let started = WAIT.get_or_init(web_time::Instant::now);
            if (crate::fonts::busy() || crate::icons::busy()) && started.elapsed() < std::time::Duration::from_secs(30) {
                LAST_BUSY.store(self.frame_count as u64, Ordering::Relaxed);
            }
            if (self.font_gate.is_some() || self.font_fade.is_some()) && std::env::var_os("PLUME_SHOT_FONTCOVER").is_none() && started.elapsed() < std::time::Duration::from_secs(30) {
                LAST_BUSY.store(self.frame_count as u64, Ordering::Relaxed);
            }
            if (self.frame_count as u64) < LAST_BUSY.load(Ordering::Relaxed) + 10 {
                return;
            }
        }
        // PLUME_SHOT_HOVER: wait out the fields' name delay (sidebar::TIP_DELAY) and a little more.
        if std::env::var_os("PLUME_SHOT_HOVER").is_some() {
            static HOVER_FROM: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
            if self.frame_count >= 20 {
                let from = HOVER_FROM.get_or_init(web_time::Instant::now);
                if from.elapsed().as_secs_f64() < crate::sidebar::TIP_DELAY + 2.0 {
                    ctx.request_repaint();
                    return;
                }
            } else {
                return;
            }
        }
        if self.frame_count >= 120 && !self.shot_requested {
            self.shot_requested = true;
            let done = self.shot_done.clone();
            ctx.request_screenshot(move |img| {
                let res = crate::files::save_full(&img, &path);
                *done.lock().unwrap() = Some(res);
            });
        }
        if self.shot_requested {
            if let Some(res) = self.shot_done.lock().unwrap().take() {
                if let Err(e) = res {
                    eprintln!("screenshot failed: {e}");
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

pub fn fmt_num(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

/// The layers under a world point, outermost first, with `tol` world units of slack around each.
/// Instances are entered: their own layers are listed too.
pub fn hit_layers(list: &[RNode], p: Pos2, tol: f32) -> Vec<&RNode> {
    fn hits_box(n: &RNode, p: Pos2, tol: f32) -> bool {
        let l = n.xf.inverse().apply(p);
        let s = n.xf.scale_factor().max(1e-6);
        let t = tol / s;
        l.x >= -t && l.y >= -t && l.x <= n.size.x + t && l.y <= n.size.y + t
    }
    fn rec<'a>(n: &'a RNode, p: Pos2, tol: f32, out: &mut Vec<&'a RNode>) -> bool {
        if !n.visible {
            return false;
        }
        let inside = hits_box(n, p, tol);
        if n.clip && !inside {
            return false;
        }
        for c in n.children.iter().rev() {
            let mut sub = Vec::new();
            if rec(c, p, tol, &mut sub) {
                out.push(n);
                out.extend(sub);
                return true;
            }
        }
        if n.kind == Kind::Group {
            return false;
        }
        if inside {
            out.push(n);
            return true;
        }
        false
    }
    for n in list.iter().rev() {
        let mut out = Vec::new();
        if rec(n, p, tol, &mut out) {
            return out;
        }
    }
    vec![]
}

/// Handle positions around a screen quad: (hx, hy) in 0..=2 with their points.
/// The colour a layer's outlines and labels use: instances
/// purple, components magenta, everything else blue.
pub fn ui_color(n: &RNode) -> Color32 {
    if n.is_instance {
        theme::INSTANCE
    } else if n.reusable {
        theme::COMPONENT
    } else {
        SELECTION
    }
}

fn outline(painter: &egui::Painter, q: &[Pos2; 4], width: f32, color: Color32, dashed: bool) {
    let stroke = Stroke::new(width, color);
    if dashed {
        let mut pts = q.to_vec();
        pts.push(q[0]);
        painter.add(egui::Shape::dashed_line(&pts, stroke, 4.0, 2.0));
    } else {
        painter.add(egui::Shape::closed_line(q.to_vec(), stroke));
    }
}

/// The tree node at `path` (indexes from the roots down), to change in place.
fn node_at_mut<'t>(tree: &'t mut [RNode], path: &[usize]) -> Option<&'t mut RNode> {
    let (first, rest) = path.split_first()?;
    let mut n = tree.get_mut(*first)?;
    for &i in rest {
        n = n.children.get_mut(i)?;
    }
    Some(n)
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    (p - (a + ab * t)).length()
}


impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(ui);
    }

    /// Input added to what the window system reports: the web mirror's, and a test hook for
    /// screenshot runs (PLUME_SHOT_WHEEL=ctrl|shift|plain sends one mouse-wheel notch over the
    /// canvas with that key held, then prints the zoom and pan it caused).
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // What a browser on the web mirror did since the last frame joins this window's input.
        #[cfg(not(target_arch = "wasm32"))]
        self.mirror.inject(ctx, raw);
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
        if self.screenshot_path.is_none() {
            return;
        }
        // PLUME_SHOT_HOVER=x,y rests the pointer there from frame 20 (for the fields' names).
        if self.frame_count == 20 {
            if let Some((x, y)) = std::env::var("PLUME_SHOT_HOVER").ok().and_then(|v| v.split_once(',').and_then(|(x, y)| Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?)))) {
                raw.events.push(egui::Event::PointerMoved(egui::pos2(x, y)));
            }
        }
        if let Some((x, y)) = std::env::var("PLUME_SHOT_CLICK").ok().and_then(|v| v.split_once(',').and_then(|(x, y)| Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?)))) {
            let pos = egui::pos2(x, y);
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            match self.frame_count {
                58 => raw.events.push(egui::Event::PointerMoved(pos)),
                60 => raw.events.push(button(true)),
                61 => raw.events.push(button(false)),
                _ => {}
            }
        }
        // PLUME_SHOT_DRAG=x1,y1,x2,y2 (world coordinates): press at the first point from frame 60,
        // move to the second over ten frames and keep the button down, so the picture shows the
        // move in progress (snap guides).
        if let Some(v) = std::env::var("PLUME_SHOT_DRAG").ok().map(|v| v.split(',').filter_map(|x| x.trim().parse::<f32>().ok()).collect::<Vec<f32>>()).filter(|v| v.len() == 4) {
            let (a, b) = (self.to_screen(egui::pos2(v[0], v[1])), self.to_screen(egui::pos2(v[2], v[3])));
            let f = self.frame_count;
            if f == 60 {
                raw.events.push(egui::Event::PointerMoved(a));
            } else if f == 61 {
                raw.events.push(egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
            } else if (62..=72).contains(&f) {
                let t = (f - 62) as f32 / 10.0;
                raw.events.push(egui::Event::PointerMoved(a + (b - a) * t));
            } else if f == 74 && std::env::var_os("PLUME_SHOT_DROP").is_some() {
                // PLUME_SHOT_DROP: let go at the end, to see where the layer lands.
                raw.events.push(egui::Event::PointerButton { pos: b, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
            }
        }
        let Ok(which) = std::env::var("PLUME_SHOT_WHEEL") else { return };
        // `-late`: the key is only on the wheel event, not announced before it.
        // `-sideways`: the system already turned the notch sideways.
        let modifiers = match which.split('-').next().unwrap_or("") {
            "ctrl" => egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
            "shift" => egui::Modifiers::SHIFT,
            _ => egui::Modifiers::NONE,
        };
        let delta = if which.ends_with("-sideways") { egui::vec2(-1.0, 0.0) } else { egui::vec2(0.0, -1.0) };
        let at = self.canvas_rect.center();
        match self.frame_count {
            20 => {
                eprintln!("before: zoom {:.3} offset {:?}", self.zoom, self.offset);
                raw.events.push(egui::Event::PointerMoved(at));
            }
            21 => {
                if !which.ends_with("-late") {
                    raw.events.push(egui::Event::ModifiersChanged(modifiers));
                }
                raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers });
            }
            25 => eprintln!("after {which}: zoom {:.3} offset {:?}", self.zoom, self.offset),
            _ => {}
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_exit(&mut self) {
        self.mirror.stop();
        // Take this window's socket away so the next Plume can listen there.
        if let Some(b) = &self.ai.bridge {
            crate::mcp::stop_bridge(b);
        }
    }
}

#[cfg(test)]
mod canvas_frame_tests {
    use super::*;
    use crate::ai::ChatItem;

    const DOC: &str = r##"{"version": "2.22", "children": [
      {"type": "frame", "id": "a", "name": "Near", "x": 0, "y": 0, "width": 400, "height": 300, "fill": "#FFFFFF"},
      {"type": "frame", "id": "b", "name": "Far", "x": 4000, "y": 2500, "width": 800, "height": 500, "fill": "#FF0000"}
    ]}"##;

    fn run(app: &mut App, ctx: &egui::Context, t: f64) {
        run_with(app, ctx, t, vec![]);
    }

    fn run_with(app: &mut App, ctx: &egui::Context, t: f64, events: Vec<egui::Event>) {
        let raw = egui::RawInput { time: Some(t), events, screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))), ..Default::default() };
        let mut frame = eframe::Frame::_new_kittest();
        ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, &mut frame)).textures_delta.clear();
    }

    /// Three phone screens in a row (the middle one red), and one far below.
    const PHONES: &str = r##"{"version": "2.22", "children": [
      {"type": "frame", "id": "p1", "x": 0, "y": 0, "width": 400, "height": 900, "fill": "#00FF00", "layout": "none", "children": [
        {"type": "rectangle", "id": "k1", "x": 0, "y": 0, "width": 20, "height": 20, "fill": "#0000FF"},
        {"type": "rectangle", "id": "k2", "x": 300, "y": 850, "width": 20, "height": 20, "fill": "#0000FF"}]},
      {"type": "frame", "id": "p2", "x": 500, "y": 0, "width": 400, "height": 900, "fill": "#FF0000"},
      {"type": "frame", "id": "p3", "x": 1000, "y": 0, "width": 400, "height": 900, "fill": "#00FF00"},
      {"type": "frame", "id": "p4", "x": 0, "y": 5000, "width": 400, "height": 900, "fill": "#00FF00"}
    ]}"##;

    #[test]
    fn far_apart_layers_get_pictures_of_their_own() {
        let app = App::for_test(Document::from_str(PHONES).unwrap());
        let shots = |ids: &[&str]| app.pictures(&ids.iter().map(|i| i.to_string()).collect::<Vec<_>>()).into_iter().map(|p| p.ids.join("+")).collect::<Vec<_>>();
        assert_eq!(shots(&["p1", "p2"]), ["p1+p2"], "side by side they read well together");
        assert_eq!(shots(&["p1", "p4", "p2"]), ["p1+p2", "p4"]);
        assert_eq!(shots(&["k1", "k2"]), ["k1+k2"], "layers of one screen stay together, however far apart");
        let whole = app.pictures(&[]);
        assert!(whole.len() == 1 && whole[0].roots.is_empty() && whole[0].rect.height() == 5900.0, "{whole:?}");
        let many: Vec<serde_json::Value> = (0..9).map(|i| serde_json::json!({"type": "frame", "id": format!("f{i}"), "x": 0, "y": i * 3000, "width": 400, "height": 900})).collect();
        let app = App::for_test(Document::from_str(&serde_json::json!({"version": "2.22", "children": many}).to_string()).unwrap());
        let ids: Vec<String> = (0..9).map(|i| format!("f{i}")).collect();
        assert_eq!(app.pictures(&ids[..8]).len(), 8);
        let all = app.pictures(&ids);
        assert!(all.len() == 1 && all[0].overview && all[0].roots.len() == 9);
    }

    #[test]
    fn an_agents_picture_leaves_the_neighbours_out() {
        let mut app = App::for_test(Document::from_str(PHONES).unwrap());
        let ctx = app.egui_ctx.clone().unwrap();
        // Whether the red screen and a green one are drawn in the next frame.
        let drawn = |app: &mut App, t: f64| {
            let raw = egui::RawInput { time: Some(t), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))), ..Default::default() };
            let mut frame = eframe::Frame::_new_kittest();
            let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, &mut frame));
            out.textures_delta.clear();
            let text = format!("{:?}", out.shapes);
            let has = |c: Color32| text.contains(&format!("{c:?}"));
            (has(Color32::from_rgb(255, 0, 0)), has(Color32::from_rgb(0, 255, 0)))
        };
        for i in 0..5 {
            drawn(&mut app, 1.0 + i as f64 * 0.016);
        }
        app.zoom_to_fit();
        assert_eq!(drawn(&mut app, 1.1), (true, true), "all on the canvas to begin with");
        let (tx, _rx) = std::sync::mpsc::channel();
        app.view_queue.push_back(ViewJob { ids: vec!["p1".into(), "p3".into()], jpeg: false, route: app.ai.route, reply: tx });
        for i in 0..4 {
            drawn(&mut app, 1.2 + i as f64 * 0.016);
        }
        let shot = app.pending_shot.as_ref().expect("the picture is being taken");
        assert_eq!((shot.stage, shot.reply.as_ref().unwrap().rest.len()), (3, 0));
        assert_eq!(drawn(&mut app, 1.3), (false, true), "the red screen between them isn't in the picture");
        app.pending_shot = None;
        drawn(&mut app, 1.4);
        assert_eq!(drawn(&mut app, 1.5), (true, true), "and is back after it");
    }

    #[test]
    fn a_chat_chip_flies_the_view_to_its_layer() {
        let mut app = App::for_test(Document::from_str(DOC).unwrap());
        let ctx = app.egui_ctx.clone().unwrap();
        let mut t = 1.0;
        for _ in 0..5 {
            run(&mut app, &ctx, t);
            t += 0.016;
        }
        app.go_to_node("b", t);
        for _ in 0..60 {
            run(&mut app, &ctx, t);
            t += 0.016;
        }
        let r = app.rnode("b").map(|n| n.xf.bounds_of(n.size.x, n.size.y)).unwrap();
        let on_screen = Rect::from_min_max(app.to_screen(r.min), app.to_screen(r.max));
        assert!(app.canvas_rect.contains_rect(on_screen), "{on_screen:?} not inside {:?} (zoom {})", app.canvas_rect, app.zoom);
        assert!(on_screen.width() > app.canvas_rect.width() * 0.5, "framed, not just visible: {on_screen:?}");
        assert_eq!(app.selection, vec!["b".to_string()]);
    }

    #[test]
    fn clicking_the_chip_under_a_sent_message_frames_its_layer() {
        let mut app = App::for_test(Document::from_str(DOC).unwrap());
        let ctx = app.egui_ctx.clone().unwrap();
        app.ai.open = true;
        app.ai.push(None, ChatItem::User("Make it blue".into()));
        app.ai.push(None, ChatItem::Nodes(vec![("b".into(), "Far".into())]));
        let mut t = 1.0;
        for _ in 0..5 {
            run(&mut app, &ctx, t);
            t += 0.016;
        }
        let chip: Rect = ctx.data(|d| d.get_temp(egui::Id::unique("test-chip"))).expect("the chip is drawn");
        let p = chip.center();
        let m = egui::Modifiers::NONE;
        for ev in [
            vec![egui::Event::PointerMoved(p)],
            vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: true, modifiers: m }],
            vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed: false, modifiers: m }],
        ] {
            run_with(&mut app, &ctx, t, ev);
            t += 0.016;
        }
        for _ in 0..60 {
            run(&mut app, &ctx, t);
            t += 0.016;
        }
        assert_eq!(app.selection, vec!["b".to_string()], "the click reached the chip");
        let r = app.rnode("b").map(|n| n.xf.bounds_of(n.size.x, n.size.y)).unwrap();
        let on_screen = Rect::from_min_max(app.to_screen(r.min), app.to_screen(r.max));
        assert!(app.canvas_rect.contains_rect(on_screen), "{on_screen:?} not inside {:?} (zoom {})", app.canvas_rect, app.zoom);
        assert!(on_screen.width() > app.canvas_rect.width() * 0.5, "framed, not just visible: {on_screen:?}");
    }

    #[test]
    fn deleted_letters_leave_the_canvas_while_typing() {
        let doc = r##"{"version": "2.22", "children": [
          {"type": "text", "id": "t", "name": "Title", "x": 100, "y": 100, "content": "Hello world", "fontSize": 32, "fill": "#000000"}
        ]}"##;
        let mut app = App::for_test(Document::from_str(doc).unwrap());
        let ctx = app.egui_ctx.clone().unwrap();
        app.selection = vec!["t".into()];
        app.editing_text = Some(("t".into(), "Hello wor".into(), false));
        // Only what is drawn on the canvas (the properties panel's Content field shows the words too).
        let texts = |out: &egui::FullOutput, canvas: Rect| -> Vec<String> {
            let mut v = Vec::new();
            fn walk(s: &egui::Shape, v: &mut Vec<String>) {
                match s {
                    egui::Shape::Text(t) => v.push(t.galley.text().to_string()),
                    egui::Shape::Vec(list) => list.iter().for_each(|s| walk(s, v)),
                    _ => {}
                }
            }
            out.shapes.iter().filter(|c| canvas.contains_rect(c.clip_rect)).for_each(|c| walk(&c.shape, &mut v));
            v
        };
        let mut seen = Vec::new();
        for i in 0..4 {
            let raw = egui::RawInput { time: Some(1.0 + i as f64 * 0.016), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))), ..Default::default() };
            let mut frame = eframe::Frame::_new_kittest();
            let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            seen = texts(&out, app.canvas_rect);
            out.textures_delta.clear();
        }
        assert!(seen.iter().any(|t| t == "Hello wor"), "the editor shows what is typed: {seen:?}");
        assert!(!seen.iter().any(|t| t.contains("Hello world")), "the old words are not drawn under it: {seen:?}");
        // The layer keeps its words until the edit is committed.
        assert_eq!(app.rnode("t").and_then(|n| n.text.as_ref()).map(|t| t.content.as_str()), Some("Hello world"));
    }

    #[test]
    fn going_to_a_tiny_layer_stops_at_200_percent() {
        let doc = r##"{"version": "2.22", "children": [
          {"type": "frame", "id": "a", "name": "Big", "x": 0, "y": 0, "width": 2000, "height": 1500, "fill": "#FFFFFF"},
          {"type": "frame", "id": "dot", "name": "Dot", "x": 900, "y": 700, "width": 4, "height": 4, "fill": "#FF0000"}
        ]}"##;
        let mut app = App::for_test(Document::from_str(doc).unwrap());
        let ctx = app.egui_ctx.clone().unwrap();
        let mut t = 1.0;
        for _ in 0..5 {
            run(&mut app, &ctx, t);
            t += 0.016;
        }
        app.go_to_node("dot", t);
        for _ in 0..60 {
            run(&mut app, &ctx, t);
            t += 0.016;
        }
        assert!((app.zoom - GO_TO_MAX_ZOOM).abs() < 1e-4, "zoom {}", app.zoom);
        let c = app.to_screen(pos2(902.0, 702.0));
        let inset = if app.show_ui && !app.hide_overlays { 52.0 } else { 0.0 };
        let want = app.canvas_rect.center() + vec2(inset / 2.0, 0.0);
        assert!((c - want).length() < 1.0, "centred: {c:?} vs {want:?}");
    }

    #[test]
    fn right_clicking_a_layer_row_opens_the_menu_for_it() {
        let mut app = App::for_test(Document::from_str(DOC).unwrap());
        let ctx = app.egui_ctx.clone().unwrap();
        app.show_layers = true;
        let mut t = 1.0;
        for _ in 0..5 {
            run(&mut app, &ctx, t);
            t += 0.016;
        }
        let row = ctx.read_response(egui::Id::unique(("layer-row", "b"))).expect("the row is drawn").rect;
        let p = row.center();
        let m = egui::Modifiers::NONE;
        for ev in [
            vec![egui::Event::PointerMoved(p)],
            vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Secondary, pressed: true, modifiers: m }],
            vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Secondary, pressed: false, modifiers: m }],
            vec![],
        ] {
            run_with(&mut app, &ctx, t, ev);
            t += 0.016;
        }
        assert_eq!(app.selection, vec!["b".to_string()]);
        assert!(egui::Popup::is_any_open(&ctx), "the menu opened");
    }

    #[test]
    fn delete_and_cut_from_the_right_click_menu_remove_the_layer() {
        for label in ["Delete", "Cut"] {
            let mut app = App::for_test(Document::from_str(DOC).unwrap());
            let ctx = app.egui_ctx.clone().unwrap();
            app.show_layers = true;
            let mut t = 1.0;
            for _ in 0..5 {
                run(&mut app, &ctx, t);
                t += 0.016;
            }
            let row = ctx.read_response(egui::Id::unique(("layer-row", "b"))).expect("the row is drawn").rect;
            let m = egui::Modifiers::NONE;
            let press = |p: Pos2, button, pressed| egui::Event::PointerButton { pos: p, button, pressed, modifiers: m };
            for ev in [
                vec![egui::Event::PointerMoved(row.center())],
                vec![press(row.center(), egui::PointerButton::Secondary, true)],
                vec![press(row.center(), egui::PointerButton::Secondary, false)],
            ] {
                run_with(&mut app, &ctx, t, ev);
                t += 0.016;
            }
            // Find where the menu draws the item's label.
            let raw = egui::RawInput { time: Some(t), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1440.0, 900.0))), ..Default::default() };
            let mut frame = eframe::Frame::_new_kittest();
            let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            out.textures_delta.clear();
            t += 0.016;
            fn find(s: &egui::Shape, label: &str) -> Option<Pos2> {
                match s {
                    egui::Shape::Text(x) if x.galley.text() == label => Some(x.pos + x.galley.rect.center().to_vec2()),
                    egui::Shape::Vec(list) => list.iter().find_map(|s| find(s, label)),
                    _ => None,
                }
            }
            let p = out.shapes.iter().find_map(|c| find(&c.shape, label)).expect("the menu shows the item");
            for ev in [
                vec![egui::Event::PointerMoved(p)],
                vec![press(p, egui::PointerButton::Primary, true)],
                vec![press(p, egui::PointerButton::Primary, false)],
                vec![],
            ] {
                run_with(&mut app, &ctx, t, ev);
                t += 0.016;
            }
            assert!(app.doc.find_path("b").is_none(), "{label} removed the layer");
            assert!(app.selection.is_empty());
        }
    }
}
