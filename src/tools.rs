//! The document tools the AI uses: the same set serves the built-in chat agent, Claude Code
//! (through `plume --mcp`) and any other MCP client. Every call runs on the interface thread,
//! against the open document, so edits show up on the canvas at once and can be undone.

use crate::ai;
use crate::app::App;
use crate::doc;
use eframe::egui::{pos2, Rect};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// Prefix of the placeholder url an image fill carries while its picture is being generated.
pub const PENDING_PREFIX: &str = "plume:pending-image-";

/// (name, description, JSON schema of the input), in the order the server registers its tools:
/// style and skill readers, get_app_state, the editing tools, save last.
#[cfg(not(target_arch = "wasm32"))]
pub fn definitions() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "read_guide",
            "Read Plume's design guides. Without `topic`: the main guide (document format, layout, paint, text, components, variables, rules) and the list of topic guides. With `topic`: that guide, e.g. landing-page, web-app, mobile-app, tables, slides, components, charts, review. Read the one that fits the work before the first edit.",
            json!({"type": "object", "properties": {
                "topic": {"type": "string", "description": "A guide name from the list; leave out for the main guide."}
            }}),
        ),
        (
            "get_app_state",
            "Get the state of the Plume editor: the open document, the current selection, every top-level node in a compact form (`id`, `name`, `type`, `reusable` when it is a component, `bounds` with its position and size on the canvas, and its `context` notes), how many design variables there are and their names (read them with get_variables; `welcome_sample` lists the ones that belong to Plume's welcome sample and are not the person's palette), the themes, how many interactions the prototype has and its flows (read them with get_flows), the visible part of the canvas, and whether image generation is set up. Call this first.",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "get_nodes",
            "Read nodes as JSON, exactly as the document stores them, plus computed facts: `bounds` (the box the layout gives the node, in its parent's space like its `x`/`y`; on the canvas at top level) on the node and on every node returned inside it, `world_bounds` (its box on the canvas) on a nested node you asked for, `clipped` (\"partial\" or \"full\") when a clipping ancestor (`clip: true`) hides part or all of a node, and `parent_id`. A layer that isn't drawn has no box and no `clipped`: a turned-off one is marked `enabled: false`, and the layers inside it `hidden_by` (the id of the turned-off ancestor). The document's own `layout` property (\"vertical\", \"horizontal\", \"none\") is never replaced. Without ids, returns the top-level nodes. Children deeper than `depth` are summarised as a count plus `child_outline` (each child's id, type, name, context and bounds), so you can read further where it matters. An instance (`type: \"ref\"`) shows only its overrides unless `resolve_instances` is true: then it is expanded into its component's real contents with its overrides applied, recursively, keeping `ref` (and the component's type as `component_type`); the layers inside get path ids such as `inst/layer` or `inst/inner/layer`, which update_nodes, view_nodes, select_nodes and find_nodes accept. A path id can also be read directly. `format: \"outline\"` returns a compact text map instead of JSON, one line per node indented two spaces a level: `<id> <type> \"<name>\" [layout] [ref:<component>] x,y wxh [w:<mode>] [h:<mode>] [clip] [enabled:false] [hidden_by:<id>] [clipped:<kind>] [\"<text, first 60 characters>\"] [<trigger>:<action>><target>]`, with `(+N children)` where `depth` stops. The mode says how a side is sized: `fixed` (`width`/`height` a number), `fill` (`fill_container`), `hug` (`fit_content`) or `text` (grown by the text, from `textGrowth`); it is left out when it is the type's default (`hug` for frames and groups, `text` for text, `fixed` for everything else). `clip` means the node has `clip: true`; it follows `depth`, `resolve_instances` and the same rules.",
            json!({"type": "object", "properties": {
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Node ids (or path ids into instances) to read; leave out for the top level."},
                "depth": {"type": "integer", "description": "How many levels of children to include (default 3)."},
                "resolve_instances": {"type": "boolean", "description": "Expand instances into what they really show, with path ids for the layers inside (default false)."},
                "include_bounds": {"type": "boolean", "description": "Add `bounds` to every returned node (default true). `clipped` is given either way."},
                "format": {"type": "string", "enum": ["json", "outline"], "description": "json (default): the nodes as JSON; outline: one line of text per node, for a cheap structural map."}
            }}),
        ),
        (
            "find_nodes",
            "Find layers by name and type without reading whole trees. Gives each match's `id` (a path id for a layer inside an instance), `name`, `type`, `parent_id`, `bounds` (in its parent's space), `world_bounds` (on the canvas) and, for an instance, the component it shows as `ref`. A layer that isn't drawn has no box: a turned-off one is marked `enabled: false`, one inside a turned-off layer `hidden_by` with that layer's id. Read-only.",
            json!({"type": "object", "properties": {
                "name_contains": {"type": "string", "description": "Part of the layer's name, any case (empty matches every name)."},
                "type": {"type": "string", "description": "Only this node type: frame, group, rectangle, ellipse, polygon, line, path, text, note, icon, ref (an instance) or image."},
                "within": {"type": "string", "description": "Only inside this node (an id or path id); leave out for the whole document."},
                "include_instances": {"type": "boolean", "description": "Also search the contents of instances (default false; searching `within` an instance always does)."},
                "limit": {"type": "integer", "description": "Most results (default 50, at most 1000)."}
            }}),
        ),
        (
            "insert_nodes",
            "Insert one or more nodes (each may contain nested `children`). With `parent_id` they go inside that frame, otherwise on the canvas; top-level nodes without x/y are placed in empty space. Ids are made for nodes without one. Any node may carry an optional `context` (free text about it, not drawn). Returns each inserted node's `id` and `bounds` (in its parent's space; `world_bounds` on the canvas for a nested one) and selects them.",
            json!({"type": "object", "properties": {
                "parent_id": {"type": "string", "description": "Frame to insert into; leave out for the canvas."},
                "index": {"type": "integer", "description": "Position among the parent's children (default: at the end, on top)."},
                "nodes": {"type": "array", "items": {"type": "object"}, "description": "Node objects in the document format (see read_guide)."}
            }, "required": ["nodes"]}),
        ),
        (
            "update_nodes",
            "Change properties of existing nodes. Each update merges `properties` into the node; a property set to null is removed. This is also how to write or correct a node's optional `context` notes. Setting `children` replaces all of a node's children. A path id from get_nodes with resolve_instances (`inst/layer`, `inst/inner/layer`) changes that layer in that one instance: the properties go into the instance's `descendants` override, and a property set to null goes back to the component's value. Returns each node's `id` and `bounds`.",
            json!({"type": "object", "properties": {
                "updates": {"type": "array", "items": {"type": "object", "properties": {
                    "id": {"type": "string"},
                    "properties": {"type": "object"}
                }, "required": ["id", "properties"]}}
            }, "required": ["updates"]}),
        ),
        (
            "copy_nodes",
            "Copy nodes with everything inside them. A top-level copy is placed in free canvas space to the right; a nested copy goes right after its original. Use it to make a variation of a design, then change the copy. Returns each copy's `id` and `bounds`.",
            json!({"type": "object", "properties": {
                "ids": {"type": "array", "items": {"type": "string"}},
                "name_suffix": {"type": "string", "description": "Added to each copy's name, e.g. \" · Layout 2\"."}
            }, "required": ["ids"]}),
        ),
        (
            "delete_nodes",
            "Delete nodes (and everything inside them).",
            json!({"type": "object", "properties": {"ids": {"type": "array", "items": {"type": "string"}}}, "required": ["ids"]}),
        ),
        (
            "move_node",
            "Move a node into another parent (or to the canvas when parent_id is left out) at an index. Returns its new `bounds`.",
            json!({"type": "object", "properties": {
                "id": {"type": "string"},
                "parent_id": {"type": "string"},
                "index": {"type": "integer"}
            }, "required": ["id"]}),
        ),
        (
            "get_variables",
            "Read the document's design variables and themes: each variable's `type` (color, number or string) and value (one value, or a list of `{value, theme}` entries for themed values), its value under the theme shown now, and which properties each type can drive. Reference a variable from a property as `\"$name\"`.",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "get_flows",
            "Read how the prototype behaves, not how it looks: every screen with what each trigger on it does (`layer` is the id of the layer that carries it, a path id inside an instance; `trigger` click, hover, key or delay; `action` navigate, overlay, close, back, show, hide, toggle or url; `target` and `target_name`; transition; and the `note` with conditions and data the canvas can't act out), which screens lead to it (`reached_from`), the named flows with the ids of the screens each one reaches in order, and `problems`: links to layers that are gone and screens nothing leads to. Components, the boards that hold them and frames under 120 px on a side that do nothing (titles, bars) aren't screens, unless a link opens them or a flow starts there. What an instance does just as its component does is written once: the screen lists it in `uses` (`layer` is the instance, `component` a key of `components`), and a layer or shown/hidden target `q` there is `<instance>/q` on the screen (just `q` where `layer` is the component itself). Read part of a big prototype with `flow` or `ids`; without `detail`, an answer too long for one read comes as its summary, with a `note` saying so. Read it before building the product from the prototype (it is the routing, the dialogs and the states), and after wiring a prototype to check nothing is left out. Interactions are written with insert_nodes / update_nodes as a layer's `interactions` (see read_guide).",
            json!({"type": "object", "properties": {
                "flow": {"type": "string", "description": "Only the screens this flow reaches: its name (any case) or the id of the screen it starts on."},
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Only these screens. Not together with `flow`."},
                "detail": {"type": "string", "enum": ["full", "summary"], "description": "full: triggers, notes and context, at any length; summary: each screen's name, how many interactions it has and the screens it leads to. Leave out to get full when it fits in one read."}
            }}),
        ),
        (
            "find_fonts",
            "Search the fonts a text layer can use in `fontFamily`: every Google Fonts family (downloaded automatically the first time it's used), the fonts installed on this computer, and the document's own fonts (imported files). Gives each family's exact name, where it comes from, its category and the weights (and italics) it has. Use the exact name; a family found nowhere is drawn with a plain fallback.",
            json!({"type": "object", "properties": {
                "query": {"type": "string", "description": "Part of a family name, any case (empty lists the first families)."},
                "category": {"type": "string", "enum": ["sans", "serif", "display", "handwriting", "mono"], "description": "Only Google families of this kind."},
                "source": {"type": "string", "enum": ["google", "system", "document"]},
                "limit": {"type": "integer", "description": "Most families (default 20, at most 200)."}
            }}),
        ),
        (
            "find_icons",
            "Search the icon names an `icon` layer can use. Icon sets: lucide (default), feather, phosphor, and Material Symbols (families \"Material Symbols Outlined\", \"Material Symbols Rounded\", \"Material Symbols Sharp\"). Gives the exact names that contain the query in one family; use one as the layer's `icon` with `library` set to that family.",
            json!({"type": "object", "properties": {
                "query": {"type": "string", "description": "Part of an icon name, e.g. \"arrow\" or \"user\" (empty lists the first icons)."},
                "library": {"type": "string", "enum": crate::icons::FAMILIES, "description": "Icon family (default lucide)."},
                "limit": {"type": "integer", "description": "Most names (default 40, at most 500)."}
            }}),
        ),
        (
            "set_variables",
            "Create, change or remove design variables (like components, they keep a design consistent: change the variable and every layer using it follows). `variables` maps each name (without $) to `{\"type\": \"color\" | \"number\" | \"string\", \"value\": ...}`; the value is a plain value of that type, a `\"$other\"` reference to a variable of the same type, or a list of `{\"value\": v, \"theme\": {\"Mode\": \"Dark\"}}` entries (an entry without theme is the default; theme axes and values that are new get registered). Variables are merged into the existing ones unless `replace` is true; `remove` deletes names. Read get_variables first so you don't overwrite the person's.",
            json!({"type": "object", "properties": {
                "variables": {"type": "object", "description": "name → {type, value}", "additionalProperties": {"type": "object", "properties": {
                    "type": {"type": "string", "enum": ["color", "number", "string"]},
                    "value": {}
                }, "required": ["type", "value"]}},
                "replace": {"type": "boolean", "description": "Drop every variable not given here (default false)."},
                "remove": {"type": "array", "items": {"type": "string"}, "description": "Names of variables to delete."}
            }}),
        ),
        (
            "find_empty_space",
            "Find a free spot on the canvas for a new top-level frame of the given size, to the right of what is already there.",
            json!({"type": "object", "properties": {
                "width": {"type": "number"},
                "height": {"type": "number"},
                "padding": {"type": "number", "description": "Gap to keep from other frames (default 80)."}
            }, "required": ["width", "height"]}),
        ),
        (
            "generate_image",
            "Generate a picture with OpenAI from a detailed prompt and apply it as the image fill of an existing frame or rectangle (insert it first, sized as the image should appear). The fill gets a pending url at once and the real picture a little later; keep designing meanwhile. Use it for photos, avatars, product shots and illustrations only.",
            json!({"type": "object", "properties": {
                "node_id": {"type": "string", "description": "The frame or rectangle that receives the image fill."},
                "prompt": {"type": "string", "description": "Subject, composition, style, colours and lighting."}
            }, "required": ["node_id", "prompt"]}),
        ),
        (
            "select_nodes",
            "Select nodes and bring them into view so the person sees what you are talking about. A path id into an instance selects that instance (reported in `selected_instance_for`).",
            json!({"type": "object", "properties": {"ids": {"type": "array", "items": {"type": "string"}}}, "required": ["ids"]}),
        ),
        (
            "view_nodes",
            "See nodes the way the person sees them. format png or jpeg returns a picture of them as drawn on the canvas (an image you can look at, longest side at most 1568 px), without the other screens around them; nodes far apart come as a picture each (up to 8, then one overview); svg returns them as SVG markup; html returns a standalone HTML + CSS page; tailwind returns the same page styled with Tailwind classes. In svg and html, nodes with `context` notes carry them as `data-context` attributes, and in html and tailwind nodes with interactions carry those as JSON in `data-interactions`. In html and tailwind, colours, fonts and numbers bound to design variables are written as CSS custom properties: a `:root` block declares the variables used (a name's dots become dashes, `--color.ok` -> `--color-ok`; numbers in px where the property is a length, plain for opacity and line height), each themed value gets a `[data-<axis>=\"<value>\"]` block, and the styles use `var(--name)`; `variables: \"values\"` writes the plain values instead. Each instance's element carries `data-component` (its component's name) and `data-component-id`. Icons are inline SVG paths by default; `icons: \"reference\"` writes `<i data-icon-name=... data-icon-set=...>` with the icon's size and colour, for an icon library on the page. Without ids: the whole canvas. Ids may be path ids into instances. Use it to check what you made actually looks right, or to get code or a vector for an integration. Pictures are taken from the open canvas, so they work for the design in the tab on screen; svg and html always work.",
            json!({"type": "object", "properties": {
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Nodes to show (any kind: frames, text, shapes...). Leave out for the whole canvas."},
                "format": {"type": "string", "enum": ["png", "jpeg", "svg", "html", "tailwind"], "description": "png (default), jpeg, svg, html (HTML + CSS) or tailwind (HTML + Tailwind classes)."},
                "variables": {"type": "string", "enum": ["css", "values"], "description": "html and tailwind: css (default) writes bound colours, fonts and numbers as var(--name) with a :root block; values writes the resolved values."},
                "icons": {"type": "string", "enum": ["inline", "reference"], "description": "html and tailwind: inline (default) draws icons as SVG paths; reference writes <i data-icon-name data-icon-set> tags."}
            }}),
        ),
        (
            "spawn_agents",
            "Start more designer agents that work in parallel with you on the same canvas, one per task. Give each a self-contained task (what to design, where: e.g. its own top-level frame, and the style to follow). They start at once; you continue with your own part. Only offered when the person asked for parallel agents.",
            json!({"type": "object", "properties": {
                "agents": {"type": "array", "items": {"type": "object", "properties": {
                    "name": {"type": "string", "description": "Short name shown in the chat, e.g. \"Pricing page\"."},
                    "task": {"type": "string", "description": "The full instructions for that designer."}
                }, "required": ["task"]}}
            }, "required": ["agents"]}),
        ),
        (
            "send_prompt",
            "Ask Plume's own built-in AI agent to do something on the canvas, as if the person had typed it into Plume's chat: e.g. \"make the header 8 px tighter and the button text bolder\". The message shows in Plume's chat, and Plume's agent works with its own model and the person's AI settings (it costs their credits). Give `ids` to select those layers first: the agent is told what is selected, so \"this\" means them. Answers at once with a `prompt_id` and `status: \"in_progress\"`; follow it with get_prompt_status until it is `finished` or `failed`, then check the canvas with get_nodes or view_nodes. One request at a time: while Plume's agent is busy it is refused. Only for agents outside Plume; you can also make the change yourself with update_nodes.",
            json!({"type": "object", "properties": {
                "prompt": {"type": "string", "description": "What Plume's agent should do, in plain words, with everything it needs to know."},
                "ids": {"type": "array", "items": {"type": "string"}, "description": "Layers to select before sending (node ids or path ids), so the prompt can say \"this\"."}
            }, "required": ["prompt"]}),
        ),
        (
            "get_prompt_status",
            "How a send_prompt request is going, by its `prompt_id`: `status` is \"in_progress\", \"finished\" or \"failed\", with Plume's agent's `reply` text so far, `errors` (why it failed), how many `steps` (tool calls) it made and the `designers` it started. Answers at once; with `wait_seconds` it waits up to that long for the request to end, so you don't have to ask over and over.",
            json!({"type": "object", "properties": {
                "prompt_id": {"type": "string", "description": "The id send_prompt returned, e.g. \"prompt-3\"."},
                "wait_seconds": {"type": "number", "minimum": 0, "maximum": 55, "description": "Wait up to this long for it to finish or fail (default 0: answer at once)."}
            }, "required": ["prompt_id"]}),
        ),
        (
            "save_document",
            "Save the document. A document that was never saved needs `path` (a .plm file; .pen is also written).",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        ),
    ]
}

/// Which tools an agent gets: `spawn_agents` only when parallel agents were asked for, and a
/// spawned designer gets neither `spawn_agents` nor `get_app_state`.
/// The tools an agent gets. `images` is false when no image provider is connected: then
/// `generate_image` isn't offered at all, so the agent never plans around pictures it can't make.
/// Tools only agents outside Plume get: Plume's own agents would be handing work to themselves.
pub const OUTSIDE_ONLY: [&str; 2] = ["send_prompt", "get_prompt_status"];

/// The longest get_prompt_status wait, kept under the bridge's 62 s answer limit.
pub const MAX_PROMPT_WAIT: f64 = 55.0;

#[cfg(not(target_arch = "wasm32"))]
pub fn offered(spawn: bool, subagent: bool, images: bool) -> Vec<(&'static str, &'static str, Value)> {
    definitions()
        .into_iter()
        .filter(|(n, _, _)| !OUTSIDE_ONLY.contains(n))
        .filter(|(n, _, _)| !(*n == "spawn_agents" && (!spawn || subagent)) && !(subagent && *n == "get_app_state") && !(!images && *n == "generate_image"))
        .collect()
}

/// The definitions in the Anthropic Messages API form.
#[cfg(not(target_arch = "wasm32"))]
pub fn anthropic_tools(spawn: bool, subagent: bool, images: bool) -> Value {
    Value::Array(
        offered(spawn, subagent, images)
            .into_iter()
            .map(|(name, description, schema)| json!({"name": name, "description": description, "input_schema": schema}))
            .collect(),
    )
}

/// The definitions in the OpenAI Responses API form.
#[cfg(not(target_arch = "wasm32"))]
pub fn openai_tools(spawn: bool, subagent: bool, images: bool) -> Value {
    Value::Array(
        offered(spawn, subagent, images)
            .into_iter()
            .map(|(name, description, schema)| json!({"type": "function", "name": name, "description": description, "parameters": schema}))
            .collect(),
    )
}

/// MCP annotations: (title, readOnlyHint, destructiveHint, idempotentHint, openWorldHint).
/// get_app_state is read-only, idempotent and closed world; save_document writes but is not
/// destructive and is idempotent; the rest follow the same rule for what they do.
#[cfg(not(target_arch = "wasm32"))]
pub fn annotations(name: &str) -> (&'static str, bool, bool, bool, bool) {
    match name {
        "get_app_state" => ("Get Plume app state", true, false, true, false),
        "read_guide" => ("Read Plume design guide", true, false, true, false),
        "get_nodes" => ("Read Plume layers", true, false, true, false),
        "find_nodes" => ("Find Plume layers by name or type", true, false, true, false),
        "find_empty_space" => ("Find empty canvas space", true, false, true, false),
        "get_variables" => ("Read Plume variables", true, false, true, false),
        "get_flows" => ("Read the prototype's screens and flows", true, false, true, false),
        "find_fonts" => ("Find fonts for Plume text", true, false, true, false),
        "find_icons" => ("Find icons for Plume icon layers", true, false, true, false),
        "set_variables" => ("Set Plume variables", false, true, true, false),
        "insert_nodes" => ("Insert Plume layers", false, false, false, false),
        "update_nodes" => ("Update Plume layers", false, false, true, false),
        "delete_nodes" => ("Delete Plume layers", false, true, true, false),
        "move_node" => ("Move a Plume layer", false, false, true, false),
        "generate_image" => ("Generate an image fill", false, false, false, true),
        "select_nodes" => ("Select Plume layers", false, false, true, false),
        "view_nodes" => ("View Plume layers as a picture or code", true, false, true, false),
        "save_document" => ("Save Plume document", false, false, true, false),
        "copy_nodes" => ("Copy Plume layers", false, false, false, false),
        "spawn_agents" => ("Start parallel designers", false, false, false, false),
        "send_prompt" => ("Ask Plume's built-in agent", false, false, false, true),
        "get_prompt_status" => ("Follow a prompt sent to Plume's agent", true, false, true, false),
        _ => ("", false, false, false, false),
    }
}

/// The definitions in the MCP `tools/list` form, with annotations. `outside` (an agent not
/// started by Plume) adds send_prompt and get_prompt_status. `disable_save` leaves out
/// save_document and `enable_spawn` adds spawn_agents (the `--disable_save_tool` and
/// `--enable_spawn_agents` flags of `plume --mcp`).
#[cfg(not(target_arch = "wasm32"))]
pub fn mcp_tools(disable_save: bool, enable_spawn: bool, images: bool, outside: bool) -> Value {
    let mut list = offered(enable_spawn, false, images);
    if outside {
        let at = list.iter().position(|(n, _, _)| *n == "save_document").unwrap_or(list.len());
        let extra: Vec<_> = definitions().into_iter().filter(|(n, _, _)| OUTSIDE_ONLY.contains(n)).collect();
        list.splice(at..at, extra);
    }
    Value::Array(
        list
            .into_iter()
            .filter(|(name, _, _)| !(disable_save && *name == "save_document"))
            .map(|(name, description, mut schema)| {
                // Outside agents can narrate their work into Plume's chat (Plume's own agents
                // stream their words there already).
                if outside && !OUTSIDE_ONLY.contains(&name) {
                    if let Some(props) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
                        props.insert("note".into(), json!({"type": "string", "description": NOTE_DESCRIPTION}));
                    }
                }
                let (title, read_only, destructive, idempotent, open_world) = annotations(name);
                json!({"name": name, "title": title, "description": description, "inputSchema": schema,
                    "annotations": {"title": title, "readOnlyHint": read_only, "destructiveHint": destructive,
                        "idempotentHint": idempotent, "openWorldHint": open_world}})
            })
            .collect(),
    )
}

/// The text an agent sees when a tool fails. Two tools put a fixed prefix before the error:
/// "could not read the app state" and "could not save the design".
#[cfg(not(target_arch = "wasm32"))]
pub fn failure_text(name: &str, error: &str) -> String {
    match name {
        "get_app_state" => format!("could not read the app state: {error}"),
        "save_document" => format!("could not save the design: {error}"),
        _ => error.to_string(),
    }
}

/// The optional `note` every tool offers outside agents (see `mcp_tools`): one sentence on what
/// the step is doing, shown in Plume's chat.
#[cfg(not(target_arch = "wasm32"))]
const NOTE_DESCRIPTION: &str = "Optional: one short sentence, in the language you speak with the person, on what this step does \
(e.g. \"Header done; now the stats row\"). Plume shows it in its chat so the person can follow along there; it doesn't change the design. \
Give one at each new stage of the work, not on every call.";

/// Take an outside agent's `note` out of a tool call's arguments, so the tool itself never sees it.
pub fn take_note(input: &mut Value) -> Option<String> {
    let note = input.as_object_mut()?.remove("note")?;
    let note = note.as_str()?.trim();
    (!note.is_empty()).then(|| note.to_string())
}

/// Some agents send list and object arguments as JSON text (`"agents": "[{...}]"`). Read those as
/// the JSON they hold.
pub fn normalize_args(input: &Value) -> Value {
    let mut v = input.clone();
    if let Value::Object(o) = &mut v {
        for key in ["nodes", "updates", "ids", "agents", "properties"] {
            if let Some(Value::String(t)) = o.get(key) {
                let t = t.trim();
                if t.starts_with('[') || t.starts_with('{') {
                    if let Ok(parsed) = serde_json::from_str::<Value>(t) {
                        o.insert(key.into(), parsed);
                    }
                }
            }
        }
    }
    v
}

/// Short text for the chat transcript: what a tool call did.
pub fn describe(name: &str, input: &Value) -> String {
    let input = &normalize_args(input);
    let count = |k: &str| input.get(k).and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    match name {
        "get_app_state" => "Looked at the canvas".into(),
        "read_guide" => match input.get("topic").and_then(|t| t.as_str()).filter(|t| !t.is_empty()) {
            Some(t) => format!("Skill · {t}"),
            None => "Skill · Plume design guide".into(),
        },
        "get_nodes" => "Read layers".into(),
        "find_nodes" => match input.get("name_contains").and_then(|q| q.as_str()).filter(|q| !q.trim().is_empty()) {
            Some(q) => format!("Looked for layers named \"{q}\""),
            None => "Looked for layers".into(),
        },
        "insert_nodes" => {
            let names: Vec<String> = input
                .get("nodes")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().map(|n| n.get("name").and_then(|s| s.as_str()).unwrap_or(doc::node_type(n)).to_string()).collect())
                .unwrap_or_default();
            if names.is_empty() { "Added layers".into() } else { format!("Added {}", names.join(", ")) }
        }
        "update_nodes" => format!("Changed {} layer{}", count("updates"), if count("updates") == 1 { "" } else { "s" }),
        "delete_nodes" => format!("Deleted {} layer{}", count("ids"), if count("ids") == 1 { "" } else { "s" }),
        "move_node" => "Moved a layer".into(),
        "find_empty_space" => "Found space on the canvas".into(),
        "get_variables" => "Read the variables".into(),
        "get_flows" => "Read the prototype's flows".into(),
        "find_fonts" => match input.get("query").and_then(|q| q.as_str()).filter(|q| !q.trim().is_empty()) {
            Some(q) => format!("Looked for fonts like \"{q}\""),
            None => "Looked through the fonts".into(),
        },
        "find_icons" => match input.get("query").and_then(|q| q.as_str()).filter(|q| !q.trim().is_empty()) {
            Some(q) => format!("Looked for icons like \"{q}\""),
            None => "Looked through the icons".into(),
        },
        "set_variables" => {
            let mut names: Vec<String> = input.get("variables").and_then(|v| v.as_object()).map(|o| o.keys().cloned().collect()).unwrap_or_default();
            let removed = input.get("remove").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
            let more = names.len().saturating_sub(4);
            names.truncate(4);
            let mut t = if names.is_empty() { "Changed variables".to_string() } else { format!("Set {}{}", names.join(", "), if more > 0 { format!(" +{more}") } else { String::new() }) };
            if removed > 0 {
                t.push_str(&format!(" · removed {removed}"));
            }
            t
        }
        "generate_image" => {
            let p = input.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
            let short: String = p.chars().take(60).collect();
            format!("Generating image: {short}{}", if p.chars().count() > 60 { "…" } else { "" })
        }
        "select_nodes" => "Selected layers".into(),
        "view_nodes" => format!("Looked at the design ({})", view_format(input).0),
        "copy_nodes" => "Copied a design".into(),
        "spawn_agents" => {
            let n = input.get("agents").and_then(|a| a.as_array()).map(|a| a.len()).unwrap_or(0);
            format!("Started {n} more designer{}", if n == 1 { "" } else { "s" })
        }
        "save_document" => "Saved the document".into(),
        other => other.replace('_', " "),
    }
}

/// A request for image generation the interface hands to a background thread.
pub struct ImageJob {
    pub placeholder: String,
    pub prompt: String,
    pub aspect: f32,
}

fn num(v: &Value) -> Option<f32> {
    v.as_f64().map(|f| f as f32)
}

/// Give every node in `v` an id that isn't in `taken` (keeping ids that are free), recursively.
/// `renamed` collects the ids that had to change, so links to those nodes can follow.
fn fresh_ids(v: &mut Value, taken: &mut HashSet<String>, renamed: &mut HashMap<String, String>) {
    if let Value::Object(o) = v {
        let asked = o.get("id").and_then(|i| i.as_str()).filter(|i| !i.is_empty()).map(String::from);
        let id = match &asked {
            Some(i) if !taken.contains(i) => i.clone(),
            _ => loop {
                let n = doc::new_id();
                if !taken.contains(&n) {
                    break n;
                }
            },
        };
        if let Some(old) = asked.filter(|old| *old != id) {
            renamed.insert(old, id.clone());
        }
        taken.insert(id.clone());
        o.insert("id".into(), json!(id));
        if !o.contains_key("type") {
            o.insert("type".into(), json!(if o.contains_key("children") { "frame" } else { "rectangle" }));
        }
        if let Some(Value::Array(ch)) = o.get_mut("children") {
            for c in ch {
                fresh_ids(c, taken, renamed);
            }
        }
    }
}

/// Merge `props` into an instance's override for the layer at `path` (a path id without its
/// first step): a property set to null is taken out of the override (the component's value shows
/// again), and a `type` replaces the layer whole, as in the document format.
fn override_descendant(inst: &mut Map<String, Value>, path: &str, props: Map<String, Value>) {
    let desc = inst.entry("descendants").or_insert_with(|| json!({}));
    if !desc.is_object() {
        *desc = json!({});
    }
    let Some(d) = desc.as_object_mut() else { return };
    if props.contains_key("type") {
        let clean: Map<String, Value> = props.into_iter().filter(|(k, v)| k != "id" && !v.is_null()).collect();
        d.insert(path.to_string(), Value::Object(clean));
    } else {
        let entry = d.entry(path.to_string()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        if let Some(e) = entry.as_object_mut() {
            for (k, v) in props {
                if k == "id" {
                    continue;
                }
                if v.is_null() {
                    e.remove(&k);
                } else {
                    e.insert(k, v);
                }
            }
        }
        if d.get(path).and_then(|e| e.as_object()).is_some_and(|e| e.is_empty()) {
            d.remove(path);
        }
    }
    if d.is_empty() {
        inst.remove("descendants");
    }
}

pub(crate) fn truncate_depth(v: &Value, depth: usize) -> Value {
    let mut v = v.clone();
    if let Value::Object(o) = &mut v {
        if let Some(Value::Array(ch)) = o.get_mut("children") {
            if depth == 0 {
                let n = ch.len();
                // One line per child, with its context notes, so the agent knows where to look.
                let outline: Vec<Value> = ch
                    .iter()
                    .map(|c| {
                        let mut row = json!({"id": doc::node_id(c), "type": doc::node_type(c), "name": doc::display_name(c)});
                        if let Some(t) = c.get("context").and_then(|t| t.as_str()).filter(|t| !t.trim().is_empty()) {
                            row["context"] = json!(t);
                        }
                        if let Some(i) = c.get("interactions") {
                            row["interactions"] = i.clone();
                        }
                        row
                    })
                    .collect();
                o.insert("children".into(), json!(format!("{n} children (read them with get_nodes)")));
                o.insert("child_outline".into(), Value::Array(outline));
            } else {
                for c in ch.iter_mut() {
                    *c = truncate_depth(c, depth - 1);
                }
            }
        }
    }
    v
}

/// Parse JSON that is still arriving: open strings, lists and objects are closed, and a half-written
/// key or value is cut back to the last complete one. `None` until something parses.
pub fn parse_partial(s: &str) -> Option<Value> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str(s) {
        return Some(v);
    }
    let mut cuts = Vec::new();
    let (mut in_str, mut esc) = (false, false);
    for (i, c) in s.char_indices() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            ',' => cuts.push(i),
            '{' | '[' => cuts.push(i + 1),
            _ => {}
        }
    }
    std::iter::once(s.len()).chain(cuts.into_iter().rev().take(16)).find_map(|end| close_and_parse(&s[..end]))
}

fn close_and_parse(p: &str) -> Option<Value> {
    let mut stack = Vec::new();
    let (mut in_str, mut esc) = (false, false);
    for c in p.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' => {
                stack.pop();
            }
            _ => {}
        }
    }
    let mut t = p.trim_end().to_string();
    if in_str {
        if esc {
            t.pop();
        }
        t.push('"');
    }
    while let Some(c) = stack.pop() {
        t.push(c);
    }
    serde_json::from_str(&t).ok()
}

const NODE_TYPES: [&str; 13] = ["frame", "group", "rectangle", "ellipse", "polygon", "line", "path", "text", "note", "icon", "icon_font", "ref", "image"];

/// The part of a streamed node that can already be drawn: nodes whose type has arrived, with
/// their children likewise.
fn drawable(n: &Value) -> Option<Value> {
    let t = n.get("type")?.as_str()?;
    if !NODE_TYPES.contains(&t) {
        return None;
    }
    let mut n = n.clone();
    if let Some(o) = n.as_object_mut() {
        match o.get("children").cloned() {
            Some(Value::Array(ch)) => {
                o.insert("children".into(), Value::Array(ch.iter().filter_map(drawable).collect()));
            }
            Some(_) => {
                o.remove("children");
            }
            None => {}
        }
    }
    Some(n)
}

impl App {
    /// Draw what has arrived of the tool calls still streaming: an `insert_nodes` shows its nodes
    /// as they are written (and rewrites them as more arrives), an `update_nodes` applies each
    /// update once it is complete. The real call later replaces the preview.
    pub fn refresh_live(&mut self, now: f64) {
        // Every refresh lays the whole document out (about 14 µs a layer): a big one is refreshed
        // less often, so most of the time stays with the person's own panning and editing.
        let every = (self.index.len() as f64 * 40e-6).clamp(0.08, 0.5);
        for i in 0..self.ai.live.len() {
            if self.ai.live[i].taken || !self.ai.live[i].dirty {
                continue;
            }
            if now - self.ai.live[i].last < every {
                if let Some(c) = &self.egui_ctx {
                    c.request_repaint_after(std::time::Duration::from_secs_f64(every));
                }
                continue;
            }
            let mut l = std::mem::take(&mut self.ai.live[i]);
            l.dirty = false;
            l.last = now;
            if let Some(v) = parse_partial(&l.json) {
                let v = normalize_args(&v);
                let label = describe(&l.name, &v);
                self.ai.tool_end(&l.owner, &l.id, Some(label), None);
                match l.name.as_str() {
                    "insert_nodes" => {
                        self.preview_insert(&mut l, &v);
                        // The frame being drawn into glows while the agent writes it.
                        let agent = l.owner.clone().unwrap_or_else(|| "main".into());
                        let parent = v.get("parent_id").and_then(|p| p.as_str()).map(String::from);
                        for id in l.inserted.iter().cloned().chain(parent).collect::<Vec<_>>() {
                            self.mark_working(&agent, &id, now);
                        }
                        if std::env::var_os("PLUME_TRACE_LIVE").is_some() {
                            eprintln!("live {} {}: {} bytes, {} preview nodes in the document", l.name, l.id, l.json.len(), self.doc.all_ids().len());
                        }
                    }
                    "update_nodes" => self.preview_update(&mut l, &v, now),
                    _ => {}
                }
            }
            self.ai.live[i] = l;
        }
    }

    fn remove_nodes(&mut self, ids: &[String]) {
        if !ids.is_empty() {
            self.take_out(ids);
            self.laid_out();
        }
    }

    /// `remove_nodes` without laying the document out again.
    fn take_out(&mut self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        for id in ids {
            if let Some(p) = self.doc.find_path(id) {
                self.doc.remove(&p);
            }
        }
        self.selection.retain(|s| !ids.contains(s));
        self.touch();
    }

    /// Runs many times a second while an agent writes, and a layout covers the whole document, so
    /// it is laid out only to find a new node's place; the frame that draws the preview does the rest.
    fn preview_insert(&mut self, l: &mut ai::LiveTool, v: &Value) {
        let old = std::mem::take(&mut l.inserted);
        self.take_out(&old);
        // Each with its index in the call, which is what `places` goes by.
        let nodes: Vec<(usize, Value)> =
            v.get("nodes").and_then(|n| n.as_array()).map(|a| a.iter().enumerate().filter_map(|(k, n)| Some((k, drawable(n)?))).collect()).unwrap_or_default();
        if nodes.is_empty() {
            return;
        }
        let parent = v.get("parent_id").and_then(|p| p.as_str()).filter(|s| !s.is_empty() && *s != "document").map(String::from);
        let ppath = match &parent {
            Some(p) => match self.doc.find_path(p) {
                Some(path) if self.doc.node(&path).map(|n| doc::can_have_children(doc::node_type(n))).unwrap_or(false) => path,
                _ => return,
            },
            None => vec![],
        };
        let mut taken: HashSet<String> = self.doc.all_ids().into_iter().collect();
        let mut index = v.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).unwrap_or(usize::MAX).min(self.doc.list_len(&ppath));
        for (k, mut n) in nodes {
            // (A preview's links aren't followed: the real call replaces it.)
            fresh_ids(&mut n, &mut taken, &mut HashMap::new());
            if parent.is_none() {
                if let Value::Object(o) = &mut n {
                    if !o.contains_key("x") || !o.contains_key("y") {
                        let (x, y) = *l.places.entry(k).or_insert_with(|| {
                            let w = o.get("width").and_then(num).unwrap_or(400.0);
                            let h = o.get("height").and_then(num).unwrap_or(400.0);
                            self.laid_out();
                            self.find_empty_space(w, h, 80.0)
                        });
                        o.insert("x".into(), json!(x));
                        o.insert("y".into(), json!(y));
                    }
                }
            }
            l.inserted.push(doc::node_id(&n).to_string());
            self.doc.insert(&ppath, index, n);
            index += 1;
            self.touch();
        }
        if let Some(p) = &parent {
            self.expanded.insert(p.clone());
        }
    }

    fn preview_update(&mut self, l: &mut ai::LiveTool, v: &Value, now: f64) {
        let Some(list) = v.get("updates").and_then(|u| u.as_array()) else { return };
        // The last entry may still be arriving.
        let complete = list.len().saturating_sub(1);
        if complete > l.applied {
            let batch: Vec<Value> = list[l.applied..complete].to_vec();
            l.applied = complete;
            let _ = self.run_tool("update_nodes", &json!({"updates": batch}), now);
        }
    }

    /// The real call for a streamed tool use arrived: take its preview off the canvas and give the
    /// call the places the preview used, so the design stays where it was drawn.
    pub fn finish_live(&mut self, call: &ai::ToolCall) -> Value {
        let mut input = normalize_args(&call.input);
        let pos = match &call.preview {
            Some(id) => self.ai.live.iter().position(|l| &l.id == id && !l.taken),
            None => {
                let owner = call.agent.clone().filter(|a| a != "Claude Code");
                self.ai.live.iter().position(|l| l.owner == owner && l.name == call.name && !l.taken)
            }
        };
        let Some(pos) = pos else { return input };
        self.ai.live[pos].taken = true;
        let ids = std::mem::take(&mut self.ai.live[pos].inserted);
        let places = self.ai.live[pos].places.clone();
        self.remove_nodes(&ids);
        let top = input.get("parent_id").and_then(|p| p.as_str()).filter(|s| !s.is_empty() && *s != "document").is_none();
        if call.name == "insert_nodes" && top {
            if let Some(nodes) = input.get_mut("nodes").and_then(|n| n.as_array_mut()) {
                for (k, n) in nodes.iter_mut().enumerate() {
                    if let (Some(o), Some((x, y))) = (n.as_object_mut(), places.get(&k)) {
                        if !o.contains_key("x") || !o.contains_key("y") {
                            o.insert("x".into(), json!(x));
                            o.insert("y".into(), json!(y));
                        }
                    }
                }
            }
        }
        input
    }

    /// Forget streamed tool uses (one by id, or every one of an agent), removing what they drew.
    pub fn drop_live(&mut self, id: Option<&str>, owner: &Option<String>) {
        let mut ids = Vec::new();
        self.ai.live.retain_mut(|l| {
            let hit = match id {
                Some(i) => l.id == i,
                None => &l.owner == owner,
            };
            if hit {
                ids.append(&mut l.inserted);
            }
            !hit
        });
        self.remove_nodes(&ids);
    }

    fn laid_out(&mut self) {
        if let Some(ctx) = self.egui_ctx.clone() {
            self.ensure_tree(&ctx);
        }
    }

    pub(crate) fn world_bounds(&self, id: &str) -> Option<Rect> {
        let (n, _) = self.rnode_path(id)?;
        Some(n.xf.bounds_of(n.size.x, n.size.y))
    }

    /// view_nodes' code choices: variables as `var()` unless `variables: "values"`, icons as
    /// SVG paths unless `icons: "reference"`.
    fn code_opts(&self, input: &Value) -> crate::export::CodeOpts {
        let vars = input.get("variables").and_then(|v| v.as_str()) != Some("values");
        let defaults: std::collections::HashMap<String, String> = self.doc.themes().into_iter().filter_map(|(axis, vals)| Some((axis, vals.first()?.clone()))).collect();
        crate::export::CodeOpts {
            vars: vars.then(|| crate::export::VarSheet { vars: self.doc.variables().cloned().unwrap_or_default(), defaults, shown: self.theme_sel.clone() }),
            icon_ref: input.get("icons").and_then(|v| v.as_str()) == Some("reference"),
            components: true,
        }
    }

    /// Free space for a new top-level frame: right of everything on the canvas, top-aligned with it.
    pub fn find_empty_space(&self, w: f32, h: f32, padding: f32) -> (f32, f32) {
        let others: Vec<Rect> = self.tree.iter().map(|n| n.xf.bounds_of(n.size.x, n.size.y)).collect();
        if others.is_empty() {
            return (0.0, 0.0);
        }
        let top = others.iter().map(|r| r.min.y).fold(f32::MAX, f32::min);
        let mut x = others.iter().map(|r| r.max.x).fold(f32::MIN, f32::max) + padding;
        loop {
            let cand = Rect::from_min_size(pos2(x, top), eframe::egui::vec2(w.max(1.0), h.max(1.0))).expand(padding * 0.5);
            match others.iter().find(|r| r.intersects(cand)) {
                Some(r) => x = r.max.x + padding,
                None => break,
            }
        }
        (x.round(), top.round())
    }

    /// Run one tool call against the open document.
    pub fn run_tool(&mut self, name: &str, input: &Value, now: f64) -> Result<Value, String> {
        self.laid_out();
        let input = &normalize_args(input);
        let empty = Map::new();
        let args = input.as_object().unwrap_or(&empty);
        match name {
            "get_app_state" => Ok(self.app_state()),
            "view_nodes" => {
                let ids = view_ids(input);
                for id in &ids {
                    if self.doc.node_by_id(id).is_none() && self.rnode_path(id).is_none() {
                        return Err(format!("no node with id {id}"));
                    }
                }
                let nodes: Vec<&crate::model::RNode> = if ids.is_empty() { self.tree.iter().filter(|n| n.visible).collect() } else { ids.iter().filter_map(|i| self.rnode_path(i).map(|(n, _)| n)).collect() };
                if nodes.is_empty() {
                    return Err("there is nothing on the canvas to show".into());
                }
                let opts = self.code_opts(input);
                let page = crate::export::Page { scaffold: true, center: true, body: crate::export::own_page_color(&nodes), canvas: false };
                match view_format(input) {
                    ("svg", _) => Ok(json!(crate::export::to_svg(&nodes))),
                    ("html", _) => Ok(json!(crate::export::to_html_code(&nodes, crate::export::Flavor::Css, page, &opts))),
                    ("tailwind", _) => Ok(json!(crate::export::to_html_code(&nodes, crate::export::Flavor::Tailwind, page, &opts))),
                    // Pictures are taken by the window a few frames later (see chat.rs pump_ai).
                    _ => Err("pictures can't be taken here; ask for svg or html".into()),
                }
            }
            "read_guide" => match args.get("topic").and_then(|t| t.as_str()).filter(|t| !t.trim().is_empty()) {
                None => Ok(json!(crate::skills::system_prompt(&self.ai.settings))),
                Some(t) => match crate::skills::find(t) {
                    Some(k) => Ok(json!(k.body)),
                    None => Err(format!("no guide called {t}. {}", crate::skills::index())),
                },
            },
            "copy_nodes" => {
                let ids: Vec<String> = args.get("ids").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
                if ids.is_empty() {
                    return Err("`ids` is empty".into());
                }
                let suffix = args.get("name_suffix").and_then(|v| v.as_str()).unwrap_or("").to_string();
                self.checkpoint("ai", now);
                let mut made = Vec::new();
                let mut copies = ids.iter().map(|id| self.doc.node_by_id(id).cloned().ok_or_else(|| format!("no node with id {id}"))).collect::<Result<Vec<Value>, String>>()?;
                doc::reassign_ids(&mut copies);
                for (id, mut copy) in ids.into_iter().zip(copies) {
                    let path = self.doc.find_path(&id).ok_or_else(|| format!("no node with id {id}"))?;
                    if !suffix.is_empty() {
                        let name = self.doc.node(&path).map(doc::display_name).unwrap_or_default();
                        copy["name"] = json!(format!("{name}{suffix}"));
                    }
                    let (last, parent) = path.split_last().ok_or("bad path")?;
                    if parent.is_empty() {
                        let b = self.world_bounds(&id).unwrap_or(Rect::from_min_size(pos2(0.0, 0.0), eframe::egui::vec2(400.0, 400.0)));
                        let (x, y) = self.find_empty_space(b.width(), b.height(), 80.0);
                        copy["x"] = json!(x);
                        copy["y"] = json!(y);
                        let n = self.doc.list_len(&[]);
                        self.doc.insert(&[], n, copy.clone());
                    } else {
                        self.doc.insert(parent, last + 1, copy.clone());
                    }
                    self.touch();
                    self.laid_out();
                    made.push(doc::node_id(&copy).to_string());
                }
                self.selection = made.clone();
                let layouts: Vec<Value> = made.iter().map(|i| self.id_with_bounds(i)).collect();
                Ok(json!({"copies": layouts}))
            }
            "spawn_agents" => {
                let list = args.get("agents").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                let tasks: Vec<(Option<String>, String)> = list
                    .iter()
                    .filter_map(|a| {
                        let task = a.get("task").and_then(|t| t.as_str()).or_else(|| a.as_str())?.trim().to_string();
                        let name = a.get("name").and_then(|n| n.as_str()).map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
                        (!task.is_empty()).then_some((name, task))
                    })
                    .collect();
                if tasks.is_empty() {
                    return Err("`agents` needs at least one entry with a `task`".into());
                }
                let started = self.spawn_designers(tasks)?;
                Ok(json!({"started": started, "note": "They are working now. Continue with your own part; don't redo theirs."}))
            }
            "get_nodes" => {
                let opts = crate::inspect::ReadOpts {
                    depth: args.get("depth").and_then(|d| d.as_u64()).unwrap_or(3) as usize,
                    resolve_instances: args.get("resolve_instances").and_then(|d| d.as_bool()).unwrap_or(false),
                    include_bounds: args.get("include_bounds").and_then(|d| d.as_bool()).unwrap_or(true),
                };
                let ids: Vec<String> = match args.get("ids").and_then(|v| v.as_array()) {
                    Some(a) if !a.is_empty() => a.iter().filter_map(|s| s.as_str().map(String::from)).collect(),
                    _ => self.doc.children().iter().map(|n| doc::node_id(n).to_string()).collect(),
                };
                let out: Vec<Value> = ids
                    .into_iter()
                    .map(|id| match self.read_node(&id, &opts) {
                        Ok(v) => v,
                        Err(e) => json!({"id": id, "error": e}),
                    })
                    .collect();
                match args.get("format").and_then(|f| f.as_str()).unwrap_or("json") {
                    "json" => Ok(Value::Array(out)),
                    "outline" => {
                        let mut text = String::new();
                        for v in &out {
                            match v.get("error").and_then(|e| e.as_str()) {
                                Some(e) => text.push_str(&format!("{} error: {e}\n", doc::node_id(v))),
                                None => {
                                    let n = self.rnode_chain(doc::node_id(v)).and_then(|c| c.last().copied());
                                    crate::inspect::outline(v, n, 0, &mut text)
                                }
                            }
                        }
                        Ok(json!(text))
                    }
                    other => Err(format!("unknown format \"{other}\"; use json or outline")),
                }
            }
            "find_nodes" => {
                let q = args.get("name_contains").and_then(|v| v.as_str()).unwrap_or("");
                let kind = args.get("type").and_then(|v| v.as_str()).filter(|t| !t.is_empty());
                let within = args.get("within").and_then(|v| v.as_str()).filter(|t| !t.is_empty());
                let inst = args.get("include_instances").and_then(|v| v.as_bool()).unwrap_or(false);
                let limit = args.get("limit").and_then(|l| l.as_u64()).unwrap_or(50).clamp(1, 1000) as usize;
                self.find_nodes(q, kind, within, inst, limit)
            }
            "insert_nodes" => {
                let mut nodes = args.get("nodes").and_then(|v| v.as_array()).cloned().ok_or("`nodes` must be a list of node objects")?;
                if nodes.is_empty() {
                    return Err("`nodes` is empty".into());
                }
                let parent = args.get("parent_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "document").map(String::from);
                let ppath = match &parent {
                    Some(p) => {
                        let path = self.doc.find_path(p).ok_or_else(|| format!("no node with id {p}"))?;
                        let t = self.doc.node(&path).map(doc::node_type).unwrap_or("");
                        if !doc::can_have_children(t) {
                            return Err(format!("{p} is a {t} and can't hold children; insert into a frame"));
                        }
                        path
                    }
                    None => vec![],
                };
                self.checkpoint("ai", now);
                let mut taken: HashSet<String> = self.doc.all_ids().into_iter().collect();
                let mut index = args.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).unwrap_or(usize::MAX).min(self.doc.list_len(&ppath));
                let mut ids = Vec::new();
                if nodes.iter().any(|n| !n.is_object()) {
                    return Err("every entry of `nodes` must be an object".into());
                }
                let mut renamed = HashMap::new();
                nodes.iter_mut().for_each(|n| fresh_ids(n, &mut taken, &mut renamed));
                nodes.iter_mut().for_each(|n| crate::flow::retarget(n, &renamed));
                for mut n in nodes {
                    if parent.is_none() {
                        if let Value::Object(o) = &mut n {
                            if !o.contains_key("x") || !o.contains_key("y") {
                                let w = o.get("width").and_then(num).unwrap_or(400.0);
                                let h = o.get("height").and_then(num).unwrap_or(400.0);
                                let (x, y) = self.find_empty_space(w, h, 80.0);
                                o.insert("x".into(), json!(x));
                                o.insert("y".into(), json!(y));
                            }
                        }
                    }
                    ids.push(doc::node_id(&n).to_string());
                    self.doc.insert(&ppath, index, n);
                    index += 1;
                    self.touch();
                    // Lay out now so the next top-level node finds this one in the way.
                    self.laid_out();
                }
                if let Some(p) = &parent {
                    self.expanded.insert(p.clone());
                }
                self.selection = ids.clone();
                let layouts: Vec<Value> = ids.iter().map(|i| self.id_with_bounds(i)).collect();
                let warnings: Vec<String> = ids.iter().filter_map(|i| self.doc.node_by_id(i)).flat_map(|n| crate::vars::reference_warnings(&self.doc, n)).collect();
                Ok(self.with_warnings(json!({"inserted": layouts}), &ids, warnings))
            }
            "update_nodes" => {
                let updates = args.get("updates").and_then(|v| v.as_array()).cloned().ok_or("`updates` must be a list")?;
                self.checkpoint("ai", now);
                let mut done = Vec::new();
                let mut errors = Vec::new();
                for u in updates {
                    let Some(id) = u.get("id").and_then(|v| v.as_str()).map(String::from) else {
                        errors.push("an update without `id`".to_string());
                        continue;
                    };
                    let Some(props) = u.get("properties").and_then(|v| v.as_object()).cloned() else {
                        errors.push(format!("{id}: `properties` must be an object"));
                        continue;
                    };
                    if self.doc.node_by_id(&id).is_none() {
                        // A path id (`inst/layer`) changes that layer in this instance only: the
                        // properties go into the instance's `descendants` override for it.
                        let inside = id.split_once('/').map(|(a, b)| (a.to_string(), b.to_string()));
                        match inside {
                            Some((root, rest)) if self.rnode_path(&id).is_some() && self.doc.node_by_id(&root).map(doc::node_type) == Some("ref") => {
                                self.edit_node(&root, |o| override_descendant(o, &rest, props));
                                done.push(id);
                            }
                            _ => errors.push(format!("{id}: no node with this id")),
                        }
                        continue;
                    }
                    let mut taken: HashSet<String> = self.doc.all_ids().into_iter().collect();
                    self.edit_node(&id, |o| {
                        for (k, mut v) in props {
                            if k == "id" {
                                continue;
                            }
                            if v.is_null() {
                                o.remove(&k);
                                continue;
                            }
                            if k == "children" {
                                if let Value::Array(ch) = &mut v {
                                    let mut renamed = HashMap::new();
                                    ch.iter_mut().for_each(|c| fresh_ids(c, &mut taken, &mut renamed));
                                    ch.iter_mut().for_each(|c| crate::flow::retarget(c, &renamed));
                                }
                            }
                            o.insert(k, v);
                        }
                    });
                    done.push(id);
                }
                self.laid_out();
                let layouts: Vec<Value> = done.iter().map(|i| self.id_with_bounds(i)).collect();
                if done.is_empty() && !errors.is_empty() {
                    return Err(errors.join("; "));
                }
                let warnings: Vec<String> = done.iter().filter_map(|i| self.doc.node_by_id(i)).flat_map(|n| crate::vars::reference_warnings(&self.doc, n)).collect();
                Ok(self.with_warnings(json!({"updated": layouts, "errors": errors}), &done, warnings))
            }
            "delete_nodes" => {
                let ids: Vec<String> = args.get("ids").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
                self.checkpoint("ai", now);
                let mut deleted = Vec::new();
                for id in ids {
                    if let Some(p) = self.doc.find_path(&id) {
                        self.doc.remove(&p);
                        deleted.push(id);
                    }
                }
                self.selection.retain(|s| !deleted.contains(s));
                self.touch();
                Ok(json!({"deleted": deleted}))
            }
            "move_node" => {
                let id = args.get("id").and_then(|v| v.as_str()).ok_or("`id` is required")?.to_string();
                let parent = args.get("parent_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty() && *s != "document").map(String::from);
                if let Some(p) = &parent {
                    if p == &id || self.doc.find_path(p).map(|pp| self.doc.find_path(&id).map(|ip| pp.starts_with(&ip)).unwrap_or(false)).unwrap_or(false) {
                        return Err("a node can't move inside itself".into());
                    }
                }
                let path = self.doc.find_path(&id).ok_or_else(|| format!("no node with id {id}"))?;
                self.checkpoint("ai", now);
                let node = self.doc.remove(&path).ok_or("could not remove the node")?;
                let ppath = match &parent {
                    Some(p) => self.doc.find_path(p).ok_or_else(|| format!("no node with id {p}"))?,
                    None => vec![],
                };
                let index = args.get("index").and_then(|i| i.as_u64()).map(|i| i as usize).unwrap_or(usize::MAX).min(self.doc.list_len(&ppath));
                self.doc.insert(&ppath, index, node);
                self.touch();
                self.laid_out();
                let mut r = Map::new();
                r.insert("moved".into(), json!(id));
                r.extend(self.bounds_entry(&id));
                Ok(Value::Object(r))
            }
            "find_fonts" => {
                crate::fonts::sync_document(&self.doc);
                crate::fonts::ensure_system();
                let q = input.get("query").and_then(|q| q.as_str()).unwrap_or("");
                let cat = input.get("category").and_then(|c| c.as_str());
                let src = input.get("source").and_then(|c| c.as_str());
                let limit = input.get("limit").and_then(|l| l.as_u64()).unwrap_or(20).clamp(1, 200) as usize;
                let found: Vec<Value> = crate::fonts::search(q, cat, 5000)
                    .into_iter()
                    .filter(|f| src.map(|s| f.source.label() == s).unwrap_or(true))
                    .take(limit)
                    .map(|f| {
                        let mut w: Vec<u16> = f.styles.iter().filter(|s| !s.1).map(|s| s.0).collect();
                        w.dedup();
                        let mut it: Vec<u16> = f.styles.iter().filter(|s| s.1).map(|s| s.0).collect();
                        it.dedup();
                        let mut o = json!({"name": f.name, "source": f.source.label(), "weights": w});
                        if !f.category.is_empty() {
                            o["category"] = json!(f.category);
                        }
                        if !it.is_empty() {
                            o["italic_weights"] = json!(it);
                        }
                        o
                    })
                    .collect();
                Ok(json!({"fonts": found, "note": "Set a text layer's fontFamily to the exact name and fontWeight to one of its weights; fontStyle \"italic\" uses an italic when the family has one."}))
            }
            "find_icons" => {
                let lib = input.get("library").and_then(|c| c.as_str()).unwrap_or(crate::icons::DEFAULT_FAMILY);
                let Some(fam) = crate::icons::canonical(lib) else {
                    return Err(format!("unknown icon library \"{lib}\"; use one of: {}", crate::icons::FAMILIES.join(", ")));
                };
                let q = input.get("query").and_then(|q| q.as_str()).unwrap_or("");
                let limit = input.get("limit").and_then(|l| l.as_u64()).unwrap_or(40).clamp(1, 500) as usize;
                let all = crate::icons::search(fam, q);
                let names: Vec<&str> = all.iter().copied().take(limit).collect();
                Ok(json!({"library": fam, "matches": all.len(), "icons": names,
                    "note": "Use {\"type\": \"icon\", \"icon\": <name>, \"library\": <family>, \"width\": 24, \"height\": 24, \"fill\": <colour>}. The glyph is centred in the box at the size of its shorter side."}))
            }
            "get_flows" => self.flows(input),
            "get_variables" => {
                let bc = crate::model::BuildCtx::new(&self.doc);
                let resolved: Map<String, Value> = self.doc.variables().map(|m| m.keys().map(|k| (k.clone(), bc.resolve(&json!(format!("${k}")), &self.theme_sel))).collect()).unwrap_or_default();
                let mut out = json!({
                    "variables": self.doc.variables().cloned().map(Value::Object).unwrap_or(json!({})),
                    "themes": self.doc.json.get("themes").cloned().unwrap_or(json!({})),
                    "theme_shown": self.theme_sel,
                    "values_now": resolved,
                    "bindable_properties": crate::vars::bindable(),
                    "reference": "Bind a property with \"$name\", e.g. {\"fill\": \"$--accent\", \"gap\": \"$--space-2\", \"fontFamily\": \"$--font-body\"}."
                });
                if let Some(w) = crate::sample::welcome_variables_entry(&self.doc) {
                    out["welcome_sample"] = w;
                }
                Ok(out)
            }
            "set_variables" => {
                self.checkpoint("ai", now);
                let r = crate::vars::set_variables(&mut self.doc.json, input)?;
                for (axis, vals) in self.doc.themes() {
                    if !self.theme_sel.contains_key(&axis) {
                        if let Some(first) = vals.first() {
                            self.theme_sel.insert(axis, first.clone());
                        }
                    }
                }
                self.touch();
                self.laid_out();
                Ok(r)
            }
            "find_empty_space" => {
                let w = args.get("width").and_then(num).unwrap_or(400.0);
                let h = args.get("height").and_then(num).unwrap_or(400.0);
                let pad = args.get("padding").and_then(num).unwrap_or(80.0);
                let (x, y) = self.find_empty_space(w, h, pad);
                Ok(json!({"x": x, "y": y}))
            }
            "generate_image" => {
                let id = args.get("node_id").and_then(|v| v.as_str()).ok_or("`node_id` is required")?.to_string();
                let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if prompt.is_empty() {
                    return Err("`prompt` is empty".into());
                }
                if self.ai.settings.placeholders_only {
                    return Err("The person chose placeholders only: leave a neutral frame named with a tag such as <background_image>, with the tag as small muted text inside.".into());
                }
                if let Some(why) = self.ai.settings.image_not_ready() {
                    return Err(format!("Image generation isn't set up: {why}. Design without the image for now (a neutral placeholder fill) and tell the person."));
                }
                let t = self.doc.node_by_id(&id).map(|n| doc::node_type(n).to_string()).ok_or_else(|| format!("no node with id {id}"))?;
                if t == "text" || t == "ref" {
                    return Err(format!("{id} is a {t}; image fills go on frames and rectangles"));
                }
                let aspect = self.world_bounds(&id).map(|b| b.width() / b.height().max(1.0)).unwrap_or(1.0);
                let placeholder = format!("{PENDING_PREFIX}{}", doc::new_id());
                self.checkpoint("ai", now);
                self.edit_node(&id, |o| {
                    o.insert("fill".into(), json!({"type": "image", "url": placeholder, "mode": "fill"}));
                });
                self.start_image_job(ImageJob { placeholder: placeholder.clone(), prompt, aspect });
                Ok(json!({"status": "pending", "url": placeholder, "note": "The picture lands in this fill when it is ready. Don't generate it again."}))
            }
            "select_nodes" => {
                let ids: Vec<String> = args.get("ids").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
                // A layer inside an instance can't be selected by itself: its instance is.
                let mut mapped = Map::new();
                let mut sel: Vec<String> = Vec::new();
                for i in ids {
                    let pick = if self.doc.node_by_id(&i).is_some() {
                        Some(i.clone())
                    } else if self.rnode_path(&i).is_some() {
                        let root = i.split('/').next().unwrap_or("").to_string();
                        mapped.insert(i.clone(), json!(root));
                        Some(root)
                    } else {
                        None
                    };
                    if let Some(p) = pick.filter(|p| !sel.contains(p)) {
                        sel.push(p);
                    }
                }
                self.selection = sel;
                if !self.selection.is_empty() {
                    self.zoom_to_selection();
                }
                if mapped.is_empty() {
                    Ok(json!({"selected": self.selection}))
                } else {
                    Ok(json!({"selected": self.selection, "selected_instance_for": mapped}))
                }
            }
            "save_document" => {
                let path = match (args.get("path").and_then(|v| v.as_str()), self.doc.path.clone()) {
                    (_, Some(p)) => p,
                    (Some(p), None) => {
                        let p = std::path::PathBuf::from(p);
                        if p.extension().is_none() { p.with_extension(crate::doc::EXT) } else { p }
                    }
                    (None, None) => return Err("the document was never saved: pass `path` (a .plm file), or let the person save it".into()),
                };
                self.doc.save_to(&path)?;
                self.saved_revision = self.revision;
                self.images.base_dir = path.parent().map(|d| d.to_path_buf());
                crate::files::push_recent(&mut self.recent, &path);
                Ok(json!({"saved": path.display().to_string()}))
            }
            "send_prompt" | "get_prompt_status" => Err("this tool is only answered through Plume's MCP bridge".into()),
            other => Err(format!("unknown tool {other}")),
        }
    }

    /// An editing tool's answer with what is wrong in the nodes it wrote, when anything is.
    fn with_warnings(&self, mut answer: Value, ids: &[String], variables: Vec<String>) -> Value {
        if !variables.is_empty() {
            answer["variable_warnings"] = json!(variables);
        }
        let links: Vec<String> = ids.iter().filter_map(|i| self.doc.node_by_id(i)).flat_map(|n| crate::flow::warnings(&self.doc, n)).collect();
        if !links.is_empty() {
            answer["interaction_warnings"] = json!(links);
        }
        answer
    }

    pub fn app_state(&self) -> Value {
        let selection: Vec<Value> = self
            .selection
            .iter()
            .filter_map(|id| {
                self.doc.node_by_id(id).map(|n| {
                    let mut v = json!({"id": id, "name": doc::display_name(n), "type": doc::node_type(n)});
                    v.as_object_mut().unwrap().extend(self.bounds_entry(id));
                    if let Some(c) = n.get("context").and_then(|c| c.as_str()).filter(|c| !c.trim().is_empty()) {
                        v["context"] = json!(c);
                    }
                    v
                })
            })
            .collect();
        let top: Vec<Value> = self
            .doc
            .children()
            .iter()
            .map(|n| {
                let id = doc::node_id(n);
                let mut v = json!({"id": id, "name": doc::display_name(n), "type": doc::node_type(n)});
                if n.get("reusable").and_then(|r| r.as_bool()) == Some(true) {
                    v["reusable"] = json!(true);
                }
                v["bounds"] = self.bounds_entry(id).remove("bounds").unwrap_or(Value::Null);
                if let Some(c) = n.get("context").and_then(|c| c.as_str()).filter(|c| !c.trim().is_empty()) {
                    v["context"] = json!(c);
                }
                if let Some(f) = crate::flow::flow_name(n) {
                    v["flow"] = json!(f);
                }
                v
            })
            .collect();
        let view = {
            let a = self.to_world(self.canvas_rect.min);
            let b = self.to_world(self.canvas_rect.max);
            json!({"x": a.x.round(), "y": a.y.round(), "width": (b.x - a.x).round(), "height": (b.y - a.y).round(), "zoom": self.zoom})
        };
        let themes: Vec<Value> = self.doc.themes().into_iter().map(|(axis, vals)| json!({"axis": axis, "values": vals})).collect();
        let mut variables = json!({
            "count": self.doc.variables().map(|m| m.len()).unwrap_or(0),
            "names": self.doc.variables().map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            "read_with": "get_variables (types, values per theme, values now and which properties each type can drive)"
        });
        // The sample's own variables are no palette to follow: say which they are.
        if let Some(w) = crate::sample::welcome_variables_entry(&self.doc) {
            variables["welcome_sample"] = w;
        }
        json!({
            "app": "Plume",
            "document": {
                "file": self.doc.path.as_ref().map(|p| p.display().to_string()),
                "name": self.doc.file_name(),
                "unsaved_changes": self.is_modified(),
            },
            "selection": selection,
            "top_level": top,
            "variables": variables,
            "themes": themes,
            "prototype": self.flows_summary(),
            "visible_canvas": view,
            "image_generation": match (self.ai.settings.placeholders_only, self.ai.settings.image_not_ready()) {
                (true, _) => "off: the person chose placeholders only (leave tagged placeholders such as <background_image>)".to_string(),
                (false, None) => format!("available ({})", crate::ai::image_model(&self.ai.settings.image_model).name),
                (false, Some(why)) => format!("off, {why} (leave tagged placeholders such as <background_image>)"),
            },
        })
    }

    /// Put a finished picture into every fill still waiting on `placeholder` (or drop the fill when
    /// generation failed).
    pub fn resolve_image(&mut self, placeholder: &str, result: &Result<String, String>) -> bool {
        fn walk(v: &mut Value, placeholder: &str, result: &Result<String, String>, hit: &mut bool) {
            match v {
                Value::Object(o) => {
                    if let Some(fill) = o.get_mut("fill") {
                        fix_fill(fill, placeholder, result, hit);
                    }
                    for (_, c) in o.iter_mut() {
                        if c.is_array() || c.is_object() {
                            walk(c, placeholder, result, hit);
                        }
                    }
                }
                Value::Array(a) => a.iter_mut().for_each(|c| walk(c, placeholder, result, hit)),
                _ => {}
            }
        }
        fn fix_fill(fill: &mut Value, placeholder: &str, result: &Result<String, String>, hit: &mut bool) {
            let is_pending = |f: &Value| f.get("url").and_then(|u| u.as_str()) == Some(placeholder);
            match fill {
                Value::Array(list) => {
                    for f in list.iter_mut() {
                        if is_pending(f) {
                            *hit = true;
                            if let Ok(url) = result {
                                f["url"] = json!(url);
                            }
                        }
                    }
                    if result.is_err() {
                        list.retain(|f| !is_pending(f));
                    }
                }
                f if is_pending(f) => {
                    *hit = true;
                    match result {
                        Ok(url) => f["url"] = json!(url),
                        Err(_) => *f = json!("#E4E4E7"),
                    }
                }
                _ => {}
            }
        }
        let mut hit = false;
        let mut children = Value::Array(std::mem::take(self.doc.children_mut()));
        walk(&mut children, placeholder, result, &mut hit);
        if let Value::Array(c) = children {
            *self.doc.children_mut() = c;
        }
        // Undo snapshots taken while the picture was pending get it too, so undo doesn't bring back
        // a fill that never resolves.
        for s in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            if let Some(c) = s.json.get_mut("children") {
                let mut h = false;
                walk(c, placeholder, result, &mut h);
            }
        }
        if hit {
            self.touch();
        }
        hit
    }
}

#[cfg(test)]
mod partial_tests {
    use super::*;

    #[test]
    fn half_written_json_shows_what_has_arrived() {
        let full = r#"{"nodes":[{"type":"frame","name":"Home","children":[{"type":"text","content":"Hello there"},{"type":"rect"#;
        let v = parse_partial(full).unwrap();
        assert_eq!(v["nodes"][0]["children"][0]["content"], "Hello there");
        let d = drawable(&v["nodes"][0]).unwrap();
        // The child whose type is still "rect" (not yet "rectangle") isn't drawn.
        assert_eq!(d["children"].as_array().unwrap().len(), 1);
        let v = parse_partial(r#"{"nodes":[{"type":"text","content":"Hel"#).unwrap();
        assert_eq!(v["nodes"][0]["content"], "Hel");
        let v = parse_partial(r#"{"nodes":[{"type":"text","conte"#).unwrap();
        assert_eq!(v["nodes"][0]["type"], "text");
        assert!(parse_partial(r#"{"nod"#).is_some());
    }
}

#[cfg(test)]
mod image_offer_tests {
    #[test]
    fn generate_image_only_with_a_provider() {
        let names = |images| super::offered(true, false, images).into_iter().map(|(n, _, _)| n).collect::<Vec<_>>();
        assert!(names(true).contains(&"generate_image"));
        assert!(!names(false).contains(&"generate_image"));
        let mut s = crate::ai::AiSettings::default();
        s.placeholders_only = true;
        assert!(!s.images_on());
        assert!(crate::skills::system_prompt(&s).contains("<background_image>"));
        assert_eq!(s.images_off_reason(), Some(crate::guide::NoImages::Chosen));
    }
}

/// view_nodes: the format asked for (png, jpeg, svg or html) and whether it's a picture.
pub fn view_format(input: &Value) -> (&'static str, bool) {
    match input.get("format").and_then(|f| f.as_str()).unwrap_or("png").trim().to_ascii_lowercase().as_str() {
        "svg" => ("svg", false),
        "html" | "code" => ("html", false),
        "tailwind" | "html-tailwind" => ("tailwind", false),
        "jpeg" | "jpg" => ("jpeg", true),
        _ => ("png", true),
    }
}

/// view_nodes: the ids asked for (empty for the whole canvas).
pub fn view_ids(input: &Value) -> Vec<String> {
    input.get("ids").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// A tool answer made of MCP content blocks (an image and a caption) instead of plain text.
/// `mcp.rs` passes the blocks on as they are; the in-app agents turn them into their API's image
/// parts.
pub fn content_blocks(v: &Value) -> Option<&Vec<Value>> {
    v.get("__content").and_then(|c| c.as_array())
}

/// The longest side of a picture for an agent, in px: what vision models read without shrinking
/// it again.
pub const PICTURE_MAX: u32 = 1568;

/// Encode a picture for view_nodes, scaled down to `PICTURE_MAX`, with its caption.
pub fn picture_blocks(img: &eframe::egui::ColorImage, jpeg: bool, caption: &str) -> Result<Vec<Value>, String> {
    use base64::Engine;
    let [w, h] = img.size;
    let mut buf = Vec::with_capacity(w * h * 4);
    for p in &img.pixels {
        buf.extend_from_slice(&p.to_srgba_unmultiplied());
    }
    let mut rgba = image::RgbaImage::from_raw(w as u32, h as u32, buf).ok_or("the picture came out empty")?;
    if rgba.width().max(rgba.height()) > PICTURE_MAX {
        let k = PICTURE_MAX as f32 / rgba.width().max(rgba.height()) as f32;
        let (nw, nh) = (((rgba.width() as f32 * k).round() as u32).max(1), ((rgba.height() as f32 * k).round() as u32).max(1));
        rgba = image::imageops::resize(&rgba, nw, nh, image::imageops::FilterType::Triangle);
    }
    let (fw, fh) = (rgba.width(), rgba.height());
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mime = if jpeg {
        image::DynamicImage::ImageRgba8(rgba).to_rgb8().write_to(&mut bytes, image::ImageFormat::Jpeg).map_err(|e| e.to_string())?;
        "image/jpeg"
    } else {
        rgba.write_to(&mut bytes, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        "image/png"
    };
    let data = base64::engine::general_purpose::STANDARD.encode(bytes.into_inner());
    Ok(vec![
        json!({"type": "image", "data": data, "mimeType": mime}),
        json!({"type": "text", "text": format!("{caption} ({fw}x{fh} px {})", if jpeg { "JPEG" } else { "PNG" })}),
    ])
}

#[cfg(test)]
mod view_tests {
    use super::*;

    #[test]
    fn unexpanded_children_keep_their_context_in_the_outline() {
        let node = json!({"type": "frame", "id": "f", "children": [
            {"type": "ellipse", "id": "a", "name": "Avatar", "context": "Author photo"},
            {"type": "text", "id": "t", "name": "Title", "content": "Hi"}
        ]});
        let v = truncate_depth(&node, 0);
        assert_eq!(v["children"], json!("2 children (read them with get_nodes)"));
        assert_eq!(v["child_outline"][0]["context"], json!("Author photo"));
        assert!(v["child_outline"][1].get("context").is_none());
        // Expanded children are the nodes themselves, context included.
        assert_eq!(truncate_depth(&node, 1)["children"][0]["context"], json!("Author photo"));
    }

    #[test]
    fn formats_and_ids_are_read() {
        assert_eq!(view_format(&json!({})), ("png", true));
        assert_eq!(view_format(&json!({"format": "JPG"})), ("jpeg", true));
        assert_eq!(view_format(&json!({"format": "svg"})), ("svg", false));
        assert_eq!(view_format(&json!({"format": "html"})), ("html", false));
        assert_eq!(view_format(&json!({"format": "tailwind"})), ("tailwind", false));
        assert_eq!(view_ids(&json!({"ids": ["a", "b"]})), vec!["a".to_string(), "b".to_string()]);
        assert!(offered(false, false, false).iter().any(|(n, _, _)| *n == "view_nodes"));
    }

    #[test]
    fn big_pictures_are_scaled_to_1568_and_sent_as_image_blocks() {
        use base64::Engine;
        let img = eframe::egui::ColorImage::new([3000, 1000], vec![eframe::egui::Color32::RED; 3000 * 1000]);
        let blocks = picture_blocks(&img, false, "Test").unwrap();
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[0]["mimeType"], "image/png");
        let bytes = base64::engine::general_purpose::STANDARD.decode(blocks[0]["data"].as_str().unwrap()).unwrap();
        let png = image::load_from_memory(&bytes).unwrap();
        assert_eq!((png.width(), png.height()), (1568, 523));
        assert!(blocks[1]["text"].as_str().unwrap().contains("1568x523"));
        let j = picture_blocks(&img, true, "Test").unwrap();
        assert_eq!(j[0]["mimeType"], "image/jpeg");
    }
}

#[cfg(test)]
mod structure_tests {
    use super::*;
    use crate::doc::Document;

    /// A column with an auto layout, two components (one using the other), an instance with
    /// overrides, a clipping frame and variables with a themed value.
    const DOC: &str = r##"{
      "version": "2.22",
      "themes": {"Vision": ["normal", "deuteranopia"]},
      "variables": {
        "color.ok": {"type": "color", "value": [{"value": "#3FB950"}, {"value": "#58A6FF", "theme": {"Vision": "deuteranopia"}}]},
        "font.body": {"type": "string", "value": "Inter"}
      },
      "children": [
        {"type": "frame", "id": "col", "name": "Column", "x": 0, "y": 0, "width": 200, "layout": "vertical", "gap": 4, "padding": 8, "children": [
          {"type": "rectangle", "id": "r1", "name": "Row", "width": "fill_container", "height": 20, "fill": "$color.ok"},
          {"type": "text", "id": "t1", "name": "Label", "content": "Hi", "fill": "$color.ok", "fontFamily": "$font.body"},
          {"type": "icon", "id": "ic", "name": "Check", "icon": "check", "library": "lucide", "width": 24, "height": 24, "fill": "$color.ok"}
        ]},
        {"type": "frame", "id": "comp", "name": "Chip", "reusable": true, "x": 400, "y": 0, "width": 60, "height": 20, "layout": "none", "children": [
          {"type": "text", "id": "lbl", "name": "Chip label", "content": "A"},
          {"type": "ref", "id": "dot", "ref": "pip", "x": 40, "y": 4},
          {"type": "rectangle", "id": "off", "name": "Hidden bar", "enabled": false, "width": 10, "height": 2}
        ]},
        {"type": "frame", "id": "pip", "name": "Pip", "reusable": true, "x": 600, "y": 0, "width": 8, "height": 8, "layout": "none", "children": [
          {"type": "ellipse", "id": "core", "name": "Core", "width": 4, "height": 4, "fill": "#FF0000"}
        ]},
        {"type": "ref", "id": "inst", "ref": "comp", "name": "Chip one", "x": 0, "y": 200, "descendants": {"lbl": {"content": "G"}, "dot/core": {"fill": "#00FF00"}}},
        {"type": "frame", "id": "clipper", "x": 0, "y": 400, "width": 100, "height": 100, "clip": true, "layout": "none", "children": [
          {"type": "rectangle", "id": "inside", "x": 10, "y": 10, "width": 20, "height": 20},
          {"type": "rectangle", "id": "half", "x": 90, "y": 10, "width": 20, "height": 20},
          {"type": "rectangle", "id": "out", "x": 150, "y": 10, "width": 20, "height": 20}
        ]}
      ]
    }"##;

    fn app() -> App {
        App::for_test(Document::from_str(DOC).unwrap())
    }

    fn get(app: &mut App, input: Value) -> Value {
        app.run_tool("get_nodes", &input, 0.0).unwrap()
    }

    // ---- 1: the computed box is `bounds`, the schema's `layout` stays ----

    #[test]
    fn computed_box_is_bounds_and_layout_property_survives() {
        let mut a = app();
        let v = get(&mut a, json!({"ids": ["col"]}));
        assert_eq!(v[0]["layout"], json!("vertical"), "the document's layout property must not be overwritten");
        assert_eq!(v[0]["bounds"]["width"], json!(200.0));
        assert_eq!(v[0]["bounds"]["x"], json!(0.0));
        let ins = a.run_tool("insert_nodes", &json!({"parent_id": "col", "nodes": [{"type": "rectangle", "id": "new", "width": 10, "height": 10}]}), 0.0).unwrap();
        assert!(ins["inserted"][0].get("layout").is_none());
        assert_eq!(ins["inserted"][0]["bounds"]["width"], json!(10.0));
        assert!(ins["inserted"][0]["world_bounds"].is_object(), "a nested node also gets its box on the canvas");
        let up = a.run_tool("update_nodes", &json!({"updates": [{"id": "col", "properties": {"gap": 6}}]}), 0.0).unwrap();
        assert_eq!(up["updated"][0]["bounds"]["width"], json!(200.0));
        let cp = a.run_tool("copy_nodes", &json!({"ids": ["col"]}), 0.0).unwrap();
        assert!(cp["copies"][0]["bounds"].is_object());
        let mv = a.run_tool("move_node", &json!({"id": "new"}), 0.0).unwrap();
        assert!(mv["bounds"].is_object() && mv.get("layout").is_none());
        let st = a.app_state();
        let top = st["top_level"].as_array().unwrap();
        let col = top.iter().find(|t| t["id"] == "col").unwrap();
        assert!(col["bounds"].is_object() && col.get("layout").is_none());
        assert!(st["selection"][0]["bounds"].is_object());
    }

    // ---- 2: instances expanded, with path ids the editing tools accept ----

    #[test]
    fn instances_resolve_into_their_contents_with_path_ids() {
        let mut a = app();
        let plain = get(&mut a, json!({"ids": ["inst"]}));
        assert!(plain[0].get("children").is_none(), "without resolve_instances an instance shows its overrides only");
        let v = get(&mut a, json!({"ids": ["inst"], "depth": 6, "resolve_instances": true}));
        let inst = &v[0];
        assert_eq!(inst["ref"], json!("comp"));
        assert_eq!(inst["component_type"], json!("frame"));
        assert!(inst.get("descendants").is_none());
        let kids = inst["children"].as_array().unwrap();
        assert_eq!(kids[0]["id"], json!("inst/lbl"));
        assert_eq!(kids[0]["content"], json!("G"), "the instance's override is applied");
        assert_eq!(kids[1]["id"], json!("inst/dot"));
        assert_eq!(kids[1]["ref"], json!("pip"));
        assert_eq!(kids[1]["children"][0]["id"], json!("inst/dot/core"));
        assert_eq!(kids[1]["children"][0]["fill"], json!("#00FF00"), "a nested override reaches the inner instance");
        assert_eq!(kids[2]["enabled"], json!(false), "layers turned off stay, marked");
        assert!(kids[2].get("clipped").is_none() && kids[2].get("bounds").is_none(), "a layer turned off has no box and no clipping");
        // A path id can be read directly, and edits just that instance.
        let core = get(&mut a, json!({"ids": ["inst/dot/core"]}));
        assert_eq!(core[0]["parent_id"], json!("inst/dot"));
        assert_eq!(core[0]["fill"], json!("#00FF00"));
        a.run_tool("update_nodes", &json!({"updates": [{"id": "inst/dot/core", "properties": {"width": 6}}, {"id": "inst/lbl", "properties": {"content": null}}]}), 0.0).unwrap();
        let ov = &a.doc.node_by_id("inst").unwrap()["descendants"];
        assert_eq!(ov["dot/core"], json!({"fill": "#00FF00", "width": 6}), "merged into the override already there");
        assert!(ov.get("lbl").is_none(), "an override emptied by null is dropped");
        assert!(a.doc.node_by_id("core").unwrap().get("width") == Some(&json!(4)), "the component itself is untouched");
        let v = get(&mut a, json!({"ids": ["inst/lbl"]}));
        assert_eq!(v[0]["content"], json!("A"), "null brings back the component's value");
        // view_nodes and select_nodes take path ids.
        assert!(a.run_tool("view_nodes", &json!({"ids": ["inst/dot"], "format": "svg"}), 0.0).is_ok());
        let sel = a.run_tool("select_nodes", &json!({"ids": ["inst/dot/core"]}), 0.0).unwrap();
        assert_eq!(sel["selected"], json!(["inst"]));
        assert_eq!(sel["selected_instance_for"]["inst/dot/core"], json!("inst"));
    }

    // ---- 3: bounds on every node, relative to the parent, and `clipped` ----

    #[test]
    fn every_node_has_bounds_in_its_parent_space_and_clipping_is_reported() {
        let mut a = app();
        let v = get(&mut a, json!({"ids": ["col"]}));
        let row = &v[0]["children"][0];
        assert_eq!(row["bounds"], json!({"x": 8.0, "y": 8.0, "width": 184.0, "height": 20.0}), "relative to the parent, inside its padding");
        let c = get(&mut a, json!({"ids": ["clipper"]}));
        let kids = c[0]["children"].as_array().unwrap();
        assert!(kids[0].get("clipped").is_none());
        assert_eq!(kids[1]["clipped"], json!("partial"));
        assert_eq!(kids[2]["clipped"], json!("full"));
        assert_eq!(kids[2]["bounds"]["x"], json!(150.0));
        // Asked for directly, a node still knows its clipping ancestors.
        let out = get(&mut a, json!({"ids": ["out"]}));
        assert_eq!(out[0]["clipped"], json!("full"));
        assert_eq!(out[0]["world_bounds"]["y"], json!(410.0));
        let none = get(&mut a, json!({"ids": ["col"], "include_bounds": false}));
        assert!(none[0].get("bounds").is_none() && none[0]["children"][0].get("bounds").is_none());
        // Inside a resolved instance too.
        let r = get(&mut a, json!({"ids": ["inst"], "depth": 4, "resolve_instances": true}));
        assert_eq!(r[0]["children"][1]["bounds"]["x"], json!(40.0));
        assert_eq!(r[0]["children"][1]["children"][0]["bounds"]["width"], json!(4.0));
    }

    // ---- 4 and 5: variables and icon references in code export ----

    #[test]
    fn code_export_writes_variables_and_icon_references() {
        let mut a = app();
        let html = a.run_tool("view_nodes", &json!({"ids": ["col"], "format": "html"}), 0.0).unwrap();
        // The page indents its style block; compare without the indentation.
        let html = html.as_str().unwrap().lines().map(str::trim_start).collect::<Vec<_>>().join("\n");
        assert!(html.contains(":root {\n--color-ok: #3FB950;\n--font-body: \"Inter\";\n}"), "{html}");
        assert!(html.contains("[data-vision=\"deuteranopia\"] {\n--color-ok: #58A6FF;\n}"), "{html}");
        assert!(html.contains("background-color: var(--color-ok);"));
        assert!(html.contains("color: var(--color-ok);"));
        assert!(html.contains("font-family: var(--font-body), system-ui, sans-serif;"));
        assert!(html.contains("style=\"fill: var(--color-ok)\""), "an icon path takes the variable through its style");
        let tw = a.run_tool("view_nodes", &json!({"ids": ["col"], "format": "tailwind", "icons": "reference"}), 0.0).unwrap();
        let tw = tw.as_str().unwrap();
        assert!(tw.contains("bg-[var(--color-ok)]") && tw.contains("text-[var(--color-ok)]"), "{tw}");
        assert!(tw.contains("[font-family:var(--font-body),system-ui,sans-serif]"), "{tw}");
        assert!(tw.contains("--color-ok: #3FB950;"));
        assert!(tw.contains("data-icon-name=\"check\" data-icon-set=\"lucide\"></i>"), "{tw}");
        assert!(tw.contains("<i class=") && tw.contains("text-[24px]/[1]") && tw.contains("w-[24px]") && !tw.contains("<path"), "{tw}");
        let plain = a.run_tool("view_nodes", &json!({"ids": ["col"], "format": "html", "variables": "values"}), 0.0).unwrap();
        let plain = plain.as_str().unwrap();
        assert!(!plain.contains("var(--") && plain.contains("#3FB950"), "{plain}");
        assert!(plain.contains("<path"), "icons are inline paths by default");
        // The theme shown on the canvas is selected on the page's body.
        a.theme_sel.insert("Vision".into(), "deuteranopia".into());
        a.touch();
        let themed = a.run_tool("view_nodes", &json!({"ids": ["col"], "format": "html"}), 0.0).unwrap();
        assert!(themed.as_str().unwrap().contains("<body data-vision=\"deuteranopia\""));
        assert_eq!(crate::export::css_var_name("color.ok"), "--color-ok");
        assert_eq!(crate::export::css_var_name("--accent"), "--accent");
    }

    // ---- 6: a light app state ----

    #[test]
    fn app_state_is_compact() {
        let a = app();
        let st = a.app_state();
        let top = st["top_level"].as_array().unwrap();
        assert_eq!(top.len(), 5, "every top-level node is listed");
        for t in top {
            let keys: Vec<&str> = t.as_object().unwrap().keys().map(|k| k.as_str()).collect();
            assert!(keys.iter().all(|k| ["id", "name", "type", "reusable", "bounds", "context"].contains(k)), "{keys:?}");
        }
        assert_eq!(top.iter().find(|t| t["id"] == "comp").unwrap()["reusable"], json!(true));
        assert_eq!(st["variables"]["count"], json!(2));
        assert_eq!(st["variables"]["names"], json!(["color.ok", "font.body"]));
        assert!(st.get("variable_bindings").is_none());
        assert!(st["variables"].get("welcome_sample").is_none(), "the person's variables carry no sample mark");
    }

    #[test]
    fn the_welcome_samples_variables_are_marked_as_not_the_persons() {
        let mut a = App::for_test(Document::from_str(crate::sample::WELCOME).unwrap());
        let st = a.app_state();
        assert_eq!(st["variables"]["count"], json!(5));
        assert_eq!(st["variables"]["welcome_sample"]["names"].as_array().unwrap().len(), 5);
        assert!(st["variables"]["welcome_sample"]["note"].as_str().unwrap().contains("not to the person's design"));
        assert!(st["top_level"].as_array().unwrap().iter().all(|t| t["context"].as_str().is_some_and(|c| c.contains("welcome sample"))));
        // A palette made for the brief sits beside the sample's and is not marked.
        a.run_tool("set_variables", &json!({"variables": {"--accent": {"type": "color", "value": "#0F766E"}}}), 0.0).unwrap();
        let vars = a.run_tool("get_variables", &json!({}), 0.0).unwrap();
        assert!(vars["variables"].get("--accent").is_some());
        let marked = vars["welcome_sample"]["names"].as_array().unwrap();
        assert!(marked.len() == 5 && !marked.contains(&json!("--accent")), "{marked:?}");
    }

    // ---- 7: find_nodes ----

    #[test]
    fn find_nodes_searches_by_name_type_and_place() {
        let mut a = app();
        let r = a.run_tool("find_nodes", &json!({"name_contains": "chip"}), 0.0).unwrap();
        let ids: Vec<&str> = r["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["comp", "lbl", "inst"], "case-insensitive, instances' contents left out by default");
        let inst = r["nodes"].as_array().unwrap().iter().find(|n| n["id"] == "inst").unwrap();
        assert_eq!(inst["ref"], json!("comp"));
        assert_eq!(inst["type"], json!("ref"));
        let lbl = &r["nodes"][1];
        assert_eq!(lbl["parent_id"], json!("comp"));
        assert!(lbl["bounds"].is_object() && lbl["world_bounds"].is_object());
        let deep = a.run_tool("find_nodes", &json!({"name_contains": "core", "include_instances": true}), 0.0).unwrap();
        let ids: Vec<&str> = deep["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
        // `dot` is an instance in the component itself, so its contents are `dot/...`.
        assert_eq!(ids, vec!["dot/core", "core", "inst/dot/core"]);
        let within = a.run_tool("find_nodes", &json!({"type": "rectangle", "within": "clipper"}), 0.0).unwrap();
        assert_eq!(within["matches"], json!(3));
        let one = a.run_tool("find_nodes", &json!({"type": "rectangle", "limit": 1}), 0.0).unwrap();
        assert_eq!(one["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(one["truncated"], json!(true));
        let hidden = a.run_tool("find_nodes", &json!({"name_contains": "hidden bar"}), 0.0).unwrap();
        assert_eq!(hidden["nodes"][0]["enabled"], json!(false));
        assert!(annotations("find_nodes").1, "read-only");
        assert!(mcp_tools(false, false, false, true).as_array().unwrap().iter().any(|t| t["name"] == "find_nodes"));
    }
}

#[cfg(test)]
mod structure_tests_2 {
    use super::*;
    use crate::doc::Document;

    /// Number variables (one themed), a turned-off frame with layers inside, and instances.
    const DOC: &str = r##"{
      "version": "2.22",
      "themes": {"Density": ["regular", "compact"]},
      "variables": {
        "radius.1": {"type": "number", "value": 2},
        "space.1": {"type": "number", "value": 4},
        "space.2": {"type": "number", "value": [{"value": 8}, {"value": 6, "theme": {"Density": "compact"}}]},
        "space.alias": {"type": "number", "value": "$space.1"},
        "fade": {"type": "number", "value": 0.5},
        "lh": {"type": "number", "value": 1.25},
        "fs": {"type": "number", "value": 15},
        "track": {"type": "number", "value": 1.5},
        "hair": {"type": "number", "value": 1},
        "blur.2": {"type": "number", "value": 12}
      },
      "children": [
        {"type": "frame", "id": "card", "name": "Card", "x": 0, "y": 0, "width": 300, "layout": "vertical",
         "gap": "$space.2", "padding": ["$space.1", "$space.2"], "cornerRadius": "$radius.1", "opacity": "$fade",
         "fill": "#FFFFFF", "stroke": "#000000", "strokeWidth": "$hair",
         "effect": [{"type": "shadow", "offset": {"x": 0, "y": "$space.alias"}, "blur": "$blur.2", "spread": 0, "color": "#00000033"}],
         "children": [
          {"type": "text", "id": "title", "name": "Title", "content": "Hello there", "fontSize": "$fs", "lineHeight": "$lh", "letterSpacing": "$track"},
          {"type": "frame", "id": "corners", "name": "Corners", "width": 10, "height": 10, "cornerRadius": ["$radius.1", 0, "$radius.1", 0]},
          {"type": "frame", "id": "wave", "name": "Special Wave", "enabled": false, "layout": "horizontal", "children": [
            {"type": "text", "id": "warn", "name": "Warning", "content": "WAVE"},
            {"type": "frame", "id": "box", "name": "Box", "width": 4, "height": 4, "children": [{"type": "rectangle", "id": "dot", "width": 2, "height": 2}]}
          ]}
        ]},
        {"type": "frame", "id": "glyph", "name": "CMP/InputGlyph", "reusable": true, "x": 400, "y": 0, "padding": 4, "cornerRadius": "$radius.1", "children": [
          {"type": "text", "id": "key", "name": "Key", "content": "G"}
        ]},
        {"type": "frame", "id": "bar", "name": "CMP/Bar", "reusable": true, "x": 500, "y": 0, "gap": 4, "children": [
          {"type": "ref", "id": "g1", "ref": "glyph", "name": "Glyph"},
          {"type": "ref", "id": "g2", "ref": "glyph", "name": "Glyph", "descendants": {"key": {"content": "T"}}}
        ]},
        {"type": "ref", "id": "hud", "ref": "bar", "name": "HUD", "x": 0, "y": 300}
      ]
    }"##;

    fn app() -> App {
        App::for_test(Document::from_str(DOC).unwrap())
    }

    fn flat(s: &str) -> String {
        s.lines().map(str::trim_start).collect::<Vec<_>>().join("\n")
    }

    /// A layer set to the default theme keeps it on a page that shows another one: the default
    /// values need a block of their own, since `:root` loses to what the body passes down.
    #[test]
    fn a_layer_in_the_default_theme_keeps_it_on_a_page_in_another() {
        let doc = json!({
            "version": "2.14",
            "themes": {"Mode": ["Light", "Dark"]},
            "variables": {
                "--bg": {"type": "color", "value": [{"value": "#FFFFFF"}, {"value": "#111111", "theme": {"Mode": "Dark"}}]},
                "--ink": {"type": "color", "value": [{"value": "#222222", "theme": {"Mode": "Light"}}, {"value": "#EEEEEE", "theme": {"Mode": "Dark"}}]},
                "--accent": {"type": "color", "value": "#4F6BFF"}
            },
            "children": [{"type": "frame", "id": "home", "theme": {"Mode": "Light"}, "width": 100, "height": 100, "fill": "$--bg", "children": [
                {"type": "rectangle", "id": "a", "width": 10, "height": 10, "fill": "$--ink"},
                {"type": "rectangle", "id": "b", "width": 10, "height": 10, "fill": "$--accent"}
            ]}]
        });
        let mut a = App::for_test(Document::from_str(&doc.to_string()).unwrap());
        a.theme_sel.insert("Mode".into(), "Dark".into());
        a.touch();
        for format in ["html", "tailwind"] {
            let page = a.run_tool("view_nodes", &json!({"ids": ["home"], "format": format}), 0.0).unwrap();
            let page = flat(page.as_str().unwrap());
            assert!(page.contains("<body data-mode=\"Dark\"") && page.contains(" data-mode=\"Light\">"), "{page}");
            assert!(page.contains("[data-mode=\"Light\"] {\n--bg: #FFFFFF;\n--ink: #222222;\n}"), "{page}");
            assert!(page.contains("[data-mode=\"Dark\"] {\n--bg: #111111;\n--ink: #EEEEEE;\n}"), "{page}");
        }
    }

    // ---- 1: number variables in code export ----

    #[test]
    fn number_variables_export_as_custom_properties() {
        let mut a = app();
        let tw = a.run_tool("view_nodes", &json!({"ids": ["card"], "format": "tailwind"}), 0.0).unwrap();
        let tw = flat(tw.as_str().unwrap());
        for want in ["--radius-1: 2px;", "--space-1: 4px;", "--space-2: 8px;", "--fade: 0.5;", "--lh: 1.25;", "--fs: 15px;", "--track: 1.5px;", "--hair: 1px;", "--blur-2: 12px;", "--space-alias: var(--space-1);"] {
            assert!(tw.contains(want), "{want} missing:\n{tw}");
        }
        assert!(tw.contains("[data-density=\"compact\"] {\n--space-2: 6px;\n}"), "{tw}");
        for want in [
            "rounded-[var(--radius-1)]",
            "gap-[var(--space-2)]",
            "p-[var(--space-1)_var(--space-2)]",
            "opacity-[var(--fade)]",
            "text-[length:var(--fs)]/[var(--lh)]",
            "tracking-[var(--track)]",
            "[outline:var(--hair)_solid_#000000]",
            "[outline-offset:calc(var(--hair)_*_-0.5)]",
            "[box-shadow:0px_var(--space-alias)_var(--blur-2)_0px_#00000033]",
            "rounded-[var(--radius-1)_0px]",
        ] {
            assert!(tw.contains(want), "{want} missing:\n{tw}");
        }
        assert!(!tw.contains("rounded-[2px]") && !tw.contains("gap-[8px]"), "{tw}");
        let css = flat(a.run_tool("view_nodes", &json!({"ids": ["card"], "format": "html"}), 0.0).unwrap().as_str().unwrap());
        assert!(css.contains("padding: var(--space-1) var(--space-2);") && css.contains("line-height: var(--lh);") && css.contains("font-size: var(--fs);"), "{css}");
        let plain = a.run_tool("view_nodes", &json!({"ids": ["card"], "format": "tailwind", "variables": "values"}), 0.0).unwrap();
        assert!(plain.as_str().unwrap().contains("rounded-[2px]") && !plain.as_str().unwrap().contains("var(--"));
    }

    // ---- 2: turned-off layers have no box and no fake clipping ----

    #[test]
    fn turned_off_layers_have_no_box_and_their_contents_say_why() {
        let mut a = app();
        let v = a.run_tool("get_nodes", &json!({"ids": ["card"], "depth": 1}), 0.0).unwrap();
        let wave = &v[0]["children"][2];
        assert_eq!(wave["enabled"], json!(false));
        for k in ["bounds", "world_bounds", "clipped", "hidden_by"] {
            assert!(wave.get(k).is_none(), "{k} on the turned-off layer: {wave}");
        }
        for row in wave["child_outline"].as_array().unwrap() {
            assert_eq!(row["hidden_by"], json!("wave"));
            assert!(row.get("bounds").is_none());
        }
        let deep = a.run_tool("get_nodes", &json!({"ids": ["wave"], "depth": 3}), 0.0).unwrap();
        assert!(deep[0].get("bounds").is_none() && deep[0].get("world_bounds").is_none());
        let dot = &deep[0]["children"][1]["children"][0];
        assert_eq!(dot["hidden_by"], json!("wave"), "the outermost turned-off ancestor is named");
        assert!(dot.get("clipped").is_none() && dot.get("bounds").is_none());
        let direct = a.run_tool("get_nodes", &json!({"ids": ["dot"]}), 0.0).unwrap();
        assert_eq!(direct[0]["hidden_by"], json!("wave"));
        assert!(direct[0].get("world_bounds").is_none());
        let found = a.run_tool("find_nodes", &json!({"within": "card"}), 0.0).unwrap();
        let rows = found["nodes"].as_array().unwrap();
        let row = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap().clone();
        assert_eq!(row("wave")["enabled"], json!(false));
        assert!(row("wave").get("bounds").is_none());
        assert_eq!(row("warn")["hidden_by"], json!("wave"));
        assert!(row("warn").get("world_bounds").is_none());
        assert!(row("title")["bounds"].is_object(), "visible layers keep their box");
    }

    // ---- 3: instances carry their component in code export ----

    #[test]
    fn instances_carry_their_component_in_code() {
        let mut a = app();
        let tw = a.run_tool("view_nodes", &json!({"ids": ["hud"], "format": "tailwind"}), 0.0).unwrap();
        let tw = tw.as_str().unwrap();
        assert_eq!(tw.matches("data-component=\"CMP/InputGlyph\" data-component-id=\"glyph\"").count(), 2, "{tw}");
        assert_eq!(tw.matches("data-component=\"CMP/Bar\" data-component-id=\"bar\"").count(), 1, "{tw}");
        assert_eq!(tw.matches("data-name=\"Glyph\"").count(), 2, "data-name stays the instance's name");
        let css = a.run_tool("view_nodes", &json!({"ids": ["hud"], "format": "html"}), 0.0).unwrap();
        assert_eq!(css.as_str().unwrap().matches("data-component=\"CMP/InputGlyph\"").count(), 2);
        // The editor's own export leaves out the component attributes.
        let n = a.rnode("hud").unwrap();
        let own = crate::export::to_html_page(&[n], crate::export::Flavor::Tailwind, crate::export::Page { scaffold: true, center: true, body: None, canvas: false });
        assert!(!own.contains("data-component"));
    }

    // ---- 4: outline format ----

    #[test]
    fn outline_is_one_line_per_node() {
        let mut a = app();
        let o = a.run_tool("get_nodes", &json!({"ids": ["card"], "depth": 1, "format": "outline"}), 0.0).unwrap();
        let o = o.as_str().unwrap();
        let lines: Vec<&str> = o.lines().collect();
        assert!(lines[0].starts_with("card frame \"Card\" vertical 0,0 300x"), "{o}");
        assert!(lines[1].starts_with("  title text \"Title\" 8,4 ") && lines[1].ends_with("\"Hello there\""), "{o}");
        assert_eq!(lines[3], "  wave frame \"Special Wave\" horizontal enabled:false (+2 children)", "{o}");
        assert_eq!(lines.len(), 4);
        let r = a.run_tool("get_nodes", &json!({"ids": ["hud"], "depth": 3, "resolve_instances": true, "format": "outline"}), 0.0).unwrap();
        let r = r.as_str().unwrap();
        assert!(r.starts_with("hud ref \"HUD\" horizontal ref:bar 0,300 "), "{r}");
        assert!(r.contains("\n  hud/g2 ref \"Glyph\" horizontal ref:glyph "), "{r}");
        assert!(r.contains("\n    hud/g2/key text \"Key\" 4,4 ") && r.contains("\"T\""), "{r}");
        let hidden = a.run_tool("get_nodes", &json!({"ids": ["wave"], "depth": 2, "format": "outline"}), 0.0).unwrap();
        assert!(hidden.as_str().unwrap().contains("  warn text \"Warning\" hidden_by:wave \"WAVE\""), "{}", hidden.as_str().unwrap());
        assert!(a.run_tool("get_nodes", &json!({"ids": ["card"], "format": "xml"}), 0.0).is_err());
    }

    #[test]
    fn outline_says_how_each_side_is_sized_and_what_clips() {
        // A clipping frame filling its parent's width around a fixed-width child (the 16 px strip
        // of prototype.pen's path cards), and text in each growth mode.
        let doc = r##"{"version": "2.22", "children": [
          {"type": "frame", "id": "card", "name": "Card", "x": 0, "y": 0, "width": 416, "layout": "vertical", "children": [
            {"type": "frame", "id": "pv", "name": "Preview", "width": "fill_container", "height": 150, "clip": true, "layout": "none", "children": [
              {"type": "rectangle", "id": "art", "name": "Art", "width": 400, "height": 150}
            ]},
            {"type": "frame", "id": "fill", "name": "Filler", "width": "fill_container", "height": "fill_container"},
            {"type": "text", "id": "auto", "name": "Auto", "content": "Hi"},
            {"type": "text", "id": "wrap", "name": "Wrap", "content": "Wrapped", "textGrowth": "fixed-width", "width": 120},
            {"type": "text", "id": "wide", "name": "Wide", "content": "Wide", "textGrowth": "fixed-width", "width": "fill_container"},
            {"type": "text", "id": "box", "name": "Box", "content": "Box", "textGrowth": "fixed-width-height", "width": 80, "height": 40},
            {"type": "rectangle", "id": "bar", "name": "Bar", "width": "fill_container", "height": 4},
            {"type": "frame", "id": "hug", "name": "Hug", "children": [{"type": "rectangle", "id": "sq", "width": 8, "height": 8}]}
          ]}
        ]}"##;
        let mut a = App::for_test(crate::doc::Document::from_str(doc).unwrap());
        let o = a.run_tool("get_nodes", &json!({"ids": ["card"], "depth": 2, "format": "outline"}), 0.0).unwrap();
        let o = o.as_str().unwrap();
        let line = |id: &str| o.lines().find(|l| l.trim_start().starts_with(&format!("{id} "))).unwrap_or_else(|| panic!("{id} missing:\n{o}")).to_string();
        assert!(line("card").contains(" 416x") && line("card").contains(" w:fixed") && !line("card").contains(" h:"), "a vertical frame hugs its height by default: {o}");
        assert!(line("pv").ends_with(" 0,0 416x150 w:fill h:fixed clip"), "{o}");
        assert!(line("art").ends_with(" 0,0 400x150"), "a rectangle's fixed size is its default: {o}");
        assert!(line("fill").contains(" w:fill h:fill"), "{o}");
        assert!(!line("auto").contains(" w:") && !line("auto").contains(" h:"), "auto text is the default: {o}");
        assert!(line("wrap").contains("x") && line("wrap").contains(" w:fixed ") && !line("wrap").contains(" h:"), "{o}");
        assert!(line("wide").contains(" w:fill ") && !line("wide").contains(" h:"), "{o}");
        assert!(line("box").contains(" w:fixed h:fixed "), "{o}");
        assert!(line("bar").contains(" w:fill") && !line("bar").contains(" h:"), "{o}");
        assert!(!line("hug").contains(" w:") && !line("hug").contains(" h:") && !line("hug").contains(" clip"), "{o}");
        // The token comes after the size and before the turned-off and clipping marks.
        let pv = line("pv");
        let tokens: Vec<&str> = pv.split_whitespace().collect();
        let at = |t: &str| tokens.iter().position(|x| *x == t).unwrap();
        assert!(at("416x150") < at("w:fill") && at("w:fill") < at("h:fixed") && at("h:fixed") < at("clip"));
        // JSON stays as it was.
        let j = a.run_tool("get_nodes", &json!({"ids": ["pv"]}), 0.0).unwrap();
        assert!(j[0].get("w").is_none() && j[0]["width"] == json!("fill_container"));
    }
}

/// The acceptance checks of the structure tools against the reference design. It reads a copy
/// at /tmp/plume-e2e-scratch/ref/prototype.pen, so it only runs when asked:
/// `cargo test -- --ignored prototype_acceptance --nocapture`.
#[cfg(test)]
mod prototype_acceptance {
    use super::*;

    fn texts(v: &Value, out: &mut Vec<String>) {
        if v.get("type").and_then(|t| t.as_str()) == Some("text") {
            if let Some(c) = v.get("content").and_then(|c| c.as_str()) {
                out.push(c.to_string());
            }
        }
        if let Some(ch) = v.get("children").and_then(|c| c.as_array()) {
            ch.iter().for_each(|c| texts(c, out));
        }
    }

    fn find<'v>(v: &'v Value, id: &str) -> Option<&'v Value> {
        if v.get("id").and_then(|i| i.as_str()) == Some(id) {
            return Some(v);
        }
        v.get("children")?.as_array()?.iter().find_map(|c| find(c, id))
    }

    #[test]
    #[ignore]
    fn prototype_acceptance() {
        let doc = crate::doc::Document::load(std::path::Path::new("/tmp/plume-e2e-scratch/ref/prototype.pen")).unwrap();
        let mut a = App::for_test(doc);
        // SCR/HUD--default: the damage indicator arc exports as its shape.
        let hud = a.run_tool("view_nodes", &json!({"ids": ["n0lhXh"], "format": "tailwind"}), 0.0).unwrap();
        let hud = hud.as_str().unwrap();
        let arc = hud.lines().find(|l| l.contains("data-name=\"Arc\"")).expect("the Arc layer");
        println!("HUD arc: {}", arc.trim());
        if let Ok(p) = std::env::var("PLUME_HUD_DUMP") {
            let _ = std::fs::write(p, hud);
        }
        assert!(arc.contains("[clip-path:path('M165_14.737_A110_110_0_0_0_90.899_1.671_L92.809_12.504_A99_99_0_0_1_159.5_24.263_Z')]") && !arc.contains("rounded-[50%]"), "{arc}");
        let v = a.run_tool("get_nodes", &json!({"ids": ["UNo5U"], "depth": 6, "resolve_instances": true}), 0.0).unwrap();
        let mut t = Vec::new();
        texts(&v[0], &mut t);
        println!("UNo5U texts: {t:?}");
        for key in ["G", "T", "Q", "SHOCK"] {
            assert!(t.iter().any(|x| x == key), "{key} missing from {t:?}");
        }
        let chip = find(&v[0], "UNo5U/AeZsZ").expect("the SHOCK chip");
        assert_eq!(chip["children"].as_array().map(|c| c.len()), Some(2));
        let pips = find(&v[0], "UNo5U/HKGQ7").expect("the tier pips");
        assert_eq!(pips["children"].as_array().map(|c| c.len()), Some(5));
        let n = a.run_tool("get_nodes", &json!({"ids": ["n0lhXh"], "depth": 8, "resolve_instances": true}), 0.0).unwrap();
        let hit = find(&n[0], "IjksZ/tieNE").or_else(|| find(&n[0], "n0lhXh/IjksZ/tieNE"));
        let hit = hit.expect("IjksZ/tieNE");
        println!("tieNE: {}", json!({"id": hit["id"], "bounds": hit["bounds"], "clipped": hit["clipped"]}));
        // Turned off by the instance: no box, no clipping; what's inside says why.
        assert_eq!(hit["enabled"], json!(false));
        assert!(hit.get("clipped").is_none() && hit.get("bounds").is_none());
        for c in hit["children"].as_array().unwrap() {
            assert_eq!(c["hidden_by"], json!("IjksZ/tieNE"));
            assert!(c.get("clipped").is_none() && c.get("bounds").is_none());
        }
        let f = a.run_tool("find_nodes", &json!({"name_contains": "", "within": "n0lhXh", "include_instances": true, "limit": 1000}), 0.0).unwrap();
        for r in f["nodes"].as_array().unwrap() {
            if r["id"].as_str().unwrap().contains("tieNE") {
                println!("find tieNE: {r}");
            }
        }
        let p = a.run_tool("get_nodes", &json!({"ids": ["ll0u5"], "depth": 2}), 0.0).unwrap();
        let pc = find(&p[0], "pc4v7").expect("pc4v7");
        println!("ll0u5 bounds {} pc4v7 {}", p[0]["bounds"], pc["bounds"]);
        assert_eq!(p[0]["bounds"]["width"], json!(416.0));
        assert_eq!(pc["bounds"]["width"], json!(400.0));
        let st = a.app_state();
        println!("app_state bytes {} top {} vars {}", st.to_string().len(), st["top_level"].as_array().unwrap().len(), st["variables"]["count"]);
        let plain = a.run_tool("view_nodes", &json!({"ids": ["UNo5U"], "format": "tailwind"}), 0.0).unwrap();
        let plain = plain.as_str().unwrap();
        assert!(plain.contains("--radius-1: 2px") && plain.contains("var(--radius-1)"));
        let glyphs: Vec<&str> = plain.lines().filter(|l| l.contains("data-component=\"CMP/InputGlyph\"")).collect();
        assert_eq!(glyphs.len(), 3, "{plain}");
        assert!(glyphs.iter().all(|l| !l.contains("rounded-[2px]") && l.contains("rounded-[var(--radius-1)]")), "{glyphs:?}");
        assert_eq!(plain.matches("data-component=\"CMP/ElementChip--shock\"").count(), 1);
        // ll0u5 is 6 levels below C87ixi (Panel / Main / Paths / Path Row / Path OVERPRESSURE),
        // so depth 4 stops at Path Row ("(+3 children)"); depth 7 reaches pc4v7 inside it.
        let o4 = a.run_tool("get_nodes", &json!({"ids": ["C87ixi"], "depth": 4, "resolve_instances": true, "format": "outline"}), 0.0).unwrap();
        let o4 = o4.as_str().unwrap();
        println!("C87ixi outline at depth 4: {} bytes, {} lines", o4.len(), o4.lines().count());
        let row = o4.lines().find(|l| l.trim_start().starts_with("Kccd3 ")).expect("Kccd3 line");
        assert!(row.contains("Kccd3 frame \"Path Row\" horizontal 0,28 1280x581.6") && row.ends_with(" (+3 children)") && o4.len() < 8192, "{row}");
        let o = a.run_tool("get_nodes", &json!({"ids": ["C87ixi"], "depth": 7, "resolve_instances": true, "format": "outline"}), 0.0).unwrap();
        let o = o.as_str().unwrap();
        println!("C87ixi outline at depth 7: {} bytes, {} lines", o.len(), o.lines().count());
        let ll = o.lines().find(|l| l.trim_start().starts_with("ll0u5 ")).expect("ll0u5 line");
        let pc = o.lines().find(|l| l.trim_start().starts_with("pc4v7 ")).expect("pc4v7 line");
        println!("{ll}\n{pc}");
        assert!(ll.contains(" 416x150") && pc.contains(" 0,0 400x150"));
        let k = a.run_tool("get_nodes", &json!({"ids": ["Kccd3"], "depth": 3, "resolve_instances": true, "format": "outline"}), 0.0).unwrap();
        let k = k.as_str().unwrap();
        println!("Kccd3 outline: {} bytes\n{k}", k.len());
        let find = |id: &str| k.lines().find(|l| l.trim_start().starts_with(&format!("{id} "))).unwrap_or_else(|| panic!("{id} missing")).to_string();
        assert!(find("ll0u5").contains(" 416x150 w:fill h:fixed clip"), "{}", find("ll0u5"));
        assert!(find("pc4v7").contains(" 400x150 w:fixed h:fixed"), "{}", find("pc4v7"));
        assert!(find("AzoDE").contains(" w:fill h:fill"), "{}", find("AzoDE"));
        assert!(pc.len() - pc.trim_start().len() > ll.len() - ll.trim_start().len(), "pc4v7 sits inside ll0u5");
        assert!(o.len() < 20_000, "a few KB: {}", o.len());
        let tw = a.run_tool("view_nodes", &json!({"ids": ["UNo5U"], "format": "tailwind", "icons": "reference"}), 0.0).unwrap();
        let tw = tw.as_str().unwrap();
        println!("tailwind {} bytes, :root {}, var() {}, <i> {}", tw.len(), tw.contains(":root"), tw.matches("var(--").count(), tw.matches("<i ").count());
    }
}

#[cfg(test)]
mod prompt_tests {
    use super::*;
    use crate::ai::{AgentMsg, ChatItem, Entry, PromptRun, ToolCall, ToolState};
    use crate::doc::Document;
    use std::sync::mpsc;

    const DOC: &str = r#"{"version": "2.22", "children": [{"type": "frame", "id": "hdr", "name": "Header", "width": 200, "height": 40}]}"#;

    /// Hand `name` to the open tab as an outside agent (or an in-app one with `route`) and run a frame.
    fn call(a: &mut App, ctx: &eframe::egui::Context, name: &str, input: Value, route: Option<u64>) -> mpsc::Receiver<Result<Value, String>> {
        let (tx, rx) = mpsc::channel();
        a.ai.deliver(ToolCall { name: name.into(), input, reply: tx, agent: Some("Claude Code".into()), preview: None, route });
        a.pump_ai(ctx);
        rx
    }

    /// A prompt as send_prompt leaves it once Plume's agent has started on it.
    fn started(a: &mut App, id: &str) {
        let from = a.ai.items.len();
        a.ai.prompts.push(PromptRun { id: id.into(), route: a.ai.route, from, main_ok: None, ended: None, status: Value::Null });
        a.ai.running = 1;
        a.ai.push(None, ChatItem::User("Make the header tighter".into()));
        a.ai.push(None, ChatItem::Tool { text: "Skill · Plume design guide".into(), state: ToolState::Ok });
        a.ai.push(None, ChatItem::Tool { text: "Updated Header".into(), state: ToolState::Ok });
    }

    fn finish(a: &mut App, ctx: &eframe::egui::Context, ok: bool) {
        a.ai.msg_tx.send(AgentMsg::Finished { who: None, ok }).unwrap();
        a.pump_ai(ctx);
    }

    #[test]
    fn only_outside_agents_get_the_prompt_tools() {
        let names = |v: Value| v.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let outside = names(mcp_tools(false, false, false, true));
        let (s, g, save) = (
            outside.iter().position(|n| n == "send_prompt").unwrap(),
            outside.iter().position(|n| n == "get_prompt_status").unwrap(),
            outside.iter().position(|n| n == "save_document").unwrap(),
        );
        assert!(s < g && g < save, "{outside:?}");
        assert!(!outside.iter().any(|n| n == "get_prompt_reply"));
        assert!(!names(mcp_tools(false, false, false, false)).iter().any(|n| OUTSIDE_ONLY.contains(&n.as_str())));
        assert!(!names(anthropic_tools(true, false, true)).iter().any(|n| OUTSIDE_ONLY.contains(&n.as_str())));
        assert!(!names(openai_tools(true, false, true)).iter().any(|n| OUTSIDE_ONLY.contains(&n.as_str())));
        let t = mcp_tools(false, false, false, true);
        let find = |n: &str| t.as_array().unwrap().iter().find(|t| t["name"] == n).unwrap().clone();
        assert_eq!(find("send_prompt")["inputSchema"]["required"], json!(["prompt"]));
        assert!(find("send_prompt")["inputSchema"]["properties"].get("wait_seconds").is_none());
        let st = find("get_prompt_status");
        assert_eq!(st["inputSchema"]["required"], json!(["prompt_id"]));
        assert_eq!(st["inputSchema"]["properties"]["wait_seconds"]["maximum"].as_f64(), Some(MAX_PROMPT_WAIT));
        assert!(MAX_PROMPT_WAIT < crate::mcp::REQUEST_TIMEOUT.as_secs_f64());
    }

    #[test]
    fn prompt_tools_refuse_what_they_cant_do() {
        let ctx = eframe::egui::Context::default();
        let mut a = App::for_test(Document::from_str(DOC).unwrap());
        let err = |rx: mpsc::Receiver<Result<Value, String>>| rx.try_recv().expect("answered").unwrap_err();
        assert!(err(call(&mut a, &ctx, "get_prompt_status", json!({}), None)).contains("prompt_id"));
        assert!(err(call(&mut a, &ctx, "get_prompt_status", json!({"prompt_id": "prompt-9"}), None)).contains("no prompt with id prompt-9"));
        assert!(err(call(&mut a, &ctx, "send_prompt", json!({"prompt": "  "}), None)).contains("empty"));
        assert!(err(call(&mut a, &ctx, "send_prompt", json!({"prompt": "bolder"}), Some(7))).contains("outside Plume"));
        assert!(err(call(&mut a, &ctx, "get_prompt_status", json!({"prompt_id": "prompt-1"}), Some(7))).contains("outside Plume"));
        assert!(err(call(&mut a, &ctx, "send_prompt", json!({"prompt": "bolder", "ids": ["nope"]}), None)).contains("no node with id nope"));
        // Nothing reached the chat.
        assert!(a.ai.items.is_empty());
        started(&mut a, "prompt-1");
        let busy = err(call(&mut a, &ctx, "send_prompt", json!({"prompt": "bolder"}), None));
        assert!(busy.contains("still working") && busy.contains("prompt-1"), "{busy}");
        assert!(a.run_tool("send_prompt", &json!({"prompt": "x"}), 0.0).is_err());
    }

    #[test]
    fn status_goes_from_in_progress_to_finished_or_failed() {
        let ctx = eframe::egui::Context::default();
        let mut a = App::for_test(Document::from_str(DOC).unwrap());
        a.ai.push(None, ChatItem::Note("earlier".into()));
        started(&mut a, "prompt-1");
        let now = call(&mut a, &ctx, "get_prompt_status", json!({"prompt_id": "prompt-1"}), None).try_recv().unwrap().unwrap();
        assert_eq!(now["status"], "in_progress");
        assert_eq!(now["prompt_id"], "prompt-1");
        let rx = call(&mut a, &ctx, "get_prompt_status", json!({"prompt_id": "prompt-1", "wait_seconds": 1000}), None);
        assert!(rx.try_recv().is_err(), "it waits while the agent works");
        a.ai.items.push(Entry { who: Some("Designer 2".into()), key: None, item: ChatItem::Tool { text: "Inserted Footer".into(), state: ToolState::Ok } });
        a.ai.push(None, ChatItem::Assistant("Tightened the header to 8 px padding.".into()));
        finish(&mut a, &ctx, true);
        let r = rx.try_recv().expect("answered once it ends").unwrap();
        assert_eq!(r["status"], "finished", "{r}");
        assert_eq!(r["reply"], "Tightened the header to 8 px padding.");
        assert_eq!(r["steps"], 2, "{r}");
        assert_eq!(r["designers"], json!(["Designer 2"]));
        assert!(r.get("errors").is_none());
        assert!(a.ai.prompt_waits.is_empty());

        // A second prompt that fails; the first one keeps its answer.
        started(&mut a, "prompt-2");
        a.ai.push(None, ChatItem::Error("The model refused the request".into()));
        finish(&mut a, &ctx, false);
        let r2 = call(&mut a, &ctx, "get_prompt_status", json!({"prompt_id": "prompt-2"}), None).try_recv().unwrap().unwrap();
        assert_eq!(r2["status"], "failed", "{r2}");
        assert_eq!(r2["errors"], json!(["The model refused the request"]));
        assert!(r2["reply"].as_str().unwrap().is_empty());
        let r1 = call(&mut a, &ctx, "get_prompt_status", json!({"prompt_id": "prompt-1", "wait_seconds": 30}), None).try_recv().unwrap().unwrap();
        assert_eq!(r1["status"], "finished");
        assert_eq!(r1["steps"], 2);
    }

    #[test]
    fn only_outside_agents_are_offered_a_note() {
        let has_note = |outside: bool, name: &str| {
            let t = mcp_tools(false, false, false, outside);
            let t = t.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap().clone();
            t["inputSchema"]["properties"].get("note").is_some()
        };
        assert!(has_note(true, "insert_nodes") && has_note(true, "get_app_state"));
        assert!(!has_note(true, "send_prompt"), "send_prompt carries its own prompt");
        assert!(!has_note(false, "insert_nodes"), "a tab's own Claude Code run streams its words already");
        assert!(!anthropic_tools(true, false, true).to_string().contains(NOTE_DESCRIPTION));
    }

    #[test]
    fn outside_steps_show_in_the_chat_with_their_notes() {
        let ctx = eframe::egui::Context::default();
        let mut a = App::for_test(Document::from_str(DOC).unwrap());
        let r = call(&mut a, &ctx, "update_nodes", json!({"updates": [{"id": "hdr", "properties": {"height": 48}}], "note": "  Header taller  "}), None);
        assert!(r.try_recv().unwrap().is_ok(), "the note never reaches the tool");
        assert!(call(&mut a, &ctx, "no_such_tool", json!({}), None).try_recv().unwrap().is_err());
        call(&mut a, &ctx, "get_app_state", json!({"note": " "}), None);
        let shown: Vec<_> = a.ai.items.iter().map(|e| (e.who.clone(), e.item.clone())).collect();
        let who = Some("Claude Code".to_string());
        assert!(matches!(&shown[0], (w, ChatItem::Assistant(t)) if *w == who && t == "Header taller"), "{:?}", shown.len());
        assert!(matches!(&shown[1], (_, ChatItem::Tool { text, state: ToolState::Ok }) if text == "Changed 1 layer"));
        assert!(matches!(&shown[2], (_, ChatItem::Tool { state: ToolState::Failed, .. })));
        assert!(matches!(&shown[3], (_, ChatItem::Tool { text, state: ToolState::Ok }) if text == "Looked at the canvas"));
        assert_eq!(shown.len(), 4, "a blank note writes nothing");

        // A tab's own Claude Code run (tagged with its route) streams into the chat by itself.
        a.ai.items.clear();
        call(&mut a, &ctx, "get_app_state", json!({"note": "x"}), Some(7));
        assert!(a.ai.items.is_empty());

        // While an outside agent waits on a prompt, its own reads aren't counted as the run's.
        started(&mut a, "prompt-1");
        call(&mut a, &ctx, "get_nodes", json!({}), None);
        let st = call(&mut a, &ctx, "get_prompt_status", json!({"prompt_id": "prompt-1"}), None).try_recv().unwrap().unwrap();
        assert_eq!(st["steps"], 1, "{st}");
        assert!(st.get("designers").is_none(), "{st}");
    }
}

#[cfg(test)]
mod arc_export_tests {
    use super::*;
    use crate::doc::Document;

    /// The prototype's damage indicator (an arc of a ring) beside a whole circle, a pie slice and a full ring.
    const DOC: &str = r##"{"version": "2.22", "children": [
      {"type": "frame", "id": "dd", "name": "Damage Direction", "x": 0, "y": 0, "width": 220, "height": 220, "layout": "none", "children": [
        {"type": "ellipse", "id": "arc", "name": "Arc", "x": 0, "y": 0, "width": 220, "height": 220, "innerRadius": 0.9, "startAngle": 60, "sweepAngle": 40, "fill": "#D3242C"}
      ]},
      {"type": "ellipse", "id": "dot", "name": "Dot", "x": 300, "y": 0, "width": 40, "height": 20, "fill": "#000000"},
      {"type": "ellipse", "id": "pie", "name": "Pie", "x": 400, "y": 0, "width": 100, "height": 100, "startAngle": 0, "sweepAngle": 270, "fill": "#000000"},
      {"type": "ellipse", "id": "ring", "name": "Ring", "x": 600, "y": 0, "width": 100, "height": 100, "innerRadius": 0.5, "fill": "#000000"}
    ]}"##;

    /// The expected path for this arc: outer edge from 60° to 100°, inner edge back.
    const ARC: &str = "M165 14.737 A110 110 0 0 0 90.899 1.671 L92.809 12.504 A99 99 0 0 1 159.5 24.263 Z";

    #[test]
    fn arcs_export_as_their_shape_not_a_whole_ellipse() {
        let mut a = App::for_test(Document::from_str(DOC).unwrap());
        assert_eq!(crate::geom::ellipse_arc_d(220.0, 220.0, 60.0, 40.0, 0.9).as_deref(), Some(ARC));
        let html = a.run_tool("view_nodes", &json!({"ids": ["dd"], "format": "html"}), 0.0).unwrap();
        let html = html.as_str().unwrap();
        assert!(html.contains(&format!("clip-path: path('{ARC}');")), "{html}");
        assert!(!html.contains("border-radius: 50%"), "{html}");
        let tw = a.run_tool("view_nodes", &json!({"ids": ["dd"], "format": "tailwind"}), 0.0).unwrap();
        let tw = tw.as_str().unwrap();
        assert!(tw.contains(&format!("[clip-path:path('{}')]", ARC.replace(' ', "_"))), "{tw}");
        assert!(!tw.contains("rounded-[50%]"), "{tw}");
        let svg = a.run_tool("view_nodes", &json!({"ids": ["dd"], "format": "svg"}), 0.0).unwrap();
        let svg = svg.as_str().unwrap();
        assert!(svg.contains(&format!("d=\"{ARC}\"")) && !svg.contains("<ellipse"), "{svg}");

        // A whole ellipse stays a round box; a pie slice goes to the centre; a full ring is two
        // circles (each split in halves, since one arc can't end where it starts).
        let dot = a.run_tool("view_nodes", &json!({"ids": ["dot"], "format": "html"}), 0.0).unwrap();
        assert!(dot.as_str().unwrap().contains("border-radius: 50%") && !dot.as_str().unwrap().contains("clip-path"));
        assert!(a.run_tool("view_nodes", &json!({"ids": ["dot"], "format": "svg"}), 0.0).unwrap().as_str().unwrap().contains("<ellipse"));
        let pie = crate::geom::ellipse_arc_d(100.0, 100.0, 0.0, 270.0, 0.0).unwrap();
        // 270° in two equal 135° pieces: through the upper-left point, ending at the bottom.
        assert_eq!(pie, "M100 50 A50 50 0 0 0 14.645 14.645 A50 50 0 0 0 50 100 L50 50 Z");
        let ring = crate::geom::ellipse_arc_d(100.0, 100.0, 0.0, 360.0, 0.5).unwrap();
        assert_eq!(ring.matches(" A50 50").count(), 2, "{ring}");
        assert_eq!(ring.matches(" A25 25 0 0 1").count(), 2, "{ring}");
        assert!(crate::geom::ellipse_arc_d(100.0, 100.0, 0.0, 360.0, 0.0).is_none());
    }
}

#[cfg(test)]
mod stroke_export_tests {
    use super::*;
    use crate::doc::Document;

    /// A teammate card with a left stroke, a key cap with an even stroke, an inside-stroked slot
    /// with a drop shadow, and a fixed bar in a row.
    const DOC: &str = r##"{"version": "2.22", "children": [
      {"type": "frame", "id": "row", "name": "Row", "x": 0, "y": 0, "width": 320, "layout": "horizontal", "padding": [6, 10], "gap": 10,
       "stroke": {"fill": "#D3242C", "thickness": {"left": 3}}, "children": [
        {"type": "frame", "id": "cap", "name": "Cap", "layout": "horizontal", "padding": [4, 8], "stroke": {"fill": "#E8E4DC", "thickness": 1}, "children": [
          {"type": "text", "id": "key", "name": "Key", "content": "G", "fontSize": 13}
        ]},
        {"type": "rectangle", "id": "bar", "name": "Bar", "width": 180, "height": 4, "fill": "#E8E4DC"},
        {"type": "frame", "id": "slot", "name": "Slot", "width": 22, "height": 22, "stroke": {"fill": "#8C8A85", "thickness": 2, "align": "inside"},
         "effect": {"type": "shadow", "offset": {"x": 0, "y": 2}, "blur": 4, "color": "#00000033"}}
      ]}
    ]}"##;

    #[test]
    fn strokes_take_no_room_and_fixed_children_keep_their_size() {
        let mut a = App::for_test(Document::from_str(DOC).unwrap());
        let tw = a.run_tool("view_nodes", &json!({"ids": ["row"], "format": "tailwind"}), 0.0).unwrap();
        let tw = tw.as_str().unwrap();
        // The left stroke is centred on the edge: half inside, half outside, no border.
        assert!(tw.contains("[box-shadow:inset_1.5px_0_0_0_#D3242C,_-1.5px_0_0_0_#D3242C]"), "{tw}");
        assert!(tw.contains("[outline:1px_solid_#E8E4DC] [outline-offset:-0.5px]"), "{tw}");
        assert!(!tw.lines().any(|l| l.contains("data-name=") && l.contains("border")), "{tw}");
        // An inside stroke and a drop shadow are both kept.
        assert!(tw.contains("[box-shadow:inset_0_0_0_2px_#8C8A85,_0px_2px_"), "{tw}");
        let bar = tw.lines().find(|l| l.contains("data-name=\"Bar\"")).unwrap();
        assert!(bar.contains("shrink-0"), "{bar}");
        let key = tw.lines().find(|l| l.contains("data-name=\"Key\"")).unwrap();
        assert!(!key.contains("shrink-0"), "{key}");
        // A text states its line height, so Tailwind's preflight (line-height 1.5) can't grow it.
        assert!(key.contains("text-[13px]/[normal]"), "{key}");
    }
}

#[cfg(test)]
mod prototype_tool_tests {
    use super::*;
    use crate::doc::Document;

    fn shop() -> App {
        App::for_test(Document::from_str(crate::flow::tests::SHOP).unwrap())
    }

    #[test]
    fn an_agent_wires_two_screens_in_one_call_and_hears_about_a_broken_link() {
        let mut a = App::for_test(Document::empty());
        let r = a
            .run_tool(
                "insert_nodes",
                &json!({"nodes": [
                    {"type": "frame", "id": "one", "width": 100, "height": 100, "flow": "Start", "interactions": [{"target": "two"}]},
                    {"type": "frame", "id": "two", "width": 100, "height": 100, "interactions": [{"target": "three"}]}
                ]}),
                0.0,
            )
            .unwrap();
        let w = r["interaction_warnings"].as_array().unwrap();
        assert!(w.len() == 1 && w[0].as_str().unwrap().contains("three"), "{w:?}");
        let r = a.run_tool("update_nodes", &json!({"updates": [{"id": "two", "properties": {"interactions": [{"action": "back"}]}}]}), 0.0).unwrap();
        assert!(r.get("interaction_warnings").is_none());
        let f = a.run_tool("get_flows", &json!({}), 0.0).unwrap();
        assert_eq!((f["problems"].as_array().unwrap().len(), f["flows"][0]["screens"].as_array().unwrap().len()), (0, 2));
    }

    #[test]
    fn nodes_renamed_on_the_way_in_keep_their_links() {
        let mut a = shop();
        // Both ids are taken, so both nodes get new ones.
        let r = a.run_tool("insert_nodes", &json!({"nodes": [{"type": "frame", "id": "cart", "interactions": [{"target": "done"}]}, {"type": "frame", "id": "done"}]}), 0.0).unwrap();
        let id = |k: usize| r["inserted"][k]["id"].as_str().unwrap().to_string();
        assert_eq!(a.doc.node_by_id(&id(0)).unwrap()["interactions"][0]["target"], json!(id(1)));
    }

    #[test]
    fn copies_made_together_link_to_each_other() {
        let mut a = shop();
        let r = a.run_tool("copy_nodes", &json!({"ids": ["cart", "done"]}), 0.0).unwrap();
        let id = |k: usize| r["copies"][k]["id"].as_str().unwrap().to_string();
        assert_eq!(a.doc.node_by_id(&id(0)).unwrap()["children"][0]["interactions"][0]["target"], json!(id(1)));
    }

    #[test]
    fn behaviour_shows_in_the_state_the_outline_and_the_code() {
        let mut a = shop();
        let st = a.app_state();
        assert_eq!(st["prototype"]["flows"], json!([{"name": "Checkout", "starts_on": "cart"}]));
        assert_eq!(st["prototype"]["interactions"], json!(6), "the component's own and its instance's both count");
        let o = a.run_tool("get_nodes", &json!({"ids": ["cart"], "format": "outline"}), 0.0).unwrap();
        assert!(o.as_str().unwrap().contains("click:navigate>done"), "{o}");
        let html = a.run_tool("view_nodes", &json!({"ids": ["cart"], "format": "html"}), 0.0).unwrap();
        assert!(html.as_str().unwrap().contains("data-interactions=\"[{&quot;"), "{html}");
        assert!(!crate::files::export_html(&a, true, crate::export::Flavor::Css).contains("data-interactions"), "the editor's own export stays plain");
    }
}

#[cfg(test)]
mod live_preview_tests {
    use super::*;
    use crate::doc::Document;

    /// What has arrived of an `insert_nodes` call, drawn as the frame loop does.
    fn stream(a: &mut App, json: &str, now: f64) {
        if a.ai.live.is_empty() {
            a.ai.live.push(ai::LiveTool { id: "t".into(), name: "insert_nodes".into(), ..Default::default() });
        }
        let l = &mut a.ai.live[0];
        l.json = json.into();
        l.dirty = true;
        a.refresh_live(now);
    }

    fn call(input: &str) -> ai::ToolCall {
        let (reply, _) = std::sync::mpsc::channel();
        ai::ToolCall { name: "insert_nodes".into(), input: serde_json::from_str(input).unwrap(), reply, agent: None, preview: Some("t".into()), route: None }
    }

    #[test]
    fn screens_with_and_without_a_place_stream_in_together() {
        let mut a = App::for_test(Document::empty());
        // The first one says where it goes, the others leave it to Plume (this once ended the app).
        let input = r#"{"nodes": [{"type": "frame", "name": "a", "x": 0, "y": 900, "width": 100, "height": 100},
            {"type": "frame", "name": "b", "width": 100, "height": 100}, {"type": "frame", "name": "c", "width": 100, "height": 100}]}"#;
        stream(&mut a, input, 1.0);
        let at = |a: &App, name: &str| {
            let n = a.doc.children().iter().find(|n| n["name"] == name).unwrap();
            (n["x"].as_f64().unwrap(), n["y"].as_f64().unwrap())
        };
        let (b, c) = (at(&a, "b"), at(&a, "c"));
        assert_eq!(at(&a, "a"), (0.0, 900.0));
        assert_ne!(b, c);
        // The real call puts each one where its preview was.
        let real = a.finish_live(&call(input));
        assert!(a.doc.children().is_empty());
        let place = |k: usize| (real["nodes"][k]["x"].as_f64().unwrap(), real["nodes"][k]["y"].as_f64().unwrap());
        assert_eq!((place(0), place(1), place(2)), ((0.0, 900.0), b, c));
    }

    #[test]
    fn a_screen_that_arrives_whole_between_two_looks_is_no_trouble() {
        let mut a = App::for_test(Document::empty());
        let node = |x: i32| format!(r#"{{"type": "frame", "x": {x}, "y": 0, "width": 100, "height": 100}}"#);
        // The first is seen before its place arrives, the second only whole, the third again before.
        stream(&mut a, r#"{"nodes": [{"type": "frame""#, 1.0);
        stream(&mut a, &format!(r#"{{"nodes": [{}, {}, {{"type": "frame""#, node(0), node(200)), 2.0);
        assert_eq!(a.doc.children().len(), 3);
        stream(&mut a, &format!(r#"{{"nodes": [{}, {}, {}]}}"#, node(0), node(200), node(400)), 3.0);
        assert_eq!(a.doc.children().iter().map(|n| n["x"].as_f64().unwrap()).collect::<Vec<_>>(), [0.0, 200.0, 400.0]);
    }

    /// `PLUME_BENCH_FILE=x.plm cargo test --release streaming_into_a_big_file -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn streaming_into_a_big_file() {
        let Ok(path) = std::env::var("PLUME_BENCH_FILE") else { return };
        let mut a = App::for_test(Document::from_str(&std::fs::read_to_string(path).unwrap()).unwrap());
        let one = r#"{"type": "frame", "width": 390, "height": 800, "children": [{"type": "text", "content": "Hi"}]}"#;
        let input = format!("{{\"nodes\": [{}]}}", vec![one; 7].join(","));
        for k in 0..5 {
            let t = std::time::Instant::now();
            stream(&mut a, &input, 1.0 + k as f64);
            a.laid_out(); // (what the frame does next)
            println!("refresh {k}: {:?}", t.elapsed());
        }
        let t = std::time::Instant::now();
        a.touch();
        a.laid_out();
        println!("one layout: {:?}", t.elapsed());
    }
}
