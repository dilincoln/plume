//! The font picker in the sidebar's Typography section and the Custom Fonts window.
//!
//! The picker lists every family `fonts` knows (the document's, the computer's and Google's)
//! with a search box, an All Fonts / Custom Fonts switch and an "Add font files" button.
//! The Custom Fonts window edits the document's `fonts` list: one row per font file, typed as a
//! path (or web address) or imported, in which case the file is copied beside the design file.

use crate::app::{App, DialogKind, FileDialog};
use crate::fonts::{self, FaceInfo, Source};
use crate::prompt_ui::{self as pu, Icon};
use crate::sidebar::{ico, look, medium, wbtn, ROW, TXT};
use eframe::egui::{self, pos2, vec2, Align, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, UiBuilder};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub enum PickOut {
    Family(String),
    AddCustom,
}

const LIST_ROW: f32 = 28.0;

/// The family field: the current family and a chevron; a click opens the font list.
/// `shown` is what the field says (a variable's name when bound); `current` the family in use.
pub fn picker(ui: &mut egui::Ui, shown: &str, current: &str, color: Option<Color32>, right_room: f32) -> Option<PickOut> {
    let lk = look(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2((ui.available_width() - right_room).max(40.0), ROW), Sense::click());
    let pid = egui::Id::unique("font-picker");
    let open = egui::Popup::is_id_open(ui.ctx(), pid);
    let p = ui.painter();
    p.rect_filled(rect, 4.0, if resp.hovered() || open { lk.control_hover } else { lk.control });
    let fg = color.unwrap_or(lk.t.fg);
    let shown = if shown.is_empty() { "Default" } else { shown };
    let mut job = egui::text::LayoutJob::simple_singleline(shown.to_string(), FontId::proportional(TXT), fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 30.0).max(10.0));
    let g = p.layout_job(job);
    p.galley(pos2(rect.min.x + 8.0, rect.center().y - g.size().y / 2.0 + crate::sidebar::ink_dy(ui.ctx(), &FontId::proportional(TXT))), g, fg);
    ico(p, Rect::from_center_size(pos2(rect.max.x - 11.0, rect.center().y), vec2(14.0, 14.0)), "chevron-down", lk.t.muted_fg);
    // Its name and where the family comes from, after the pointer rests on it like the other
    // fields' names.
    if !open {
        let from = match fonts::source_of(current) {
            Some(Source::Google) => "Google Fonts: downloaded the first time it's used",
            Some(Source::System) => "Installed on this computer",
            Some(Source::Document) => "A font of this document",
            None if current.is_empty() => "The built-in font",
            None => "Not found: drawn with the built-in font",
        };
        crate::sidebar::slow_tip(ui, rect, pid, &format!("Font family\n{from}"));
    }
    font_list(ui, &resp, pid, current, egui::RectAlign::LEFT_START)
}

/// Ask the app to open the Custom Fonts window (from places that can't reach the app).
fn request_custom(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("open-custom-fonts"), true));
}

/// Whether something asked for the Custom Fonts window this frame.
pub fn custom_requested(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique("open-custom-fonts"))).unwrap_or(false)
}

/// The font list as a popup under `resp` (opened and closed by clicks on it): a search box,
/// All Fonts / Custom Fonts, "Add font files", and every family, `current` checked.
pub fn font_list(ui: &mut egui::Ui, resp: &egui::Response, pid: egui::Id, current: &str, align: egui::RectAlign) -> Option<PickOut> {
    let lk = look(ui);
    let open = egui::Popup::is_id_open(ui.ctx(), pid);
    let mut out = None;
    let qid = pid.with("query");
    let tab_id = pid.with("tab");
    let fresh_id = pid.with("fresh");
    if resp.clicked() && !open {
        ui.data_mut(|d| {
            d.insert_temp(qid, String::new());
            d.insert_temp(fresh_id, true);
        });
    }
    egui::Popup::menu(resp)
        .id(pid)
        .frame(pu::menu_frame(&lk.t).inner_margin(egui::Margin::same(0)))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(align)
        .gap(12.0)
        .width(240.0)
        .show(|ui| {
            ui.set_width(240.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let fresh = ui.data_mut(|d| d.remove_temp::<bool>(fresh_id)).unwrap_or(false);
            let mut q: String = ui.data_mut(|d| d.get_temp(qid)).unwrap_or_default();
            let mut custom: bool = ui.data_mut(|d| d.get_temp(tab_id)).unwrap_or(false);
            // Search.
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
                let r = ui.add(egui::TextEdit::singleline(&mut q).hint_text("Search fonts...").frame(egui::Frame::NONE).font(FontId::proportional(12.0)).desired_width(f32::INFINITY));
                if fresh {
                    r.request_focus();
                }
            });
            ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top(), Stroke::new(1.0, lk.t.border));
            // All Fonts | Custom Fonts.
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 4 }).show(ui, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                ui.painter().rect_filled(rect, 4.0, lk.control);
                let inner = rect.shrink(1.0);
                let w = (inner.width() - 1.0) / 2.0;
                for (i, label) in ["All Fonts", "Custom Fonts"].iter().enumerate() {
                    let r = Rect::from_min_size(pos2(inner.min.x + i as f32 * (w + 1.0), inner.min.y), vec2(w, inner.height()));
                    let resp = ui.interact(r, ui.scope_id().with(("font-tab", i)), Sense::click());
                    let on = custom == (i == 1);
                    if on {
                        ui.painter().rect_filled(r, 3.5, lk.seg_on);
                    }
                    let c = if on || resp.hovered() { lk.t.fg } else { lk.t.muted_fg };
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, *label, FontId::proportional(TXT), c);
                    if resp.clicked() {
                        custom = i == 1;
                    }
                }
            });
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 6 }).show(ui, |ui| {
                if wbtn(ui, "Add font files", true).clicked() {
                    request_custom(ui.ctx());
                    out = Some(PickOut::AddCustom);
                    ui.close();
                }
            });
            let ql = q.trim().to_lowercase();
            let list: Vec<fonts::Family> = fonts::families().iter().cloned().filter(|f| !custom || f.source == Source::Document).filter(|f| ql.is_empty() || f.name.to_lowercase().contains(&ql)).collect();
            let cur = current.trim().to_lowercase();
            if list.is_empty() {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    let msg = if custom && ql.is_empty() { "No custom fonts in this document yet." } else { "No fonts match." };
                    ui.label(RichText::new(msg).size(11.5).color(lk.t.muted_fg));
                });
            } else {
                let mut sa = egui::ScrollArea::vertical().id_salt(("font-list", custom)).max_height(320.0).auto_shrink([false, true]);
                if fresh && ql.is_empty() {
                    if let Some(i) = list.iter().position(|f| f.name.to_lowercase() == cur) {
                        sa = sa.vertical_scroll_offset((i as f32 * LIST_ROW - 4.0 * LIST_ROW).max(0.0));
                    }
                }
                sa.show_rows(ui, LIST_ROW, list.len(), |ui, range| {
                    for f in &list[range] {
                        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW), Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(r.shrink2(vec2(4.0, 1.0)), 6.0, lk.t.hover);
                        }
                        let sel = f.name.to_lowercase() == cur;
                        let mut job = egui::text::LayoutJob::simple_singleline(f.name.clone(), FontId::proportional(12.0), lk.t.fg);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 70.0);
                        let g = ui.painter().layout_job(job);
                        ui.painter().galley(pos2(r.min.x + 12.0, r.center().y - g.size().y / 2.0), g, lk.t.fg);
                        if sel {
                            pu::icon(ui.painter(), Icon::Check, Rect::from_center_size(pos2(r.max.x - 20.0, r.center().y), vec2(14.0, 14.0)), lk.t.fg);
                        } else if f.source != Source::Google {
                            let tag = if f.source == Source::System { "System" } else { "Document" };
                            ui.painter().text(pos2(r.max.x - 12.0, r.center().y), egui::Align2::RIGHT_CENTER, tag, FontId::proportional(10.0), lk.t.muted_fg);
                        }
                        if resp.clicked() {
                            out = Some(PickOut::Family(f.name.clone()));
                            ui.close();
                        }
                    }
                });
            }
            ui.data_mut(|d| {
                d.insert_temp(qid, q);
                d.insert_temp(tab_id, custom);
            });
        });
    out
}

/// The weights shown for a family: the ones it has, or the nine standard ones when unknown.
pub fn weights(family: &str) -> Vec<u32> {
    match fonts::weights_for(family) {
        Some(w) if !w.is_empty() => w.into_iter().map(|w| w as u32).collect(),
        _ => vec![100, 200, 300, 400, 500, 600, 700, 800, 900],
    }
}

// ------------------------------------------------------------------ the Custom Fonts window

type Pending = Arc<Mutex<Option<Result<FaceInfo, String>>>>;

pub struct Row {
    pub path: String,
    /// What the path held when it was last read.
    checked: String,
    record: Option<(String, Value)>,
    error: Option<String>,
    pending: Option<Pending>,
}

impl Row {
    fn empty() -> Self {
        Row { path: String::new(), checked: String::new(), record: None, error: None, pending: None }
    }
}

pub struct CustomFonts {
    pub rows: Vec<Row>,
}

pub fn open_custom(app: &mut App) {
    if app.desktop_only() {
        return;
    }
    let mut rows = Vec::new();
    for f in app.doc.json.get("fonts").and_then(|v| v.as_array()).into_iter().flatten() {
        let name = f.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
        for s in f.get("styles").and_then(|s| s.as_array()).into_iter().flatten() {
            let url = s.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
            rows.push(Row { path: url.clone(), checked: url, record: Some((name.clone(), s.clone())), error: None, pending: None });
        }
    }
    if rows.is_empty() {
        rows.push(Row::empty());
    }
    app.custom_fonts = Some(CustomFonts { rows });
}

fn style_json(url: &str, info: &FaceInfo) -> Value {
    let mut s = json!({ "url": url, "weight": info.weight, "italic": info.italic });
    if !info.axes.is_empty() {
        s["axes"] = Value::Array(info.axes.iter().map(|(t, a, b)| json!({ "tag": t, "start": a, "end": b })).collect());
    }
    s
}

/// Read what a typed path or address points at (a web address on a background thread).
fn check_row(row: &mut Row, base: Option<&Path>, ctx: &egui::Context) {
    row.checked = row.path.clone();
    row.record = None;
    row.error = None;
    row.pending = None;
    let typed = row.path.trim().to_string();
    if typed.is_empty() {
        return;
    }
    let target = fonts::resolve_url(&typed, base);
    if target.starts_with("http://") || target.starts_with("https://") {
        let slot: Pending = Arc::new(Mutex::new(None));
        row.pending = Some(slot.clone());
        let c = ctx.clone();
        std::thread::spawn(move || {
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(fonts::inspect_url(&target));
            c.request_repaint();
        });
        return;
    }
    match fonts::inspect_file(Path::new(&target)) {
        Ok(info) => row.record = Some((info.family.clone(), style_json(&typed, &info))),
        Err(e) => row.error = Some(e),
    }
}

/// Copy an imported font beside the design file (a numbered name when another file has the name)
/// and say how the document refers to it; an unsaved document keeps the full path.
fn copy_beside(doc_path: Option<&Path>, src: &Path) -> Result<String, String> {
    let Some(dir) = doc_path.and_then(|p| p.parent()) else { return Ok(src.display().to_string()) };
    let name = src.file_name().ok_or("That isn't a file")?.to_string_lossy().to_string();
    if src.parent() == Some(dir) {
        return Ok(name);
    }
    let bytes = std::fs::read(src).map_err(|e| format!("Could not read {}: {e}", src.display()))?;
    let stem = Path::new(&name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = Path::new(&name).extension().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    for k in 0..100 {
        let candidate = if k == 0 { name.clone() } else { format!("{stem}-{k}.{ext}") };
        let dest: PathBuf = dir.join(&candidate);
        match std::fs::read(&dest) {
            Ok(old) if old == bytes => return Ok(candidate),
            Ok(_) => continue,
            Err(_) => {
                std::fs::write(&dest, &bytes).map_err(|e| format!("Could not copy the font beside the design file: {e}"))?;
                return Ok(candidate);
            }
        }
    }
    Err("Too many fonts with that name beside the design file".into())
}

/// The file picked with "Choose font file" for row `i`.
pub fn imported(app: &mut App, i: usize, path: &Path) {
    let info = match fonts::inspect_file(path) {
        Ok(i) => i,
        Err(e) => {
            if let Some(row) = app.custom_fonts.as_mut().and_then(|c| c.rows.get_mut(i)) {
                row.error = Some(e);
            }
            return;
        }
    };
    let url = copy_beside(app.doc.path.as_deref(), path);
    let Some(row) = app.custom_fonts.as_mut().and_then(|c| c.rows.get_mut(i)) else { return };
    match url {
        Ok(url) => {
            row.path = url.clone();
            row.checked = url.clone();
            row.error = None;
            row.pending = None;
            row.record = Some((info.family.clone(), style_json(&url, &info)));
        }
        Err(e) => row.error = Some(e),
    }
}

/// Write the rows into the document's `fonts`, grouped by family, each file once.
fn save(app: &mut App, ctx: &egui::Context) {
    let Some(cf) = app.custom_fonts.take() else { return };
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    let mut urls = std::collections::HashSet::new();
    for r in cf.rows {
        let Some((name, style)) = r.record else { continue };
        let url = style.get("url").and_then(|u| u.as_str()).unwrap_or("").to_string();
        if !urls.insert(url) {
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == name) {
            Some(g) => g.1.push(style),
            None => groups.push((name, vec![style])),
        }
    }
    let list: Vec<Value> = groups.into_iter().map(|(n, s)| json!({ "name": n, "styles": s })).collect();
    let before = app.doc.json.get("fonts").cloned();
    let after = if list.is_empty() { None } else { Some(Value::Array(list)) };
    if before == after {
        return;
    }
    app.checkpoint("custom-fonts", App::now(ctx));
    match after {
        Some(v) => {
            app.doc.json.insert("fonts".into(), v);
        }
        None => {
            app.doc.json.remove("fonts");
        }
    }
}

fn weight_label(w: u16) -> &'static str {
    match w {
        0..=149 => "Thin",
        150..=249 => "Extra Light",
        250..=349 => "Light",
        350..=449 => "Regular",
        450..=549 => "Medium",
        550..=649 => "Semi Bold",
        650..=749 => "Bold",
        750..=849 => "Extra Bold",
        _ => "Black",
    }
}

pub fn custom_fonts_window(app: &mut App, ctx: &egui::Context) {
    if app.custom_fonts.is_none() {
        return;
    }
    // The file picker sits on top while it is open.
    if matches!(app.dialog.as_ref().map(|d| &d.kind), Some(DialogKind::FontFile(_))) {
        return;
    }
    let t = pu::tone(&crate::theme::palette(ctx.global_style().visuals.dark_mode));
    let base = app.doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let mut import: Option<usize> = None;
    let (mut do_save, mut cancel) = (false, false);
    let frame = egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(24))
        .shadow(egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if t.dark { 120 } else { 40 }) });
    let height = (ctx.content_rect().height() * 0.8).clamp(320.0, 1000.0);
    let cf = app.custom_fonts.as_mut().unwrap();
    // Finished web-address checks.
    for r in &mut cf.rows {
        let done = r.pending.as_ref().and_then(|p| p.lock().unwrap_or_else(|e| e.into_inner()).take());
        if let Some(res) = done {
            r.pending = None;
            match res {
                Ok(info) => r.record = Some((info.family.clone(), style_json(r.path.trim(), &info))),
                Err(e) => r.error = Some(e),
            }
        }
    }
    egui::Modal::new(egui::Id::unique("custom-fonts")).frame(frame).backdrop_color(Color32::from_black_alpha(if t.dark { 140 } else { 70 })).show(ctx, |ui| {
        ui.set_width(572.0);
        ui.set_height(height - 48.0);
        let lk = look(ui);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new("Custom Fonts").size(18.0).family(egui::FontFamily::Name("w700".into())).color(t.fg));
                for line in [
                    "These fonts belong to this design only.",
                    "Supported files: TTF, OTF, WOFF and WOFF2.",
                    "Files from this computer are copied into the design's folder.",
                ] {
                    ui.label(RichText::new(line).size(12.0).color(t.muted_fg));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if pu::icon_button(ui, &t, Icon::X, false).on_hover_text("Close without saving").clicked() {
                    cancel = true;
                }
            });
        });
        ui.add_space(18.0);
        let list_h = (ui.available_height() - 3.0 * 36.0 - 12.0).max(80.0);
        let mut remove: Option<usize> = None;
        egui::ScrollArea::vertical().id_salt("custom-font-rows").max_height(list_h).min_scrolled_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            for (i, row) in cf.rows.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (lr, _) = ui.allocate_exact_size(vec2(50.0, ROW), Sense::hover());
                    ui.painter().text(pos2(lr.min.x, lr.center().y), egui::Align2::LEFT_CENTER, "Path", FontId::proportional(12.0), t.muted_fg);
                    let field_w = ui.available_width() - 118.0 - 54.0 - 12.0;
                    let (fr, _) = ui.allocate_exact_size(vec2(field_w, ROW), Sense::hover());
                    ui.painter().rect_filled(fr, 4.0, if ui.rect_contains_pointer(fr) { lk.control_hover } else { lk.control });
                    let mut c = ui.new_child(UiBuilder::new().max_rect(fr.shrink2(vec2(8.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
                    let r = c.add(egui::TextEdit::singleline(&mut row.path).id(egui::Id::unique(("font-path", i))).hint_text("Path or web address of a TTF, OTF, WOFF or WOFF2 file").frame(egui::Frame::NONE).font(FontId::proportional(TXT)).desired_width(f32::INFINITY));
                    if r.lost_focus() && row.path != row.checked {
                        check_row(row, base.as_deref(), ui.ctx());
                    }
                    // Choose font file.
                    let (ir, iresp) = ui.allocate_exact_size(vec2(118.0, ROW), Sense::click());
                    ui.painter().rect_filled(ir, 4.0, if iresp.hovered() { lk.control_hover } else { lk.control });
                    ico(ui.painter(), Rect::from_center_size(pos2(ir.min.x + 15.0, ir.center().y), vec2(13.0, 13.0)), "upload", t.fg);
                    ui.painter().text(pos2(ir.min.x + 26.0, ir.center().y), egui::Align2::LEFT_CENTER, "Choose font file", FontId::proportional(TXT), t.fg);
                    if iresp.clicked() {
                        import = Some(i);
                    }
                    // Delete.
                    let (dr, dresp) = ui.allocate_exact_size(vec2(54.0, ROW), Sense::click());
                    let red = Color32::from_rgb(0xef, 0x44, 0x44);
                    ui.painter().rect_filled(dr, 4.0, red.gamma_multiply(if dresp.hovered() { 0.32 } else { 0.2 }));
                    ui.painter().text(dr.center(), egui::Align2::CENTER_CENTER, "Delete", FontId::proportional(TXT), Color32::from_rgb(0xf8, 0x71, 0x71));
                    if dresp.clicked() {
                        remove = Some(i);
                    }
                });
                let note: Option<(String, Color32)> = if row.pending.is_some() {
                    Some(("Loading…".into(), t.muted_fg))
                } else if let Some(e) = &row.error {
                    Some((e.clone(), Color32::from_rgb(0xf8, 0x71, 0x71)))
                } else if let Some((name, s)) = &row.record {
                    let w = s.get("weight").and_then(|w| w.as_u64()).unwrap_or(400) as u16;
                    let it = s.get("italic").and_then(|b| b.as_bool()).unwrap_or(false);
                    let var = s.get("axes").and_then(|a| a.as_array()).and_then(|a| a.iter().find(|x| x.get("tag").and_then(|t| t.as_str()) == Some("wght"))).map(|x| {
                        format!(" · variable {}–{}", x.get("start").and_then(|v| v.as_f64()).unwrap_or(0.0), x.get("end").and_then(|v| v.as_f64()).unwrap_or(0.0))
                    });
                    Some((format!("{name} · {}{}{}", weight_label(w), if it { " Italic" } else { "" }, var.unwrap_or_default()), t.muted_fg))
                } else {
                    None
                };
                if let Some((text, col)) = note {
                    ui.horizontal(|ui| {
                        ui.add_space(56.0);
                        ui.label(RichText::new(text).size(11.0).color(col));
                    });
                }
                ui.add_space(4.0);
            }
        });
        if let Some(i) = remove {
            cf.rows.remove(i);
            if cf.rows.is_empty() {
                cf.rows.push(Row::empty());
            }
        }
        ui.add_space(12.0);
        ui.spacing_mut().item_spacing.y = 8.0;
        let big = |ui: &mut egui::Ui, label: &str, primary: bool| -> egui::Response {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
            let (bg, fg) = if primary { (if resp.hovered() { t.primary.gamma_multiply(0.9) } else { t.primary }, t.primary_fg) } else { (if resp.hovered() { lk.control_hover } else { lk.control }, t.fg) };
            ui.painter().rect_filled(r, 6.0, bg);
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, label, medium(12.5), fg);
            resp
        };
        if big(ui, "Add another font", false).clicked() {
            cf.rows.push(Row::empty());
        }
        if big(ui, "Save", true).clicked() {
            do_save = true;
        }
        if big(ui, "Cancel", false).clicked() {
            cancel = true;
        }
    });
    // A typed path that is still focused counts when saving.
    if do_save {
        if let Some(cf) = app.custom_fonts.as_mut() {
            for r in &mut cf.rows {
                if r.path != r.checked {
                    check_row(r, base.as_deref(), ctx);
                }
            }
        }
        save(app, ctx);
        app.custom_fonts = None;
    } else if cancel {
        app.custom_fonts = None;
    } else if let Some(i) = import {
        let dir = app
            .doc
            .path
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("."));
        app.dialog = Some(FileDialog { kind: DialogKind::FontFile(i), dir, name: String::new(), error: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_fonts_are_copied_beside_the_design_file() {
        let root = std::env::temp_dir().join(format!("plume-fontui-test-{}", std::process::id()));
        let docs = root.join("docs");
        let elsewhere = root.join("downloads");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        let pen = docs.join("a.pen");
        let src = elsewhere.join("Brand.ttf");
        std::fs::write(&src, b"one").unwrap();
        // Unsaved document: the full path is kept.
        assert_eq!(copy_beside(None, &src).unwrap(), src.display().to_string());
        // Copied beside the file, and the same file again isn't copied twice.
        assert_eq!(copy_beside(Some(&pen), &src).unwrap(), "Brand.ttf");
        assert_eq!(copy_beside(Some(&pen), &src).unwrap(), "Brand.ttf");
        // A different file with the same name gets a numbered name.
        std::fs::write(&src, b"two").unwrap();
        assert_eq!(copy_beside(Some(&pen), &src).unwrap(), "Brand-1.ttf");
        assert_eq!(std::fs::read(docs.join("Brand-1.ttf")).unwrap(), b"two");
    }
}
