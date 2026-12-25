//! The sidebar's Interactions section: what a layer does when the prototype plays (see `flow`).

use super::*;
use crate::flow::{self, Action, Trigger};
use crate::links::LinkPick;

/// A layer's `interactions` as written; an instance without its own shows its component's.
pub fn interactions_of(doc: &doc::Document, id: &str) -> Vec<Value> {
    let list = doc.node_by_id(id).and_then(|n| effective(doc, n).get("interactions").and_then(|v| v.as_array()).cloned());
    list.unwrap_or_default()
}

/// Set a key of an interaction, or take it out.
fn put(i: &mut Value, key: &str, v: Option<Value>) {
    if let Some(o) = i.as_object_mut() {
        match v {
            Some(v) => drop(o.insert(key.into(), v)),
            None => drop(o.remove(key)),
        }
    }
}

fn pick<T: Copy + PartialEq>(ui: &mut egui::Ui, id: &str, tip: &str, table: &[(T, &'static str, &'static str)], now: T) -> Option<&'static str> {
    let labels: Vec<&str> = table.iter().map(|r| r.2).collect();
    let at = table.iter().position(|r| r.0 == now);
    dropdown_tip(ui, id, tip, at.map(|i| labels[i]).unwrap_or(""), &labels, at, true).map(|i| table[i].1)
}

pub(super) fn section(app: &mut App, ui: &mut egui::Ui, id: &str, sets: &mut Vec<Set>, key_hint: &mut String) {
    let lk = look(ui);
    let mut list = interactions_of(&app.doc, id);
    let before = list.clone();
    let mut remove = None;
    let mut start_pick = None;
    let mut s = sec_open(ui);
    {
        let ui = &mut s.content_ui;
        if head(ui, "Interactions", &[("plus", "Add an interaction", false)])[0].clicked() {
            list.push(json!({"trigger": "click", "action": "navigate", "transition": "slide_left"}));
            start_pick = Some(list.len() - 1);
        }
        // A screen can start a flow, which gives Play and the agents its name.
        let top_frame = app.index.get(id).is_some_and(|p| p.len() == 1) && app.rnode(id).is_some_and(|n| n.kind == crate::model::Kind::Frame && !n.reusable);
        if top_frame {
            let name = app.node_json(id).and_then(|n| doc::get_str(n, "flow")).map(String::from);
            if let Some(on) = check(ui, "A flow starts here", name.is_some(), None) {
                sets.push(if on { Set::Key("flow", json!("Flow 1")) } else { Set::Remove("flow") });
            }
            if let Some(name) = name {
                if let Some(v) = text_box(ui, ("flow", id), &name, "Name of the flow", None, 0.0) {
                    sets.push(Set::Key("flow", json!(v)));
                    *key_hint = "flow".into();
                }
            }
        }
        for (n, i) in list.iter_mut().enumerate() {
            if n > 0 || top_frame {
                ui.add_space(4.0);
            }
            let key = |part: &str| format!("ix-{part}-{n}");
            let Ok(it) = flow::parse(i) else {
                // Written by hand or by another version: kept, and said to be unreadable.
                with_action(ui, |ui| drop(ui.label(RichText::new(format!("Can't read this one: {}", flow::parse(i).err().unwrap_or_default())).size(10.0).color(lk.t.muted_fg))), |ui| {
                    if ibtn(ui, "minus", false, "Remove").clicked() {
                        remove = Some(n);
                    }
                });
                continue;
            };
            let removed = with_action(
                ui,
                |ui| {
                    cols(ui, 2, |ui, col| {
                        if col == 0 {
                            let kinds = flow::TRIGGERS.map(|t| t.1);
                            let at = match it.trigger {
                                Trigger::Click => 0,
                                Trigger::Hover => 1,
                                Trigger::Key(_) => 2,
                                Trigger::Delay(_) => 3,
                            };
                            if let Some(k) = dropdown_tip(ui, &key("trigger"), "When", kinds[at], &kinds, Some(at), true) {
                                put(i, "trigger", Some(json!(flow::TRIGGERS[k].0)));
                                put(i, "key", (k == 2).then(|| json!("Enter")));
                                put(i, "delay", (k == 3).then(|| json!(flow::DEFAULT_DELAY)));
                            }
                        } else if let Some(a) = pick(ui, &key("action"), "What happens", &flow::ACTIONS, it.action) {
                            put(i, "action", Some(json!(a)));
                            // A screen is no layer to hide, nor the other way round.
                            let new = flow::parse(i).map(|i| i.action).unwrap_or(it.action);
                            if (new.to_screen(), new.to_layer()) != (it.action.to_screen(), it.action.to_layer()) {
                                put(i, "target", None);
                            }
                        }
                    });
                    match it.trigger {
                        Trigger::Delay(ms) => {
                            if let Some(NumEdit::Num(v)) = field(ui, "Delay", Pre::L("D"), ms as f32, 50.0, 0.0..=600_000.0, " ms", None, true, false) {
                                put(i, "delay", Some(json!(v.round())));
                                *key_hint = "delay".into();
                            }
                        }
                        Trigger::Key(k) => {
                            // Pressing the key sets it; names can be typed too ("Enter").
                            let shown = i.get("key").and_then(|k| k.as_str()).unwrap_or(k.name()).to_string();
                            let edit = ui.data(|d| d.get_temp::<String>(egui::Id::unique(("ix-key", id, n)))).unwrap_or(shown);
                            if let Some(v) = text_box(ui, ("ix-key", id, n), &edit, "Key, e.g. Enter", None, 0.0) {
                                if flow::key_named(&v).is_some() {
                                    put(i, "key", Some(json!(v.trim())));
                                    *key_hint = "key".into();
                                    ui.data_mut(|d| d.remove::<String>(egui::Id::unique(("ix-key", id, n))));
                                } else {
                                    ui.data_mut(|d| d.insert_temp(egui::Id::unique(("ix-key", id, n)), v));
                                }
                            }
                        }
                        _ => {}
                    }
                    if it.action == Action::Url {
                        if let Some(v) = text_box(ui, ("ix-url", id, n), it.url.as_deref().unwrap_or(""), "https://…", None, 0.0) {
                            put(i, "url", Some(json!(v)));
                            *key_hint = "url".into();
                        }
                    }
                    if it.action.to_screen() || it.action.to_layer() {
                        let picking = app.link_pick == Some(LinkPick { node: id.to_string(), index: n });
                        let label = match (&it.target, picking) {
                            (_, true) => "Click it on the canvas…".to_string(),
                            (Some(t), _) => app.link_name(id, t).map(|n| format!("→ {n}")).unwrap_or_else(|| "Its target was deleted: pick another".into()),
                            (None, _) if it.action.to_screen() => "Choose a screen".into(),
                            (None, _) => "Choose a layer".into(),
                        };
                        if wbtn(ui, &label, true).on_hover_text("Pick the target by clicking it on the canvas").clicked() {
                            start_pick = Some(n);
                        }
                    }
                    if it.action.to_screen() {
                        if it.action == Action::Overlay {
                            if let Some(p) = pick(ui, &key("place"), "Where it opens", &flow::PLACES, it.place) {
                                put(i, "position", Some(json!(p)));
                            }
                        }
                        cols(ui, 2, |ui, col| {
                            if col == 0 {
                                if let Some(t) = pick(ui, &key("transition"), "Transition", &flow::TRANSITIONS, it.transition) {
                                    put(i, "transition", Some(json!(t)));
                                }
                            } else if it.transition != flow::Transition::Instant {
                                if let Some(NumEdit::Num(v)) = field(ui, "Duration", Pre::L("T"), it.ms as f32, 10.0, 0.0..=10_000.0, " ms", None, true, false) {
                                    put(i, "duration", Some(json!(v.round())));
                                    *key_hint = "duration".into();
                                }
                            }
                        });
                    }
                    let note = i.get("note").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    if let Some(v) = text_box(ui, ("ix-note", id, n), &note, "Note: a condition, the data it sends…", None, 0.0) {
                        put(i, "note", (!v.is_empty()).then(|| json!(v)));
                        *key_hint = "note".into();
                    }
                },
                |ui| ibtn(ui, "minus", false, "Remove this interaction").clicked(),
            );
            if removed {
                remove = Some(n);
            }
        }
    }
    sec_close(s, ui);
    if let Some(n) = remove {
        list.remove(n);
        app.link_pick = None;
    }
    if list != before {
        sets.push(if list.is_empty() && app.node_json(id).is_some_and(|n| doc::node_type(n) != "ref") { Set::Remove("interactions") } else { Set::Key("interactions", json!(list)) });
    }
    if let Some(index) = start_pick {
        let again = LinkPick { node: id.to_string(), index };
        app.link_pick = if app.link_pick.as_ref() == Some(&again) { None } else { Some(again) };
        // A layer to show is usually hidden, and only the list has it.
        if list.get(index).and_then(|i| flow::parse(i).ok()).is_some_and(|i| i.action.to_layer()) {
            app.show_layers = true;
        }
    }
}
