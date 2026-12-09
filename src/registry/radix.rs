//! What headless primitives (Radix and its relatives) contribute to a first paint.
//!
//! Registry components wrap parts like `Switch.Root` or `Tabs.Content`, whose source is not in
//! the registry. Styling hangs on what those parts do at run time: they set `data-state`, show
//! one tab's content, keep a menu closed. This table states that behaviour for the parts where
//! it changes the picture; every other part is a plain box around its children.

use super::eval::{text_of, truthy, V};

/// Props that switch a component on or off, each worth a variant of its own.
pub const STATE_PROPS: &[&str] = &["checked", "pressed"];

/// What a part passes down to the parts inside it.
#[derive(Clone, Debug)]
pub struct Frame {
    pub family: String,
    pub values: Vec<(String, String)>,
}

impl Frame {
    fn get(&self, key: &str) -> Option<&str> {
        self.values.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

pub struct Part<'a> {
    pub family: &'a str,
    pub part: &'a str,
}

pub enum Outcome {
    /// Not on screen at first paint (a closed menu, another tab's content).
    Hidden,
    /// A part that only shows a text of its own (a select's placeholder).
    Text(String),
    Show {
        tag: String,
        attrs: Vec<(String, String)>,
        frame: Option<Frame>,
    },
}

fn pascal(kebab: &str) -> String {
    kebab
        .split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

/// The primitive (`Avatar`) and its part (`Root`) an import path names.
pub fn family_and_part(package: &str, path: &[String]) -> (String, String) {
    let last = path.last().cloned().unwrap_or_default();
    if package == "radix-ui" {
        return (path.first().cloned().unwrap_or_default(), path.get(1).cloned().unwrap_or_else(|| "Root".into()));
    }
    if let Some(name) = package.strip_prefix("@radix-ui/react-") {
        let family = pascal(name);
        let part = if last.is_empty() || last == family { "Root".to_string() } else { last };
        return (family, part);
    }
    if package == "vaul" {
        return ("Dialog".into(), path.get(1).cloned().unwrap_or_else(|| "Root".into()));
    }
    (String::new(), last)
}

/// Primitives whose content floats above the page and starts closed.
const OVERLAYS: [&str; 11] = ["Select", "Dialog", "AlertDialog", "Popover", "DropdownMenu", "Tooltip", "HoverCard", "ContextMenu", "Menubar", "NavigationMenu", "Combobox"];

fn state(on: bool, yes: &str, no: &str) -> (String, String) {
    ("data-state".into(), if on { yes } else { no }.to_string())
}

/// What a part shows at first paint. `open_all` shows floating content as if it were open.
pub fn behave(p: &Part, prop: &dyn Fn(&str) -> V, ctx: &[Frame], open_all: bool) -> Outcome {
    let above = |family: &str| ctx.iter().rev().find(|f| f.family == family);
    let text = |k: &str| text_of(&prop(k));
    let first = |keys: &[&str]| keys.iter().find_map(|k| text(k));
    let on = |keys: &[&str]| keys.iter().any(|k| truthy(&prop(k)));
    let show = |attrs: Vec<(String, String)>, frame: Option<Frame>| Outcome::Show { tag: "div".into(), attrs, frame };
    let frame = |values: Vec<(String, String)>| Some(Frame { family: p.family.to_string(), values });
    let inherit = |family: &str| above(family).and_then(|f| f.get("data-state")).map(|s| vec![("data-state".to_string(), s.to_string())]).unwrap_or_default();

    if p.family.is_empty() {
        // Not a known primitive: `motion.div` draws a div, anything else a box.
        let tag = if p.part.chars().next().map(|c| c.is_lowercase()).unwrap_or(false) { p.part } else { "div" };
        return Outcome::Show { tag: tag.to_string(), attrs: vec![], frame: None };
    }
    if OVERLAYS.contains(&p.family) {
        match p.part {
            "Root" => {
                let open = open_all || on(&["open", "defaultOpen"]);
                let mut values = vec![("open".to_string(), open.to_string())];
                if let Some(v) = first(&["value", "defaultValue"]) {
                    values.push(("value".into(), v));
                }
                // The root itself draws nothing: its children sit where it stands.
                return Outcome::Show { tag: "fragment".into(), attrs: vec![], frame: frame(values) };
            }
            "Portal" | "Content" | "Overlay" | "Positioner" | "Popup" | "Viewport" | "ScrollUpButton" | "ScrollDownButton" => {
                if above(p.family).and_then(|f| f.get("open")) != Some("true") {
                    return Outcome::Hidden;
                }
            }
            _ => {}
        }
    }
    match (p.family, p.part) {
        ("Select", "Value") => match above("Select").and_then(|f| f.get("value")) {
            Some(v) => Outcome::Text(v.to_string()),
            None => Outcome::Text(text("placeholder").unwrap_or_default()),
        },
        ("Select", "Trigger") => {
            let empty = above("Select").map(|f| f.get("value").is_none()).unwrap_or(true);
            show(if empty { vec![("data-placeholder".into(), String::new())] } else { vec![] }, None)
        }
        ("Avatar", "Image") => Outcome::Hidden,
        ("Switch" | "Checkbox", "Root") => {
            let checked = on(&["checked", "defaultChecked"]);
            let attrs = vec![state(checked, "checked", "unchecked")];
            show(attrs.clone(), frame(attrs))
        }
        ("Switch", "Thumb") => show(inherit("Switch"), None),
        ("Checkbox", "Indicator") => match above("Checkbox").and_then(|f| f.get("data-state")) {
            Some("checked") => show(inherit("Checkbox"), None),
            _ => Outcome::Hidden,
        },
        ("Toggle", "Root") => show(vec![state(on(&["pressed", "defaultPressed"]), "on", "off")], None),
        ("RadioGroup", "Root") => show(vec![], frame(first(&["value", "defaultValue"]).map(|v| vec![("value".to_string(), v)]).unwrap_or_default())),
        ("RadioGroup", "Item") => {
            let checked = text("value").is_some() && text("value").as_deref() == above("RadioGroup").and_then(|f| f.get("value"));
            let attrs = vec![state(checked, "checked", "unchecked")];
            show(attrs.clone(), Some(Frame { family: "RadioGroupItem".into(), values: attrs }))
        }
        ("RadioGroup", "Indicator") => match above("RadioGroupItem").and_then(|f| f.get("data-state")) {
            Some("checked") => show(inherit("RadioGroupItem"), None),
            _ => Outcome::Hidden,
        },
        ("Tabs", "Root") => {
            let mut values = vec![("data-orientation".to_string(), text("orientation").unwrap_or_else(|| "horizontal".into()))];
            if let Some(v) = first(&["value", "defaultValue"]) {
                values.push(("value".into(), v));
            }
            show(vec![], frame(values))
        }
        ("Tabs", "Trigger") | ("Tabs", "Content") => {
            let active = text("value").is_some() && text("value").as_deref() == above("Tabs").and_then(|f| f.get("value"));
            if p.part == "Content" && !active {
                return Outcome::Hidden;
            }
            show(vec![state(active, "active", "inactive")], None)
        }
        ("Accordion", "Root") => show(vec![], frame(first(&["value", "defaultValue"]).map(|v| vec![("value".to_string(), v)]).unwrap_or_default())),
        ("Accordion", "Item") => {
            let open = text("value").is_some() && text("value").as_deref() == above("Accordion").and_then(|f| f.get("value"));
            let attrs = vec![state(open, "open", "closed")];
            show(attrs.clone(), Some(Frame { family: "AccordionItem".into(), values: attrs }))
        }
        ("Accordion", "Header" | "Trigger") => show(inherit("AccordionItem"), None),
        ("Accordion", "Content") => match above("AccordionItem").and_then(|f| f.get("data-state")) {
            Some("open") => show(inherit("AccordionItem"), None),
            _ => Outcome::Hidden,
        },
        ("Collapsible", "Root") => {
            let attrs = vec![state(on(&["open", "defaultOpen"]), "open", "closed")];
            show(attrs.clone(), frame(attrs))
        }
        ("Collapsible", "Content") => match above("Collapsible").and_then(|f| f.get("data-state")) {
            Some("open") => show(inherit("Collapsible"), None),
            _ => Outcome::Hidden,
        },
        ("Separator", "Root") => show(vec![("data-orientation".into(), text("orientation").unwrap_or_else(|| "horizontal".into()))], None),
        ("ScrollArea", "Scrollbar" | "ScrollAreaScrollbar" | "Corner") => Outcome::Hidden,
        // The root cuts what its viewport would scroll.
        ("ScrollArea", "Root") => show(vec![("data-plume-class".into(), "overflow-hidden".into())], None),
        ("Label", _) => Outcome::Show { tag: "label".into(), attrs: vec![], frame: None },
        _ => show(vec![], None),
    }
}
