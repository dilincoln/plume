//! Skills: short design guides the agent reads for a kind of work (a landing page, an app screen,
//! slides...). A main guide is always in the system prompt, topic guides are read on demand, and
//! extra skills are attached from the chat with `/`.
//!
//! The person can add their own: any `.md` file in `~/.plume/skills/`. A first line `# Title`
//! names it; the file name is its id.

use std::path::PathBuf;

pub struct Skill {
    pub name: String,
    pub description: String,
    pub body: String,
}

const BUILTIN: &[(&str, &str, &str)] = &[
    ("landing-page", "Landing pages and marketing sites that lead to one action.", LANDING),
    ("web-app", "Product screens for web apps: dashboards, tools, admin panels.", WEB_APP),
    ("mobile-app", "Phone app screens with status bar, content and tab bar.", MOBILE),
    ("tables", "Tables, lists of records and data-heavy dashboards.", TABLES),
    ("slides", "Presentation slides at 1920x1080.", SLIDES),
    ("components", "Reusable components, instances, overrides and design variables.", COMPONENTS),
    ("charts", "Bar, progress and donut charts built from layout.", CHARTS),
    ("review", "Checking a finished design and fixing what is off.", REVIEW),
];

fn user_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".plume").join("skills"))
}

/// Every skill: the built-in ones, then the person's own.
pub fn all() -> Vec<Skill> {
    let mut out: Vec<Skill> = BUILTIN
        .iter()
        .map(|(n, d, b)| Skill { name: n.to_string(), description: d.to_string(), body: b.to_string() })
        .collect();
    if let Some(dir) = user_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        files.sort();
        for p in files {
            if p.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(body) = std::fs::read_to_string(&p) else { continue };
            let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("skill").to_string();
            if out.iter().any(|s| s.name == name) {
                continue;
            }
            let description = body
                .lines()
                .find(|l| l.starts_with("# "))
                .map(|l| l.trim_start_matches("# ").trim().to_string())
                .unwrap_or_else(|| "Your own skill".into());
            out.push(Skill { name, description, body: body.chars().take(60_000).collect() });
        }
    }
    out
}

pub fn find(name: &str) -> Option<Skill> {
    let n = name.trim().trim_start_matches('/').to_lowercase();
    all().into_iter().find(|s| s.name.to_lowercase() == n)
}

/// The list of guides, for the system prompt and for `read_guide` without a topic.
pub fn index() -> String {
    let mut s = String::from("## Topic guides\nRead the guide that matches the work with `read_guide` and its `topic` before you start; they are short.\n\n");
    for k in all() {
        s.push_str(&format!("- `{}`: {}\n", k.name, k.description));
    }
    s
}

/// Plume's main guide plus the guide index: the agent's system prompt.
pub fn system_prompt(settings: &crate::ai::AiSettings) -> String {
    let mut s = format!("{}\n\n{}", crate::guide::GUIDE, index());
    if let Some(why) = settings.images_off_reason() {
        s.push_str(&crate::guide::no_images_note(why));
    }
    s
}

const LANDING: &str = r##"# Landing pages

A landing page exists to get the visitor to do one thing: sign up, buy, book, download. Every section either moves them toward it or goes.

## Message first
- Write the words before you style anything. Decide the headline, the promise, the proof and the call to action, then design around them.
- The first screen (hero) carries the whole pitch on its own: what this is, why it matters to the visitor, and the one button to press.
- Headlines that describe the visitor's result win over ones that describe the product. "Your Sunday back" beats "Automated meal planning", which beats "AI recipe engine".
- One primary call to action, repeated at the end. Secondary links stay visually quiet.

## Story
- Order the sections as an argument: promise -> how it works -> proof (numbers, quotes, logos as text wordmarks) -> objections answered (pricing, FAQ) -> the action again.
- Alternate dense and airy sections, and text-led and picture-led ones. Two similar sections in a row feel like a template.
- A dark band or a coloured band can mark the proof or the final call to action.

## Layout and type
- Desktop width 1440, content column about 1120-1200 centred with `padding` on the section frames, never fixed x positions.
- Each section has one alignment axis: all centred or all left-aligned, not both.
- Clear type jumps: e.g. 64-72 hero, 40-48 section titles, 20-22 lead text, 16-18 body. Body text never under 14.
- Type: one or two Google Fonts families chosen for the brand's voice (e.g. a characterful display face for headlines and a plain sans for body). Any Google Fonts family works without being installed; check exact names and weights with `find_fonts`.
- Keep lines of body text to about 60-75 characters (a `fixed-width` text in a column of about 560-640).
- Group related things tightly (8-16 gap), separate groups generously (64-120 between sections).

## Colour and imagery
- The accent colour is for actions. Don't spend it on decoration.
- Pictures show people or places in the situation the product creates, made with `generate_image` on a frame of the final size. Text over a picture always gets a scrim (a gradient fill frame) or its own container.

## Context notes
- Give each section frame a short `context`: its job in the page's argument (promise, proof, objection) and where its button leads. It's optional, but it tells later work why the section exists.
"##;

const WEB_APP: &str = r##"# Web app screens

You are designing working product UI, not marketing.

- One screen, one main question and one main action. If two goals compete, they are two screens or a screen and a panel.
- One dominant region carries most of the visual weight (the table, the editor, the board); everything else is clearly secondary.
- Pick a density and keep it: compact for data tools (13-14 text, 32-36 rows), medium for general apps, airy for simple flows.
- Two structural zones beat three: e.g. a 240-264 sidebar + the main area. Add a right panel only when the task needs it.
- Type: one legible sans from Google Fonts (any family works without being installed; check names with `find_fonts`), plus a mono family only for code or figures. Set it once in a string variable so screens stay consistent.
- Labels are plain words; icons support text, they don't replace it. Show the state of things: counts, statuses as coloured badges, last updated times.
- Actions have a clear order: one filled primary button, outlined or ghost secondary ones, destructive ones in red and apart, rare ones in an overflow (`ellipsis` icon).
- Show realistic data: real names, plausible numbers, dates, currencies. Five to eight rows tell the story; twenty don't.
- Consider the empty, loading and error look of the main region when the request is about a feature; draw them as extra frames beside the main screen if asked.
- Screens are 1440 x 900-1024 for desktop; the sidebar is `height: "fill_container"` inside a horizontal root frame.
- Spacing comes from a scale (4, 8, 12, 16, 24, 32, 48) applied through `gap` and `padding`, never through spacer rectangles.

## Context notes
- Use the optional `context` on screens, tables, forms and key controls for what the picture can't show: where the data comes from, what each action does, and the empty, loading and error states.
- Actions that open something carry it in `interactions` (navigation, dialogs and drawers as an `overlay`, menus and tabs with `show` / `hide`), so Play shows it and `get_flows` lists it.
"##;

const MOBILE: &str = r##"# Phone app screens

- Screen frame: width 390, vertical layout, `height: "fit_content"` so it grows with the content (don't force 844 when content is longer), `clip: true`, fill the app background.
- Build the frame in this order: status bar, then the tab bar if the app has one, then fill the content between.
- Status bar: a horizontal frame 62 tall, `padding: [0, 24]`, `justifyContent: "space_between"`, `alignItems: "center"`: the time ("9:41", 16 semibold) on the left and three small icons (signal, wifi, battery-full) on the right.
- Content: one wrapper frame with the horizontal padding (16-20) set once, `width: "fill_container"`, vertical layout, gap 24-32 between sections and 12-16 inside them. Sections don't add their own side padding.
- Tab bar (3-5 destinations): a floating capsule, last child of the screen, inside a frame with `padding: [0, 16, 12, 16]`. The capsule is about 56-64 tall, `cornerRadius` half its height, inner padding 6, white or near-white with 0.8-0.9 opacity, a soft shadow. Items are vertical: icon 22 above a 10-11 label; the current one in the accent colour on a soft tinted pill, the rest muted.
- The top of the content says where the person is and what they can do: a large title (28-34 bold, the same size on every screen) and, if needed, a search field or segmented control.
- Type: one Google Fonts family that reads well small (any family works without being installed; check names and weights with `find_fonts`), used on every screen.
- Touch targets at least 44 tall. Put the main action where a thumb reaches: a full-width button near the bottom, or a floating button.
- One idea per screen. Use cards only when items really are separate objects (a booking, a product); lists are rows with dividers.

## Context notes
- Use the optional `context` on each screen and its main controls for navigation and behaviour: what the tab bar items open, what a tap or swipe does, and which screen comes next.
- What a tap opens goes in `interactions` (tab bar items, list rows, the main button, sheets as an `overlay` at `position: "bottom"` with `slide_up`), so Play walks through the app. Context keeps the rest: data, rules, gestures Play doesn't have.
"##;

const TABLES: &str = r##"# Tables and data screens

- A table is a vertical frame of rows; each row is a horizontal frame; each cell is a frame holding the content (text, badge, avatar, button). Never put text straight into a row.
- Header row: same structure, 12-13 medium muted text, a bottom stroke or a subtle fill.
- Columns line up because every row gives the same cell the same width: fixed numbers for narrow columns (checkbox 40, status 120, amount 120), `fill_container` for the one flexible column (name or title).
- Cells: `height: "fill_container"`, `alignItems: "center"`, `padding: [0, 12]`. Rows 44-52 tall (compact 36), with a 1 px bottom border (`"stroke": "#EEEEF0", "strokeWidth": { "top": 0, "right": 0, "bottom": 1, "left": 0 }, "strokeAlignment": "inner"`) or zebra fills.
- Numbers are right-aligned in their cells (`justifyContent: "end"`), with the same number of decimals.
- Statuses are small pill frames (`cornerRadius` 999, padding [2, 8]) with a tinted fill and a darker text of the same hue.
- Put a toolbar above the table (search field, filters, primary action) and a footer below (count, pagination).
- On a phone, turn a wide table into a list of cards: one card per record with its two or three key fields.
- A dashboard leads with 3-4 key numbers in equal `fill_container` cards, then one main chart, then the detail table.

## Context notes
- Use the optional `context` on a table or list for its data: the source, what each column means, units, sorting and filtering, and what a row click opens.
"##;

const SLIDES: &str = r##"# Slides

- Each slide is a top-level frame of 1920 x 1080, named "Slide 1 - Title" etc., placed in a row (top-level inserts without x/y are placed beside the last one).
- One message per slide; the title states the takeaway ("Churn halved after onboarding redesign"), not the topic ("Churn").
- Type: titles 56-72, body 28-36, never under 24. Key numbers can go to 120-200. At most two font families (any Google Fonts family; check names with `find_fonts`). Line height 1.1-1.25.
- Keep at least 100-120 px of padding from the edges (set it as the slide frame's `padding`). Generous empty space; no paragraphs.
- 2-3 colours plus neutrals. Accent only for emphasis. Text contrast always high.
- Useful slide types: cover (big title, subtitle, date), section break (label + title), statement (one sentence, centred), concept + picture (two `fill_container` columns, gap 64+), three points (three columns with icon, short title, one line), big number with caption, chart with one highlighted bar, quote, closing with contact or call to action.
- Charts: one insight per chart, highlight the bar that matters with the accent and grey the rest.
- Keep everything consistent across the deck: same title position and size, same margins.

## Context notes
- Use the optional `context` on each slide frame as its speaker notes: the point it makes and the source of its numbers.
- Play already steps through top-level frames with the arrow keys, in reading order: place the slides in a row, and no interactions are needed.
"##;

const COMPONENTS: &str = r##"# Components and variables

## Components
- A frame with `reusable: true` is a component. Build repeated pieces once (button, input, card, nav item, list row) and place them with `ref` instances.
- Put components on the canvas above or beside the screens, in a frame named "Components", and the screens below or to the right.
- Instance: `{ "type": "ref", "ref": "<component id>" }`. Override the root's properties directly on the ref (`width`, `fill`...). Override inner nodes with `descendants`, keyed by the inner node's id: `{ "descendants": { "label-id": { "content": "Delete" }, "icon-id": { "icon": "trash" } } }`.
- Read the component with `get_nodes` first to learn its inner ids, or read the instance with `resolve_instances: true` to see what it shows and get path ids (`inst/layer`) that `update_nodes` overrides in that instance. Don't rebuild a component's insides in an instance.
- Change the component itself to change every instance.

## Variables
- Variables are to values what components are to layers: one definition, used in many places. Each has a type: `color`, `number` or `string`.
- Read them with `get_variables` (it also says which properties each type can drive and the values under the theme shown now). Reference them as `"$name"`:
  - colours in fills (plain fills, fill objects, gradient stops), text fills, strokes and shadow colours;
  - numbers in gap, padding (or one side), corner radius (or one corner), opacity, stroke width, font size, line height, letter spacing, shadow offset / blur / spread;
  - strings in `fontFamily`.
  - Never in x, y, width, height or rotation.
- When the document has none of the person's own (the welcome sample's `--welcome-*`, listed under `welcome_sample`, don't count), define a small set first with `set_variables` and use it everywhere: colours (background, surface, text, muted text, border, accent) chosen for the brief, a spacing scale (`--space-1`..), radii, and the font families. The shape of the call, with your own values in place of the placeholders: `set_variables({"variables": {"--bg": {"type": "color", "value": [{"value": "#RRGGBB"}, {"value": "#RRGGBB", "theme": {"Mode": "Dark"}}]}, "--space-4": {"type": "number", "value": 16}, "--font-body": {"type": "string", "value": "<font family>"}}})`.
- Themed values: give a list of `{value, theme}` entries; the axis (e.g. `Mode`: Light / Dark) is registered for you and the person switches it from the Theme button.
- Fix every `variable_warnings` entry that insert_nodes / update_nodes return.

## Context notes
- Use the optional `context` on a component for when to use it, its variants and states, and the rules instances must follow; instances can carry their own `context` for what makes them different.
"##;

const CHARTS: &str = r##"# Charts

Build charts from layout so they line up by themselves; never place bars or labels by hand with x/y.

- Bar chart: a horizontal frame (`alignItems: "end"`, gap 8-16, fixed height e.g. 200) of vertical column frames, each `width: "fill_container"`, holding a rectangle of the bar's height (value / max x chart height, rounded corners on top: `cornerRadius: [6, 6, 0, 0]`) and a label under it. Value labels go inside each column above the bar.
- Horizontal bars: rows of [label cell 120 wide] [track frame `fill_container`, 8-12 tall, light fill, holding a bar rectangle of a fixed share of the track width] [value].
- Progress: the same track-and-bar pattern.
- Donut or pie: an `ellipse` with `innerRadius` (0..1, e.g. 0.7) and `startAngle` / `sweepAngle` in degrees for each segment, stacked in a frame with `layout: "none"` at the same x/y; a centred text on top shows the total.
- Line charts can't be drawn well with layout; prefer bars, or a `path` with an explicit `viewBox` when a trend line is essential.
- Highlight the data point that matters in the accent colour; the rest stay neutral. Gridlines, if any, are 1 px and very light.

## Context notes
- Use the optional `context` on a chart frame for its data: the series, units, time range and source, and the insight it should show.
"##;

const REVIEW: &str = r##"# Reviewing a design

After each section, and again at the end, check what you built with `get_nodes` (the `bounds` on every node show the real result, and `clipped` what a clipping frame hides) and fix it in place with `update_nodes`. Never delete a design to start over.

- Nothing collapsed: no frame 0 wide or 0 tall, no text squeezed to one letter per line (a `fixed-width` text inside a `fit_content` parent collapses; give the parent a width or `fill_container`).
- Nothing clipped: children fit inside their frames; grow the frame or let it `fit_content`.
- Contrast: body text against its background is clearly readable; muted text is still legible.
- Alignment and spacing: edges line up, gaps come from the same scale, similar items are the same size.
- Text: every text has a `fill`; long text wraps (`fixed-width`); nothing overflows its container.
- Names: layers are named for what they are (Header, Price, Primary button).
- Variety: avoid identical card grids and boxes around everything; one or two distinctive moves (a bold type size, an asymmetric split, a colour band) make the design feel designed.

## Context notes
- Read each node's `context` (in `get_nodes`, or `child_outline` for children it doesn't expand) and check the design does what it says; when the design and its context disagree, fix the design or correct the context.
- Screens, sections and key controls without a `context` are worth one or two sentences (it's optional for purely visual layers).
"##;
