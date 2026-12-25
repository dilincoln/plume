//! The interface around the canvas: menu bar, layers, properties, floating tools, zoom, dialogs.

use crate::actions;
use crate::app::{fmt_num, App, DialogKind, ExportKind, Tool};
use crate::doc;
use crate::theme::{self, SELECTION};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind};
use serde_json::{json, Value};

// ------------------------------------------------------------------ icons

/// Small line icons for tools and layer types, drawn with the painter (no icon font needed).
pub fn glyph(p: &egui::Painter, r: Rect, kind: &str, c: Color32) {
    let s = Stroke::new(1.4, c);
    let r = r.shrink(r.width() * 0.18);
    let cx = r.center();
    match kind {
        "icon-tool" => {
            // The icon tool: lucide's "cross" outline.
            crate::icons::paint_ui(p, r.expand(r.width() * 0.12), "lucide", "cross", c);
        }
        "move" => {
            let pts = vec![pos2(r.min.x + 2.0, r.min.y), pos2(r.max.x - 1.0, cx.y + 1.0), pos2(cx.x + 1.0, cx.y + 2.0), pos2(cx.x - 1.0, r.max.y)];
            p.add(egui::Shape::convex_polygon(pts, Color32::TRANSPARENT, s));
        }
        "scale" => {
            p.rect_stroke(Rect::from_min_max(pos2(r.min.x, cx.y), pos2(cx.x, r.max.y)), 1.0, s, StrokeKind::Middle);
            p.line_segment([pos2(cx.x, cx.y), r.right_top()], s);
            p.line_segment([r.right_top(), r.right_top() + vec2(-4.0, 0.0)], s);
            p.line_segment([r.right_top(), r.right_top() + vec2(0.0, 4.0)], s);
        }
        "hand" => {
            for i in 0..4 {
                let x = r.min.x + 2.0 + i as f32 * (r.width() - 4.0) / 3.0;
                p.line_segment([pos2(x, r.min.y + 2.0 + (i as f32 - 1.5).abs()), pos2(x, cx.y + 2.0)], s);
            }
            p.rect_stroke(Rect::from_min_max(pos2(r.min.x + 1.0, cx.y), pos2(r.max.x - 1.0, r.max.y)), 3.0, s, StrokeKind::Middle);
        }
        "rectangle" | "rect" => {
            p.rect_stroke(r.shrink(1.0), 1.5, s, StrokeKind::Middle);
        }
        "ellipse" => {
            p.circle_stroke(cx, r.width() / 2.0 - 0.5, s);
        }
        "polygon" => {
            let pts = vec![pos2(cx.x, r.min.y), r.right_bottom(), r.left_bottom()];
            p.add(egui::Shape::closed_line(pts, s));
        }
        "pen" | "path" | "line" => {
            p.line_segment([r.left_bottom(), pos2(cx.x + 2.0, cx.y - 2.0)], s);
            let tip = vec![pos2(cx.x - 1.0, r.min.y + 3.0), pos2(r.max.x - 3.0, cx.y + 1.0), pos2(r.max.x, r.min.y)];
            p.add(egui::Shape::closed_line(tip, s));
        }
        "text" => {
            p.line_segment([r.left_top(), r.right_top()], s);
            p.line_segment([pos2(cx.x, r.min.y), pos2(cx.x, r.max.y)], s);
        }
        "frame" => {
            let a = r.width() * 0.28;
            p.line_segment([pos2(r.min.x + a, r.min.y), pos2(r.min.x + a, r.max.y)], s);
            p.line_segment([pos2(r.max.x - a, r.min.y), pos2(r.max.x - a, r.max.y)], s);
            p.line_segment([pos2(r.min.x, r.min.y + a), pos2(r.max.x, r.min.y + a)], s);
            p.line_segment([pos2(r.min.x, r.max.y - a), pos2(r.max.x, r.max.y - a)], s);
        }
        "note" | "sticky_note" => {
            let pts = vec![r.left_top(), r.right_top(), pos2(r.max.x, r.max.y - 4.0), pos2(r.max.x - 4.0, r.max.y), r.left_bottom()];
            p.add(egui::Shape::closed_line(pts, s));
        }
        "group" => {
            let dash = Stroke::new(1.2, c);
            for (a, b) in [(r.left_top(), r.right_top()), (r.right_top(), r.right_bottom()), (r.right_bottom(), r.left_bottom()), (r.left_bottom(), r.left_top())] {
                p.add(egui::Shape::dashed_line(&[a, b], dash, 2.0, 2.0));
            }
        }
        "ref" | "component" => {
            let pts = vec![pos2(cx.x, r.min.y), pos2(r.max.x, cx.y), pos2(cx.x, r.max.y), pos2(r.min.x, cx.y)];
            let col = if kind == "ref" { theme::INSTANCE } else { theme::COMPONENT };
            p.add(egui::Shape::closed_line(pts, Stroke::new(1.4, col)));
        }
        "icon" | "icon_font" => {
            crate::icons::paint_ui(p, r.expand(r.width() * 0.12), "lucide", "cross", c);
        }
        "eye" => {
            p.add(egui::Shape::closed_line(
                vec![pos2(r.min.x, cx.y), pos2(cx.x, r.min.y + 2.0), pos2(r.max.x, cx.y), pos2(cx.x, r.max.y - 2.0)],
                s,
            ));
            p.circle_filled(cx, 1.8, c);
        }
        "eye-off" => {
            p.line_segment([pos2(r.min.x, cx.y), pos2(r.max.x, cx.y)], s);
            p.line_segment([pos2(r.min.x + 2.0, cx.y + 3.0), pos2(r.max.x - 2.0, cx.y + 3.0)], Stroke::new(1.0, c.gamma_multiply(0.6)));
        }
        "variables" => {
            // A droplet: a point at the top, round at the bottom.
            let rad = r.width() * 0.32;
            let c0 = pos2(cx.x, r.max.y - rad - 0.5);
            let top = pos2(cx.x, r.min.y + 0.5);
            let mut pts = vec![top];
            for i in 0..=16 {
                let a = std::f32::consts::PI * (-0.15 + 1.3 * i as f32 / 16.0);
                pts.push(c0 + vec2(a.cos(), a.sin()) * rad);
            }
            pts.push(top);
            p.add(egui::Shape::line(pts, s));
        }
        "theme" => {
            // A circle, its right half filled: light and dark.
            let rad = r.width() * 0.45;
            p.circle_stroke(cx, rad, s);
            let mut pts = vec![];
            for i in 0..=16 {
                let a = std::f32::consts::PI * (-0.5 + i as f32 / 16.0);
                pts.push(cx + vec2(a.cos(), a.sin()) * rad);
            }
            p.add(egui::Shape::convex_polygon(pts, c, Stroke::NONE));
        }
        _ => {
            p.rect_stroke(r.shrink(2.0), 1.0, s, StrokeKind::Middle);
        }
    }
}

fn tool_glyph(t: Tool) -> &'static str {
    match t {
        Tool::Move => "move",
        Tool::Scale => "scale",
        Tool::Hand => "hand",
        Tool::Rect => "rectangle",
        Tool::Ellipse => "ellipse",
        Tool::Polygon => "polygon",
        Tool::Pen => "pen",
        Tool::Text => "text",
        Tool::Frame => "frame",
        Tool::Note => "note",
        Tool::Icon => "icon-tool",
    }
}

fn icon_button(ui: &mut egui::Ui, glyph_name: &str, active: bool, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let v = ui.visuals();
    let fg = v.override_text_color.unwrap_or(v.text_color());
    if active {
        ui.painter().rect_filled(rect, 7.0, SELECTION.gamma_multiply(if v.dark_mode { 0.5 } else { 0.14 }));
        ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.0, SELECTION.gamma_multiply(0.6)), StrokeKind::Inside);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 7.0, v.widgets.hovered.weak_bg_fill);
    }
    glyph(ui.painter(), Rect::from_center_size(rect.center(), vec2(18.0, 18.0)), glyph_name, if active { SELECTION } else { fg });
    resp.on_hover_text(tip)
}

// ------------------------------------------------------------------ top bar

pub fn top_bar(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let now = App::now(&ctx);
    // One 32 px row: every item (menus, tabs and +) is centred on the same line.
    // A horizontal row centres against its starting height, so it starts at the tallest item's.
    ui.spacing_mut().interact_size.y = 32.0;
    ui.horizontal(|ui| {
        // (The left sidebar toggle lives at the top of the tool island.)
        ui.add_space(4.0);
        // A browser client shows the same bar; what it can't do from where it is (setting up
        // other apps on the desktop computer, the first-run setup) is left out.
        let client = app.client.is_some();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.add(egui::Button::new("New file").shortcut_text("Ctrl+N")).clicked() {
                    crate::files::new_document(app);
                }
                if ui.button("Open…").clicked() {
                    crate::files::open_open_dialog(app);
                }
                ui.menu_button("Open recent", |ui| {
                    if app.recent.is_empty() {
                        ui.label(RichText::new("No recent files").weak());
                    }
                    for p in app.recent.clone() {
                        let label = p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
                        if ui.button(label).on_hover_text(p.display().to_string()).clicked() {
                            crate::files::open_path(app, &ctx, &p);
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("Clear recent files").clicked() {
                        crate::files::clear_recent(app);
                    }
                });
                if ui.button("Open the welcome sample").clicked() && !app.asked(|| json!({"cmd": "open.sample"})) {
                    if let Ok(d) = doc::Document::from_str(crate::sample::WELCOME) {
                        app.open_in_tab(&ctx, d);
                    }
                }
                ui.separator();
                if ui.button("Save").clicked() {
                    crate::files::save(app, &ctx);
                }
                if ui.button("Save as…").clicked() {
                    crate::files::open_save_dialog(app);
                }
                ui.separator();
                if ui.add(egui::Button::new("Close tab").shortcut_text("Ctrl+W")).clicked() {
                    app.close_tab(&ctx, app.active_tab());
                }
                if ui.add_enabled(app.can_reopen_tab(), egui::Button::new("Reopen closed tab").shortcut_text("Ctrl+Shift+T")).clicked() {
                    app.reopen_closed_tab(&ctx);
                }
                ui.separator();
                ui.menu_button("Export selection", |ui| {
                    for (label, k) in [("PNG", ExportKind::Png), ("JPEG", ExportKind::Jpeg), ("SVG", ExportKind::Svg), ("HTML", ExportKind::Html)] {
                        if ui.button(label).clicked() {
                            crate::files::open_export_dialog(app, k);
                            ui.close();
                        }
                    }
                });
            });
            ui.menu_button("Edit", |ui| {
                if ui.add_enabled(app.can_undo(), egui::Button::new("Undo")).clicked() {
                    app.undo();
                }
                if ui.add_enabled(app.can_redo(), egui::Button::new("Redo")).clicked() {
                    app.redo();
                }
                ui.separator();
                let has = !app.selection.is_empty();
                if ui.add_enabled(has, egui::Button::new("Copy")).clicked() {
                    if let Some(t) = actions::copy_text(app) {
                        ctx.copy_text(t);
                    }
                }
                if ui.add_enabled(has, egui::Button::new("Duplicate")).clicked() {
                    actions::duplicate(app, now);
                }
                if ui.add_enabled(has, egui::Button::new("Delete")).clicked() {
                    actions::delete(app, now);
                }
                if ui.button("Select all").clicked() {
                    actions::select_all(app);
                }
                ui.separator();
                if ui.add_enabled(has, egui::Button::new("Group")).clicked() {
                    actions::group(app, false, now);
                }
                if ui.add_enabled(has, egui::Button::new("Frame selection")).clicked() {
                    actions::group(app, true, now);
                }
                if ui.add_enabled(has, egui::Button::new("Ungroup")).clicked() {
                    actions::ungroup(app, now);
                }
                if ui.add_enabled(has, egui::Button::new("Add flex layout")).clicked() {
                    actions::add_layout(app, now);
                }
                if ui.add_enabled(has, egui::Button::new("Rotate 90° right")).clicked() {
                    actions::rotate90(app, true, now);
                }
                if ui.add_enabled(has, egui::Button::new("Rotate 90° left")).clicked() {
                    actions::rotate90(app, false, now);
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button(if app.show_layers { "Hide left sidebar" } else { "Show left sidebar" }).clicked() {
                    app.show_layers = !app.show_layers;
                }
                if ui.button(if app.ai.open { "Hide AI chat" } else { "Show AI chat" }).clicked() {
                    app.ai.open = !app.ai.open;
                }
                if ui.button(if app.show_ui { "Hide interface" } else { "Show interface" }).clicked() {
                    app.show_ui = !app.show_ui;
                }
                if ui.button(if app.dark { "Switch to light mode" } else { "Switch to dark mode" }).clicked() {
                    let m = if app.dark { crate::ai::ThemeMode::Light } else { crate::ai::ThemeMode::Dark };
                    app.set_theme_mode(ui.ctx(), m);
                }
                if ui.button(format!("Show code ({})", app.code_flavor.label())).clicked() {
                    show_code(app);
                }
                ui.checkbox(&mut app.show_pixel_grid, "Show pixel grid");
                ui.checkbox(&mut app.snap_to_objects, "Snap to objects");
                ui.checkbox(&mut app.show_links, "Show prototype links");
                ui.separator();
                if ui.add(egui::Button::new("Play").shortcut_text("F5")).clicked() {
                    app.start_play(&ctx);
                }
                ui.separator();
                if ui.button("Zoom in").clicked() {
                    app.zoom_in();
                }
                if ui.button("Zoom out").clicked() {
                    app.zoom_out();
                }
                if ui.button("Zoom to fit").clicked() {
                    app.zoom_to_fit();
                }
                if ui.button("Zoom to selection").clicked() {
                    app.zoom_to_selection();
                }
            });
            // Not a menu: it opens the Settings window directly.
            if ui.button("Settings").clicked() {
                app.ai.draft = Some(app.ai.settings.clone());
            }
            ui.menu_button("Export", |ui| export_menu(app, ui));
            ui.menu_button("Help", |ui| {
                if ui.button("Keyboard shortcuts").clicked() {
                    app.show_shortcuts = true;
                }
                if !client && ui.button("Welcome setup…").clicked() {
                    app.open_onboarding();
                }
            });
            // The open designs as tabs, then + for a new one, centred in the window. The menu
            // bar holds the rest of the row.
            let center = ctx.content_rect().center().x;
            let left = ui.cursor().left() + 12.0;
            let play = Rect::from_min_max(pos2(ctx.content_rect().right() - 12.0 - PLAY_W, ui.max_rect().center().y - 13.0), pos2(ctx.content_rect().right() - 12.0, ui.max_rect().center().y + 13.0));
            let right = play.left() - 12.0;
            let half = (center - left).min(right - center).max(80.0);
            tab_strip(app, ui, &ctx, center, half * 2.0);
            play_button(app, ui, play);
        });
    });
}

const PLAY_W: f32 = 66.0;

/// Play, at the right end of the top bar.
fn play_button(app: &mut App, ui: &mut egui::Ui, rect: Rect) {
    let t = crate::prompt_ui::tone(&app.palette());
    let r = ui.interact(rect, egui::Id::unique("play-button"), Sense::click());
    let p = ui.painter();
    p.rect_filled(rect, 7.0, if r.hovered() { t.primary.gamma_multiply(0.88) } else { t.primary });
    let c = pos2(rect.min.x + 16.0, rect.center().y);
    p.add(egui::Shape::convex_polygon(vec![c + vec2(-3.5, -5.0), c + vec2(5.0, 0.0), c + vec2(-3.5, 5.0)], t.primary_fg, Stroke::NONE));
    p.text(pos2(rect.min.x + 27.0, rect.center().y), Align2::LEFT_CENTER, "Play", egui::FontId::new(12.5, egui::FontFamily::Name("w500".into())), t.primary_fg);
    if r.on_hover_text("Play the prototype from the selected screen (F5)").clicked() {
        let ctx = ui.ctx().clone();
        app.start_play(&ctx);
    }
}

/// The tabs in the top bar (shadcn-like: the open tab raised on the panel, the rest muted),
/// each with its unsaved dot that turns into × on hover, and a + button for a new design.
/// Middle-click closes a tab; Ctrl+Tab cycles; Ctrl+W closes; Ctrl+Shift+T reopens.
fn tab_strip(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context, center: f32, room: f32) {
    let pal = app.palette();
    let t = crate::prompt_ui::tone(&pal);
    let rows = app.tab_rows();
    let font = egui::FontId::new(12.5, egui::FontFamily::Name("w500".into()));
    // Each tab is as wide as its name (padding, name, room for the dot or ×), up to MAX_W; when
    // they don't all fit, the widest ones shrink to an equal share first and names are cut.
    const MIN_W: f32 = 64.0;
    const MAX_W: f32 = 200.0;
    let natural: Vec<f32> = rows
        .iter()
        .map(|(label, ..)| {
            let text = ui.fonts_mut(|f| f.layout_no_wrap(label.clone(), font.clone(), t.fg).size().x);
            (text + 40.0).clamp(MIN_W, MAX_W)
        })
        .collect();
    let avail = (room - 34.0 - 2.0 * rows.len() as f32).max(MIN_W);
    let mut cap = MAX_W;
    if natural.iter().sum::<f32>() > avail {
        // The largest width cap whose total still fits ("water-filling").
        let mut sorted = natural.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let mut used = 0.0;
        cap = MIN_W;
        for (k, w) in sorted.iter().enumerate() {
            let left = sorted.len() - k;
            let share = (avail - used) / left as f32;
            if *w > share {
                cap = share.max(MIN_W);
                break;
            }
            used += w;
            cap = *w;
        }
    }
    let widths: Vec<f32> = natural.iter().map(|w| w.min(cap)).collect();
    let total = widths.iter().map(|w| w + 2.0).sum::<f32>() + 32.0;
    ui.add_space((center - total / 2.0 - ui.cursor().left()).max(8.0));
    let mut open = None;
    let mut close = None;
    ui.spacing_mut().item_spacing.x = 2.0;
    for (i, (label, unsaved, path)) in rows.iter().enumerate() {
        let active = i == app.active_tab();
        let w = widths[i];
        let working = app.tab_working(i);
        let (rect, r) = ui.allocate_exact_size(vec2(w, 26.0), Sense::click());
        let x_rect = Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(16.0, 16.0));
        let x_resp = ui.interact(x_rect, r.id.with("close"), Sense::click());
        let hovered = r.hovered() || x_resp.hovered();
        let p = ui.painter();
        if active {
            p.rect_filled(rect, 7.0, t.card);
            p.rect_stroke(rect, 7.0, Stroke::new(1.0, t.border), StrokeKind::Inside);
        } else if hovered {
            p.rect_filled(rect, 7.0, t.hover);
        }
        let c = if active || hovered { t.fg } else { t.muted_fg };
        let mut job = egui::text::LayoutJob::simple_singleline(label.clone(), font.clone(), c);
        job.wrap = egui::text::TextWrapping::truncate_at_width(w - 34.0);
        let galley = p.layout_job(job);
        p.galley(pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0), galley, c);
        if hovered {
            if x_resp.hovered() {
                p.rect_filled(x_rect, 4.0, t.pressed);
            }
            crate::prompt_ui::icon(p, crate::prompt_ui::Icon::X, x_rect.shrink(3.0), if x_resp.hovered() { t.fg } else { t.muted_fg });
        } else if working {
            // This tab's AI is working (it carries on while another tab is open).
            egui::Spinner::new().size(11.0).color(t.muted_fg).paint_at(ui, x_rect.shrink(2.5));
        } else if *unsaved {
            p.circle_filled(x_rect.center(), 3.5, c);
        }
        if x_resp.on_hover_text(if *unsaved { "Close (not saved: Ctrl+Shift+T reopens it)" } else { "Close" }).clicked() || r.middle_clicked() {
            close = Some(i);
        } else if r.clicked() {
            open = Some(i);
        }
        if r.hovered() {
            let tip = match path {
                Some(p) => format!("{}{}", p.display(), if *unsaved { "\nNot saved yet: kept for you until you save" } else { "" }),
                None => "Not saved to a file yet: kept for you until you save".to_string(),
            };
            r.on_hover_text(tip);
        }
    }
    let plus = crate::prompt_ui::icon_button(ui, &t, crate::prompt_ui::Icon::Plus, false);
    if plus.on_hover_text("New design (Ctrl+N)").clicked() {
        crate::files::new_document(app);
    }
    if let Some(i) = close {
        app.close_tab(ctx, i);
    } else if let Some(i) = open {
        app.switch_tab(ctx, i);
    }
}

/// The canvas's right-click menu (shadcn ContextMenu look): edit, copy as PNG / SVG / code /
/// JSON, arrange, structure, component and view actions for what was clicked.
pub fn canvas_menu(app: &mut App, resp: &egui::Response) {
    context_menu(app, resp, true);
}

/// The right-click menu on `resp`: the canvas, or a row of the layers list (`on_canvas` false,
/// so the screenshot hook opens only the canvas's).
fn context_menu(app: &mut App, resp: &egui::Response, on_canvas: bool) {
    use crate::prompt_ui as pu;
    let pal = app.palette();
    let t = pu::tone(&pal);
    let ctx = resp.ctx.clone();
    let now = App::now(&ctx);
    // Where the menu opens: at the click, moved up when it wouldn't fit below (a full menu is
    // about 870 px; a small window scrolls it).
    let pos_id = egui::Id::unique("canvas-menu-pos");
    if resp.secondary_clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            ctx.data_mut(|d| d.insert_temp(pos_id, p));
        }
    }
    // Screenshot hook: PLUME_SHOT_POPUP=context opens the menu beside the selection.
    let shot = on_canvas && app.screenshot_path.is_some() && std::env::var("PLUME_SHOT_POPUP").as_deref() == Ok("context");
    if shot {
        if let Some(b) = app.selection_bounds() {
            let p = app.to_screen(b.center());
            ctx.data_mut(|d| d.insert_temp(pos_id, p));
        }
    }
    let screen = ctx.content_rect();
    let est = if app.selection.is_empty() { 330.0 } else { 870.0 };
    let click = ctx.data(|d| d.get_temp::<egui::Pos2>(pos_id)).unwrap_or(screen.center());
    let y = click.y.min(screen.bottom() - est - 8.0).max(screen.top() + 8.0);
    let at = pos2(click.x.min(screen.right() - 262.0), y);
    let max_h = (screen.bottom() - y - 16.0).max(160.0);
    let popup = egui::Popup::context_menu(resp).frame(pu::menu_frame(&t)).width(250.0).at_position(at);
    if shot && app.frame_count > 30 && !app.selection.is_empty() {
        egui::Popup::open_id(&ctx, popup.get_id());
    }
    popup.show(|ui| {
        // A small window scrolls the menu instead of cutting it off.
        if max_h >= est {
            canvas_menu_items(app, ui, &t, &ctx, now);
        } else {
            egui::ScrollArea::vertical().max_height(max_h).min_scrolled_height(max_h).show(ui, |ui| canvas_menu_items(app, ui, &t, &ctx, now));
        }
    });
}

fn canvas_menu_items(app: &mut App, ui: &mut egui::Ui, t: &crate::prompt_ui::Tone, ctx: &egui::Context, now: f64) {
    use crate::prompt_ui as pu;
    let t = *t;
    let ctx = ctx.clone();
    {
        ui.set_width(250.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        let item = |ui: &mut egui::Ui, label: &str, hint: &str| pu::menu_item(ui, &t, None, label, None, if hint.is_empty() { None } else { Some(hint) }, false, true).clicked();
        let has = !app.selection.is_empty();
        if !has {
            if item(ui, "Select all", "Ctrl+A") {
                actions::select_all(app);
                ui.close();
            }
            if item(ui, "Zoom to fit", "Shift+1") {
                app.zoom_to_fit();
                ui.close();
            }
            pu::menu_separator(ui, &t);
            pu::menu_heading(ui, &t, "Copy the whole canvas as");
        }
        if has {
            let one = app.selection.len() == 1;
            let first = app.selection[0].clone();
            let json = app.node_json(&first).cloned();
            let name = if one { json.as_ref().map(doc::display_name).unwrap_or_default() } else { format!("{} layers", app.selection.len()) };
            pu::menu_heading(ui, &t, &name);
            if item(ui, "Copy", "Ctrl+C") {
                if let Some(s) = actions::copy_text(app) {
                    ctx.copy_text(s);
                }
                ui.close();
            }
            if item(ui, "Cut", "Ctrl+X") {
                if let Some(s) = actions::copy_text(app) {
                    ctx.copy_text(s);
                    actions::delete(app, now);
                }
                ui.close();
            }
            if item(ui, "Duplicate", "Ctrl+D") {
                actions::duplicate(app, now);
                ui.close();
            }
            if item(ui, "Delete", "Del") {
                actions::delete(app, now);
                ui.close();
            }
            pu::menu_separator(ui, &t);
            pu::menu_heading(ui, &t, "Copy as");
        }
        // (Pictures and files are made by the desktop app: not offered in a browser client.)
        if app.client.is_none() && pu::menu_item(ui, &t, None, "PNG picture", None, None, false, true).clicked() {
            crate::files::copy_png(app);
            ui.close();
        }
        if pu::menu_item(ui, &t, None, "SVG", None, None, false, true).clicked() {
            let svg = crate::export::to_svg(&crate::files::export_nodes(app));
            ctx.copy_text(svg);
            app.notify(&ctx, "Copied as SVG");
            ui.close();
        }
        // Copy as HTML with CSS, or as HTML with Tailwind.
        for flavor in [crate::export::Flavor::Css, crate::export::Flavor::Tailwind] {
            if pu::menu_item(ui, &t, None, &format!("Code ({})", flavor.label()), None, None, false, true).clicked() {
                let html = crate::files::export_html(app, app.code_scaffold, flavor);
                ctx.copy_text(html);
                app.notify(&ctx, format!("Copied as {}", flavor.label()));
                ui.close();
            }
        }
        if has && pu::menu_item(ui, &t, None, "JSON", None, None, false, true).clicked() {
            if let Some(s) = actions::copy_text(app) {
                ctx.copy_text(s);
                app.notify(&ctx, "Copied as JSON");
            }
            ui.close();
        }
        if pu::menu_item(ui, &t, None, "Show the code…", None, None, false, true).clicked() {
            show_code(app);
            ui.close();
        }
        // Read the selection again, not `has`: Cut and Delete above empty it in this same frame,
        // and the rest of the menu is still drawn after the click.
        if app.selection.is_empty() {
            return;
        }
        let first = app.selection[0].clone();
        let json = app.node_json(&first).cloned();
        let ty = json.as_ref().map(|j| doc::node_type(j).to_string()).unwrap_or_default();
        pu::menu_separator(ui, &t);
        if item(ui, "Bring forward", "Ctrl+]") {
            actions::reorder(app, true, false, now);
            ui.close();
        }
        if item(ui, "Bring to front", "") {
            actions::reorder(app, true, true, now);
            ui.close();
        }
        if item(ui, "Send backward", "Ctrl+[") {
            actions::reorder(app, false, false, now);
            ui.close();
        }
        if item(ui, "Send to back", "") {
            actions::reorder(app, false, true, now);
            ui.close();
        }
        pu::menu_separator(ui, &t);
        if item(ui, "Group", "Ctrl+G") {
            actions::group(app, false, now);
            ui.close();
        }
        if item(ui, "Frame selection", "Ctrl+Alt+G") {
            actions::group(app, true, now);
            ui.close();
        }
        if (ty == "group" || ty == "frame") && item(ui, "Ungroup", "Ctrl+⌫") {
            actions::ungroup(app, now);
            ui.close();
        }
        if ty == "frame" && json.as_ref().and_then(|j| j.get("layout")).and_then(|l| l.as_str()) == Some("none") || ty != "frame" {
            if item(ui, "Add flex layout", "Shift+A") {
                actions::add_layout(app, now);
                ui.close();
            }
        } else if item(ui, "Remove flex layout", "Alt+Shift+A") {
            actions::remove_layout(app, now);
            ui.close();
        }
        let reusable = json.as_ref().and_then(|j| j.get("reusable")).and_then(|v| v.as_bool()).unwrap_or(false);
        if ty == "ref" {
            if item(ui, "Detach instance", "") {
                app.checkpoint("", now);
                actions::detach_instance(app, &first);
                ui.close();
            }
        } else if item(ui, if reusable { "Detach component" } else { "Create component" }, "Ctrl+Alt+K") {
            actions::toggle_component(app, now);
            ui.close();
        }
        pu::menu_separator(ui, &t);
        if item(ui, "Flip horizontal", "Shift+H") {
            actions::flip(app, true, now);
            ui.close();
        }
        if item(ui, "Flip vertical", "Shift+V") {
            actions::flip(app, false, now);
            ui.close();
        }
        if item(ui, "Hide", "") {
            app.checkpoint("", now);
            for id in app.selection.clone() {
                app.edit_node(&id, |o| {
                    o.insert("enabled".into(), json!(false));
                });
            }
            ui.close();
        }
        if app.selection.len() == 1 && item(ui, "Rename…", "") {
            app.show_layers = true;
            app.reveal_in_layers(&first);
            let n = json.as_ref().map(doc::display_name).unwrap_or_default();
            app.renaming = Some((first.clone(), n));
            ui.close();
        }
        if item(ui, "Zoom to selection", "Shift+2") {
            app.zoom_to_selection();
            ui.close();
        }
        if item(ui, "Export…", "") {
            crate::files::open_export_dialog(app, ExportKind::Png);
            ui.close();
        }
    }
}

pub fn show_code(app: &mut App) {
    app.code_view = Some(crate::files::export_html(app, true, app.code_flavor));
}

// ------------------------------------------------------------------ layers

struct Row {
    id: String,
    depth: usize,
    name: String,
    kind: String,
    has_children: bool,
    expanded: bool,
    visible: bool,
    reusable: bool,
}

pub fn layers_panel(app: &mut App, ui: &mut egui::Ui) {
    let pal = app.palette();
    let now = App::now(ui.ctx());
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        ui.label(RichText::new("Layers").strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(8.0);
            if ui.small_button("Collapse").on_hover_text("Collapse every layer").clicked() {
                app.expanded.clear();
            }
        });
    });
    ui.add_space(4.0);
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().min.y, Stroke::new(1.0, pal.border));
    ui.add_space(4.0);

    let mut rows = Vec::new();
    fn walk(list: &[Value], depth: usize, expanded: &std::collections::HashSet<String>, out: &mut Vec<Row>) {
        for n in list.iter().rev() {
            let id = doc::node_id(n).to_string();
            let kids = n.get("children").and_then(|c| c.as_array());
            let has_children = kids.map(|k| !k.is_empty()).unwrap_or(false);
            let exp = expanded.contains(&id);
            out.push(Row {
                id: id.clone(),
                depth,
                name: doc::display_name(n),
                kind: doc::node_type(n).to_string(),
                has_children,
                expanded: exp,
                visible: n.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true),
                reusable: n.get("reusable").and_then(|r| r.as_bool()).unwrap_or(false),
            });
            if exp {
                if let Some(k) = kids {
                    walk(k, depth + 1, expanded, out);
                }
            }
        }
    }
    walk(app.doc.children(), 0, &app.expanded, &mut rows);
    if rows.is_empty() {
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Empty canvas.").color(pal.muted));
            ui.label(RichText::new("Pick a tool and draw.").color(pal.muted).small());
        });
        return;
    }

    enum Act {
        Select(String, bool),
        Toggle(String),
        Visibility(String),
        Rename(String, String),
        StartRename(String, String),
    }
    let mut acts = Vec::new();
    let row_h = 26.0;
    let renaming = app.renaming.clone();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, rows.len(), |ui, range| {
        for r in &rows[range] {
            let width = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
            // Keyed by the layer, so its right-click menu stays open while the list scrolls.
            let resp = ui.interact(rect, egui::Id::unique(("layer-row", &r.id)), Sense::click());
            if resp.secondary_clicked() && !app.selection.contains(&r.id) {
                // Like the canvas: the menu acts on the row under the pointer unless it's
                // already part of the selection.
                app.selection = vec![r.id.clone()];
            }
            let selected = app.selection.contains(&r.id);
            let hovered = resp.hovered() || app.hover.as_deref() == Some(r.id.as_str());
            let p = ui.painter();
            if selected {
                p.rect_filled(rect.shrink2(vec2(6.0, 1.0)), 6.0, SELECTION.gamma_multiply(if pal.dark { 0.45 } else { 0.14 }));
            } else if hovered {
                p.rect_filled(rect.shrink2(vec2(6.0, 1.0)), 6.0, pal.accent_bg);
            }
            let x0 = rect.min.x + 12.0 + r.depth as f32 * 14.0;
            // Disclosure arrow.
            let arrow = Rect::from_center_size(pos2(x0 + 5.0, rect.center().y), vec2(12.0, 12.0));
            if r.has_children {
                let c = pal.muted;
                let pts = if r.expanded {
                    vec![pos2(arrow.min.x + 2.0, arrow.min.y + 4.0), pos2(arrow.max.x - 2.0, arrow.min.y + 4.0), pos2(arrow.center().x, arrow.max.y - 3.0)]
                } else {
                    vec![pos2(arrow.min.x + 4.0, arrow.min.y + 2.0), pos2(arrow.max.x - 3.0, arrow.center().y), pos2(arrow.min.x + 4.0, arrow.max.y - 2.0)]
                };
                p.add(egui::Shape::convex_polygon(pts, c, Stroke::NONE));
            }
            let kind = if r.reusable { "component" } else { r.kind.as_str() };
            let gcol = if r.kind == "ref" { theme::INSTANCE } else if r.reusable { theme::COMPONENT } else { pal.muted };
            glyph(p, Rect::from_center_size(pos2(x0 + 22.0, rect.center().y), vec2(15.0, 15.0)), kind, gcol);
            let text_col = if r.visible { pal.text } else { pal.muted };
            let name_rect = Rect::from_min_max(pos2(x0 + 34.0, rect.min.y), pos2(rect.max.x - 30.0, rect.max.y));
            if let Some((rid, buf)) = renaming.as_ref().filter(|(rid, _)| *rid == r.id) {
                let mut b = buf.clone();
                let te = ui.put(name_rect.shrink2(vec2(0.0, 3.0)), egui::TextEdit::singleline(&mut b));
                te.request_focus();
                if te.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    acts.push(Act::Rename(rid.clone(), b));
                } else {
                    acts.push(Act::StartRename(rid.clone(), b));
                }
            } else {
                let mut job = egui::text::LayoutJob::simple_singleline(r.name.clone(), egui::FontId::proportional(12.5), text_col);
                job.wrap = egui::text::TextWrapping::truncate_at_width(name_rect.width());
                let galley = ui.painter().layout_job(job);
                let galley_h = galley.size().y;
                ui.painter().with_clip_rect(name_rect).galley(pos2(name_rect.min.x, rect.center().y - galley_h / 2.0), galley, text_col);
            }
            // Visibility toggle (shown on hover, or when hidden).
            let eye = Rect::from_center_size(pos2(rect.max.x - 18.0, rect.center().y), vec2(16.0, 16.0));
            if hovered || !r.visible {
                glyph(ui.painter(), eye, if r.visible { "eye" } else { "eye-off" }, pal.muted);
            }
            if resp.clicked() {
                let pos = ui.input(|i| i.pointer.interact_pos()).unwrap_or_default();
                if r.has_children && arrow.expand(4.0).contains(pos) {
                    acts.push(Act::Toggle(r.id.clone()));
                } else if eye.expand(3.0).contains(pos) {
                    acts.push(Act::Visibility(r.id.clone()));
                } else {
                    let shift = ui.input(|i| i.modifiers.shift);
                    acts.push(Act::Select(r.id.clone(), shift));
                }
            }
            if resp.double_clicked() {
                acts.push(Act::StartRename(r.id.clone(), r.name.clone()));
            }
            if resp.hovered() {
                app.hover = Some(r.id.clone());
            }
            // The canvas's right-click menu, on the layer's row.
            context_menu(app, &resp, false);
        }
    });
    for a in acts {
        match a {
            // Picking an interaction's target: a hidden layer can only be clicked here.
            Act::Select(id, _) if app.link_pick.is_some() => app.finish_link(&id, now),
            Act::Select(id, shift) => {
                if shift {
                    if let Some(i) = app.selection.iter().position(|s| *s == id) {
                        app.selection.remove(i);
                    } else {
                        app.selection.push(id);
                    }
                } else {
                    app.selection = vec![id];
                }
            }
            Act::Toggle(id) => {
                if !app.expanded.remove(&id) {
                    app.expanded.insert(id);
                }
            }
            Act::Visibility(id) => {
                app.checkpoint("", now);
                app.edit_node(&id, |o| {
                    let v = o.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true);
                    if v {
                        o.insert("enabled".into(), json!(false));
                    } else {
                        o.remove("enabled");
                    }
                });
            }
            Act::StartRename(id, b) => app.renaming = Some((id, b)),
            Act::Rename(id, b) => {
                app.renaming = None;
                let b = b.trim().to_string();
                if !b.is_empty() {
                    app.checkpoint("", now);
                    app.edit_node(&id, |o| {
                        o.insert("name".into(), json!(b));
                    });
                }
            }
        }
    }
}

// ------------------------------------------------------------------ properties

pub use crate::sidebar::properties_panel;

/// The top bar's Export menu (the sidebar's Export section with nothing selected, moved here).
fn export_menu(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let n = app.selection.len();
    let what = if n == 0 { "Whole canvas".to_string() } else { format!("{n} selected layer{}", if n == 1 { "" } else { "s" }) };
    ui.label(RichText::new(what).weak().small());
    ui.separator();
    for (label, k) in [("PNG…", ExportKind::Png), ("JPEG…", ExportKind::Jpeg), ("SVG…", ExportKind::Svg), ("HTML…", ExportKind::Html)] {
        if ui.button(label).clicked() {
            crate::files::open_export_dialog(app, k);
            ui.close();
        }
    }
    ui.separator();
    // (A picture is drawn by the desktop app, whose clipboard is another computer's.)
    if app.client.is_none() && ui.button("Copy as PNG").clicked() {
        crate::files::copy_png(app);
        ui.close();
    }
    for flavor in [crate::export::Flavor::Css, crate::export::Flavor::Tailwind] {
        if ui.button(format!("Copy {}", flavor.label())).clicked() {
            let html = crate::files::export_html(app, app.code_scaffold, flavor);
            ctx.copy_text(html);
            app.notify(&ctx, format!("Copied {}", flavor.label()));
            ui.close();
        }
    }
    if ui.button("Copy JSON").clicked() {
        let text = if app.selection.is_empty() { serde_json::to_string_pretty(&Value::Object(app.doc.json.clone())).ok() } else { actions::copy_text(app) };
        if let Some(t) = text {
            ctx.copy_text(t);
            app.notify(&ctx, "Copied JSON");
        }
        ui.close();
    }
}

// ------------------------------------------------------------------ floating islands

fn island_frame(pal: &theme::Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(pal.island)
        .corner_radius(12)
        .stroke(Stroke::new(1.0, pal.border))
        .inner_margin(egui::Margin::same(4))
        .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if pal.dark { 90 } else { 28 }) })
}

/// A 30 px panel toggle of the tool island: highlighted while its panel shows. Returns its
/// rect, response and the colour to draw its icon in.
fn panel_toggle(ui: &mut egui::Ui, on: bool) -> (Rect, egui::Response, Color32) {
    let (rect, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let v = ui.visuals();
    let fg = v.override_text_color.unwrap_or(v.text_color());
    if on {
        ui.painter().rect_filled(rect, 7.0, SELECTION.gamma_multiply(if v.dark_mode { 0.5 } else { 0.14 }));
        ui.painter().rect_stroke(rect, 7.0, Stroke::new(1.0, SELECTION.gamma_multiply(0.6)), StrokeKind::Inside);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, 7.0, v.widgets.hovered.weak_bg_fill);
    }
    (rect, resp, if on { SELECTION } else { fg })
}

pub fn tool_island(app: &mut App, ui: &mut egui::Ui) {
    let pal = app.palette();
    let now = App::now(ui.ctx());
    let pos = app.canvas_rect.min + vec2(10.0, 10.0);
    egui::Area::new(egui::Id::unique("tool-island")).order(egui::Order::Middle).fixed_pos(pos).show(ui.ctx(), |ui| {
        island_frame(&pal).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
            ui.vertical(|ui| {
                // AI chat toggle, above the layers one and drawn the same way (person's request).
                let (rect, resp, c) = panel_toggle(ui, app.ai.open);
                crate::prompt_ui::icon(ui.painter(), crate::prompt_ui::Icon::Sparkle, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), c);
                if resp.on_hover_text(if app.ai.open { "Hide AI chat" } else { "Show AI chat" }).clicked() {
                    app.ai.open = !app.ai.open;
                }
                // Left sidebar (layers) toggle, moved here from the top bar.
                let (rect, resp, c) = panel_toggle(ui, app.show_layers);
                let ir = Rect::from_center_size(rect.center(), vec2(15.0, 13.0));
                ui.painter().rect_stroke(ir, 2.5, Stroke::new(1.4, c), StrokeKind::Middle);
                ui.painter().line_segment([pos2(ir.min.x + 5.0, ir.min.y), pos2(ir.min.x + 5.0, ir.max.y)], Stroke::new(1.4, c));
                if resp.on_hover_text(if app.show_layers { "Hide left sidebar" } else { "Show left sidebar (layers)" }).clicked() {
                    app.show_layers = !app.show_layers;
                }
                let (r, _) = ui.allocate_exact_size(vec2(30.0, 5.0), Sense::hover());
                ui.painter().hline(r.x_range().shrink(6.0), r.center().y, Stroke::new(1.0, pal.border));
                let groups: [&[Tool]; 4] = [&[Tool::Move, Tool::Scale], &[Tool::Frame, Tool::Rect, Tool::Ellipse, Tool::Polygon, Tool::Icon], &[Tool::Pen, Tool::Text, Tool::Note], &[Tool::Hand]];
                for (gi, g) in groups.iter().enumerate() {
                    if gi > 0 {
                        let (r, _) = ui.allocate_exact_size(vec2(30.0, 5.0), Sense::hover());
                        ui.painter().hline(r.x_range().shrink(6.0), r.center().y, Stroke::new(1.0, pal.border));
                    }
                    for t in g.iter() {
                        let tip = if t.key().is_empty() { t.label().to_string() } else { format!("{}   {}", t.label(), t.key()) };
                        if icon_button(ui, tool_glyph(*t), app.tool == *t, &tip).clicked() {
                            crate::shortcuts::set_tool(app, *t, now);
                        }
                    }
                }
                // Document-wide panels, floating beside the island (they replaced the sidebar's
                // Document / Theme / Variables sections).
                let (r, _) = ui.allocate_exact_size(vec2(30.0, 5.0), Sense::hover());
                ui.painter().hline(r.x_range().shrink(6.0), r.center().y, Stroke::new(1.0, pal.border));
                use crate::varpanel::Floating;
                for (which, name, tip) in [(Floating::Variables, "variables", "Variables"), (Floating::Theme, "theme", "Theme")] {
                    let on = app.floating == Some(which);
                    if icon_button(ui, name, on, tip).clicked() {
                        app.floating = if on { None } else { Some(which) };
                    }
                }
            });
        });
    });
    // While drawing a path, a small side panel says how to finish.
    if app.tool == Tool::Pen && !app.pen_points.is_empty() {
        egui::Area::new(egui::Id::unique("pen-hint")).order(egui::Order::Middle).fixed_pos(pos + vec2(52.0, 0.0)).show(ui.ctx(), |ui| {
            island_frame(&pal).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Click to add points · click the first point to close").small());
                    if ui.button("Done ↵").clicked() {
                        app.finish_pen(false, now);
                    }
                });
            });
        });
    }
}

pub fn zoom_island(app: &mut App, ui: &mut egui::Ui) {
    let pal = app.palette();
    let pos = app.canvas_rect.max - vec2(8.0, 8.0);
    egui::Area::new(egui::Id::unique("zoom-island")).order(egui::Order::Middle).pivot(Align2::RIGHT_BOTTOM).fixed_pos(pos).show(ui.ctx(), |ui| {
        island_frame(&pal).inner_margin(egui::Margin::same(2)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                if ui.add(egui::Button::new("−").frame(false).min_size(vec2(24.0, 22.0))).on_hover_text("Zoom out (Ctrl -)").clicked() {
                    app.zoom_out();
                }
                let label = format!("{}%", (app.zoom * 100.0).round() as i64);
                ui.menu_button(label, |ui| {
                    if ui.button("Zoom in").clicked() {
                        app.zoom_in();
                    }
                    if ui.button("Zoom out").clicked() {
                        app.zoom_out();
                    }
                    if ui.button("Zoom to fit      Shift 1").clicked() {
                        app.zoom_to_fit();
                    }
                    if ui.button("Zoom to selection  Shift 2").clicked() {
                        app.zoom_to_selection();
                    }
                    ui.separator();
                    for (l, z) in [("Zoom to 50%", 0.5), ("Zoom to 100%", 1.0), ("Zoom to 200%", 2.0)] {
                        if ui.button(l).clicked() {
                            app.set_zoom_centered(z);
                        }
                    }
                });
                if ui.add(egui::Button::new("+").frame(false).min_size(vec2(24.0, 22.0))).on_hover_text("Zoom in (Ctrl +)").clicked() {
                    app.zoom_in();
                }
            });
        });
    });
}

// ------------------------------------------------------------------ dialogs

pub fn dialogs(app: &mut App, ctx: &egui::Context) {
    crate::fontui::custom_fonts_window(app, ctx);
    file_dialog(app, ctx);
    if app.show_shortcuts {
        let mut open = true;
        egui::Window::new("Keyboard shortcuts").order(egui::Order::Foreground).open(&mut open).collapsible(false).resizable(true).default_width(420.0).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                let mut group = "";
                egui::Grid::new("shortcuts").num_columns(2).spacing(vec2(24.0, 4.0)).show(ui, |ui| {
                    for (g, a, k) in crate::shortcuts::SHORTCUTS {
                        if *g != group {
                            group = g;
                            ui.label(RichText::new(*g).strong());
                            ui.end_row();
                        }
                        ui.label(*a);
                        ui.label(RichText::new(*k).monospace().small());
                        ui.end_row();
                    }
                });
            });
        });
        if !open {
            app.show_shortcuts = false;
        }
    }
    if let Some(code) = app.code_view.clone() {
        let mut open = true;
        egui::Window::new(format!("Code — {}", app.code_flavor.label())).id(egui::Id::unique("code-view")).order(egui::Order::Foreground).open(&mut open).collapsible(false).resizable(true).default_size(vec2(620.0, 520.0)).pivot(Align2::CENTER_CENTER).default_pos(ctx.content_rect().center()).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(code.clone());
                    app.notify(ctx, format!("Copied {}", app.code_flavor.label()));
                }
                if ui.button("Save as HTML…").clicked() {
                    crate::files::open_export_dialog(app, ExportKind::Html);
                }
                ui.label(RichText::new(if app.selection.is_empty() { "Whole canvas" } else { "Selected layers" }).weak());
            });
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                let mut s = code.as_str();
                ui.add(egui::TextEdit::multiline(&mut s).code_editor().desired_width(f32::INFINITY));
            });
        });
        if !open {
            app.code_view = None;
        }
    }
}

fn file_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(d) = app.dialog.as_mut() else { return };
    let (title, exts, action): (&str, Vec<&str>, &str) = match &d.kind {
        DialogKind::Open => ("Open a design file", vec![".plm", ".pen", ".json"], "Open"),
        DialogKind::Attach => ("Attach to the chat", vec![".png", ".jpg", ".jpeg", ".webp", ".gif", ".md", ".txt", ".json", ".html", ".css", ".csv"], "Attach"),
        DialogKind::SaveDoc => ("Save design file", crate::doc::EXTS.to_vec(), "Save"),
        DialogKind::FontFile(_) => ("Choose font file", vec![".ttf", ".otf", ".woff", ".woff2"], "Import"),
        DialogKind::Export(k) => (
            "Export",
            vec![match k {
                ExportKind::Png => ".png",
                ExportKind::Jpeg => ".jpg",
                ExportKind::Svg => ".svg",
                ExportKind::Html => ".html",
            }],
            "Export",
        ),
    };
    // The folder shown: this computer's, or in a browser client the desktop's, which the
    // desktop app lists (and says where to start, before any folder is named).
    let remote = app.client.is_some();
    let folder: Option<std::sync::Arc<crate::client::Folder>> = if remote {
        let asked = crate::client::folder(ctx, &d.dir.to_string_lossy(), &exts);
        if let Some(f) = asked.as_ref().filter(|f| d.dir.as_os_str().is_empty() && !f.dir.is_empty()) {
            d.dir = std::path::PathBuf::from(&f.dir);
        }
        asked
    } else {
        let entries = crate::files::list_dir(&d.dir, &exts).into_iter().map(|(name, is_dir)| (d.dir.join(&name).display().to_string(), name, is_dir)).map(|(path, name, is_dir)| (name, is_dir, path)).collect();
        Some(std::sync::Arc::new(crate::client::Folder { dir: d.dir.display().to_string(), parent: d.dir.parent().map(|p| p.display().to_string()), entries, error: None }))
    };
    let mut open = true;
    // The file chosen: its folder and name (a client names it to the desktop app that way).
    let mut go: Option<String> = None;
    let mut cancel = false;
    egui::Window::new(title).order(egui::Order::Foreground).open(&mut open).collapsible(false).resizable(false).default_width(480.0).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
        ui.horizontal(|ui| {
            if ui.button("⬆ Up").clicked() {
                if let Some(p) = folder.as_ref().and_then(|f| f.parent.as_ref()) {
                    d.dir = std::path::PathBuf::from(p);
                }
            }
            let mut s = d.dir.display().to_string();
            if ui.add(egui::TextEdit::singleline(&mut s).desired_width(f32::INFINITY)).changed() {
                d.dir = std::path::PathBuf::from(s);
            }
        });
        if remote {
            ui.label(RichText::new("The folders of the computer Plume is open on.").small().weak());
        }
        ui.add_space(4.0);
        egui::Frame::new().stroke(Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)).corner_radius(6).inner_margin(4).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                let Some(f) = folder.as_ref() else {
                    ui.label(RichText::new("Asking Plume on the desktop…").weak());
                    return;
                };
                if f.entries.is_empty() {
                    ui.label(RichText::new(f.error.as_deref().unwrap_or("Nothing here")).weak());
                }
                for (name, is_dir, path) in &f.entries {
                    let label = if *is_dir { format!("📁 {name}") } else { format!("📄 {name}") };
                    let r = ui.selectable_label(!is_dir && d.name == *name, label);
                    if r.clicked() {
                        if *is_dir {
                            d.dir = std::path::PathBuf::from(path);
                        } else {
                            d.name = name.clone();
                        }
                    }
                    if r.double_clicked() && !is_dir {
                        go = Some(name.clone());
                    }
                }
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("File name");
            let r = ui.add(egui::TextEdit::singleline(&mut d.name).desired_width(260.0));
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !d.name.is_empty() {
                go = Some(d.name.clone());
            }
        });
        if let Some(e) = &d.error {
            ui.colored_label(Color32::from_rgb(0xdc, 0x26, 0x26), e);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!d.name.is_empty(), egui::Button::new(action)).clicked() {
                go = Some(d.name.clone());
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
    });
    if !open || cancel {
        app.dialog = None;
        return;
    }
    if let (Some(name), true) = (go.clone(), remote) {
        return remote_file_chosen(app, ctx, &name, folder.as_deref());
    }
    if let Some(path) = go.map(|name| d.dir.join(name)) {
        let kind = match &app.dialog.as_ref().unwrap().kind {
            DialogKind::Open => 0,
            DialogKind::SaveDoc => 1,
            DialogKind::Attach => 99,
            DialogKind::FontFile(_) => 98,
            DialogKind::Export(k) => 2 + *k as u8,
        };
        match kind {
            98 => {
                let row = match &app.dialog.as_ref().unwrap().kind {
                    DialogKind::FontFile(i) => *i,
                    _ => 0,
                };
                if path.is_file() {
                    app.dialog = None;
                    crate::fontui::imported(app, row, &path);
                } else if let Some(d) = app.dialog.as_mut() {
                    d.error = Some("That file doesn't exist".into());
                }
            }
            99 => {
                if path.is_file() {
                    app.dialog = None;
                    app.attach(&path);
                } else if let Some(d) = app.dialog.as_mut() {
                    d.error = Some("That file doesn't exist".into());
                }
            }
            0 => {
                if path.is_file() {
                    app.dialog = None;
                    crate::files::open_path(app, ctx, &path);
                } else if let Some(d) = app.dialog.as_mut() {
                    d.error = Some("That file doesn't exist".into());
                }
            }
            1 => {
                app.dialog = None;
                crate::files::save_to(app, ctx, &path);
            }
            _ => {
                let k = match &app.dialog.as_ref().unwrap().kind {
                    DialogKind::Export(k) => *k,
                    _ => ExportKind::Png,
                };
                app.dialog = None;
                if let Err(e) = crate::files::export_to(app, ctx, k, &path) {
                    app.notify(ctx, e);
                }
            }
        }
    }
}

/// In a browser client: the person chose `name` in the desktop's folder the dialog shows.
/// The desktop app is asked to open it, save there or export there; a file for the chat is
/// noted by where it is, and read there when the message is sent.
fn remote_file_chosen(app: &mut App, ctx: &egui::Context, name: &str, folder: Option<&crate::client::Folder>) {
    let Some(d) = app.dialog.take() else { return };
    let dir = d.dir.display().to_string();
    match &d.kind {
        DialogKind::Open => {
            app.asked(|| json!({"cmd": "open", "dir": dir, "name": name}));
        }
        DialogKind::SaveDoc => {
            app.asked(|| json!({"cmd": "save_as", "dir": dir, "name": name}));
        }
        DialogKind::Attach | DialogKind::FontFile(_) => {
            // Only a file the desktop app listed: where it is comes with the listing.
            match folder.and_then(|f| f.entries.iter().find(|(n, is_dir, _)| n == name && !is_dir)) {
                Some((_, _, path)) if matches!(d.kind, DialogKind::Attach) => app.attach(std::path::Path::new(path)),
                Some(_) => {}
                None => app.dialog = Some(crate::app::FileDialog { error: Some("That file doesn't exist".into()), ..d }),
            }
        }
        DialogKind::Export(k @ (ExportKind::Svg | ExportKind::Html)) => {
            // Text the client writes itself, with its own code settings; the desktop app
            // puts it in the file.
            let text = if *k == ExportKind::Svg { crate::export::to_svg(&crate::files::export_nodes(app)) } else { crate::files::export_html(app, true, app.code_flavor) };
            app.asked(|| json!({"cmd": "export.text", "dir": dir, "name": name, "ext": k.ext(), "text": text}));
        }
        DialogKind::Export(k) => {
            // A picture is drawn by the desktop app, of the layers selected here.
            let kind = if *k == ExportKind::Jpeg { "jpeg" } else { "png" };
            let cmd = json!({"cmd": "export.picture", "dir": dir, "name": name, "kind": kind, "ids": app.selection, "scale": app.shot_scale});
            app.asked(|| cmd);
        }
    }
    let _ = ctx;
}

pub fn toast(app: &mut App, ctx: &egui::Context) {
    let Some((msg, t0)) = app.toast.clone() else { return };
    let now = App::now(ctx);
    let t0 = if t0 == 0.0 {
        app.toast = Some((msg.clone(), now));
        now
    } else {
        t0
    };
    if now - t0 > 3.5 {
        app.toast = None;
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    let pal = app.palette();
    let pos = pos2(app.canvas_rect.center().x, app.canvas_rect.max.y - 16.0);
    egui::Area::new(egui::Id::unique("toast")).order(egui::Order::Tooltip).pivot(Align2::CENTER_BOTTOM).fixed_pos(pos).show(ctx, |ui| {
        egui::Frame::new().fill(pal.text).corner_radius(8).inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
            ui.label(RichText::new(msg).color(pal.panel));
        });
    });
}

#[allow(dead_code)]
fn unused(_: Pos2) -> String {
    fmt_num(0.0)
}
