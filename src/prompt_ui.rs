//! Widgets for the chat's prompt box, drawn after the look of shadcn/ui's AI prompt input
//! (a rounded card with a focus ring, a borderless text area, and a toolbar of 32 px ghost
//! buttons with a primary submit button) and its badges. Icons are drawn as strokes on a 24-unit
//! grid like the lucide set shadcn uses.

use crate::theme::Palette;
use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Painter, Pos2, Rect, Response, Sense, Shape, Stroke};

/// The shadcn tokens the prompt box uses, for the current theme.
#[derive(Clone, Copy)]
pub struct Tone {
    pub dark: bool,
    /// `--background` of the card.
    pub card: Color32,
    pub border: Color32,
    /// `--ring`, around the card while typing.
    pub ring: Color32,
    pub fg: Color32,
    pub muted_fg: Color32,
    /// `--accent`: ghost buttons on hover.
    pub hover: Color32,
    /// Ghost buttons while pressed or open.
    pub pressed: Color32,
    /// `--secondary`: badges.
    pub badge: Color32,
    pub primary: Color32,
    pub primary_fg: Color32,
}

pub fn tone(p: &Palette) -> Tone {
    if p.dark {
        Tone {
            dark: true,
            card: Color32::from_rgb(0x1c, 0x1c, 0x20),
            border: Color32::from_rgb(0x3a, 0x3a, 0x41),
            ring: Color32::from_rgb(0x71, 0x71, 0x7a),
            fg: Color32::from_rgb(0xfa, 0xfa, 0xfa),
            muted_fg: Color32::from_rgb(0xa1, 0xa1, 0xaa),
            hover: Color32::from_rgb(0x2e, 0x2e, 0x34),
            pressed: Color32::from_rgb(0x3a, 0x3a, 0x41),
            badge: Color32::from_rgb(0x2e, 0x2e, 0x34),
            primary: Color32::from_rgb(0xfa, 0xfa, 0xfa),
            primary_fg: Color32::from_rgb(0x18, 0x18, 0x1b),
        }
    } else {
        Tone {
            dark: false,
            card: Color32::WHITE,
            border: Color32::from_rgb(0xe4, 0xe4, 0xe7),
            ring: Color32::from_rgb(0xa1, 0xa1, 0xaa),
            fg: Color32::from_rgb(0x09, 0x09, 0x0b),
            muted_fg: Color32::from_rgb(0x71, 0x71, 0x7a),
            hover: Color32::from_rgb(0xf4, 0xf4, 0xf5),
            pressed: Color32::from_rgb(0xe4, 0xe4, 0xe7),
            badge: Color32::from_rgb(0xf4, 0xf4, 0xf5),
            primary: Color32::from_rgb(0x18, 0x18, 0x1b),
            primary_fg: Color32::from_rgb(0xfa, 0xfa, 0xfa),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Icon {
    Plus,
    Slash,
    ArrowUp,
    Square,
    Zap,
    Grid,
    ChevronDown,
    X,
    File,
    Target,
    Sparkle,
    Check,
    Search,
    Copy,
}

/// Draw a lucide-style icon into `r` (its 24-unit grid scaled to the rect).
pub fn icon(p: &Painter, kind: Icon, r: Rect, color: Color32) {
    let s = r.width() / 24.0;
    let at = |x: f32, y: f32| -> Pos2 { r.min + vec2(x * s, y * s) };
    let st = Stroke::new((2.0 * s).max(1.3), color);
    let line = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), st));
    };
    match kind {
        Icon::Plus => {
            line(&[(5.0, 12.0), (19.0, 12.0)]);
            line(&[(12.0, 5.0), (12.0, 19.0)]);
        }
        Icon::Slash => line(&[(16.0, 4.0), (8.0, 20.0)]),
        Icon::ArrowUp => {
            line(&[(12.0, 19.0), (12.0, 5.0)]);
            line(&[(5.0, 12.0), (12.0, 5.0), (19.0, 12.0)]);
        }
        Icon::Square => {
            p.rect_filled(Rect::from_min_max(at(6.0, 6.0), at(18.0, 18.0)), 2.0 * s, color);
        }
        Icon::Zap => {
            let pts: Vec<Pos2> = [(13.0, 2.0), (4.0, 14.0), (12.0, 14.0), (11.0, 22.0), (20.0, 10.0), (12.0, 10.0), (13.0, 2.0)].iter().map(|&(x, y)| at(x, y)).collect();
            p.add(Shape::line(pts, st));
        }
        Icon::Grid => {
            for (x, y) in [(3.0, 3.0), (14.0, 3.0), (3.0, 14.0), (14.0, 14.0)] {
                p.rect_stroke(Rect::from_min_max(at(x, y), at(x + 7.0, y + 7.0)), 1.5 * s, st, egui::StrokeKind::Middle);
            }
        }
        Icon::ChevronDown => line(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]),
        Icon::X => {
            line(&[(18.0, 6.0), (6.0, 18.0)]);
            line(&[(6.0, 6.0), (18.0, 18.0)]);
        }
        Icon::File => {
            line(&[(14.0, 2.0), (6.0, 2.0), (4.0, 4.0), (4.0, 20.0), (6.0, 22.0), (18.0, 22.0), (20.0, 20.0), (20.0, 8.0), (14.0, 2.0)]);
            line(&[(14.0, 2.0), (14.0, 8.0), (20.0, 8.0)]);
        }
        Icon::Target => {
            p.circle_stroke(at(12.0, 12.0), 9.0 * s, st);
            p.circle_filled(at(12.0, 12.0), 2.5 * s, color);
        }
        Icon::Check => line(&[(20.0, 6.0), (9.0, 17.0), (4.0, 12.0)]),
        Icon::Search => {
            p.circle_stroke(at(11.0, 11.0), 7.0 * s, st);
            line(&[(21.0, 21.0), (16.0, 16.0)]);
        }
        Icon::Copy => {
            // lucide "copy": a sheet with another peeking out behind its top-left corner.
            p.rect_stroke(Rect::from_min_max(at(8.0, 8.0), at(22.0, 22.0)), 2.0 * s, st, egui::StrokeKind::Middle);
            line(&[(4.0, 16.0), (2.6, 15.4), (2.0, 14.0), (2.0, 4.0), (2.6, 2.6), (4.0, 2.0), (14.0, 2.0), (15.4, 2.6), (16.0, 4.0)]);
        }
        Icon::Sparkle => {
            let pts: Vec<Pos2> = [(12.0, 3.0), (14.0, 10.0), (21.0, 12.0), (14.0, 14.0), (12.0, 21.0), (10.0, 14.0), (3.0, 12.0), (10.0, 10.0), (12.0, 3.0)].iter().map(|&(x, y)| at(x, y)).collect();
            p.add(Shape::line(pts, st));
        }
    }
}

pub fn hand(r: Response) -> Response {
    if r.hovered() {
        r.ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
    r
}

/// Background of a ghost button in its current state.
fn ghost_bg(t: &Tone, r: &Response, active: bool) -> Option<Color32> {
    if r.is_pointer_button_down_on() || active {
        Some(t.pressed)
    } else if r.hovered() {
        Some(t.hover)
    } else {
        None
    }
}

/// A 32 × 32 ghost icon button (shadcn `variant="ghost" size="icon"`).
pub fn icon_button(ui: &mut egui::Ui, t: &Tone, kind: Icon, active: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let p = ui.painter();
    if let Some(bg) = ghost_bg(t, &r, active) {
        p.rect_filled(rect, 8.0, bg);
    }
    let c = if r.hovered() || active { t.fg } else { t.muted_fg };
    icon(p, kind, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), c);
    hand(r)
}

/// A 32 px tall ghost button with an optional leading icon, a label and an optional chevron
/// (shadcn `variant="ghost" size="sm"`, as used for the model select).
/// A label too long for `max_w` ends in "…". An empty label leaves only the icon (8 px padding).
pub fn text_button(ui: &mut egui::Ui, t: &Tone, lead: Option<Icon>, label: &str, accent: Option<Color32>, chevron: bool, active: bool, max_w: f32) -> Response {
    let font = egui::FontId::proportional(13.0);
    let pad = if label.is_empty() { 8.0 } else { 10.0 };
    let lead_w = match (lead.is_some(), label.is_empty()) {
        (false, _) => 0.0,
        (true, true) => 16.0,
        (true, false) => 16.0 + 6.0,
    };
    let chev_w = if chevron { 4.0 + 14.0 } else { 0.0 };
    let room = (max_w - pad * 2.0 - lead_w - chev_w).max(24.0);
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_string(), font, Color32::PLACEHOLDER);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = ui.painter().layout_job(job);
    let w = pad * 2.0 + lead_w + galley.size().x + chev_w;
    let (rect, r) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    let p = ui.painter();
    if let Some(bg) = ghost_bg(t, &r, active) {
        p.rect_filled(rect, 8.0, bg);
    }
    let hot = r.hovered() || active;
    let text_c = if hot { t.fg } else { t.muted_fg };
    let mut x = rect.left() + pad;
    if let Some(k) = lead {
        icon(p, k, Rect::from_min_size(pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0)), accent.unwrap_or(text_c));
        x += lead_w;
    }
    p.galley_with_override_text_color(pos2(x, rect.center().y - galley.size().y / 2.0), galley.clone(), text_c);
    x += galley.size().x + 4.0;
    if chevron {
        icon(p, Icon::ChevronDown, Rect::from_min_size(pos2(x, rect.center().y - 7.0), vec2(14.0, 14.0)), t.muted_fg);
    }
    hand(r)
}

/// The submit button: 32 × 32 primary (shadcn `size="icon"`); half-transparent when disabled.
pub fn submit_button(ui: &mut egui::Ui, t: &Tone, kind: Icon, enabled: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, r) = ui.allocate_exact_size(vec2(32.0, 32.0), sense);
    let p = ui.painter();
    let mut bg = t.primary;
    if !enabled {
        bg = bg.gamma_multiply(0.5);
    } else if r.is_pointer_button_down_on() {
        bg = bg.gamma_multiply(0.8);
    } else if r.hovered() {
        bg = bg.gamma_multiply(0.9);
    }
    p.rect_filled(rect, 8.0, bg);
    icon(p, kind, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), t.primary_fg);
    if enabled { hand(r) } else { r }
}

/// A badge for an attachment, a skill or the selection, with a remove button when `removable`
/// (shadcn `Badge variant="secondary"` with an icon). Returns true when removed.
pub fn badge(ui: &mut egui::Ui, t: &Tone, lead: Icon, label: &str, accent: Color32, removable: bool) -> (Response, bool) {
    let font = egui::FontId::proportional(12.0);
    let mut shown: String = label.chars().take(28).collect();
    if label.chars().count() > 28 {
        shown.push('…');
    }
    let galley = ui.painter().layout_no_wrap(shown, font, t.fg);
    let w = 8.0 + 14.0 + 6.0 + galley.size().x + if removable { 4.0 + 16.0 + 4.0 } else { 8.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 6.0, t.badge);
    p.rect_stroke(rect, 6.0, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    icon(p, lead, Rect::from_min_size(pos2(rect.left() + 8.0, rect.center().y - 7.0), vec2(14.0, 14.0)), accent);
    p.galley(pos2(rect.left() + 28.0, rect.center().y - galley.size().y / 2.0), galley, t.fg);
    let mut removed = false;
    if removable {
        let xr = Rect::from_min_size(pos2(rect.right() - 20.0, rect.center().y - 8.0), vec2(16.0, 16.0));
        let xresp = hand(ui.interact(xr, r.id.with("x"), Sense::click()));
        if xresp.hovered() {
            ui.painter().rect_filled(xr, 4.0, t.pressed);
        }
        icon(ui.painter(), Icon::X, xr.shrink(3.0), if xresp.hovered() { t.fg } else { t.muted_fg });
        removed = xresp.on_hover_text("Remove").clicked();
    }
    (r, removed)
}

/// Fade the left and/or right edge of `r` into `bg`, where a sideways scroll hides more.
pub fn scroll_fade(p: &Painter, r: Rect, bg: Color32, left: bool, right: bool) {
    let w = 28.0f32.min(r.width() / 3.0);
    let clear = Color32::from_rgba_premultiplied(0, 0, 0, 0);
    let band = |x0: f32, x1: f32, c0: Color32, c1: Color32| {
        let mut m = egui::Mesh::default();
        m.colored_vertex(pos2(x0, r.top()), c0);
        m.colored_vertex(pos2(x1, r.top()), c1);
        m.colored_vertex(pos2(x1, r.bottom()), c1);
        m.colored_vertex(pos2(x0, r.bottom()), c0);
        m.add_triangle(0, 1, 2);
        m.add_triangle(0, 2, 3);
        p.add(Shape::mesh(m));
    };
    if left {
        band(r.left(), r.left() + w, bg, clear);
    }
    if right {
        band(r.right() - w, r.right(), clear, bg);
    }
}

/// shadcn's look for ordinary egui widgets inside `ui` (buttons, combo boxes, checkboxes, sliders,
/// drag values): 6 px corners, outline buttons on the card colour, accent on hover, 28 px rows.
pub fn style_panel(ui: &mut egui::Ui, t: &Tone) {
    let st = ui.style_mut();
    st.spacing.button_padding = vec2(9.0, 4.0);
    st.spacing.interact_size.y = 28.0;
    st.spacing.item_spacing = vec2(6.0, 6.0);
    st.spacing.combo_height = 320.0;
    let v = &mut st.visuals;
    v.selection.bg_fill = t.badge;
    v.selection.stroke = Stroke::new(1.0, t.fg);
    let r = egui::CornerRadius::same(6);
    let w = &mut v.widgets;
    w.inactive.weak_bg_fill = t.card;
    // bg_fill draws slider rails and checkbox boxes: a visible grey.
    w.inactive.bg_fill = t.pressed;
    w.inactive.bg_stroke = Stroke::new(1.0, t.border);
    w.inactive.fg_stroke = Stroke::new(1.0, t.fg);
    w.inactive.corner_radius = r;
    w.hovered.weak_bg_fill = t.hover;
    w.hovered.bg_fill = t.hover;
    w.hovered.bg_stroke = Stroke::new(1.0, t.border);
    w.hovered.fg_stroke = Stroke::new(1.0, t.fg);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;
    w.active.weak_bg_fill = t.pressed;
    w.active.bg_fill = t.pressed;
    w.active.bg_stroke = Stroke::new(1.0, t.ring);
    w.active.fg_stroke = Stroke::new(1.0, t.fg);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;
    w.open.weak_bg_fill = t.pressed;
    w.open.bg_fill = t.card;
    w.open.bg_stroke = Stroke::new(1.0, t.ring);
    w.open.corner_radius = r;
    w.noninteractive.bg_stroke = Stroke::new(1.0, t.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, t.fg);
    w.noninteractive.corner_radius = r;
    v.extreme_bg_color = t.card;
    v.text_edit_bg_color = Some(t.card);
    v.slider_trailing_fill = true;
}

/// The frame of a popover or menu (shadcn Popover / DropdownMenu): card colour, 1 px border,
/// 10 px corners, a soft shadow.
pub fn menu_frame(t: &Tone) -> egui::Frame {
    egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(5))
        .shadow(egui::Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(if t.dark { 110 } else { 30 }) })
}

/// A small muted group heading inside a menu.
pub fn menu_heading(ui: &mut egui::Ui, t: &Tone, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        ui.label(egui::RichText::new(text).size(11.5).color(t.muted_fg));
    });
    ui.add_space(1.0);
}

/// A thin line between menu groups.
pub fn menu_separator(ui: &mut egui::Ui, t: &Tone) {
    ui.add_space(3.0);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, t.border));
    ui.add_space(4.0);
}

/// One menu row (shadcn CommandItem / DropdownMenuItem): full width, 30 px (40 with a second
/// line), accent background on hover, an optional leading icon, a check on the right when
/// `selected`, and `hint` (a shortcut or a short note) muted on the right otherwise.
pub fn menu_item(ui: &mut egui::Ui, t: &Tone, lead: Option<Icon>, label: &str, sub: Option<&str>, hint: Option<&str>, selected: bool, enabled: bool) -> Response {
    let h = if sub.is_some() { 40.0 } else { 30.0 };
    let w = ui.available_width().max(160.0);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, r) = ui.allocate_exact_size(vec2(w, h), sense);
    let p = ui.painter();
    if enabled && (r.hovered() || r.has_focus()) {
        p.rect_filled(rect, 6.0, t.hover);
    }
    let fg = if enabled { t.fg } else { t.muted_fg.gamma_multiply(0.7) };
    let mut x = rect.left() + 8.0;
    if let Some(k) = lead {
        icon(p, k, Rect::from_min_size(pos2(x, rect.center().y - 7.5), vec2(15.0, 15.0)), if enabled { t.muted_fg } else { fg });
        x += 15.0 + 8.0;
    }
    let right_room = if selected || hint.is_some() { 70.0 } else { 8.0 };
    let room = (rect.right() - right_room - x).max(30.0);
    let mut job = egui::text::LayoutJob::simple_singleline(label.to_string(), egui::FontId::proportional(13.0), fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let g = p.layout_job(job);
    match sub {
        Some(s) => {
            p.galley(pos2(x, rect.top() + 5.0), g, fg);
            let mut job = egui::text::LayoutJob::simple_singleline(s.to_string(), egui::FontId::proportional(11.5), t.muted_fg);
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            let g2 = p.layout_job(job);
            p.galley(pos2(x, rect.top() + 22.0), g2, t.muted_fg);
        }
        None => {
            p.galley(pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
        }
    }
    if selected {
        icon(p, Icon::Check, Rect::from_min_size(pos2(rect.right() - 24.0, rect.center().y - 7.5), vec2(15.0, 15.0)), t.fg);
    } else if let Some(hint) = hint {
        p.text(pos2(rect.right() - 8.0, rect.center().y), egui::Align2::RIGHT_CENTER, hint, egui::FontId::proportional(11.5), t.muted_fg);
    }
    if enabled { hand(r) } else { r }
}

/// Two or more choices side by side in a muted track, the chosen one raised (shadcn Tabs /
/// ToggleGroup). Returns true when the choice changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, t: &Tone, value: &mut T, options: &[(T, &str)], fill_width: bool) -> bool {
    let mut changed = false;
    let track = egui::Frame::new().fill(t.badge).corner_radius(9).inner_margin(egui::Margin::same(3));
    track.show(ui, |ui| {
        if fill_width {
            ui.set_width(ui.available_width());
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let font = egui::FontId::proportional(12.5);
            let n = options.len().max(1) as f32;
            let each = if fill_width { (ui.available_width() - 2.0 * (n - 1.0)) / n } else { 0.0 };
            for (v, label) in options {
                let on = *value == *v;
                let galley = ui.painter().layout_no_wrap(label.to_string(), font.clone(), Color32::PLACEHOLDER);
                let w = if fill_width { each } else { galley.size().x + 22.0 };
                let (rect, r) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
                let p = ui.painter();
                if on {
                    p.rect_filled(rect, 7.0, t.card);
                    p.rect_stroke(rect, 7.0, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
                } else if r.hovered() {
                    p.rect_filled(rect, 7.0, t.hover.gamma_multiply(0.6));
                }
                let c = if on || r.hovered() { t.fg } else { t.muted_fg };
                p.galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, c);
                let r = hand(r);
                if r.clicked() && !on {
                    *value = *v;
                    changed = true;
                }
            }
        });
    });
    changed
}
