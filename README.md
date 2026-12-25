<p align="center">
  <img src="packaging/plume.svg" width="96" alt="Plume logo: a white feather on a violet square" />
</p>

<h1 align="center">Plume</h1>

<p align="center">
  <strong>See it before you build it.</strong><br />
  Prototype with AI agents in minutes, then hand the whole prototype to your coding agent.
</p>

<p align="center">
  <img src="docs/media/plume-agents.webp" alt="Plume with two agents building a landing page and a phone screen on the canvas: the frames they work on glow and each agent has a named cursor" />
</p>

## Why Plume

AI agents write good code, but you don't know what you will get until it is
written. You describe a screen in a paragraph, the agent fills every gap in that
paragraph with a guess, and the review is the first time anyone sees the
product. "Looks good" is the usual verdict, and it is a different thing from
"this is what I asked for".

The old answer to that is a prototype: agree on the picture first, build second.
It works, but it has its own cost. A UI team draws it, each change is a request
that comes back in days or weeks, and by the time the picture is final it has
drifted from what was asked, because that much latency sits between every
request and its adjustment.

Plume keeps the prototype and removes the wait:

1. **Anyone can prototype.** Describe the interface in the chat and an agent
   builds it on the canvas, as real layers, while you watch.
2. **Every change is one prompt away.** "Make the header darker" takes seconds,
   not a ticket. Every AI edit is an undo step, and you can still move any
   layer by hand.
3. **Your coding agent reads the whole prototype.** Plume is an MCP server.
   Claude Code, Codex, Cursor and others can ask it for every screen, every
   layer, the fonts, the themes and the variables, with the notes that say what
   each part is for.

The third point is the one that changes the outcome. The prototype stops being a
picture someone has to interpret and becomes the specification the code is
written from. Before a line of code exists you know what to expect, and if it is
not right yet, one more prompt fixes the prototype instead of the product.

The result you are after is not "looks good". It is "exactly as I expected".

https://github.com/user-attachments/assets/1cfd0aab-9a09-4aa3-9803-004017edc24c

<p align="center">
  <sub>A 92-second presentation of Plume. Its source is in <a href="presentation/"><code>presentation/</code></a>.</sub>
</p>

## Contents

- [How it works](#how-it-works)
- [Build and run](#build-and-run)
- [Prototyping with AI](#prototyping-with-ai)
- [Handing the prototype to your coding agent](#handing-the-prototype-to-your-coding-agent)
- [Working on the canvas by hand](#working-on-the-canvas-by-hand)
- [Playing the prototype](#playing-the-prototype)
- [Reaching Plume from a browser](#reaching-plume-from-a-browser)
- [The document format](#the-document-format)
- [How the code is organised](#how-the-code-is-organised)
- [Status and known gaps](#status-and-known-gaps)
- [Where the behaviour comes from](#where-the-behaviour-comes-from)
- [Contributing](#contributing)
- [Credits](#credits)

## How it works

### A prototype that is data, not a picture

What makes a prototype useful to a coding agent is how much of it is exact. A
screenshot gives an agent pixels, and it has to guess the font, the spacing and
which green that is. A written spec gives it words, and it has to guess
everything the words left out. A Plume document gives it values.

- **Layout is the browser's own.** A frame lays its children out in a row or a
  column with `gap`, `padding`, `justifyContent` and `alignItems`, and a child
  is a fixed size, hugs its content or fills its container. There is nothing to
  translate into flexbox, because it already is flexbox.
- **Colours, numbers and fonts are variables.** They are typed (`color`,
  `number`, `string`) and can hold one value per theme, such as Light and Dark.
  A fill bound to `--accent` says so, instead of repeating a hex code.
- **Type is real.** Any of the 1,961 Google Fonts families (fetched the first
  time a layer uses one, then cached), the fonts on your computer, or font files
  kept beside the design. Icons come from six libraries: Lucide (bundled),
  Feather, Phosphor and Material Symbols Outlined, Rounded and Sharp.
- **Every layer can carry context.** A note that is not drawn, for what the
  picture alone cannot say: where the data comes from, what a button does, which
  states exist.
- **Behaviour is data too.** A layer says what a click, a hover, a key or a delay
  does: which screen it opens, which dialog comes up, what shows or hides. Press
  Play to walk through it; your coding agent reads the same thing as a map of
  screens and links.

<p align="center">
  <img src="docs/media/plume-variables.webp" width="820" alt="The Variables panel: one row per variable and one column per theme value" />
</p>

### What the coding agent sees

This is what Plume's MCP server answers when an agent asks about one button of
the design in the screenshots. The answers are real, shortened here for length.

`get_nodes` gives the layer as designed, with the variables it is bound to and
the note that says what it does:

```json
{
  "type": "frame",
  "name": "Primary button",
  "fill": "$--accent",
  "cornerRadius": "$--radius",
  "padding": [14, 22],
  "gap": 8,
  "alignItems": "center",
  "context": "Opens the subscription builder with the seasonal box preselected.",
  "bounds": { "x": 0.0, "y": 0.0, "width": 210.06, "height": 46.0 }
}
```

`view_nodes` with `format: "html"` gives the same layer as code that keeps the
design's tokens, one block per theme:

```css
:root {
  --accent: #1F6F54;
  --radius: 14px;
  --font-body: "Inter";
  --accent-ink: #FFFFFF;
}

[data-mode="Light"] {
  --accent: #1F6F54;
  --accent-ink: #FFFFFF;
}

[data-mode="Dark"] {
  --accent: #5FC79E;
  --accent-ink: #0E1614;
}

.primary-button {
  position: relative;
  display: flex;
  gap: 8px;
  padding: 14px 22px 14px 22px;
  align-items: center;
  background-color: var(--accent);
  border-radius: var(--radius);
}
```

Nothing in that answer is a guess. The agent that writes your product starts
from the same numbers you approved on the canvas.

### Export, for a head start

<p align="center">
  <img src="docs/media/plume-code.webp" width="820" alt="The code window showing the HTML and Tailwind export of the selected card" />
</p>

When you want the markup itself, Plume exports it:

| Export | What you get |
|---|---|
| HTML + CSS | A page with one class per layer. Layer names become the class names; flex layout becomes flexbox. |
| HTML + Tailwind | The same structure with utility classes. |
| SVG | Vector output, icons as outlined paths. |
| PNG, JPEG | Pictures at 0.25x to 10x. |
| JSON | The layers themselves, to paste into another document or tool. |

The file [`presentation/design/fernhill-landing.export.html`](presentation/design/fernhill-landing.export.html)
is an unedited export of the landing page in the screenshots. Opened in Chrome
it lays out the way the canvas shows it.

## Build and run

There are no pre-built downloads yet, so Plume is built from source. You need a
stable [Rust toolchain](https://rustup.rs).

```bash
git clone https://github.com/dilincoln/plume.git
cd plume
cargo run --release
```

That is enough to use the app. `cargo run --release -- design.plm` opens a file.

### Install on Linux

```bash
./build-and-install.sh --linux
```

This builds a release binary and installs it for the current user: the program
in `~/.local/bin/plume`, its icon, and a menu and desktop shortcut. It deletes
nothing; every output is written over in place.

### The browser client (optional)

The desktop app can serve a copy of itself compiled for the browser. That copy
is built separately and embedded into the desktop binary:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock> --locked
./build-web.sh           # writes web-dist/
cargo build --release    # picks web-dist/ up
```

`build-web.sh` checks both tools and prints the exact install command when one is
missing or has the wrong version. `build-and-install.sh` runs it first. Without
it Plume still builds; Settings › Web then offers the whole-window mirror only.

### Windows

`./build-and-install.sh --windows` cross-compiles from Linux with
[`cargo-xwin`](https://github.com/rust-cross/cargo-xwin) and produces a portable
zip and, when Inno Setup is available under Wine, an installer in `dist/`. The
script explains how to set up whatever is missing.

The code has macOS paths, but there is no packaging script for it.

### Command line

```text
plume [design.plm] [--screenshot out.png] [--select <layer name>[,<layer name>...]]
plume --mcp [--app NAME] [--agent NAME] [--disable_save_tool] [--enable_spawn_agents]
```

`--screenshot` opens the file without taking focus, saves a picture of the
window and quits. The screenshots in this README were made that way.

## Prototyping with AI

Type what you want in the chat on the left. The agent reads Plume's design
guide, picks a palette for the brief and builds the screen as layers: the frame
it is working on glows, layers appear while the model is still writing them,
and each agent has its own named cursor. To change something, say so, or select
the layers you mean first and say "make this darker".

Plume runs on your own accounts. Nothing goes through a Plume server, because
there isn't one.

| Models | How they are reached |
|---|---|
| Claude | The Claude Code installed on your computer, with your own sign-in, or the Anthropic API with your key |
| GPT | The OpenAI Responses API with your key |
| Images | Google's Gemini API or OpenAI Image, with the matching key. Or choose "Placeholders only" and bring your own pictures |

Plume asks your Claude Code or the Anthropic API which Claude models you can use,
so new ones appear in the model picker without updating Plume. Without an answer
it shows the ones it was built with.

Connect them in **Settings › Providers**, or set `ANTHROPIC_API_KEY`,
`OPENAI_API_KEY` and `GEMINI_API_KEY` (or `GOOGLE_API_KEY`) in the environment.
Keys typed in Settings are saved in an owner-only file in Plume's config folder.

In the chat's prompt box:

- **`+`** attaches pictures and text files (a screenshot, a `DESIGN.md`).
- **`/`** attaches a skill: a short design guide for one kind of work. Eight are
  built in (landing pages, web apps, mobile apps, tables, slides, components,
  charts and review). Add your own by dropping a Markdown file into
  `~/.plume/skills/`; its first `# Title` line names it.
- **⚡** sets parallel agents, up to six, either splitting one design between
  them or working side by side.
- **⊞** keeps the agent going after the first design, producing layout or style
  variations.
- Whatever is selected on the canvas goes with the message, so "make this
  darker" means the layers you picked.

## Handing the prototype to your coding agent

`plume --mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server on standard input and output. It forwards each tool call to the Plume
window that is open, so an agent working in your codebase can read the
prototype while it writes the code. It can edit the design too; those edits
show up on the canvas at once and can be undone like any other.

<p align="center">
  <img src="docs/media/plume-mcp.webp" width="820" alt="Settings, MCP tab: a row per agent app with an Install button" />
</p>

**Settings › MCP** lists the agent apps it finds (Claude Code, Codex, Cursor,
Windsurf, Claude Desktop) and installs the server into each with one click. Each
settings file it changes is first copied beside itself as `.plume-backup`. To do
it by hand for Claude Code:

```bash
claude mcp add --scope user plume -- plume --mcp --app desktop --agent claude-code
```

For anything else, "Copy config for other apps" gives the usual block:

```json
{
  "mcpServers": {
    "plume": { "command": "plume", "args": ["--mcp", "--app", "desktop", "--agent", "mcp-client"] }
  }
}
```

Plume has to be open for the tools to reach a canvas. Then ask for the build
in terms of the prototype:

```text
Build the Landing screen from the design open in Plume. Read it with the plume
MCP tools first: use its variables as CSS custom properties, keep its fonts and
spacing, and follow the context note on each layer.
```

| Tools | What they do |
|---|---|
| `get_app_state`, `read_guide` | The open document and selection; Plume's guide to the format and to designing in it |
| `get_nodes`, `find_nodes`, `view_nodes` | Exact structure with computed boxes, search by name or type, and a picture (or SVG / HTML) of any layers |
| `insert_nodes`, `update_nodes`, `copy_nodes`, `move_node`, `delete_nodes` | Editing |
| `get_flows` | How the prototype behaves: each screen, what every trigger on it does, where it leads, the notes on each link, and links or screens that lead nowhere. What a component does is written once; `flow`, `ids` and `detail` read part of a big prototype |
| `get_variables`, `set_variables` | Design variables and themes |
| `find_fonts`, `find_icons`, `find_empty_space`, `select_nodes` | Exact font and icon names, free room on the canvas, the selection |
| `save_document` | Save (leave it out with `--disable_save_tool`) |
| `send_prompt`, `get_prompt_status` | Hand a request to Plume's own built-in agent and wait for it |
| `generate_image`, `spawn_agents` | Offered when an image provider is connected / with `--enable_spawn_agents` |

```mermaid
flowchart LR
    A["Claude Code, Codex,<br/>Cursor, ..."] -- "MCP over stdio" --> B["plume --mcp"]
    B -- "local socket" --> C["Plume window<br/>(the open design)"]
    D["Built-in chat agent"] --> C
    C -- "document feed" --> E["Browser client<br/>(WebAssembly)"]
    E -- "changes, by layer id" --> C
```

On Linux and macOS the server talks to the window over a Unix socket in
`~/.plume/socket/`. On Windows a loopback port guarded by a random token stands
in.

## Working on the canvas by hand

Everything an agent can do, you can do with the mouse: frames, groups,
rectangles, ellipses, polygons, lines, pen paths, text, icons and sticky notes
on an endless canvas. Dragging a layer into a flex frame reorders it, snapping
shows guide lines, and repeated UI becomes a component with instances and
per-instance overrides. Several designs stay open as tabs, each with its own
chat, and unsaved work is kept as a draft, so closing Plume never loses it.

A new document opens on a small sample you can pull apart. The chat is on the
left, the tools float beside it, and the properties of whatever is selected
appear on the right.

| Tool | Key | | Action | Keys |
|---|---|---|---|---|
| Move | `V` | | Pan | `Space` + drag, middle button, or the wheel |
| Scale | `K` | | Zoom | `Ctrl` + wheel, `Ctrl` `=` / `-` |
| Frame | `F` or `A` | | Zoom to fit / to selection | `Shift` `1` / `Shift` `2` |
| Rectangle | `R` | | Add / remove flex layout | `Shift` `A` / `Alt` `Shift` `A` |
| Ellipse | `O` | | Group / frame selection / ungroup | `Ctrl` `G` / `Ctrl` `Alt` `G` / `Ctrl` `Backspace` |
| Pen | `P` | | Duplicate | `Ctrl` `D` |
| Text | `T` | | Select parent / enter selection | `Shift` `Enter` / `Enter` |
| Sticky note | `N` | | Bring to front / send to back | `]` / `[` |
| Hand | `H` | | All shortcuts | `Shift` `/` |

The Export menu in the top bar covers the selection, or the whole canvas when
nothing is selected. The same choices are in the right-click menu.

<p align="center">
  <img src="docs/media/plume-canvas-dark.webp" width="820" alt="A card selected on the canvas, with its context note, alignment, position and flex layout in the sidebar" />
</p>

## Playing the prototype

**Play** (`F5` or `Ctrl` `Enter`) runs the prototype from the selected screen, or
from where its flow starts. Playing never changes the document, and a screen an
agent is still working on updates while you play it.

To make a layer do something, select it, press **+** under **Interactions** in
the sidebar and click the screen it opens. Each interaction has:

| | Choices |
|---|---|
| When | Click, hover, a key, or a delay after the layer comes on screen |
| What | Go to a screen, go back, open or close an overlay (a dialog, a sheet, a drawer), show or hide a layer, open a link |
| How | Instant, dissolve, or a slide in any direction, and how long it takes |
| Note | What Play can't act out, for whoever builds it: "only when the card is valid" |

The arrows on the canvas show where links lead (View › Show prototype links).
Tick "A flow starts here" on a screen to name the flow and give it a play mark.
Interactions in a component work in each of its instances, on that instance's
own layers, and screens that are duplicated together link to each other.

Without any interactions Play is a slide show: `→` and `←` go through the
top-level frames in reading order. `Backspace` goes back, `R` starts again, `Z`
switches between fitted and actual size, `F` fills the screen and `Esc` stops. A
click on nothing lights up what can be clicked.

Agents wire what they draw, so "a three-step checkout with a confirm dialog" is
ready to play. The interactions run in Plume only: the HTML export is still
static markup, and `view_nodes` gives them to agents as `data-interactions`.

## Reaching Plume from a browser

Turn on **Settings › Web** and the open Plume serves two pages from port 7586:

- **Live canvas** (`/app/`): Plume itself, compiled to WebAssembly, running as a
  client of the desktop app. It draws and edits its own copy of the document, so
  panning, zooming and dragging never wait for the network. What it changes
  travels to the desktop as a short list of edits keyed by layer id, and the
  desktop's copy, which is the one that counts, comes back on a feed. Tabs, the
  chat, open and save work from the browser too. API keys are never sent to it.
- **Whole window** (`/`): a mirror of the desktop window as pictures, with the
  pointer and keyboard sent back.

By default only this computer can connect. Clearing "Only on this computer"
opens the port to your network. The link carries a key and the port answers
nothing without it, so treat the link like a password.

## The document format

A design is one JSON file (`.plm`) that round-trips with every property intact:

```json
{
  "version": "2.22",
  "themes": { "Mode": ["Light", "Dark"] },
  "variables": {
    "--accent": { "type": "color", "value": [{ "value": "#1F6F54" }, { "value": "#5FC79E", "theme": { "Mode": "Dark" } }] }
  },
  "children": [
    {
      "type": "frame", "name": "Primary button",
      "layout": "horizontal", "gap": 8, "padding": [14, 22], "alignItems": "center",
      "fill": "$--accent", "cornerRadius": 14,
      "context": "Opens the subscription builder.",
      "children": [
        { "type": "text", "content": "Start a subscription", "fill": "#FFFFFF", "fontFamily": "Inter", "fontSize": 15, "fontWeight": "600" },
        { "type": "icon", "icon": "arrow-right", "library": "lucide", "width": 16, "height": 16, "fill": "#FFFFFF" }
      ]
    }
  ]
}
```

The full description, the one agents read before they draw, is in
[`src/guide.rs`](src/guide.rs). [`presentation/design/fernhill.plm`](presentation/design/fernhill.plm)
is a complete two-screen example with variables and a dark theme.

Plume names new files `.plm`. It also opens `.pen` files, which hold the same
JSON, and saves them back under their own name.

## How the code is organised

One crate, one binary. The interface is [egui](https://github.com/emilk/egui)
(through eframe), which is what lets the same program run natively and in a
browser.

| Area | Files |
|---|---|
| Document and rendering | `doc.rs` (the JSON document), `model.rs` (typed render tree: variables resolved, instances expanded), `layout.rs` (flex layout), `render.rs` (painting), `geom.rs` |
| Editor | `app.rs` (state, canvas, frame loop), `actions.rs`, `shortcuts.rs`, `snap.rs`, `panels.rs`, `sidebar.rs`, `varpanel.rs`, `tabs.rs`, `files.rs`, `theme.rs` |
| Prototype | `flow.rs` (interactions, their checks, the map of flows), `play.rs` (Play), `links.rs` (the arrows on the canvas and picking a target), `sidebar/interactions.rs` |
| Fonts and icons | `fonts.rs`, `fontui.rs`, `icons.rs` |
| Export | `export.rs` (HTML with CSS or Tailwind, SVG) |
| AI | `ai.rs` (providers and agents), `claude_models.rs` (which Claude models the picker offers), `chat.rs`, `prompt_ui.rs`, `tools.rs` (the tool set shared by chat and MCP), `inspect.rs`, `guide.rs`, `skills.rs`, `agentfx.rs` (what agents do, shown on the canvas) |
| MCP | `mcp.rs` |
| Browser | `mirror.rs` (window mirror and HTTP server), `backend.rs` and `client.rs` (the two ends of the WebAssembly client), `wire.rs`, `sync.rs` (edits as id-keyed diffs) |

Every source file opens with a comment that says what it is for and how it works.

## Status and known gaps

Plume is at version 0.1.1 and young. What is missing, so you don't have to find
out the hard way:

- Blur and background-blur effects are kept in the file but not drawn or exported.
- WebP and PDF export are not implemented.
- No comments, no Figma import, no cloud accounts or sharing.
- Bevel joins and square caps are saved and exported to SVG, but the canvas does
  not draw them differently yet.
- There are no pre-built releases; you build it yourself.

## Where the behaviour comes from

Plume is an independent re-implementation of the behaviour of an existing
Electron design app, and it can open and save that app's `.pen` documents.

No code was copied; the wording of Plume's prompts, guides and sample content is
its own. Plume is not affiliated with or endorsed by the original's vendor.

## Contributing

```bash
cargo test                      # the unit tests
cargo run -- design.plm         # a debug build with your change
cargo run -- design.plm --screenshot shot.png --select "Layer name"
```

The last command is the quickest way to see a change to the interface: it
writes a picture of the window and exits, without touching your open session.

## Credits

- [egui and eframe](https://github.com/emilk/egui) for the interface.
- [Lucide](https://lucide.dev) icons, bundled under the ISC licence
  ([`assets/lucide-LICENSE.txt`](assets/lucide-LICENSE.txt)). Feather, Phosphor
  and Material Symbols are downloaded on first use.
- [Google Fonts](https://fonts.google.com) for the font catalogue.
- The presentation was made with [HyperFrames](https://hyperframes.heygen.com).
  Its music is "Abstract Wall" by Infraction ([inaudio.org](https://inaudio.org/track/abstract-wall-experimental/)).
