//! Opening, saving, recent files and exports.

use crate::app::{App, DialogKind, ExportKind, FileDialog, PendingShot};
use crate::doc::Document;
use eframe::egui::{self, ColorImage, Rect};
use std::path::{Path, PathBuf};

pub fn config_dir() -> Option<PathBuf> {
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return Some(PathBuf::from(x).join("plume"));
        }
    }
    if let Ok(a) = std::env::var("APPDATA") {
        return Some(PathBuf::from(a).join("plume"));
    }
    std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".config").join("plume"))
}

pub fn load_recent() -> Vec<PathBuf> {
    let Some(d) = config_dir() else { return vec![] };
    let Ok(t) = std::fs::read_to_string(d.join("recent.json")) else { return vec![] };
    serde_json::from_str::<Vec<String>>(&t).map(|v| v.into_iter().map(PathBuf::from).collect()).unwrap_or_default()
}

pub fn push_recent(list: &mut Vec<PathBuf>, p: &Path) {
    let p = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    list.retain(|x| *x != p);
    list.insert(0, p);
    list.truncate(10);
    if let Some(d) = config_dir() {
        let _ = std::fs::create_dir_all(&d);
        let v: Vec<String> = list.iter().map(|p| p.to_string_lossy().to_string()).collect();
        let _ = std::fs::write(d.join("recent.json"), serde_json::to_string_pretty(&v).unwrap_or_default());
    }
}

pub fn clear_recent(app: &mut App) {
    if app.asked(|| serde_json::json!({"cmd": "recent.clear"})) {
        return;
    }
    app.recent.clear();
    if let Some(d) = config_dir() {
        let _ = std::fs::write(d.join("recent.json"), "[]");
    }
}

fn start_dir(app: &App) -> PathBuf {
    if app.client.is_some() {
        // In a browser client the folders are the desktop's: it says where its own dialog
        // would start (`client::folder` with no folder named).
        return PathBuf::new();
    }
    app.doc
        .path
        .as_ref()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .or_else(|| std::env::current_dir().ok())
        .or_else(|| std::env::var("HOME").ok().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// A new blank design in its own tab.
pub fn new_document(app: &mut App) {
    if app.asked(|| serde_json::json!({"cmd": "tab.new"})) {
        return;
    }
    let Some(ctx) = app.egui_ctx.clone() else { return };
    // A new tab opens on the welcome sample (fitted to the canvas), never on an empty page.
    app.add_tab(&ctx, App::new_tab_document(), false);
}

pub fn open_path(app: &mut App, ctx: &egui::Context, p: &Path) {
    if app.asked(|| serde_json::json!({"cmd": "open", "path": p.display().to_string()})) {
        return;
    }
    match Document::load(p) {
        Ok(d) => {
            app.open_in_tab(ctx, d);
            push_recent(&mut app.recent, p);
            app.notify(ctx, format!("Opened {}", p.display()));
        }
        Err(e) => app.notify(ctx, e),
    }
}

pub fn open_open_dialog(app: &mut App) {
    app.dialog = Some(FileDialog { kind: DialogKind::Open, dir: start_dir(app), name: String::new(), error: None });
}

pub fn open_attach_dialog(app: &mut App) {
    app.dialog = Some(FileDialog { kind: DialogKind::Attach, dir: start_dir(app), name: String::new(), error: None });
}

pub fn open_save_dialog(app: &mut App) {
    let name = app.client.as_ref().map_or_else(|| app.doc.file_name(), |c| c.file.clone());
    app.dialog = Some(FileDialog { kind: DialogKind::SaveDoc, dir: start_dir(app), name, error: None });
}

pub fn open_export_dialog(app: &mut App, kind: ExportKind) {
    let base = app
        .selection
        .first()
        .and_then(|id| app.rnode(id))
        .map(|n| n.name.clone())
        .unwrap_or_else(|| crate::doc::stem(&app.client.as_ref().map_or_else(|| app.doc.file_name(), |c| c.file.clone())).to_string());
    let safe: String = base.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    // As drawn unless the sidebar's Export section sets a scale right after.
    app.shot_scale = 0.0;
    app.dialog = Some(FileDialog { kind: DialogKind::Export(kind), dir: start_dir(app), name: format!("{}.{}", safe.trim_matches('-'), kind.ext()), error: None });
}

pub fn save(app: &mut App, ctx: &egui::Context) {
    if let Some(c) = app.client.as_mut() {
        // In a browser client the file is on the desktop's disk: it saves it, or is asked
        // where to once the person has said (the dialog lists its folders).
        return match c.path {
            Some(_) => c.ask(serde_json::json!({"cmd": "save"})),
            None => open_save_dialog(app),
        };
    }
    match app.doc.path.clone() {
        Some(p) => save_to(app, ctx, &p),
        None => open_save_dialog(app),
    }
}

pub fn save_to(app: &mut App, ctx: &egui::Context, p: &Path) {
    let p = if p.extension().is_none() { p.with_extension(crate::doc::EXT) } else { p.to_path_buf() };
    match app.doc.save_to(&p) {
        Ok(()) => {
            app.saved_revision = app.revision;
            app.images.base_dir = p.parent().map(|d| d.to_path_buf());
            push_recent(&mut app.recent, &p);
            app.notify(ctx, format!("Saved {}", p.display()));
        }
        Err(e) => app.notify(ctx, e),
    }
}

/// The nodes an export covers: the selection, or every root layer.
pub fn export_nodes(app: &App) -> Vec<&crate::model::RNode> {
    if app.selection.is_empty() {
        app.tree.iter().filter(|n| n.visible).collect()
    } else {
        app.selection.iter().filter_map(|id| app.rnode(id)).collect()
    }
}

/// The page colour for the exported layers: from the layers' closest common
/// container (or the layer itself), the nearest frame whose fill is one opaque colour.
pub fn export_page_color(app: &App) -> Option<egui::Color32> {
    let ids: Vec<&String> = app.selection.iter().collect();
    let Some(first) = ids.first() else {
        return crate::export::own_page_color(&export_nodes(app));
    };
    let holds = |anc: &str, id: &str| {
        let mut cur = Some(id.to_string());
        while let Some(c) = cur {
            if c == anc {
                return true;
            }
            cur = app.doc.parent_id(&c);
        }
        false
    };
    let mut cur = Some(first.to_string());
    while let Some(c) = cur.clone() {
        if ids.iter().all(|i| holds(&c, i)) {
            break;
        }
        cur = app.doc.parent_id(&c);
    }
    while let Some(c) = cur {
        if let Some(n) = app.rnode(&c) {
            if n.kind == crate::model::Kind::Frame {
                if let Some(crate::model::Paint::Solid(col)) = n.fills.first() {
                    if col.a() == 255 {
                        return Some(*col);
                    }
                }
            }
        }
        cur = app.doc.parent_id(&c);
    }
    None
}

/// The exported layers as HTML in the chosen flavour, with the code export settings.
pub fn export_html(app: &App, scaffold: bool, flavor: crate::export::Flavor) -> String {
    // Whole top-level layers (everything, with nothing selected) keep their canvas places;
    // layers picked from inside a frame follow one another as before.
    let canvas = app.selection.iter().all(|id| app.doc.parent_id(id).is_none());
    let page = crate::export::Page { scaffold, center: app.code_center, body: export_page_color(app), canvas };
    crate::export::to_html_page(&export_nodes(app), flavor, page)
}

pub fn export_to(app: &mut App, ctx: &egui::Context, kind: ExportKind, path: &Path) -> Result<(), String> {
    let path = if path.extension().is_none() { path.with_extension(kind.ext()) } else { path.to_path_buf() };
    match kind {
        ExportKind::Svg => {
            let s = crate::export::to_svg(&export_nodes(app));
            std::fs::write(&path, s).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
            app.notify(ctx, format!("Exported {}", path.display()));
        }
        ExportKind::Html => {
            let s = export_html(app, true, app.code_flavor);
            std::fs::write(&path, s).map_err(|e| format!("Could not write {}: {e}", path.display()))?;
            app.notify(ctx, format!("Exported {}", path.display()));
        }
        ExportKind::Png | ExportKind::Jpeg => {
            if app.selection.is_empty() {
                app.selection = app.tree.iter().filter_map(|n| n.doc_id.clone()).collect();
            }
            app.pending_shot = Some(PendingShot { path, kind, stage: 0, saved_cam: (app.offset, app.zoom), clip: None, target: None, reply: None, scale: app.shot_scale });
        }
    }
    Ok(())
}

pub fn save_full(img: &ColorImage, path: &Path) -> Result<(), String> {
    let [w, h] = img.size;
    let mut buf = Vec::with_capacity(w * h * 4);
    for c in &img.pixels {
        buf.extend_from_slice(&c.to_srgba_unmultiplied());
    }
    let out = image::RgbaImage::from_raw(w as u32, h as u32, buf).ok_or("bad image")?;
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    out.save(path).map_err(|e| format!("Could not save {}: {e}", path.display()))
}

pub fn save_crop(img: &ColorImage, rect: Rect, ppp: f32, path: &Path, kind: ExportKind, out_px: Option<(u32, u32)>) -> Result<(), String> {
    let [w, h] = img.size;
    let x0 = ((rect.min.x * ppp).floor().max(0.0) as usize).min(w);
    let y0 = ((rect.min.y * ppp).floor().max(0.0) as usize).min(h);
    let x1 = ((rect.max.x * ppp).ceil().max(0.0) as usize).min(w);
    let y1 = ((rect.max.y * ppp).ceil().max(0.0) as usize).min(h);
    if x1 <= x0 || y1 <= y0 {
        return Err("Nothing visible to export".into());
    }
    let mut out = image::RgbaImage::new((x1 - x0) as u32, (y1 - y0) as u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let c = img.pixels[y * w + x].to_srgba_unmultiplied();
            out.put_pixel((x - x0) as u32, (y - y0) as u32, image::Rgba(c));
        }
    }
    if let Some((w, h)) = out_px.filter(|s| *s != (out.width(), out.height())) {
        out = image::imageops::resize(&out, w, h, image::imageops::FilterType::Lanczos3);
    }
    match kind {
        ExportKind::Jpeg => image::DynamicImage::ImageRgba8(out).to_rgb8().save_with_format(path, image::ImageFormat::Jpeg),
        _ => out.save_with_format(path, image::ImageFormat::Png),
    }
    .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// The part of a window picture under `rect` (in points), as an image for the clipboard.
pub fn crop_image(img: &ColorImage, rect: Rect, ppp: f32) -> Result<ColorImage, String> {
    let [w, h] = img.size;
    let x0 = ((rect.min.x * ppp).floor().max(0.0) as usize).min(w);
    let y0 = ((rect.min.y * ppp).floor().max(0.0) as usize).min(h);
    let x1 = ((rect.max.x * ppp).ceil().max(0.0) as usize).min(w);
    let y1 = ((rect.max.y * ppp).ceil().max(0.0) as usize).min(h);
    if x1 <= x0 || y1 <= y0 {
        return Err("Nothing visible to copy".into());
    }
    let mut buf = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            buf.extend_from_slice(&img.pixels[y * w + x].to_srgba_unmultiplied());
        }
    }
    Ok(ColorImage::from_rgba_unmultiplied([x1 - x0, y1 - y0], &buf))
}

/// Copy the selection (or every layer) to the clipboard as a PNG picture, drawn like an export.
pub fn copy_png(app: &mut App) {
    if app.desktop_only() {
        return;
    }
    if app.selection.is_empty() {
        app.selection = app.tree.iter().filter_map(|n| n.doc_id.clone()).collect();
    }
    let clip = std::sync::Arc::new(std::sync::Mutex::new(None));
    app.pending_shot = Some(PendingShot { path: PathBuf::new(), kind: ExportKind::Png, stage: 0, saved_cam: (app.offset, app.zoom), clip: Some(clip), target: None, reply: None, scale: 0.0 });
}

/// Folder entries for the file dialog: sub-folders first, then files with one of `exts`.
pub fn list_dir(dir: &Path, exts: &[&str]) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir || exts.iter().any(|x| name.to_ascii_lowercase().ends_with(x)) {
                out.push((name, is_dir));
            }
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.to_lowercase().cmp(&b.0.to_lowercase())));
    out
}
