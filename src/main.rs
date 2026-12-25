//! Plume: a design canvas whose layers export to HTML + CSS.

// Release builds on Windows are GUI apps: no console window opens next to the canvas.
// Piped stdin/stdout (the `--mcp` server) still work under this subsystem.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod snap;
mod agentfx;
mod held_keys;
mod tabs;
mod ai;
mod app;
mod chat;
mod claude_models;
mod client;
mod doc;
mod export;
mod files;
mod flow;
mod fonts;
mod icons;
mod imports;
mod inspect;
mod fontui;
mod geom;
mod guide;
mod layout;
mod links;
mod mcp;
#[cfg(not(target_arch = "wasm32"))]
mod backend;
#[cfg(not(target_arch = "wasm32"))]
mod mirror;
#[cfg(not(target_arch = "wasm32"))]
mod registry;
mod model;
mod panels;
mod play;
mod prompt_ui;
mod render;
mod sample;
mod sidebar;
mod shortcuts;
mod skills;
mod theme;
mod varpanel;
mod vars;
mod tools;
mod sync;
mod wire;

/// In a browser (see `client`): the page has one canvas, and Plume runs in it as a client of
/// the desktop app the page came from.
#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast;
    let canvas = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("plume"))
        .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
        .expect("the page has a canvas with the id plume");
    wasm_bindgen_futures::spawn_local(async move {
        let started = eframe::WebRunner::new().start(canvas, eframe::WebOptions::default(), Box::new(|cc| Ok(Box::new(app::App::new_client(cc))))).await;
        if let Err(e) = started {
            web_sys::console::error_1(&e);
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result<()> {
    use eframe::egui;
    use std::path::PathBuf;

    let mut file: Option<PathBuf> = None;
    let mut screenshot: Option<PathBuf> = None;
    let mut select: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--screenshot" => match args.next() {
                Some(p) => screenshot = Some(PathBuf::from(p)),
                None => {
                    eprintln!("--screenshot needs a file name, e.g. --screenshot shot.png");
                    std::process::exit(2);
                }
            },
            "--select" => select = args.next(),
            "--mcp" => {
                // MCP server on stdin/stdout for Claude Code and other agents; no window.
                let rest: Vec<String> = args.by_ref().collect();
                mcp::run_stdio_server(&rest);
                return Ok(());
            }
            "--library" => {
                // Builds a component library from a registry; no window.
                let rest: Vec<String> = args.by_ref().collect();
                std::process::exit(registry::cli(&rest));
            }
            "-h" | "--help" => {
                println!("plume [design.plm] [--screenshot out.png] [--select <layer name>[,<layer name>...]]\nplume --mcp [--app NAME] [--agent NAME] [--disable_save_tool] [--enable_spawn_agents]\n               serve Plume's design tools over MCP (stdio) to Claude Code and other agents\n{}", registry::USAGE);
                return Ok(());
            }
            other => file = Some(PathBuf::from(other)),
        }
    }

    #[cfg(target_os = "linux")]
    if screenshot.is_some() && std::env::var_os("DISPLAY").is_some() {
        // A Wayland compositor only lets a window draw its next frame once that window is on
        // screen, so an unfocused window can stall after its first frame. X11 (XWayland) keeps
        // drawing, which the 120-frame screenshot needs.
        std::env::remove_var("WAYLAND_DISPLAY");
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Plume")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([720.0, 480.0]);
    if screenshot.is_some() {
        // Open without taking focus away from whatever the person is doing.
        viewport = viewport.with_active(false);
        #[cfg(target_os = "windows")]
        {
            viewport = viewport.with_window_level(egui::WindowLevel::AlwaysOnBottom);
        }
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions { viewport, ..Default::default() };
    #[cfg(target_os = "macos")]
    if screenshot.is_some() {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        options.event_loop_builder = Some(Box::new(|b| {
            b.with_activate_ignoring_other_apps(false);
        }));
    }
    eframe::run_native("Plume", options, Box::new(move |cc| {
        let mut app = app::App::new(cc, file, screenshot);
        app.select_at_start = select;
        Ok(Box::new(app))
    }))
}
