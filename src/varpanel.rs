//! The floating Variables and Theme panels, opened from the tool island (they replace the
//! Document / Theme / Variables sections the right sidebar showed with nothing selected).
//!
//! Variables is a table: one row per variable, one column per value of the
//! chosen theme axis ("Mode": Light, Dark...), each cell the value that theme uses. Document
//! format (see guide.rs): `"variables": { "--name": { "type": "color", "value": V } }` where V is a
//! plain value (every theme) or a list of `{ "value": v, "theme": { "Axis": "Value" } }` entries,
//! an entry without `theme` being the default. The first value of an axis is its default.

use crate::app::App;
use crate::model::{color_to_hex, parse_color, pick_theme_value};
use crate::prompt_ui::{self as pu, Icon};
use eframe::egui::{self, vec2, Color32, Rect, RichText, Sense, Stroke};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Floating {
    Variables,
    Theme,
}

/// What a cell edit changes: the whole variable (no themes) or one value of an axis.
struct Column<'a> {
    axis: &'a str,
    value: &'a str,
    is_default: bool,
}

fn object_mut<'a>(doc: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    if !doc.get(key).is_some_and(|v| v.is_object()) {
        doc.insert(key.to_string(), json!({}));
    }
    doc.get_mut(key).and_then(|v| v.as_object_mut()).expect("just made")
}

fn vars_mut(app: &mut App) -> &mut Map<String, Value> {
    object_mut(&mut app.doc.json, "variables")
}

fn themes_mut(app: &mut App) -> &mut Map<String, Value> {
    object_mut(&mut app.doc.json, "themes")
}

/// The value a variable has in one column.
fn cell_value(var: &Value, col: Option<&Column>) -> Value {
    match (var.get("value"), col) {
        (Some(Value::Array(entries)), Some(c)) => {
            let theme: HashMap<String, String> = [(c.axis.to_string(), c.value.to_string())].into();
            pick_theme_value(entries, &theme)
        }
        (Some(Value::Array(entries)), None) => entries.iter().find(|e| e.get("theme").is_none()).or(entries.first()).and_then(|e| e.get("value")).cloned().unwrap_or(Value::Null),
        (Some(v), _) => v.clone(),
        (None, _) => Value::Null,
    }
}

/// Set a variable's value in one column, leaving the other columns as they were.
fn set_cell(var: &mut Value, col: Option<&Column>, axis_values: &[String], v: Value) {
    let Some(c) = col else {
        match var.get_mut("value") {
            Some(Value::Array(entries)) => match entries.iter_mut().find(|e| e.get("theme").is_none()) {
                Some(e) => e["value"] = v,
                None => entries.insert(0, json!({ "value": v })),
            },
            _ => var["value"] = v,
        }
        return;
    };
    // A plain value applies to every column: spell the others out first, so only this one changes.
    if !matches!(var.get("value"), Some(Value::Array(_))) {
        let old = var.get("value").cloned().unwrap_or(Value::Null);
        let mut entries = vec![json!({ "value": old })];
        for other in axis_values.iter().skip(1) {
            entries.push(json!({ "value": old, "theme": { c.axis: other } }));
        }
        var["value"] = Value::Array(entries);
    }
    let Some(Value::Array(entries)) = var.get_mut("value") else { return };
    let exact = |e: &Value| e.get("theme").and_then(|t| t.as_object()).is_some_and(|t| t.len() == 1 && t.get(c.axis).and_then(|x| x.as_str()) == Some(c.value));
    if let Some(e) = entries.iter_mut().find(|e| exact(e)) {
        e["value"] = v;
    } else if c.is_default {
        match entries.iter_mut().find(|e| e.get("theme").is_none()) {
            Some(e) => e["value"] = v,
            None => entries.insert(0, json!({ "value": v })),
        }
    } else {
        entries.push(json!({ "value": v, "theme": { c.axis: c.value } }));
    }
}

/// Every string `$old` in the document becomes `$new` (a renamed variable).
fn rename_refs(v: &mut Value, old: &str, new: &str) {
    match v {
        Value::String(s) if s.strip_prefix('$') == Some(old) => *s = format!("${new}"),
        Value::Array(a) => a.iter_mut().for_each(|x| rename_refs(x, old, new)),
        Value::Object(o) => o.values_mut().for_each(|x| rename_refs(x, old, new)),
        _ => {}
    }
}

/// Every theme entry naming `axis` (optionally only `= value`): renamed, or dropped when `to` is None.
fn retheme(vars: &mut Map<String, Value>, axis: &str, value: Option<&str>, to: Option<(&str, Option<&str>)>) {
    for var in vars.values_mut() {
        let Some(Value::Array(entries)) = var.get_mut("value") else { continue };
        entries.retain_mut(|e| {
            let Some(Value::Object(t)) = e.get_mut("theme") else { return true };
            let Some(cur) = t.get(axis).and_then(|x| x.as_str()).map(String::from) else { return true };
            if value.is_some_and(|v| v != cur) {
                return true;
            }
            match to {
                None => false,
                Some((new_axis, new_value)) => {
                    let val = t.remove(axis).unwrap_or(Value::Null);
                    t.insert(new_axis.to_string(), new_value.map(|v| json!(v)).unwrap_or(val));
                    true
                }
            }
        });
    }
}

fn unique(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base} {n}")).find(|n| !taken(n)).unwrap_or_else(|| base.to_string())
}

fn frame(t: &pu::Tone) -> egui::Frame {
    egui::Frame::new()
        .fill(t.card)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(12)
        .inner_margin(egui::Margin::same(0))
        .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 24, spread: 0, color: Color32::from_black_alpha(if t.dark { 110 } else { 34 }) })
}

/// Draw whichever floating panel is open, beside the tool island.
pub fn floating_panels(app: &mut App, ui: &mut egui::Ui) {
    let Some(which) = app.floating else { return };
    let ctx = ui.ctx().clone();
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && ctx.memory(|m| m.focused().is_none()) {
        app.floating = None;
        return;
    }
    let t = pu::tone(&app.palette());
    let pos = app.canvas_rect.min + vec2(58.0, 10.0);
    let max_h = (app.canvas_rect.height() - 20.0).max(200.0);
    let max_w = (app.canvas_rect.width() - 70.0).max(280.0);
    egui::Area::new(egui::Id::unique("floating-panel")).order(egui::Order::Middle).fixed_pos(pos).show(&ctx, |ui| {
        frame(&t).show(ui, |ui| {
            ui.set_max_height(max_h);
            match which {
                Floating::Variables => variables(app, ui, &t, max_w, max_h),
                Floating::Theme => theme(app, ui, &t),
            }
        });
    });
}

fn close_button(app: &mut App, ui: &mut egui::Ui, t: &pu::Tone) {
    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6.0, t.hover);
    }
    pu::icon(ui.painter(), Icon::X, r.shrink(6.0), if resp.hovered() { t.fg } else { t.muted_fg });
    if resp.on_hover_text("Close (Esc)").clicked() {
        app.floating = None;
    }
}

// ------------------------------------------------------------------ Theme

fn theme(app: &mut App, ui: &mut egui::Ui, t: &pu::Tone) {
    ui.set_width(280.0);
    egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 8, top: 8, bottom: 12 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Theme").size(13.0).family(egui::FontFamily::Name("w500".into())).color(t.fg));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| close_button(app, ui, t));
        });
        ui.label(RichText::new("Which theme the canvas shows. Variables can take a different value in each.").size(11.5).color(t.muted_fg));
        ui.add_space(8.0);
        let themes = app.doc.themes();
        if themes.is_empty() {
            ui.label(RichText::new("This document has no themes yet.").size(12.0).color(t.muted_fg));
            ui.add_space(6.0);
            if ui.button("Add a Light / Dark theme").clicked() {
                let now = App::now(ui.ctx());
                app.checkpoint("", now);
                themes_mut(app).insert("Mode".into(), json!(["Light", "Dark"]));
                app.theme_sel.insert("Mode".into(), "Light".into());
                app.touch();
            }
            return;
        }
        for (axis, vals) in &themes {
            ui.label(RichText::new(axis).size(11.5).color(t.muted_fg));
            let cur = app.theme_sel.get(axis).cloned().unwrap_or_default();
            // One row per value, top to bottom; the shown one has a check.
            ui.spacing_mut().item_spacing.y = 1.0;
            for v in vals {
                if pu::menu_item(ui, t, None, v, None, None, *v == cur, true).clicked() && *v != cur {
                    app.theme_sel.insert(axis.clone(), v.clone());
                }
            }
            ui.add_space(8.0);
        }
        ui.add_space(2.0);
        if ui.add(egui::Button::new(RichText::new("Edit variables…").size(12.0)).frame_when_inactive(false)).clicked() {
            app.floating = Some(Floating::Variables);
        }
    });
}

// ------------------------------------------------------------------ Variables

enum Change {
    Cell { name: String, col: Option<(String, String, bool)>, value: Value },
    Rename { old: String, new: String },
    Duplicate(String),
    Delete(String),
    Add(&'static str),
    AddAxis,
    RenameAxis { old: String, new: String },
    AddValue(String),
    RenameValue { axis: String, old: String, new: String },
    DeleteValue { axis: String, value: String },
}

fn variables(app: &mut App, ui: &mut egui::Ui, t: &pu::Tone, max_w: f32, max_h: f32) {
    let themes = app.doc.themes();
    // The axis whose values are the columns.
    if app.var_axis.as_ref().is_none_or(|a| !themes.iter().any(|(k, _)| k == a)) {
        app.var_axis = themes.first().map(|(k, _)| k.clone());
    }
    let axis = app.var_axis.clone();
    let axis_values: Vec<String> = axis.as_ref().and_then(|a| themes.iter().find(|(k, _)| k == a)).map(|(_, v)| v.clone()).unwrap_or_default();
    let cols = axis_values.len().max(1);
    let name_w = 200.0;
    let cell_w = 150.0;
    let width = (name_w + cell_w * cols as f32 + 80.0).clamp(420.0, max_w);
    ui.set_width(width);
    let vars: Vec<(String, Value)> = app.doc.variables().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    let mut changes: Vec<Change> = vec![];
    let mut key = String::new();

    // Header: axis dropdown, + new axis, close.
    egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 6, bottom: 6 }).show(ui, |ui| {
        ui.horizontal(|ui| {
            match &axis {
                Some(a) => {
                    // The title: a dropdown whose only action is Rename (plus the other axes, when
                    // there are several); Rename turns the title itself into a field, Enter keeps it.
                    let edit_id = egui::Id::unique("axis-rename-edit");
                    match ui.data(|d| d.get_temp::<String>(edit_id)) {
                        Some(mut buf) => {
                            let font = egui::FontId::proportional(13.0);
                            let w = ui.painter().layout_no_wrap(buf.clone(), font.clone(), t.fg).size().x.max(80.0) + 24.0;
                            // Drawn as an input in place of the title: ring-coloured border, same text size.
                            let te = egui::Frame::new()
                                .fill(t.card)
                                .stroke(Stroke::new(1.0, t.ring))
                                .corner_radius(8)
                                .inner_margin(egui::Margin::symmetric(9, 6))
                                .show(ui, |ui| ui.add(egui::TextEdit::singleline(&mut buf).id(egui::Id::unique("axis-rename-input")).font(font).text_color(t.fg).frame(egui::Frame::NONE).desired_width(w.min(260.0))))
                                .inner
                                .on_hover_text("Enter to rename, Esc to cancel");
                            if te.lost_focus() {
                                let cancel = ui.input(|i| i.key_pressed(egui::Key::Escape));
                                let new = buf.trim().to_string();
                                if !cancel && !new.is_empty() && new != *a {
                                    changes.push(Change::RenameAxis { old: a.clone(), new });
                                }
                                ui.data_mut(|d| d.remove::<String>(edit_id));
                            } else {
                                if !te.has_focus() {
                                    te.request_focus();
                                }
                                ui.data_mut(|d| d.insert_temp(edit_id, buf));
                            }
                        }
                        None => {
                            let r = pu::text_button(ui, t, None, a, None, true, false, 220.0).on_hover_text("Theme axis shown as columns");
                            let mut rename = false;
                            egui::Popup::menu(&r).frame(pu::menu_frame(t)).width(180.0).show(|ui| {
                                ui.set_width(180.0);
                                if themes.len() > 1 {
                                    for (k, _) in &themes {
                                        if pu::menu_item(ui, t, None, k, None, None, Some(k) == axis.as_ref(), true).clicked() {
                                            app.var_axis = Some(k.clone());
                                        }
                                    }
                                    pu::menu_separator(ui, t);
                                }
                                if pu::menu_item(ui, t, None, "Rename", None, None, false, true).clicked() {
                                    rename = true;
                                }
                            });
                            if rename {
                                ui.data_mut(|d| d.insert_temp(edit_id, a.clone()));
                            }
                        }
                    }
                }
                None => {
                    ui.add_space(6.0);
                    ui.label(RichText::new("Variables").size(13.0).family(egui::FontFamily::Name("w500".into())).color(t.fg));
                }
            }
            if pu::icon_button(ui, t, Icon::Plus, false).on_hover_text("New theme axis (columns such as Light / Dark)").clicked() {
                changes.push(Change::AddAxis);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| close_button(app, ui, t));
        });
    });
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().min.y, Stroke::new(1.0, t.border));

    let col_info: Vec<(String, bool)> = axis_values.iter().enumerate().map(|(i, v)| (v.clone(), i == 0)).collect();
    egui::ScrollArea::both().max_height(max_h - 110.0).auto_shrink([false, true]).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 4 }).show(ui, |ui| {
            egui::Grid::new("variables-grid").spacing(vec2(10.0, 8.0)).min_col_width(40.0).show(ui, |ui| {
                // Column headers.
                ui.label(RichText::new("Name").size(12.0).family(egui::FontFamily::Name("w500".into())).color(t.fg));
                if let Some(a) = &axis {
                    for (v, is_default) in &col_info {
                        let r = ui.add(egui::Label::new(RichText::new(v).size(12.0).family(egui::FontFamily::Name("w500".into())).color(t.fg)).sense(Sense::click()));
                        let r = r.on_hover_text(if *is_default { "Default value of this axis. Click to rename." } else { "Click to rename or delete" });
                        let id = egui::Id::unique(("col-rename", a, v));
                        let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| v.clone());
                        egui::Popup::menu(&r).frame(pu::menu_frame(t)).width(200.0).show(|ui| {
                            ui.set_width(200.0);
                            ui.horizontal(|ui| {
                                ui.add_space(6.0);
                                ui.add(egui::TextEdit::singleline(&mut text).desired_width(110.0));
                                if ui.small_button("Rename").clicked() && !text.trim().is_empty() && text.trim() != v {
                                    changes.push(Change::RenameValue { axis: a.clone(), old: v.clone(), new: text.trim().to_string() });
                                }
                            });
                            if pu::menu_item(ui, t, Some(Icon::X), "Delete column", if *is_default { Some("The first column is the default") } else { None }, None, false, !*is_default).clicked() {
                                changes.push(Change::DeleteValue { axis: a.clone(), value: v.clone() });
                            }
                        });
                        ui.data_mut(|d| d.insert_temp(id, text));
                    }
                    if pu::icon_button(ui, t, Icon::Plus, false).on_hover_text(format!("New {a} value (a column)")).clicked() {
                        changes.push(Change::AddValue(a.clone()));
                    }
                } else {
                    ui.label(RichText::new("Value").size(12.0).family(egui::FontFamily::Name("w500".into())).color(t.fg));
                }
                ui.end_row();

                for (name, var) in &vars {
                    let kind = var.get("type").and_then(|k| k.as_str()).unwrap_or("string").to_string();
                    // Name, with its kind as a small mark.
                    ui.horizontal(|ui| {
                        ui.set_width(name_w);
                        let mark = match kind.as_str() {
                            "color" => "◐",
                            "number" => "#",
                            _ => "T",
                        };
                        ui.label(RichText::new(mark).size(12.0).color(t.muted_fg)).on_hover_text(&kind);
                        let id = egui::Id::unique(("var-name", name));
                        let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| name.clone());
                        let te = ui.add(egui::TextEdit::singleline(&mut text).desired_width(name_w - 26.0));
                        if te.lost_focus() {
                            let new = text.trim().to_string();
                            if !new.is_empty() && new != *name {
                                changes.push(Change::Rename { old: name.clone(), new });
                            }
                            ui.data_mut(|d| d.remove::<String>(id));
                        } else if te.has_focus() {
                            ui.data_mut(|d| d.insert_temp(id, text));
                        }
                    });
                    let columns: Vec<Option<(String, String, bool)>> = match &axis {
                        Some(a) => col_info.iter().map(|(v, d)| Some((a.clone(), v.clone(), *d))).collect(),
                        None => vec![None],
                    };
                    for col in columns {
                        let c = col.as_ref().map(|(a, v, d)| Column { axis: a, value: v, is_default: *d });
                        let cur = cell_value(var, c.as_ref());
                        if let Some(v) = value_editor(ui, t, &kind, &cur, cell_w) {
                            key = format!("var:{name}");
                            changes.push(Change::Cell { name: name.clone(), col, value: v });
                        }
                    }
                    // Row menu.
                    let r = ui.add(egui::Button::new(RichText::new("⋯").size(14.0).color(t.muted_fg)).frame_when_inactive(false)).on_hover_text("More");
                    egui::Popup::menu(&r).frame(pu::menu_frame(t)).width(170.0).show(|ui| {
                        ui.set_width(170.0);
                        if pu::menu_item(ui, t, None, "Duplicate", None, None, false, true).clicked() {
                            changes.push(Change::Duplicate(name.clone()));
                        }
                        if pu::menu_item(ui, t, Some(Icon::X), "Delete", Some("Layers using it lose the value"), None, false, true).clicked() {
                            changes.push(Change::Delete(name.clone()));
                        }
                    });
                    ui.end_row();
                }
            });
            if vars.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new("No variables yet. Variables are colours, numbers and text that layers use by name (\"$--accent\"), so one change updates every layer, and each theme can give them its own value.").size(12.0).color(t.muted_fg));
            }
        });
    });
    ui.painter().hline(ui.max_rect().x_range(), ui.cursor().min.y, Stroke::new(1.0, t.border));
    egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 8, top: 4, bottom: 6 }).show(ui, |ui| {
        let r = pu::text_button(ui, t, Some(Icon::Plus), "Add variable", None, true, false, 200.0);
        egui::Popup::menu(&r).frame(pu::menu_frame(t)).width(170.0).show(|ui| {
            ui.set_width(170.0);
            for (kind, label) in [("color", "Color"), ("number", "Number"), ("string", "String")] {
                if pu::menu_item(ui, t, None, label, None, None, false, true).clicked() {
                    changes.push(Change::Add(kind));
                }
            }
        });
    });

    if !changes.is_empty() {
        let now = App::now(ui.ctx());
        app.checkpoint(&key, now);
        for c in changes {
            apply(app, c, &axis_values);
        }
        app.touch();
    }
}

/// One cell's editor; returns the new value when it changed.
fn value_editor(ui: &mut egui::Ui, t: &pu::Tone, kind: &str, cur: &Value, w: f32) -> Option<Value> {
    let mut out = None;
    ui.horizontal(|ui| {
        ui.set_width(w);
        match (kind, cur) {
            ("color", Value::String(s)) if parse_color(s).is_some() => {
                let mut c = parse_color(s).unwrap_or(Color32::GRAY);
                egui::Frame::new().fill(t.hover).corner_radius(6).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
                    ui.spacing_mut().interact_size = vec2(22.0, 20.0);
                    if ui.color_edit_button_srgba(&mut c).on_hover_text(s).changed() {
                        out = Some(json!(color_to_hex(c)));
                    }
                    let [r, g, b, a] = c.to_srgba_unmultiplied();
                    let mut pct = (a as f32 / 255.0 * 100.0).round();
                    if ui.add(egui::DragValue::new(&mut pct).range(0.0..=100.0).suffix("%").fixed_decimals(0).speed(0.5)).changed() {
                        let a = (pct / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8;
                        out = Some(json!(color_to_hex(Color32::from_rgba_unmultiplied(r, g, b, a))));
                    }
                });
            }
            ("number", Value::Number(n)) => {
                let mut x = n.as_f64().unwrap_or(0.0);
                let decimals = if x.fract() == 0.0 { 0 } else { 2 };
                if ui.add(egui::DragValue::new(&mut x).fixed_decimals(decimals).speed(0.5)).changed() {
                    out = Some(json!((x * 100.0).round() / 100.0));
                }
            }
            ("string", other) => {
                // Free text, or a font picked from the same list as Typography's family field.
                let mut s = match other {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    v => v.to_string(),
                };
                // The same filled field as Typography's family: type in it, or open the list
                // from its chevron.
                let lk = crate::sidebar::look(ui);
                let (field, _) = ui.allocate_exact_size(vec2((w - 8.0).max(80.0), crate::sidebar::ROW), Sense::hover());
                let chev = Rect::from_min_max(egui::pos2(field.max.x - 24.0, field.min.y), field.max);
                let resp = ui.interact(chev, ui.auto_id_with("var-font-chevron"), Sense::click());
                let pid = ui.auto_id_with("var-font-list");
                // Test hook: PLUME_SHOT_VARFONT=1 opens the first string cell's font list.
                {
                    static ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                    if std::env::var_os("PLUME_SHOT_VARFONT").is_some() && ui.ctx().cumulative_frame_nr() > 40 && !ONCE.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        egui::Popup::open_id(ui.ctx(), pid);
                    }
                }
                let open = egui::Popup::is_id_open(ui.ctx(), pid);
                let hot = ui.rect_contains_pointer(field) || open;
                ui.painter().rect_filled(field, 4.0, if hot { lk.control_hover } else { lk.control });
                crate::sidebar::ico(ui.painter(), Rect::from_center_size(chev.center(), vec2(14.0, 14.0)), "chevron-down", if resp.hovered() || open { t.fg } else { t.muted_fg });
                // The text box is exactly one line tall, its capitals centred in the field.
                let font = egui::FontId::proportional(crate::sidebar::TXT + 1.0);
                let mid = crate::sidebar::mid_rect(ui.ctx(), field, &font);
                let text_rect = Rect::from_min_max(egui::pos2(field.min.x + 8.0, mid.min.y), egui::pos2(chev.min.x - 2.0, mid.max.y));
                if ui.put(text_rect, egui::TextEdit::singleline(&mut s).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).font(font).desired_width(text_rect.width())).changed() {
                    out = Some(json!(s));
                }
                let resp = resp.on_hover_text("Pick a font");
                if let Some(crate::fontui::PickOut::Family(f)) = crate::fontui::font_list(ui, &resp, pid, s.trim(), egui::RectAlign::BOTTOM_END) {
                    out = Some(json!(f));
                }
            }
            (_, other) => {
                // Text, references to other variables ("$--brand") and anything else.
                let mut s = match other {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    v => v.to_string(),
                };
                if ui.add(egui::TextEdit::singleline(&mut s).desired_width(w - 8.0)).changed() {
                    out = Some(match (kind, s.trim().parse::<f64>()) {
                        ("number", Ok(x)) => json!(x),
                        _ => json!(s),
                    });
                }
            }
        }
    });
    out
}

fn apply(app: &mut App, c: Change, axis_values: &[String]) {
    match c {
        Change::Cell { name, col, value } => {
            let c = col.as_ref().map(|(a, v, d)| Column { axis: a, value: v, is_default: *d });
            if let Some(var) = vars_mut(app).get_mut(&name) {
                set_cell(var, c.as_ref(), axis_values, value);
            }
        }
        Change::Rename { old, new } => {
            if app.doc.variables().is_some_and(|v| v.contains_key(&new)) {
                return;
            }
            let vars = vars_mut(app);
            let renamed: Map<String, Value> = std::mem::take(vars).into_iter().map(|(k, v)| if k == old { (new.clone(), v) } else { (k, v) }).collect();
            *vars = renamed;
            app.doc.json.values_mut().for_each(|v| rename_refs(v, &old, &new));
        }
        Change::Duplicate(name) => {
            let vars = vars_mut(app);
            let Some(v) = vars.get(&name).cloned() else { return };
            let copy = unique(&format!("{name}-copy"), |n| vars.contains_key(n));
            let all: Vec<(String, Value)> = std::mem::take(vars).into_iter().collect();
            for (k, val) in all {
                let hit = k == name;
                vars.insert(k, val);
                if hit {
                    vars.insert(copy.clone(), v.clone());
                }
            }
        }
        Change::Delete(name) => {
            vars_mut(app).shift_remove(&name);
        }
        Change::Add(kind) => {
            let vars = vars_mut(app);
            let base = match kind {
                "color" => "--color",
                "number" => "--number",
                _ => "--font",
            };
            let name = unique(base, |n| vars.contains_key(n));
            let value = match kind {
                "color" => json!("#4F6BFF"),
                "number" => json!(0),
                _ => json!("Inter"),
            };
            vars.insert(name, json!({ "type": kind, "value": value }));
        }
        Change::AddAxis => {
            let themes = themes_mut(app);
            let name = unique("Theme", |n| themes.contains_key(n));
            themes.insert(name.clone(), json!(["Default"]));
            app.theme_sel.insert(name.clone(), "Default".into());
            app.var_axis = Some(name);
        }
        Change::RenameAxis { old, new } => {
            let themes = themes_mut(app);
            if themes.contains_key(&new) {
                return;
            }
            let renamed: Map<String, Value> = std::mem::take(themes).into_iter().map(|(k, v)| if k == old { (new.clone(), v) } else { (k, v) }).collect();
            *themes = renamed;
            retheme(vars_mut(app), &old, None, Some((&new, None)));
            if let Some(v) = app.theme_sel.remove(&old) {
                app.theme_sel.insert(new.clone(), v);
            }
            app.var_axis = Some(new);
        }
        Change::AddValue(axis) => {
            let themes = themes_mut(app);
            let Some(Value::Array(list)) = themes.get_mut(&axis) else { return };
            let taken: Vec<String> = list.iter().filter_map(|v| v.as_str().map(String::from)).collect();
            let name = unique("Variant", |n| taken.iter().any(|t| t == n));
            list.push(json!(name));
        }
        Change::RenameValue { axis, old, new } => {
            let themes = themes_mut(app);
            let Some(Value::Array(list)) = themes.get_mut(&axis) else { return };
            if list.iter().any(|v| v.as_str() == Some(new.as_str())) {
                return;
            }
            for v in list.iter_mut() {
                if v.as_str() == Some(old.as_str()) {
                    *v = json!(new);
                }
            }
            retheme(vars_mut(app), &axis, Some(&old), Some((&axis, Some(&new))));
            if app.theme_sel.get(&axis) == Some(&old) {
                app.theme_sel.insert(axis, new);
            }
        }
        Change::DeleteValue { axis, value } => {
            let themes = themes_mut(app);
            let Some(Value::Array(list)) = themes.get_mut(&axis) else { return };
            list.retain(|v| v.as_str() != Some(value.as_str()));
            let first = list.first().and_then(|v| v.as_str()).map(String::from);
            retheme(vars_mut(app), &axis, Some(&value), None);
            if app.theme_sel.get(&axis) == Some(&value) {
                match first {
                    Some(f) => app.theme_sel.insert(axis, f),
                    None => app.theme_sel.remove(&axis),
                };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_one_column_leaves_the_others() {
        let axis = vec!["Light".to_string(), "Dark".to_string()];
        let mut var = json!({ "type": "color", "value": "#111111" });
        set_cell(&mut var, Some(&Column { axis: "Mode", value: "Dark", is_default: false }), &axis, json!("#222222"));
        let light = Column { axis: "Mode", value: "Light", is_default: true };
        let dark = Column { axis: "Mode", value: "Dark", is_default: false };
        assert_eq!(cell_value(&var, Some(&light)), json!("#111111"));
        assert_eq!(cell_value(&var, Some(&dark)), json!("#222222"));
        set_cell(&mut var, Some(&light), &axis, json!("#333333"));
        assert_eq!(cell_value(&var, Some(&light)), json!("#333333"));
        assert_eq!(cell_value(&var, Some(&dark)), json!("#222222"));
        // A plain variable edited in its default column also keeps the other column.
        let mut plain = json!({ "type": "number", "value": 4 });
        set_cell(&mut plain, Some(&light), &axis, json!(8));
        assert_eq!(cell_value(&plain, Some(&light)), json!(8));
        assert_eq!(cell_value(&plain, Some(&dark)), json!(4));
    }

    #[test]
    fn renaming_updates_references() {
        let mut doc = json!({ "children": [ { "fill": "$--ink", "stroke": { "fill": "$--ink" } }, { "fill": "$--inky" } ] });
        rename_refs(&mut doc, "--ink", "--text");
        assert_eq!(doc["children"][0]["fill"], json!("$--text"));
        assert_eq!(doc["children"][0]["stroke"]["fill"], json!("$--text"));
        assert_eq!(doc["children"][1]["fill"], json!("$--inky"));
    }

    #[test]
    fn renaming_a_theme_value_follows_into_entries() {
        let mut vars = Map::new();
        vars.insert("--bg".into(), json!({ "value": [ { "value": "#fff" }, { "value": "#000", "theme": { "Mode": "Dark" } } ] }));
        retheme(&mut vars, "Mode", Some("Dark"), Some(("Mode", Some("Night"))));
        assert_eq!(vars["--bg"]["value"][1]["theme"]["Mode"], json!("Night"));
        retheme(&mut vars, "Mode", Some("Night"), None);
        assert_eq!(vars["--bg"]["value"].as_array().unwrap().len(), 1);
    }
}

// ------------------------------------------------------------------ binding a field

/// What the variable picker beside a field chose.
pub enum Pick {
    Bind(String),
    /// "None": keep the value it shows now, as a plain value.
    Unbind,
}

/// The small button beside a sidebar field that binds it to a variable: hidden until the field's row is hovered, always shown (in the
/// instance purple) while the field is bound. Clicking opens a searchable list of the document's
/// variables of `kind` with each one's current value, and None.
pub fn balloon(ui: &mut egui::Ui, id_salt: impl std::hash::Hash + std::fmt::Debug, kind: &str, list: &[(String, Value)], bound: Option<&str>, height: f32) -> Option<Pick> {
    let row = ui.min_rect();
    let (rect, resp) = ui.allocate_exact_size(vec2(18.0, height), Sense::click());
    let id = egui::Id::unique(("var-balloon", id_salt));
    let open = egui::Popup::is_id_open(ui.ctx(), id.with("popup"));
    let hovered = ui.rect_contains_pointer(row.union(rect).expand(2.0));
    let t = pu::tone(&crate::theme::palette(ui.visuals().dark_mode));
    if bound.is_some() || hovered || open {
        let c = if bound.is_some() { crate::theme::INSTANCE } else if resp.hovered() || open { t.fg } else { t.muted_fg };
        if resp.hovered() || open {
            ui.painter().rect_filled(Rect::from_center_size(rect.center(), vec2(18.0, 18.0)), 4.0, t.hover);
        }
        // A diamond: outlined when free, filled when bound.
        let c0 = rect.center();
        let r = 4.5;
        let pts = vec![c0 + vec2(0.0, -r), c0 + vec2(r, 0.0), c0 + vec2(0.0, r), c0 + vec2(-r, 0.0)];
        let fill = if bound.is_some() { c } else { Color32::TRANSPARENT };
        ui.painter().add(egui::Shape::convex_polygon(pts, fill, Stroke::new(1.3, c)));
    }
    let tip = match bound {
        Some(n) => format!("Variable: {n}"),
        None if list.is_empty() => format!("Bind to a variable (this document has no {} variables yet; add them in Variables)", kind_label(kind)),
        None => "Bind to a variable".to_string(),
    };
    let resp = resp.on_hover_text(tip);
    // Screenshot hook: PLUME_SHOT_BIND=<kind> opens the first picker of that kind.
    static SHOT_OPENED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if std::env::var("PLUME_SHOT_BIND").as_deref() == Ok(kind) && !SHOT_OPENED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        egui::Popup::open_id(ui.ctx(), id.with("popup"));
    }
    let mut out = None;
    let search_id = id.with("search");
    egui::Popup::menu(&resp).id(id.with("popup")).frame(pu::menu_frame(&t).inner_margin(egui::Margin::same(0))).align(egui::RectAlign::RIGHT_START).gap(12.0).width(240.0).show(|ui| {
        ui.set_width(240.0);
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut q = ui.data(|d| d.get_temp::<String>(search_id)).unwrap_or_default();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            let te = ui.add(egui::TextEdit::singleline(&mut q).frame(egui::Frame::NONE).hint_text(RichText::new("Search variables…").color(t.muted_fg)).font(egui::FontId::proportional(12.5)).text_color(t.fg).desired_width(f32::INFINITY));
            if !te.has_focus() && q.is_empty() {
                te.request_focus();
            }
        });
        ui.data_mut(|d| d.insert_temp(search_id, q.clone()));
        let line = ui.cursor().min.y;
        ui.painter().hline(ui.max_rect().x_range(), line, Stroke::new(1.0, t.border));
        if picker_row(ui, &t, "None", None, bound.is_none(), kind).clicked() {
            out = Some(Pick::Unbind);
        }
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().min.y, Stroke::new(1.0, t.border));
        let ql = q.to_lowercase();
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            let shown: Vec<&(String, Value)> = list.iter().filter(|(n, _)| ql.is_empty() || n.to_lowercase().contains(&ql)).collect();
            if shown.is_empty() {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                    let msg = if list.is_empty() { format!("No {} variables. Add them in the Variables panel.", kind_label(kind)) } else { "Nothing matches.".to_string() };
                    ui.label(RichText::new(msg).size(12.0).color(t.muted_fg));
                });
            }
            for (name, value) in shown {
                if picker_row(ui, &t, name, Some(value), bound == Some(name.as_str()), kind).clicked() {
                    out = Some(Pick::Bind(name.clone()));
                }
            }
        });
        if out.is_some() {
            ui.data_mut(|d| d.remove::<String>(search_id));
        }
    });
    out
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "color" => "colour",
        "number" => "number",
        _ => "string",
    }
}

/// One row of the picker: a check for the current choice, the name, and the value on the right.
fn picker_row(ui: &mut egui::Ui, t: &pu::Tone, name: &str, value: Option<&Value>, on: bool, kind: &str) -> egui::Response {
    let w = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    let p = ui.painter();
    if r.hovered() {
        p.rect_filled(rect.shrink2(vec2(4.0, 1.0)), 5.0, t.hover);
    }
    if on {
        pu::icon(p, Icon::Check, Rect::from_center_size(egui::pos2(rect.left() + 17.0, rect.center().y), vec2(13.0, 13.0)), t.fg);
    }
    let right = match (kind, value) {
        ("color", Some(v)) => {
            let sw = Rect::from_center_size(egui::pos2(rect.right() - 20.0, rect.center().y), vec2(15.0, 15.0));
            let c = v.as_str().and_then(parse_color).unwrap_or(Color32::TRANSPARENT);
            if c.a() < 255 {
                // A checkerboard behind see-through colours.
                p.rect_filled(sw, 3.0, Color32::WHITE);
                let h = sw.width() / 2.0;
                p.rect_filled(Rect::from_min_size(sw.min, vec2(h, h)), 0.0, Color32::from_gray(200));
                p.rect_filled(Rect::from_min_size(sw.min + vec2(h, h), vec2(h, h)), 0.0, Color32::from_gray(200));
            }
            p.rect_filled(sw, 3.0, c);
            p.rect_stroke(sw, 3.0, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
            30.0
        }
        (_, Some(v)) => {
            let s = match v {
                Value::Number(n) => {
                    let f = n.as_f64().unwrap_or(0.0);
                    if f.fract() == 0.0 { format!("{}", f as i64) } else { format!("{}", (f * 100.0).round() / 100.0) }
                }
                Value::String(s) => s.chars().take(14).collect(),
                Value::Null => "—".into(),
                other => other.to_string(),
            };
            let g = p.layout_no_wrap(s, egui::FontId::proportional(11.0), t.muted_fg);
            let gw = g.size().x;
            p.galley(egui::pos2(rect.right() - 12.0 - gw, rect.center().y - g.size().y / 2.0), g, t.muted_fg);
            gw + 20.0
        }
        _ => 12.0,
    };
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), egui::FontId::proportional(12.5), t.fg);
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.width() - 32.0 - right).max(30.0));
    let g = p.layout_job(job);
    p.galley(egui::pos2(rect.left() + 32.0, rect.center().y - g.size().y / 2.0), g, t.fg);
    r
}
