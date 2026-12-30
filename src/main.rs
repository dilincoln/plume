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
    #[cfg(target_os = "windows")]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_options.wgpu_setup {
        // wgpu would pick Vulkan first, and some Intel drivers (igvk64.dll) crash the whole process
        // when it does. Direct3D 12 is part of Windows; OpenGL is the fallback. Leaving Vulkan out
        // keeps its driver from being loaded at all. WGPU_BACKEND still overrides this.
        use eframe::wgpu::Backends;
        setup.instance_descriptor.backends = Backends::from_env().unwrap_or(Backends::DX12 | Backends::GL);
    }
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
