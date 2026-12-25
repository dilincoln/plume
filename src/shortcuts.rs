//! Keyboard shortcuts and clipboard events, mapped to the editing commands in `actions`.

use crate::actions::{self, AlignKind};
use crate::app::{App, Tool};
use eframe::egui::{self, Event, Key};

pub fn handle(app: &mut App, ctx: &egui::Context) {
    let now = App::now(ctx);
    if app.editing_text.is_some() || app.renaming.is_some() || app.title_edit.is_some() {
        return;
    }
    let typing = ctx.egui_wants_keyboard_input();
    let events = ctx.input(|i| i.events.clone());
    for e in events {
        match e {
            Event::Copy if !typing => {
                if let Some(t) = actions::copy_text(app) {
                    ctx.copy_text(t);
                }
            }
            Event::Cut if !typing => {
                if let Some(t) = actions::copy_text(app) {
                    ctx.copy_text(t);
                    actions::delete(app, now);
                }
            }
            Event::Paste(text) if !typing => {
                if !actions::paste_text(app, &text, now) {
                    // Plain text becomes a text layer in the middle of the view.
                    if !text.trim().is_empty() {
                        let c = app.to_world(app.canvas_rect.center());
                        app.checkpoint("", now);
                        let mut node = app.new_node_json(Tool::Text, c.x, c.y, 1.0, 1.0);
                        node["content"] = serde_json::json!(text);
                        app.add_node(None, node);
                    }
                }
            }
            Event::Key { key, pressed: true, modifiers: m, repeat, .. } => {
                let cmd = m.command || m.ctrl;
                // File and tab shortcuts work even while a field has focus. (In a browser
                // client they ask the desktop app; the browser keeps some of these keys for
                // itself, Ctrl+N, Ctrl+W and Ctrl+Tab among them.)
                {
                    if cmd && !m.shift && key == Key::S {
                        crate::files::save(app, ctx);
                        continue;
                    }
                    if cmd && m.shift && key == Key::S {
                        crate::files::open_save_dialog(app);
                        continue;
                    }
                    if cmd && key == Key::O {
                        crate::files::open_open_dialog(app);
                        continue;
                    }
                    if cmd && key == Key::N {
                        crate::files::new_document(app);
                        continue;
                    }
                    // Tabs: Ctrl+Tab / Ctrl+PageDown next, with Shift / PageUp previous, Ctrl+W
                    // closes, Ctrl+Shift+T reopens the last closed.
                    if m.ctrl && (key == Key::Tab || key == Key::PageDown || key == Key::PageUp) {
                        app.cycle_tab(ctx, if key == Key::Tab { !m.shift } else { key == Key::PageDown });
                        continue;
                    }
                    if key == Key::F5 || (cmd && key == Key::Enter && !typing) {
                        return app.start_play(ctx);
                    }
                    if cmd && !m.shift && key == Key::W {
                        app.close_tab(ctx, app.active_tab());
                        continue;
                    }
                    if cmd && m.shift && key == Key::T {
                        app.reopen_closed_tab(ctx);
                        continue;
                    }
                }
                if typing || app.dialog.is_some() {
                    continue;
                }
                let alt = m.alt;
                let shift = m.shift;
                match key {
                    Key::Z if cmd && shift => app.redo(),
                    Key::Z if cmd => app.undo(),
                    Key::Y if cmd => app.redo(),
                    Key::D if cmd => actions::duplicate(app, now),
                    Key::A if cmd => actions::select_all(app),
                    Key::G if cmd && alt => actions::group(app, true, now),
                    Key::G if cmd => actions::group(app, false, now),
                    Key::K if cmd && alt => actions::toggle_component(app, now),
                    Key::Backspace if cmd => actions::ungroup(app, now),
                    Key::CloseBracket if cmd => actions::reorder(app, true, false, now),
                    Key::OpenBracket if cmd => actions::reorder(app, false, false, now),
                    Key::Equals | Key::Plus if cmd => app.zoom_in(),
                    Key::Minus if cmd => app.zoom_out(),
                    Key::Num0 if cmd => app.set_zoom_centered(1.0),
                    Key::Quote if cmd => app.show_pixel_grid = !app.show_pixel_grid,
                    Key::Backslash if cmd => app.show_ui = !app.show_ui,
                    Key::A if alt && shift => actions::remove_layout(app, now),
                    Key::A if alt => actions::align(app, AlignKind::Left, now),
                    Key::H if alt => actions::align(app, AlignKind::HCenter, now),
                    Key::D if alt => actions::align(app, AlignKind::Right, now),
                    Key::W if alt => actions::align(app, AlignKind::Top, now),
                    Key::V if alt => actions::align(app, AlignKind::VMiddle, now),
                    Key::S if alt => actions::align(app, AlignKind::Bottom, now),
                    Key::A if shift => actions::add_layout(app, now),
                    Key::H if shift => actions::flip(app, true, now),
                    Key::V if shift => actions::flip(app, false, now),
                    Key::Num1 if shift => app.zoom_to_fit(),
                    // A browser names a key by what it types: Shift+1 arrives as "!".
                    Key::Exclamationmark => app.zoom_to_fit(),
                    Key::Num2 if shift => app.zoom_to_selection(),
                    Key::Slash | Key::Questionmark if shift => app.show_shortcuts = !app.show_shortcuts,
                    Key::Enter if shift => actions::select_parent(app),
                    Key::Enter => {
                        if app.tool == Tool::Pen {
                            app.finish_pen(false, now);
                        } else if app.selection.len() == 1 {
                            let id = app.selection[0].clone();
                            let t = app.node_json(&id).map(|n| crate::doc::node_type(n).to_string()).unwrap_or_default();
                            if t == "text" || t == "note" {
                                let c = app.node_json(&id).and_then(|n| crate::doc::get_str(n, "content")).unwrap_or("").to_string();
                                app.editing_text = Some((id, c, false));
                            } else {
                                actions::select_children(app);
                            }
                        } else {
                            actions::select_children(app);
                        }
                    }
                    Key::Escape => {
                        if app.link_pick.take().is_some() {
                            // Only the pick ends; the layer stays selected.
                        } else if app.tool == Tool::Pen && !app.pen_points.is_empty() {
                            app.finish_pen(false, now);
                        } else if app.tool != Tool::Move {
                            app.tool = Tool::Move;
                        } else if app.show_shortcuts {
                            app.show_shortcuts = false;
                        } else {
                            app.selection.clear();
                        }
                    }
                    Key::Delete | Key::Backspace => actions::delete(app, now),
                    Key::CloseBracket => actions::reorder(app, true, true, now),
                    Key::OpenBracket => actions::reorder(app, false, true, now),
                    Key::ArrowLeft => actions::nudge(app, -1.0, 0.0, shift, now),
                    Key::ArrowRight => actions::nudge(app, 1.0, 0.0, shift, now),
                    Key::ArrowUp => actions::nudge(app, 0.0, -1.0, shift, now),
                    Key::ArrowDown => actions::nudge(app, 0.0, 1.0, shift, now),
                    _ if !cmd && !alt && !shift && !repeat => {
                        let tool = match key {
                            Key::V => Some(Tool::Move),
                            Key::K => Some(Tool::Scale),
                            Key::H => Some(Tool::Hand),
                            Key::R => Some(Tool::Rect),
                            Key::O => Some(Tool::Ellipse),
                            Key::P => Some(Tool::Pen),
                            Key::T => Some(Tool::Text),
                            Key::F | Key::A => Some(Tool::Frame),
                            Key::N => Some(Tool::Note),
                            _ => None,
                        };
                        if let Some(t) = tool {
                            set_tool(app, t, now);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

pub fn set_tool(app: &mut App, t: Tool, now: f64) {
    if app.tool == Tool::Pen && t != Tool::Pen && app.pen_points.len() > 1 {
        app.finish_pen(false, now);
    }
    app.pen_points.clear();
    app.tool = t;
}

/// Rows for the keyboard shortcuts window: (group, action, keys).
pub const SHORTCUTS: &[(&str, &str, &str)] = &[
    ("Tools", "Move", "V"),
    ("Tools", "Scale", "K"),
    ("Tools", "Frame", "F or A"),
    ("Tools", "Rectangle", "R"),
    ("Tools", "Ellipse", "O"),
    ("Tools", "Pen", "P"),
    ("Tools", "Text", "T"),
    ("Tools", "Sticky note", "N"),
    ("Tools", "Hand", "H, or hold Space"),
    ("Edit", "Undo / Redo", "Ctrl Z / Ctrl Shift Z"),
    ("Edit", "Copy / Cut / Paste", "Ctrl C / X / V"),
    ("Edit", "Duplicate", "Ctrl D, or Alt + drag"),
    ("Edit", "Delete", "Delete or Backspace"),
    ("Edit", "Group / Ungroup", "Ctrl G / Ctrl Backspace"),
    ("Edit", "Frame selection", "Ctrl Alt G"),
    ("Edit", "Create component", "Ctrl Alt K"),
    ("Edit", "Add / remove flex layout", "Shift A / Alt Shift A"),
    ("Edit", "Flip horizontal / vertical", "Shift H / Shift V"),
    ("Selection", "Select all", "Ctrl A"),
    ("Selection", "Deselect", "Esc"),
    ("Selection", "Select children / edit text", "Enter"),
    ("Selection", "Select parent", "Shift Enter"),
    ("Selection", "Deep select", "Ctrl + click"),
    ("Selection", "Add to selection", "Shift + click"),
    ("Arrange", "Nudge (big nudge)", "Arrows (Shift)"),
    ("Arrange", "Bring forward / to front", "Ctrl ] / ]"),
    ("Arrange", "Send backward / to back", "Ctrl [ / ["),
    ("Arrange", "Align left / center / right", "Alt A / Alt H / Alt D"),
    ("Arrange", "Align top / middle / bottom", "Alt W / Alt V / Alt S"),
    ("View", "Zoom in / out", "Ctrl + / Ctrl -, or Ctrl + scroll"),
    ("View", "Zoom to 100%", "Ctrl 0"),
    ("View", "Zoom to fit / selection", "Shift 1 / Shift 2"),
    ("View", "Pixel grid", "Ctrl '"),
    ("View", "Hide or show the interface", "Ctrl \\"),
    ("View", "Keyboard shortcuts", "Shift ?"),
    ("Play", "Play from the selected screen", "F5 or Ctrl Enter"),
    ("Play", "Next / previous screen", "→ / ←"),
    ("Play", "Go back / start again", "Backspace / R"),
    ("Play", "Fit or actual size / full screen", "Z / F"),
    ("Play", "Stop playing", "Esc"),
    ("File", "New / Open", "Ctrl N / Ctrl O"),
    ("File", "Save / Save as", "Ctrl S / Ctrl Shift S"),
];
