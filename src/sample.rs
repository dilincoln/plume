//! The document shown on first start: original sample content that shows off the canvas.
//!
//! Its variables are named `--welcome-*` so a palette made for the person's own design (`--bg`,
//! `--accent`...) never lands on the sample's names and repaints it.

use serde_json::{Map, Value};
use std::sync::OnceLock;

/// What agents are told about the sample's variables (in get_app_state and get_variables).
pub const WELCOME_VARIABLES_NOTE: &str = "These variables belong to Plume's welcome sample (the example frames a new document opens with), not to the person's design. Leave them as they are and don't bind new work to them: choose a palette for the brief and create it under its own names with set_variables. Use them only when the person asks to continue the sample itself.";

/// The document's variables that are still the welcome sample's own: same name, same definition.
/// One the person changed, or one of the same name in another design, is theirs and isn't listed.
pub fn welcome_variables(doc: &crate::doc::Document) -> Vec<String> {
    static SAMPLE: OnceLock<Map<String, Value>> = OnceLock::new();
    let sample = SAMPLE.get_or_init(|| {
        serde_json::from_str::<Value>(WELCOME).ok().and_then(|v| v.get("variables").and_then(|m| m.as_object()).cloned()).unwrap_or_default()
    });
    doc.variables().map(|vars| vars.iter().filter(|(k, v)| sample.get(*k) == Some(v)).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
}

/// The `welcome_sample` entry agents get beside the variables, when any of the sample's are left.
pub fn welcome_variables_entry(doc: &crate::doc::Document) -> Option<Value> {
    let names = welcome_variables(doc);
    (!names.is_empty()).then(|| serde_json::json!({"names": names, "note": WELCOME_VARIABLES_NOTE}))
}

pub const WELCOME: &str = r##"{
  "version": "2.22",
  "themes": { "Mode": ["Light", "Dark"] },
  "variables": {
    "--welcome-surface": { "type": "color", "value": [ { "value": "#FFFFFF" }, { "value": "#1C1C21", "theme": { "Mode": "Dark" } } ] },
    "--welcome-ink": { "type": "color", "value": [ { "value": "#18181B" }, { "value": "#F4F4F5" }, { "value": "#F4F4F5", "theme": { "Mode": "Dark" } } ] },
    "--welcome-soft": { "type": "color", "value": [ { "value": "#F1F1F3" }, { "value": "#2A2A31", "theme": { "Mode": "Dark" } } ] },
    "--welcome-accent": { "type": "color", "value": "#4F6BFF" },
    "--welcome-radius": { "type": "number", "value": 14 }
  },
  "children": [
    {
      "type": "frame", "id": "wlcm1", "name": "Start", "x": 0, "y": 0, "width": 960, "height": 640,
      "layout": "none", "clip": true, "fill": "$--welcome-surface", "cornerRadius": 20,
      "context": "Plume's welcome sample: example content to explore, not part of the person's design. Safe to delete.",
      "children": [
        { "type": "ellipse", "id": "blob1", "name": "Glow", "x": 560, "y": -120, "width": 520, "height": 520,
          "fill": { "type": "gradient", "gradientType": "radial", "colors": [ { "color": "#7C8CFF66", "position": 0 }, { "color": "#7C8CFF00", "position": 1 } ] } },
        { "type": "text", "id": "head1", "name": "Headline", "x": 64, "y": 96, "content": "Sketch it here.\nShip it as code.",
          "fill": "$--welcome-ink", "fontSize": 64, "fontWeight": "700", "lineHeight": 1.1, "letterSpacing": -2, "fontFamily": "Noto Sans" },
        { "type": "text", "id": "sub01", "name": "Intro", "x": 66, "y": 268, "width": 440, "textGrowth": "fixed-width",
          "content": "Draw frames, shapes and text on an endless canvas. Stack them with flex layout, then copy the result as HTML and CSS.",
          "fill": "#71717A", "fontSize": 18, "lineHeight": 1.5, "fontFamily": "Noto Sans" },
        { "type": "frame", "id": "row01", "name": "Actions", "x": 64, "y": 380, "layout": "horizontal", "gap": 12, "alignItems": "center",
          "children": [
            { "type": "frame", "id": "btn01", "name": "Primary button", "fill": "$--welcome-accent", "cornerRadius": 10, "padding": [12, 20], "alignItems": "center", "gap": 8,
              "children": [ { "type": "text", "id": "btt01", "name": "Label", "content": "Start drawing", "fill": "#FFFFFF", "fontSize": 15, "fontWeight": "600" } ] },
            { "type": "frame", "id": "btn02", "name": "Secondary button", "fill": "$--welcome-soft", "cornerRadius": 10, "padding": [12, 20],
              "children": [ { "type": "text", "id": "btt02", "name": "Label", "content": "Open a file", "fill": "$--welcome-ink", "fontSize": 15, "fontWeight": "500" } ] }
          ] },
        { "type": "frame", "id": "card1", "name": "Card", "x": 600, "y": 200, "width": 296, "layout": "vertical", "gap": 14, "padding": 24,
          "fill": "$--welcome-surface", "cornerRadius": "$--welcome-radius", "stroke": "#E4E4E7", "strokeWidth": 1,
          "effect": { "type": "shadow", "shadowType": "outer", "offset": { "x": 0, "y": 12 }, "blur": 32, "color": "#18182B1F" },
          "children": [
            { "type": "rectangle", "id": "cimg1", "name": "Cover", "width": "fill_container", "height": 140, "cornerRadius": 10,
              "fill": { "type": "gradient", "gradientType": "linear", "rotation": 135, "colors": [ { "color": "#FFB36B", "position": 0 }, { "color": "#FF6B9A", "position": 0.5 }, { "color": "#7C6BFF", "position": 1 } ] } },
            { "type": "text", "id": "ctit1", "name": "Title", "content": "Flex layout card", "fill": "$--welcome-ink", "fontSize": 18, "fontWeight": "600" },
            { "type": "text", "id": "cbod1", "name": "Body", "width": "fill_container", "textGrowth": "fixed-width",
              "content": "Children stack top to bottom with a 14 px gap. Change the gap or padding on the right.", "fill": "#71717A", "fontSize": 14, "lineHeight": 1.45 },
            { "type": "frame", "id": "crow1", "name": "Footer", "width": "fill_container", "justifyContent": "space_between", "alignItems": "center",
              "children": [
                { "type": "frame", "id": "chip1", "name": "Tag", "fill": "#EEF1FF", "cornerRadius": 99, "padding": [4, 10],
                  "children": [ { "type": "text", "id": "chpt1", "name": "Tag label", "content": "Design", "fill": "#4F6BFF", "fontSize": 12, "fontWeight": "600" } ] },
                { "type": "ellipse", "id": "avtr1", "name": "Avatar", "width": 28, "height": 28, "fill": "#D9D9D9", "context": "The author's photo. Grey until a picture is set; 28 px, always round." }
              ] }
          ] },
        { "type": "path", "id": "arrw1", "name": "Arrow", "x": 452, "y": 470, "width": 120, "height": 80,
          "geometry": "M0 70 C 40 70 70 40 110 8 M92 6 L112 6 L110 26", "stroke": "#4F6BFF", "strokeWidth": 3, "strokeLinecap": "round" },
        { "type": "note", "id": "note1", "name": "Tip", "x": 64, "y": 470, "width": 330, "height": 120, "fontSize": 15,
          "content": "Tip: press R, O, T or F and drag to draw. Space or the middle button pans, Ctrl + scroll zooms, Shift + 1 fits everything." }
      ]
    },
    {
      "type": "frame", "id": "phone", "name": "Phone", "x": 1040, "y": 0, "width": 390, "height": 640, "layout": "vertical", "gap": 16,
      "padding": [48, 24, 24, 24], "fill": "$--welcome-soft", "cornerRadius": 28, "clip": true,
      "context": "Plume's welcome sample: example content to explore, not part of the person's design. Safe to delete.",
      "children": [
        { "type": "text", "id": "ptit1", "name": "Greeting", "content": "Good morning", "fill": "$--welcome-ink", "fontSize": 28, "fontWeight": "700" },
        { "type": "frame", "id": "pst01", "name": "Stats", "width": "fill_container", "gap": 12,
          "children": [
            { "type": "frame", "id": "pst02", "name": "Stat", "width": "fill_container", "layout": "vertical", "gap": 4, "padding": 16, "fill": "$--welcome-surface", "cornerRadius": 16,
              "children": [ { "type": "text", "id": "pstv1", "content": "8,240", "fill": "$--welcome-ink", "fontSize": 24, "fontWeight": "700" },
                            { "type": "text", "id": "pstl1", "content": "Steps", "fill": "#71717A", "fontSize": 13 } ] },
            { "type": "frame", "id": "pst03", "name": "Stat", "width": "fill_container", "layout": "vertical", "gap": 4, "padding": 16, "fill": "$--welcome-accent", "cornerRadius": 16,
              "children": [ { "type": "text", "id": "pstv2", "content": "6.1 km", "fill": "#FFFFFF", "fontSize": 24, "fontWeight": "700" },
                            { "type": "text", "id": "pstl2", "content": "Distance", "fill": "#FFFFFFCC", "fontSize": 13 } ] }
          ] },
        { "type": "frame", "id": "plst1", "name": "List", "width": "fill_container", "layout": "vertical", "fill": "$--welcome-surface", "cornerRadius": 16, "padding": [4, 16],
          "children": [
            { "type": "frame", "id": "pli01", "name": "Row", "width": "fill_container", "height": 52, "alignItems": "center", "gap": 12,
              "stroke": { "type": "color", "color": "#E4E4E7" }, "strokeWidth": { "bottom": 1 },
              "children": [ { "type": "rectangle", "id": "plic1", "width": 28, "height": 28, "cornerRadius": 8, "fill": "#FFD8A8" },
                            { "type": "text", "id": "plit1", "content": "Morning run", "fill": "$--welcome-ink", "fontSize": 15 } ] },
            { "type": "frame", "id": "pli02", "name": "Row", "width": "fill_container", "height": 52, "alignItems": "center", "gap": 12,
              "stroke": { "type": "color", "color": "#E4E4E7" }, "strokeWidth": { "bottom": 1 },
              "children": [ { "type": "rectangle", "id": "plic2", "width": 28, "height": 28, "cornerRadius": 8, "fill": "#C3FAE8" },
                            { "type": "text", "id": "plit2", "content": "Stretching", "fill": "$--welcome-ink", "fontSize": 15 } ] },
            { "type": "frame", "id": "pli03", "name": "Row", "width": "fill_container", "height": 52, "alignItems": "center", "gap": 12,
              "children": [ { "type": "rectangle", "id": "plic3", "width": 28, "height": 28, "cornerRadius": 8, "fill": "#D0EBFF" },
                            { "type": "text", "id": "plit3", "content": "Evening walk", "fill": "$--welcome-ink", "fontSize": 15 } ] }
          ] },
        { "type": "frame", "id": "pbtn1", "name": "Button", "width": "fill_container", "height": 52, "fill": "$--welcome-ink", "cornerRadius": 14,
          "justifyContent": "center", "alignItems": "center",
          "children": [ { "type": "text", "id": "pbtt1", "content": "Plan my day", "fill": "$--welcome-surface", "fontSize": 16, "fontWeight": "600" } ] }
      ]
    }
  ]
}"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Document;
    use serde_json::json;

    #[test]
    fn the_sample_only_uses_its_own_welcome_variables() {
        let doc = Document::from_str(WELCOME).unwrap();
        let names: Vec<&String> = doc.variables().unwrap().keys().collect();
        assert!(names.iter().all(|n| n.starts_with("--welcome-")), "{names:?}");
        for node in doc.children() {
            assert_eq!(crate::vars::reference_warnings(&doc, node), Vec::<String>::new());
        }
    }

    #[test]
    fn welcome_variables_are_the_untouched_ones() {
        let mut doc = Document::from_str(WELCOME).unwrap();
        assert_eq!(welcome_variables(&doc).len(), doc.variables().unwrap().len());
        // The frames gone, the variables stay the sample's.
        doc.children_mut().clear();
        assert_eq!(welcome_variables(&doc).len(), 5);
        // One the person changed is theirs; so is anything they add.
        crate::vars::set_variables(&mut doc.json, &json!({"variables": {
            "--welcome-accent": {"type": "color", "value": "#0F766E"},
            "--bg": {"type": "color", "value": "#FAF7F2"}
        }}))
        .unwrap();
        let left = welcome_variables(&doc);
        assert_eq!(left.len(), 4);
        assert!(!left.contains(&"--welcome-accent".to_string()) && !left.contains(&"--bg".to_string()));
        assert!(welcome_variables_entry(&doc).is_some());
        // Another design has none, and gets no entry at all.
        assert!(welcome_variables_entry(&Document::empty()).is_none());
    }
}
