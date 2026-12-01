# Plume presentation

A 92-second film about Plume, written as a [HyperFrames](https://hyperframes.heygen.com)
composition: one HTML file whose animation is a GSAP timeline, rendered to MP4
frame by frame.

| | |
|---|---|
| `index.html` | The whole film: ten scenes and one timeline |
| `assets/shots/` | Screenshots of Plume, taken with `plume --screenshot`, and pictures its MCP server returned |
| `assets/fonts/` | Bricolage Grotesque, Inter, JetBrains Mono and Fraunces (all under the SIL Open Font License) |
| `design/fernhill.plm` | The design shown in the film: a made-up tea shop, drawn for it |
| `design/journal-placeholders.plm` | Two more screens of it, with tagged placeholders where pictures go |
| `design/journal-pictures.plm` | The same two screens with the pictures in `design/images/` dropped in |
| `design/fernhill-landing.export.html` | Plume's unedited HTML + CSS export of the landing page (the main README points at it) |

## Render it

You need Node.js 22 or newer, FFmpeg and, once, the music:

```bash
npm run music    # fetches the track with yt-dlp into assets/music/
npm run check    # lint, layout, contrast and timing checks
npm run render   # writes renders/plume.mp4
npm run dev      # or: preview and edit it in the browser
```

The music is "Abstract Wall" by Infraction
([inaudio.org](https://inaudio.org/track/abstract-wall-experimental/)), which
the artist offers free to use in videos with credit. The file is not kept in
this repository; `npm run music` downloads it from the artist's own upload.

## How it is timed

The track runs at 135 BPM, so a bar lasts 1.7775 s and the first one starts at
1.795 s. `index.html` places everything with `B(k)`, the start of bar `k`:

| Bars | Seconds | Music | Scene |
|---|---|---|---|
| 0-8 | 0-16.0 | quiet intro | The wait: you ask for a prototype, changes take days, the result still isn't what you pictured |
| 8-12 | 16.0-23.1 | first drop | Title: "See it before you build it." |
| 12-16 | 23.1-30.2 | | Anyone can prototype: a prompt, then agents building on the canvas |
| 16-20 | 30.2-37.3 | | Every change is one prompt away |
| 20-24 | 37.3-44.5 | | Detail: variables, themes, layout, context notes |
| 24-32 | 44.5-58.7 | breakdown | The missing piece: AI does great work, but without predictability |
| 32-40 | 58.7-72.9 | second drop | Hand-off: the coding agent asks three questions over MCP and Plume answers |
| 40-44 | 72.9-80.0 | | Pictures: tagged placeholders, then the pictures dropped into them |
| 44-46 | 80.0-83.6 | | Three lines |
| 46-end | 83.6-92.0 | outro | "Exactly as I expected." and where to get it |

The three answers in the hand-off scene are what `plume --mcp` returns for
`design/fernhill.plm` (`get_app_state`, `get_variables`, `get_nodes` and
`view_nodes`), drawn instead of printed: the pictures of the screens and of the
button are the server's own, the values are copied from its JSON. If the
design or the tools' output changes, update them.

The pictures in `design/images/` are flat illustrations drawn for the film.
No image model made them: they stand for the pictures a person brings.

## Retaking the screenshots

Every picture of Plume in the film is real. To retake one after the interface
changes, point Plume at a scratch config folder so it leaves your own settings
and session alone:

```bash
XDG_CONFIG_HOME=/tmp/plume-shots-config WINIT_X11_SCALE_FACTOR=1.5 \
  plume design/fernhill.plm --screenshot shot.png --select "Tea card"
```

A fresh config folder follows the system theme; put `{"theme": "dark", "onboarded": true}`
in `plume/ai.json` inside it to choose one. Convert the result to lossless WebP
and replace the file in `assets/shots/`.
