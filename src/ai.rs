//! Designing with AI: the chat that builds interfaces on the canvas, the models it can use and the
//! way each is reached, and image generation.
//!
//! The model, its effort and the image model are picked in the chat itself, while Settings only
//! holds providers and keys.
//!
//! - Claude models: Claude Code on this computer (the engine behind the Agent SDK, with the
//!   person's own sign-in) or the Anthropic Messages API with their key.
//! - GPT models: the OpenAI Responses API with the person's key.
//! - Images: Nano Banana through the Gemini API with a Google key, or OpenAI Image with the OpenAI key.
//!
//! Agents run on background threads. Whenever they need the document they send a [`ToolCall`] to
//! the interface thread, which runs it (`App::run_tool`) and answers on the call's own channel.

use crate::tools;
use eframe::egui;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

/// Width of the chat sidebar.
pub const SIDEBAR_WIDTH: f32 = 378.0;
/// Most model turns one request may take.
#[cfg(not(target_arch = "wasm32"))]
const MAX_TURNS: usize = 500;
/// Most parallel agents.
pub const MAX_PARALLEL: u8 = 6;
/// Most variants "Keep exploring" makes (its buttons go to 6).
pub const MAX_VARIANTS: u8 = 6;

pub struct ModelInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
}

const fn m(id: &'static str, name: &'static str, note: &'static str) -> ModelInfo {
    ModelInfo { id, name, note }
}

/// GPT models, in the order the picker lists them.
pub const GPT_MODELS: &[ModelInfo] = &[
    m("gpt-6.1-sol", "GPT 6.1 Sol", ""),
    m("gpt-6.1-terra", "GPT 6.1 Terra", ""),
    m("gpt-6-astra", "GPT 6 Astra", ""),
    m("gpt-6-sol", "GPT 6 Sol", ""),
    m("gpt-6-luna", "GPT 6 Luna", ""),
    m("gpt-5.6-sol", "GPT 5.6 Sol", ""),
    m("gpt-5.6-terra", "GPT 5.6 Terra", ""),
    m("gpt-5.6-luna", "GPT 5.6 Luna", ""),
    m("gpt-5.5", "GPT 5.5", ""),
    m("gpt-5.3-codex-spark", "GPT 5.3 Codex Spark", ""),
];

/// Default models for Claude and GPT.
pub const DEFAULT_CLAUDE: &str = "claude-opus-5-6";
pub const DEFAULT_GPT: &str = "gpt-5.6-terra";

/// Effort levels per provider and their defaults.
pub const CLAUDE_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
pub const GPT_EFFORTS: [&str; 5] = ["minimal", "low", "medium", "high", "xhigh"];
pub const DEFAULT_CLAUDE_EFFORT: &str = "high";
pub const DEFAULT_GPT_EFFORT: &str = "medium";

pub fn effort_label(e: &str) -> &'static str {
    match e {
        "minimal" => "Minimal",
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Very high",
        "max" => "Max",
        _ => "Default",
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
    Anthropic,
    OpenAi,
    Google,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::Anthropic => "Anthropic",
            Provider::OpenAi => "OpenAI",
            Provider::Google => "Google",
        }
    }
}

/// Which provider serves a chat model: "gpt-" models go to OpenAI, everything else to Anthropic.
pub fn provider_of(model: &str) -> Provider {
    if model.starts_with("gpt-") {
        Provider::OpenAi
    } else {
        Provider::Anthropic
    }
}

pub fn model_name(id: &str) -> String {
    GPT_MODELS.iter().find(|m| m.id == id).map(|m| m.name.to_string()).unwrap_or_else(|| crate::claude_models::name_of(id))
}

pub struct ImageModel {
    pub id: &'static str,
    pub name: &'static str,
    pub provider: Provider,
    /// The provider's model id Plume asks for first. When the provider doesn't know it, Plume
    /// picks the closest image model the key can use (see `resolve_image_model`).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub api_model: &'static str,
    /// Words that pick the closest model when `api_model` isn't available.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub hint: &'static str,
}

/// Image models, with Plume's ids and names; default `nano_banana_lite`. Each is reached with the
/// person's own provider key, through the provider model id below (estimated).
pub const IMAGE_MODELS: &[ImageModel] = &[
    ImageModel { id: "nano_banana_lite", name: "Nano Banana Lite", provider: Provider::Google, api_model: "gemini-2.5-flash-image", hint: "flash" },
    ImageModel { id: "nano_banana", name: "Nano Banana 2.1", provider: Provider::Google, api_model: "gemini-3-pro-image-preview", hint: "pro" },
    ImageModel { id: "openai_gpt_image_2", name: "OpenAI Image 2", provider: Provider::OpenAi, api_model: "gpt-image-2", hint: "gpt-image-2" },
    ImageModel { id: "openai_gpt_image_flare", name: "OpenAI Image 2.5 Flare", provider: Provider::OpenAi, api_model: "gpt-image-2.5-flare", hint: "flare" },
    ImageModel { id: "openai_gpt_image_sunburst", name: "OpenAI Image 2.5 Sunburst", provider: Provider::OpenAi, api_model: "gpt-image-2.5-sunburst", hint: "sunburst" },
];
pub const DEFAULT_IMAGE_MODEL: &str = "nano_banana_lite";

pub fn image_model(id: &str) -> &'static ImageModel {
    IMAGE_MODELS.iter().find(|m| m.id == id).unwrap_or(&IMAGE_MODELS[0])
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ClaudeVia {
    /// The Claude Code agent installed on this computer, signed in with the person's own account.
    ClaudeCode,
    /// The Anthropic Messages API with the person's API key.
    ApiKey,
}

/// How several agents share a request: split it into parts (the default), or each take on the
/// same task side by side.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ParallelMode {
    Split,
    SideBySide,
}

/// What "Keep exploring" varies: the layout (the default) or the style.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IterateMode {
    Layout,
    Style,
}

/// The interface theme: fixed, or following the system's light/dark setting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

/// Whether the system asks for dark mode, read once from the desktop's own setting when the
/// window toolkit doesn't report it (GNOME/GTK `color-scheme`, macOS `AppleInterfaceStyle`,
/// Windows `AppsUseLightTheme`).
pub fn system_dark() -> Option<bool> {
    let run = |cmd: &str, args: &[&str]| no_window(&mut Command::new(cmd)).args(args).stderr(Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase());
    if cfg!(target_os = "macos") {
        return Some(run("defaults", &["read", "-g", "AppleInterfaceStyle"]).map(|t| t.contains("dark")).unwrap_or(false));
    }
    if cfg!(windows) {
        let t = run("reg", &["query", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "/v", "AppsUseLightTheme"])?;
        return Some(t.contains("0x0"));
    }
    if let Some(t) = run("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]) {
        if t.contains("dark") {
            return Some(true);
        }
        if t.contains("light") {
            return Some(false);
        }
    }
    run("gsettings", &["get", "org.gnome.desktop.interface", "gtk-theme"]).map(|t| t.contains("dark"))
}

/// The first-run setup: theme, providers, MCP.
pub struct Onboarding {
    pub step: u8,
    pub draft: AiSettings,
    /// What the last MCP install said, per app.
    pub results: Vec<(String, Result<String, String>)>,
}

#[derive(Clone)]
pub struct AiSettings {
    // Providers (the Settings window).
    pub claude_via: ClaudeVia,
    pub anthropic_key: String,
    pub openai_key: String,
    pub google_key: String,
    /// Where each provider's API is reached, when not its own address (a proxy, a gateway, a
    /// compatible server). Empty means the default; written the way each official SDK takes
    /// its base URL (see `DEFAULT_ANTHROPIC_URL` and the others).
    pub anthropic_url: String,
    pub openai_url: String,
    pub google_url: String,
    // Choices made in the chat.
    pub model: String,
    pub claude_effort: String,
    pub gpt_effort: String,
    pub image_model: String,
    pub parallel: u8,
    pub parallel_mode: ParallelMode,
    pub iterate_mode: IterateMode,
    pub variants: u8,
    /// The interface theme, set in Settings or the first-run setup.
    pub theme: ThemeMode,
    /// The first-run setup was finished or skipped.
    pub onboarded: bool,
    /// The person brings their own pictures: agents leave tagged placeholders such as
    /// `<background_image>` and never generate, even with an image provider connected.
    pub placeholders_only: bool,
    /// The web mirror (Settings › Web): on or off, whether only this computer may open it, the
    /// port it asks for, and the key its link carries (made the first time it is turned on).
    pub mirror: bool,
    pub mirror_local_only: bool,
    pub mirror_port: u16,
    pub mirror_key: String,
    /// In a browser client (None in the desktop app): what the desktop app has to design
    /// with. "Is there a key" and "is Claude Code installed" are then answered for the
    /// desktop, where the agents run.
    pub desk: Option<DeskHas>,
}

impl Default for AiSettings {
    fn default() -> Self {
        AiSettings {
            claude_via: if find_claude().is_some() { ClaudeVia::ClaudeCode } else { ClaudeVia::ApiKey },
            anthropic_key: String::new(),
            openai_key: String::new(),
            google_key: String::new(),
            anthropic_url: String::new(),
            openai_url: String::new(),
            google_url: String::new(),
            model: DEFAULT_CLAUDE.into(),
            claude_effort: DEFAULT_CLAUDE_EFFORT.into(),
            gpt_effort: DEFAULT_GPT_EFFORT.into(),
            image_model: DEFAULT_IMAGE_MODEL.into(),
            parallel: 1,
            parallel_mode: ParallelMode::Split,
            iterate_mode: IterateMode::Layout,
            variants: 1,
            theme: ThemeMode::System,
            onboarded: false,
            placeholders_only: false,
            mirror: false,
            mirror_local_only: true,
            mirror_port: crate::wire::DEFAULT_PORT,
            mirror_key: String::new(),
            desk: None,
        }
    }
}

fn settings_path() -> Option<PathBuf> {
    crate::files::config_dir().map(|d| d.join("ai.json"))
}

fn env_key(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
}

/// Each provider's own address, as its SDK's base URL: Anthropic's without the version (requests
/// add `/v1/messages`), OpenAI's with it (requests add `/responses`), Google's without it
/// (requests add `/v1beta/models/…`).
pub const DEFAULT_ANTHROPIC_URL: &str = "https://api.anthropic.com";
pub const DEFAULT_OPENAI_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_GOOGLE_URL: &str = "https://generativelanguage.googleapis.com";

/// `path` under the custom base URL, or under `default` when none is set.
#[cfg(not(target_arch = "wasm32"))]
fn endpoint(custom: &str, default: &str, path: &str) -> String {
    let base = Some(custom.trim()).filter(|u| !u.is_empty()).unwrap_or(default);
    format!("{}{path}", base.trim_end_matches('/'))
}

fn own_or_env(own: &str, vars: &[&str]) -> Option<String> {
    Some(own.trim().to_string()).filter(|k| !k.is_empty()).or_else(|| vars.iter().find_map(|v| env_key(v)))
}

/// What the desktop app has to design with, as a browser client is told: the keys stay there,
/// and the client only learns which of them exist.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct DeskHas {
    /// Where Claude Code is on the desktop, when it is installed there.
    pub claude: Option<String>,
    pub anthropic: bool,
    pub openai: bool,
    pub google: bool,
}

impl DeskHas {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn json(&self) -> Value {
        json!({"claude": self.claude, "anthropic": self.anthropic, "openai": self.openai, "google": self.google})
    }

    pub fn from_json(v: &Value) -> DeskHas {
        let flag = |k: &str| v.get(k).and_then(|b| b.as_bool()).unwrap_or(false);
        DeskHas { claude: v.get("claude").and_then(|c| c.as_str()).map(String::from), anthropic: flag("anthropic"), openai: flag("openai"), google: flag("google") }
    }
}

/// Stands for a key the desktop app keeps, in a browser client (which never sees the key).
const KEPT_ON_DESKTOP: &str = "kept by the desktop app";

impl AiSettings {
    pub fn load() -> Self {
        let mut s = AiSettings::default();
        let Some(v) = settings_path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
            return s;
        };
        let get = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from).filter(|x| !x.is_empty());
        s.apply_choices(&v);
        // Settings saved before the setup existed get the setup once too.
        s.onboarded = v.get("onboarded").and_then(|b| b.as_bool()).unwrap_or(false);
        s.mirror = v.get("mirror").and_then(|b| b.as_bool()).unwrap_or(false);
        // Anything but an explicit `false` keeps the mirror to this computer.
        s.mirror_local_only = v.get("mirror_local_only").and_then(|b| b.as_bool()).unwrap_or(true);
        s.mirror_port = v.get("mirror_port").and_then(|p| p.as_u64()).and_then(|p| u16::try_from(p).ok()).filter(|p| *p >= 1024).unwrap_or(crate::wire::DEFAULT_PORT);
        s.mirror_key = get("mirror_key").unwrap_or_default();
        s
    }

    /// Take the choices `v` names (the settings file, or what a browser client changed): the
    /// way to Claude, the keys, the chat's choices and the theme. What it doesn't name stays.
    /// Not the first-run flag nor the web mirror's settings, which only the file sets.
    pub fn apply_choices(&mut self, v: &Value) {
        let get = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from).filter(|x| !x.is_empty());
        // "backend" is the name an earlier Plume used.
        match get("claude_via").or_else(|| get("backend")).as_deref() {
            Some("claude_code") => self.claude_via = ClaudeVia::ClaudeCode,
            Some("api_key") | Some("anthropic_api") => self.claude_via = ClaudeVia::ApiKey,
            _ => {}
        }
        for (name, key) in [("anthropic_key", &mut self.anthropic_key), ("openai_key", &mut self.openai_key), ("google_key", &mut self.google_key)] {
            if let Some(k) = v.get(name).and_then(|k| k.as_str()) {
                *key = k.trim().to_string();
            }
        }
        // Unlike the keys, a URL is told to a browser client, and an empty one (back to the
        // default) is a choice too.
        for (name, url) in [("anthropic_url", &mut self.anthropic_url), ("openai_url", &mut self.openai_url), ("google_url", &mut self.google_url)] {
            if let Some(u) = v.get(name).and_then(|u| u.as_str()) {
                *url = u.trim().to_string();
            }
        }
        if let Some(m) = get("model") {
            self.model = m;
        }
        if let Some(e) = get("claude_effort").filter(|e| CLAUDE_EFFORTS.contains(&e.as_str())) {
            self.claude_effort = e;
        }
        if let Some(e) = get("gpt_effort").filter(|e| GPT_EFFORTS.contains(&e.as_str())) {
            self.gpt_effort = e;
        }
        if let Some(m) = get("image_model").filter(|m| IMAGE_MODELS.iter().any(|i| i.id == m)) {
            self.image_model = m;
        }
        let n = |k: &str, max: u8| v.get(k).and_then(|x| x.as_u64()).map(|x| (x.min(255) as u8).clamp(1, max));
        if let Some(p) = n("parallel", MAX_PARALLEL) {
            self.parallel = p;
        }
        if let Some(x) = n("variants", MAX_VARIANTS) {
            self.variants = x;
        }
        match get("parallel_mode").as_deref() {
            Some("side-by-side") => self.parallel_mode = ParallelMode::SideBySide,
            Some(_) => self.parallel_mode = ParallelMode::Split,
            None => {}
        }
        match get("iterate_mode").as_deref() {
            Some("style") => self.iterate_mode = IterateMode::Style,
            Some(_) => self.iterate_mode = IterateMode::Layout,
            None => {}
        }
        match get("theme").as_deref() {
            Some("dark") => self.theme = ThemeMode::Dark,
            Some("light") => self.theme = ThemeMode::Light,
            Some(_) => self.theme = ThemeMode::System,
            None => {}
        }
        if let Some(i) = get("images") {
            self.placeholders_only = i == "placeholders";
        }
    }

    /// The choices a browser client is told (and tells back when it changes one): everything
    /// `apply_choices` reads but the keys, which never leave this computer.
    pub fn choices(&self) -> Value {
        json!({
            "claude_via": match self.claude_via { ClaudeVia::ClaudeCode => "claude_code", ClaudeVia::ApiKey => "api_key" },
            "anthropic_url": self.anthropic_url.trim(),
            "openai_url": self.openai_url.trim(),
            "google_url": self.google_url.trim(),
            "model": self.model,
            "claude_effort": self.claude_effort,
            "gpt_effort": self.gpt_effort,
            "image_model": self.image_model,
            "parallel": self.parallel,
            "parallel_mode": match self.parallel_mode { ParallelMode::Split => "split", ParallelMode::SideBySide => "side-by-side" },
            "iterate_mode": match self.iterate_mode { IterateMode::Layout => "layout", IterateMode::Style => "style" },
            "variants": self.variants,
            "theme": match self.theme { ThemeMode::Dark => "dark", ThemeMode::Light => "light", ThemeMode::System => "system" },
            "images": if self.placeholders_only { "placeholders" } else { "generate" },
        })
    }

    /// Which keys this computer has to design with (see `DeskHas`; where Claude Code is, the
    /// caller fills in).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn has_keys(&self) -> DeskHas {
        DeskHas {
            claude: None,
            anthropic: self.anthropic_key().is_some(),
            openai: self.openai_key().is_some(),
            google: self.google_key().is_some(),
        }
    }

    /// Saved in the person's own config folder, readable only by them.
    pub fn save(&self) -> Result<(), String> {
        // A browser client keeps no settings of its own: what changes there is sent to the
        // desktop app (`client`), which saves it. (And a test never writes the person's.)
        if self.desk.is_some() || cfg!(target_arch = "wasm32") || cfg!(test) {
            return Ok(());
        }
        let p = settings_path().ok_or("no config folder")?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        let mut v = self.choices();
        for (k, x) in [
            ("anthropic_key", json!(self.anthropic_key.trim())),
            ("openai_key", json!(self.openai_key.trim())),
            ("google_key", json!(self.google_key.trim())),
            ("onboarded", json!(self.onboarded)),
            ("mirror", json!(self.mirror)),
            ("mirror_local_only", json!(self.mirror_local_only)),
            ("mirror_port", json!(self.mirror_port)),
            ("mirror_key", json!(self.mirror_key)),
        ] {
            v[k] = x;
        }
        write_private(&p, &serde_json::to_string_pretty(&v).unwrap_or_default())
    }

    pub fn anthropic_key(&self) -> Option<String> {
        own_or_env(&self.anthropic_key, &["ANTHROPIC_API_KEY"]).or_else(|| self.kept(|d| d.anthropic))
    }
    pub fn openai_key(&self) -> Option<String> {
        own_or_env(&self.openai_key, &["OPENAI_API_KEY"]).or_else(|| self.kept(|d| d.openai))
    }
    pub fn google_key(&self) -> Option<String> {
        own_or_env(&self.google_key, &["GEMINI_API_KEY", "GOOGLE_API_KEY"]).or_else(|| self.kept(|d| d.google))
    }

    /// The address of `path` on each provider's API (the custom URL, or the provider's own).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn anthropic_endpoint(&self, path: &str) -> String {
        endpoint(&self.anthropic_url, DEFAULT_ANTHROPIC_URL, path)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn openai_endpoint(&self, path: &str) -> String {
        endpoint(&self.openai_url, DEFAULT_OPENAI_URL, path)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn google_endpoint(&self, path: &str) -> String {
        endpoint(&self.google_url, DEFAULT_GOOGLE_URL, path)
    }

    /// In a browser client: a stand-in for a key the desktop app says it has.
    fn kept(&self, which: impl Fn(&DeskHas) -> bool) -> Option<String> {
        self.desk.as_ref().filter(|d| which(d)).map(|_| KEPT_ON_DESKTOP.to_string())
    }

    /// Where Claude Code is on the computer that runs the agents: this one, or in a browser
    /// client the desktop's.
    pub fn claude(&self) -> Option<PathBuf> {
        match &self.desk {
            Some(d) => d.claude.as_ref().map(PathBuf::from),
            None => find_claude(),
        }
    }

    pub fn key_for(&self, p: Provider) -> Option<String> {
        match p {
            Provider::Anthropic => self.anthropic_key(),
            Provider::OpenAi => self.openai_key(),
            Provider::Google => self.google_key(),
        }
    }

    /// Whether this provider's chat models can run now.
    pub fn provider_ready(&self, p: Provider) -> bool {
        match p {
            Provider::Anthropic => match self.claude_via {
                ClaudeVia::ClaudeCode => self.claude().is_some(),
                ClaudeVia::ApiKey => self.anthropic_key().is_some(),
            },
            Provider::OpenAi => self.openai_key().is_some(),
            Provider::Google => self.google_key().is_some(),
        }
    }

    /// Why the chosen model can't run yet, if it can't.
    pub fn not_ready(&self) -> Option<String> {
        match provider_of(&self.model) {
            Provider::Anthropic => match self.claude_via {
                ClaudeVia::ClaudeCode if self.claude().is_none() => {
                    Some("Claude Code isn't installed on this computer. Install it, or add an Anthropic API key in Settings.".into())
                }
                ClaudeVia::ApiKey if self.anthropic_key().is_none() => Some("Add your Anthropic API key in Settings to design with Claude.".into()),
                _ => None,
            },
            _ if self.openai_key().is_none() => Some("Add your OpenAI API key in Settings to design with GPT models.".into()),
            _ => None,
        }
    }

    /// The effort for the chosen model's provider.
    pub fn effort(&self) -> &str {
        match provider_of(&self.model) {
            Provider::OpenAi => &self.gpt_effort,
            _ => &self.claude_effort,
        }
    }

    /// Why pictures can't be made, if they can't.
    /// Whether agents get the image tool: a provider is connected and the person didn't pick
    /// placeholders only.
    pub fn images_on(&self) -> bool {
        !self.placeholders_only && self.image_not_ready().is_none()
    }

    /// Why agents leave placeholders instead of pictures, or None when they generate them.
    pub fn images_off_reason(&self) -> Option<crate::guide::NoImages> {
        if self.placeholders_only {
            Some(crate::guide::NoImages::Chosen)
        } else if self.image_not_ready().is_some() {
            Some(crate::guide::NoImages::NoProvider)
        } else {
            None
        }
    }

    pub fn image_not_ready(&self) -> Option<String> {
        let m = image_model(&self.image_model);
        if self.key_for(m.provider).is_some() {
            return None;
        }
        Some(match m.provider {
            Provider::Google => format!("{} needs a Google (Gemini) API key in Settings", m.name),
            _ => format!("{} needs an OpenAI API key in Settings", m.name),
        })
    }

    /// The "via" words for the chosen model.
    pub fn route(&self) -> &'static str {
        match (provider_of(&self.model), self.claude_via) {
            (Provider::Anthropic, ClaudeVia::ClaudeCode) => "Claude Code",
            (Provider::Anthropic, ClaudeVia::ApiKey) => "Anthropic API",
            _ => "OpenAI API",
        }
    }
}

/// Write a file only its owner can read (keys live in it).
pub fn write_private(p: &std::path::Path, text: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(p).map_err(|e| e.to_string())?;
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        f.write_all(text.as_bytes()).map_err(|e| e.to_string())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(p, text).map_err(|e| e.to_string())
    }
}

/// The Claude Code command, from PATH or its usual install places.
/// Keep a console program from flashing its own window when started from the GUI on Windows.
pub fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn find_claude() -> Option<PathBuf> {
    let exe = if cfg!(windows) { "claude.exe" } else { "claude" };
    if let Some(paths) = std::env::var_os("PATH") {
        for d in std::env::split_paths(&paths) {
            let p = d.join(exe);
            if p.is_file() {
                return Some(p);
            }
            if cfg!(windows) {
                let c = d.join("claude.cmd");
                if c.is_file() {
                    return Some(c);
                }
            }
        }
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)?;
    [home.join(".claude/local").join(exe), home.join(".local/bin").join(exe), home.join(".npm-global/bin").join(exe)].into_iter().find(|p| p.is_file())
}

// ------------------------------------------------------------------ messages between threads

pub struct ToolCall {
    pub name: String,
    pub input: Value,
    pub reply: Sender<Result<Value, String>>,
    /// The agent that sent it, when it introduced itself (`plume --mcp --agent NAME`).
    pub agent: Option<String>,
    /// The streamed tool use this call finishes (API agents), so its live preview is replaced.
    pub preview: Option<String>,
    /// The tab whose agent sent it (`plume --mcp --route <tab id>`, given to the Claude Code
    /// runs a tab starts); None for outside agents, which work on the open tab.
    pub route: Option<u64>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ToolState {
    Running,
    Ok,
    Failed,
}

/// A tool call whose input is still streaming in: what the canvas shows of it so far.
#[derive(Default)]
pub struct LiveTool {
    pub owner: Option<String>,
    pub id: String,
    pub name: String,
    /// The input JSON received so far.
    pub json: String,
    pub dirty: bool,
    /// The real call arrived; the preview is gone and further input is ignored.
    pub taken: bool,
    /// Top-level preview nodes now in the document.
    pub inserted: Vec<String>,
    /// Where top-level preview nodes that came without a place were put, by their index in the
    /// call's `nodes`, kept for the real insert. Not every node has one: some say where they go,
    /// and one that arrives whole between two refreshes is never seen without its place.
    pub places: HashMap<usize, (f32, f32)>,
    /// Updates already applied while streaming.
    pub applied: usize,
    pub last: f64,
}

#[derive(Clone)]
pub enum ChatItem {
    User(String),
    Assistant(String),
    Tool { text: String, state: ToolState },
    /// The model's reasoning summary, shown folded.
    Thinking(String),
    Error(String),
    /// A line from Plume itself (a variation starting, agents spawned).
    Note(String),
    /// The layers that went with the user's message above it (selected on the canvas when it
    /// was sent): `(id, name)` pairs, shown as chips that fly the view to each one.
    Nodes(Vec<(String, String)>),
}

/// A chat line and which agent wrote it (`None`: the main conversation).
#[derive(Clone)]
pub struct Entry {
    pub who: Option<String>,
    /// Streamed items (text, thinking, tool lines) are updated in place by this key.
    pub key: Option<String>,
    pub item: ChatItem,
}

pub enum AgentMsg {
    Item(Option<String>, ChatItem),
    /// The full Anthropic API conversation after a finished request (main agent only).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    History(Vec<Value>),
    /// The Claude Code session to resume next time (main agent only).
    Session(String),
    /// The OpenAI response to continue from next time (main agent only).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Response(String),
    Finished { who: Option<String>, ok: bool },
    /// More answer text as it streams.
    Text { who: Option<String>, key: String, delta: String },
    /// More reasoning text as it streams.
    Thinking { who: Option<String>, key: String, delta: String },
    /// A tool use began.
    ToolStart { who: Option<String>, id: String, label: String },
    /// More of a Plume tool's input JSON (`name` without the `mcp__plume__` prefix).
    ToolInput { who: Option<String>, id: String, name: String, delta: String },
    /// A tool use's full description and/or its outcome.
    ToolEnd { who: Option<String>, id: String, label: Option<String>, ok: Option<bool> },
}

pub struct ImageDone {
    pub placeholder: String,
    pub result: Result<String, String>,
}

/// One file attached to a message.
#[derive(Clone)]
pub struct Attachment {
    pub path: PathBuf,
    pub name: String,
    /// Text content, for text files.
    pub text: Option<String>,
    /// (mime type, base64), for pictures.
    pub image: Option<(String, String)>,
}

impl Attachment {
    pub fn load(path: &std::path::Path) -> Result<Attachment, String> {
        use base64::Engine;
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        let bytes = std::fs::read(path).map_err(|e| format!("Couldn't read {name}: {e}"))?;
        let mime = match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "webp" => Some("image/webp"),
            "gif" => Some("image/gif"),
            _ => None,
        };
        if let Some(mime) = mime {
            if bytes.len() > 5 * 1024 * 1024 {
                return Err(format!("{name} is bigger than 5 MB"));
            }
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            return Ok(Attachment { path: path.to_path_buf(), name, text: None, image: Some((mime.into(), b64)) });
        }
        if bytes.len() > 400 * 1024 {
            return Err(format!("{name} is bigger than 400 KB"));
        }
        let text = String::from_utf8(bytes).map_err(|_| format!("{name} isn't a text file or a picture"))?;
        Ok(Attachment { path: path.to_path_buf(), name, text: Some(text), image: None })
    }
}

/// One agent run.
pub struct Job {
    /// `None` for the main conversation; a name ("Designer 2") for the others.
    pub who: Option<String>,
    pub prompt: String,
    pub images: Vec<Attachment>,
    /// Offer `spawn_agents` (Divide the work).
    pub spawn: bool,
    /// A spawned designer: no `get_app_state` and no `spawn_agents`.
    pub subagent: bool,
}

/// "Keep exploring": variations still to make after the current design.
#[derive(Clone)]
pub struct Cook {
    pub mode: IterateMode,
    pub total: u8,
    pub done: u8,
}

/// One request an agent outside Plume handed to Plume's agent with send_prompt.
pub struct PromptRun {
    /// `prompt-<n>`, unique in this Plume window.
    pub id: String,
    /// The tab it runs in, and where its lines start in that tab's chat.
    pub route: u64,
    pub from: usize,
    /// How the main agent's last run ended (`AgentMsg::Finished`).
    pub main_ok: Option<bool>,
    /// None while in progress; Some(true) finished, Some(false) failed.
    pub ended: Option<bool>,
    /// What get_prompt_status answers, refreshed while its tab is pumped.
    pub status: Value,
}

/// An outside agent waiting (get_prompt_status with `wait_seconds`) for a prompt to end.
pub struct PromptWait {
    pub id: String,
    pub reply: Sender<Result<Value, String>>,
    /// When to answer anyway, in `App::now` seconds.
    pub until: f64,
}

/// Everything about the AI the interface keeps.
pub struct Ai {
    pub settings: AiSettings,
    /// The provider settings being edited in the Settings window.
    pub draft: Option<AiSettings>,
    pub open: bool,
    pub items: Vec<Entry>,
    pub input: String,
    pub attachments: Vec<Attachment>,
    pub skills: Vec<String>,
    pub history: Vec<Value>,
    pub session: Option<String>,
    pub response: Option<String>,
    /// The model the current conversation started with (a conversation can't move between providers).
    pub convo_model: Option<String>,
    pub cancel: Arc<AtomicBool>,
    pub running: usize,
    pub children: Arc<Mutex<Vec<Child>>>,
    pub cook: Option<Cook>,
    /// Designers `spawn_agents` may still start for the current request.
    pub spawn_budget: usize,
    pub tool_tx: Sender<ToolCall>,
    pub tool_rx: Receiver<ToolCall>,
    pub msg_tx: Sender<AgentMsg>,
    pub msg_rx: Receiver<AgentMsg>,
    pub img_tx: Sender<ImageDone>,
    pub img_rx: Receiver<ImageDone>,
    pub pending_images: usize,
    pub bridge: Option<crate::mcp::Bridge>,
    /// The last outside agent named in a toast.
    pub last_agent: Option<String>,
    pub mcp_results: Vec<(String, Result<String, String>)>,
    pub model_search: String,
    /// Tool calls whose input is still arriving.
    pub live: Vec<LiveTool>,
    pub onboarding: Option<Onboarding>,
    /// The in-app agents running now ("main" for the main conversation).
    pub active: std::collections::HashSet<String>,
    /// The system's dark setting as read at start (when the toolkit doesn't say).
    pub system_dark: Option<bool>,
    /// The open tab's id: Claude Code runs it starts tag their tool calls with it.
    pub route: u64,
    /// The open conversation's id, and the project's other conversations (newest first).
    pub chat_id: u64,
    pub chats: Vec<SavedChat>,
    /// Tool calls arriving through the MCP bridge, for every tab; `App::route_mcp_calls` hands
    /// each to its tab.
    pub mcp_tx: Sender<ToolCall>,
    pub mcp_rx: Receiver<ToolCall>,
    /// send_prompt requests from outside agents, for every tab (newest last), the agents
    /// waiting on them, and the last id handed out.
    pub prompts: Vec<PromptRun>,
    pub prompt_waits: Vec<PromptWait>,
    pub prompt_seq: u64,
    /// In a browser client (Some there): what the chat asks the desktop app to do, where the
    /// conversations and the agents are. `client` sends it on.
    pub asks: Option<Vec<Value>>,
    /// In a browser client: the desktop app's skills (name and description), its own files
    /// included. The client only lists and names them; the desktop app reads what they say.
    pub desk_skills: Option<Vec<(String, String)>>,
    /// The Claude models the picker offers, as the provider lists them.
    pub claude_models: crate::claude_models::ClaudeModels,
}

/// One tab's conversation: its chat, composer, agents and their channels. The open tab's lives
/// in `Ai`; the others are swapped out with their tab (see tabs.rs), so nothing of one tab's
/// chat or agents shows in another.
pub struct Convo {
    open: bool,
    items: Vec<Entry>,
    input: String,
    attachments: Vec<Attachment>,
    skills: Vec<String>,
    history: Vec<Value>,
    session: Option<String>,
    response: Option<String>,
    convo_model: Option<String>,
    cancel: Arc<AtomicBool>,
    pub running: usize,
    children: Arc<Mutex<Vec<Child>>>,
    cook: Option<Cook>,
    spawn_budget: usize,
    tool_tx: Sender<ToolCall>,
    tool_rx: Receiver<ToolCall>,
    msg_tx: Sender<AgentMsg>,
    msg_rx: Receiver<AgentMsg>,
    img_tx: Sender<ImageDone>,
    img_rx: Receiver<ImageDone>,
    pub pending_images: usize,
    live: Vec<LiveTool>,
    active: std::collections::HashSet<String>,
    model_search: String,
    last_agent: Option<String>,
    pub route: u64,
    /// A tool call was handed to it while its tab wasn't open.
    pub wake: bool,
    chat_id: u64,
    chats: Vec<SavedChat>,
}

/// A conversation that isn't the open one: its lines and what the provider needs to carry on.
#[derive(Clone)]
pub struct SavedChat {
    pub id: u64,
    pub title: String,
    /// When it was last open (seconds since 1970).
    pub updated: u64,
    items: Vec<Entry>,
    history: Vec<Value>,
    session: Option<String>,
    response: Option<String>,
    convo_model: Option<String>,
}

fn now_secs() -> u64 {
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A conversation id (microseconds; two made at once still differ).
pub fn new_chat_id() -> u64 {
    static BUMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0) + BUMP.fetch_add(1, Ordering::Relaxed)
}

/// A conversation's name: its first message, shortened.
pub fn chat_title(items: &[Entry]) -> String {
    let first = items.iter().find_map(|e| match &e.item {
        ChatItem::User(t) if e.who.is_none() => Some(t.trim().to_string()),
        _ => None,
    });
    match first {
        Some(t) if !t.is_empty() => {
            let line = t.lines().next().unwrap_or("").trim();
            if line.chars().count() > 60 {
                format!("{}…", line.chars().take(58).collect::<String>().trim_end())
            } else {
                line.to_string()
            }
        }
        _ => "New conversation".into(),
    }
}

/// How long ago, in a few words.
pub fn ago(then: u64) -> String {
    let d = now_secs().saturating_sub(then);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86399 => format!("{} h ago", d / 3600),
        86400..=172799 => "yesterday".into(),
        _ => format!("{} days ago", d / 86400),
    }
}

fn entry_json(e: &Entry) -> Value {
    if let ChatItem::Nodes(nodes) = &e.item {
        let list: Vec<Value> = nodes.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
        return json!({"who": e.who, "kind": "nodes", "text": "", "nodes": list});
    }
    let (kind, text, state) = match &e.item {
        ChatItem::User(t) => ("user", t, None),
        ChatItem::Assistant(t) => ("assistant", t, None),
        ChatItem::Tool { text, state } => ("tool", text, Some(if *state == ToolState::Ok { "ok" } else { "failed" })),
        ChatItem::Thinking(t) => ("thinking", t, None),
        ChatItem::Error(t) => ("error", t, None),
        ChatItem::Note(t) => ("note", t, None),
        ChatItem::Nodes(_) => unreachable!("written above"),
    };
    json!({"who": e.who, "kind": kind, "text": text, "state": state})
}

fn entry_from(v: &Value) -> Option<Entry> {
    let text = v.get("text")?.as_str()?.to_string();
    let item = match v.get("kind")?.as_str()? {
        "user" => ChatItem::User(text),
        "assistant" => ChatItem::Assistant(text),
        "tool" => ChatItem::Tool {
            text,
            state: match v.get("state").and_then(|s| s.as_str()) {
                Some("ok") => ToolState::Ok,
                Some("running") => ToolState::Running,
                _ => ToolState::Failed,
            },
        },
        "thinking" => ChatItem::Thinking(text),
        "error" => ChatItem::Error(text),
        "nodes" => ChatItem::Nodes(
            v.get("nodes")?
                .as_array()?
                .iter()
                .filter_map(|n| Some((n.get("id")?.as_str()?.to_string(), n.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string())))
                .collect(),
        ),
        _ => ChatItem::Note(text),
    };
    Some(Entry { who: v.get("who").and_then(|w| w.as_str()).map(String::from), key: v.get("key").and_then(|k| k.as_str()).map(String::from), item })
}

/// A chat line as a browser client is shown it: as it is kept, plus what only matters while
/// it is live (the key streamed text is found by, a tool still running).
#[cfg(not(target_arch = "wasm32"))]
fn entry_wire(e: &Entry) -> Value {
    let mut v = entry_json(e);
    if let Some(k) = &e.key {
        v["key"] = json!(k);
    }
    if matches!(e.item, ChatItem::Tool { state: ToolState::Running, .. }) {
        v["state"] = json!("running");
    }
    v
}

fn saved_json(c: &SavedChat) -> Value {
    json!({
        "id": c.id, "title": c.title, "updated": c.updated,
        "items": c.items.iter().map(entry_json).collect::<Vec<_>>(),
        "history": c.history, "session": c.session, "response": c.response, "model": c.convo_model,
    })
}

fn saved_from(v: &Value) -> Option<SavedChat> {
    let items: Vec<Entry> = v.get("items")?.as_array()?.iter().filter_map(entry_from).collect();
    Some(SavedChat {
        id: v.get("id")?.as_u64()?,
        title: v.get("title").and_then(|t| t.as_str()).map(String::from).unwrap_or_else(|| chat_title(&items)),
        updated: v.get("updated").and_then(|u| u.as_u64()).unwrap_or(0),
        history: v.get("history").and_then(|h| h.as_array()).cloned().unwrap_or_default(),
        session: v.get("session").and_then(|s| s.as_str()).map(String::from),
        response: v.get("response").and_then(|s| s.as_str()).map(String::from),
        convo_model: v.get("model").and_then(|s| s.as_str()).map(String::from),
        items,
    })
}

/// The open conversation and the others, the same for `Ai` (the open tab) and `Convo` (a tab
/// that isn't open), so both read and write one store format.
macro_rules! chat_store {
    ($t:ty) => {
        impl $t {
            fn current_saved(&self) -> SavedChat {
                SavedChat {
                    id: self.chat_id,
                    title: chat_title(&self.items),
                    updated: now_secs(),
                    items: self.items.clone(),
                    history: self.history.clone(),
                    session: self.session.clone(),
                    response: self.response.clone(),
                    convo_model: self.convo_model.clone(),
                }
            }

            /// Everything to keep for this project's conversations: `{current, chats: [...]}`.
            pub fn chats_json(&self) -> Value {
                let mut all: Vec<Value> = vec![];
                if !self.items.is_empty() {
                    all.push(saved_json(&self.current_saved()));
                }
                all.extend(self.chats.iter().map(saved_json));
                json!({"version": 1, "current": self.chat_id, "chats": all})
            }

            /// How many conversations have something in them.
            pub fn chat_count(&self) -> usize {
                self.chats.len() + usize::from(!self.items.is_empty())
            }

            /// Take a stored `{current, chats}`: the current one opens, the rest are listed.
            pub fn load_chats(&mut self, v: &Value) {
                let cur = v.get("current").and_then(|c| c.as_u64());
                let mut all: Vec<SavedChat> = v.get("chats").and_then(|c| c.as_array()).map(|a| a.iter().filter_map(saved_from).collect()).unwrap_or_default();
                all.sort_by(|a, b| b.updated.cmp(&a.updated));
                if let Some(i) = cur.and_then(|c| all.iter().position(|s| s.id == c)) {
                    let c = all.remove(i);
                    self.chat_id = c.id;
                    self.items = c.items;
                    self.history = c.history;
                    self.session = c.session;
                    self.response = c.response;
                    self.convo_model = c.convo_model;
                }
                self.chats = all;
            }
        }
    };
}
chat_store!(Ai);
chat_store!(Convo);

impl Ai {
    /// Nothing said in any conversation.
    pub fn no_chats(&self) -> bool {
        self.items.is_empty() && self.chats.is_empty()
    }

    /// The open tab's chat as a browser client is shown it: the open conversation's lines, how
    /// many agents and pictures are on the way, and the other conversations by name.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn chat_wire(&self) -> Value {
        json!({
            "id": self.chat_id.to_string(),
            "items": self.items.iter().map(entry_wire).collect::<Vec<_>>(),
            "running": self.running,
            "images": self.pending_images,
            "chats": self.chats.iter().map(|c| json!({"id": c.id.to_string(), "title": c.title, "updated": c.updated})).collect::<Vec<_>>(),
        })
    }

    /// In a browser client: show the chat the desktop app sent (`chat_wire`).
    pub fn take_chat_wire(&mut self, v: &Value) {
        let id = |v: &Value| v.get("id").and_then(|i| i.as_str()).and_then(|i| i.parse::<u64>().ok());
        let count = |k: &str| v.get(k).and_then(|n| n.as_u64()).unwrap_or(0) as usize;
        self.chat_id = id(v).unwrap_or(self.chat_id);
        self.items = v.get("items").and_then(|i| i.as_array()).map(|a| a.iter().filter_map(entry_from).collect()).unwrap_or_default();
        self.running = count("running");
        self.pending_images = count("images");
        self.chats = v
            .get("chats")
            .and_then(|c| c.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|c| {
                        Some(SavedChat {
                            id: id(c)?,
                            title: c.get("title").and_then(|t| t.as_str()).unwrap_or("New conversation").to_string(),
                            updated: c.get("updated").and_then(|u| u.as_u64()).unwrap_or(0),
                            items: vec![],
                            history: vec![],
                            session: None,
                            response: None,
                            convo_model: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
    }

    /// Changes whenever `chat_wire` would say something else, without writing it out: text only
    /// grows while it streams, so its length stands for it.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn chat_stamp(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.chat_id, self.running, self.pending_images, self.items.len()).hash(&mut h);
        for e in &self.items {
            e.who.hash(&mut h);
            match &e.item {
                ChatItem::User(t) => (0u8, t.len()).hash(&mut h),
                ChatItem::Assistant(t) => (1u8, t.len()).hash(&mut h),
                ChatItem::Tool { text, state } => (2u8, text, *state as u8).hash(&mut h),
                ChatItem::Thinking(t) => (3u8, t.len()).hash(&mut h),
                ChatItem::Error(t) => (4u8, t.len()).hash(&mut h),
                ChatItem::Note(t) => (5u8, t).hash(&mut h),
                ChatItem::Nodes(n) => (6u8, n).hash(&mut h),
            }
        }
        for c in &self.chats {
            (c.id, &c.title, c.updated).hash(&mut h);
        }
        h.finish()
    }
}

impl Convo {
    /// An empty conversation for tab `route`, chat panel open.
    pub fn new(route: u64) -> Self {
        let (tool_tx, tool_rx) = mpsc::channel();
        let (msg_tx, msg_rx) = mpsc::channel();
        let (img_tx, img_rx) = mpsc::channel();
        Convo {
            open: true,
            items: vec![],
            input: String::new(),
            attachments: vec![],
            skills: vec![],
            history: vec![],
            session: None,
            response: None,
            convo_model: None,
            cancel: Arc::new(AtomicBool::new(false)),
            running: 0,
            children: Arc::new(Mutex::new(Vec::new())),
            cook: None,
            spawn_budget: 0,
            tool_tx,
            tool_rx,
            msg_tx,
            msg_rx,
            img_tx,
            img_rx,
            pending_images: 0,
            live: vec![],
            active: Default::default(),
            model_search: String::new(),
            last_agent: None,
            route,
            wake: false,
            chat_id: new_chat_id(),
            chats: vec![],
        }
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Nothing said in it yet.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Whether its agents or pictures still need the app's attention.
    pub fn busy(&self) -> bool {
        self.running > 0 || self.pending_images > 0
    }

    /// Stop its agents (a tab being closed).
    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.cook = None;
        if let Ok(mut ch) = self.children.lock() {
            for c in ch.iter_mut() {
                let _ = c.kill();
            }
        }
    }

    /// Hand a tool call to this conversation's agent loop.
    pub fn deliver(&self, call: ToolCall) {
        let _ = self.tool_tx.send(call);
    }
}

impl Ai {
    pub fn new() -> Self {
        let (tool_tx, tool_rx) = mpsc::channel();
        let (msg_tx, msg_rx) = mpsc::channel();
        let (img_tx, img_rx) = mpsc::channel();
        let (mcp_tx, mcp_rx) = mpsc::channel();
        let mut settings = AiSettings::load();
        // Start on a model that can run: GPT when only an OpenAI key is there.
        if settings.not_ready().is_some() && provider_of(&settings.model) == Provider::Anthropic && settings.openai_key().is_some() {
            settings.model = DEFAULT_GPT.into();
        }
        Ai {
            settings,
            draft: None,
            open: true,
            items: vec![],
            input: String::new(),
            attachments: vec![],
            skills: vec![],
            history: vec![],
            session: None,
            response: None,
            convo_model: None,
            cancel: Arc::new(AtomicBool::new(false)),
            running: 0,
            children: Arc::new(Mutex::new(Vec::new())),
            cook: None,
            spawn_budget: 0,
            tool_tx,
            tool_rx,
            msg_tx,
            msg_rx,
            img_tx,
            img_rx,
            pending_images: 0,
            bridge: None,
            last_agent: None,
            mcp_results: vec![],
            model_search: String::new(),
            live: vec![],
            onboarding: None,
            active: Default::default(),
            system_dark: system_dark(),
            route: 0,
            mcp_tx,
            mcp_rx,
            chat_id: new_chat_id(),
            chats: vec![],
            prompts: vec![],
            prompt_waits: vec![],
            prompt_seq: 0,
            asks: None,
            desk_skills: None,
            claude_models: crate::claude_models::ClaudeModels::new(),
        }
    }

    /// The skills to pick from: this computer's, or in a browser client the desktop's.
    pub fn skill_list(&self) -> Vec<crate::skills::Skill> {
        match &self.desk_skills {
            Some(list) => list.iter().map(|(name, description)| crate::skills::Skill { name: name.clone(), description: description.clone(), body: String::new() }).collect(),
            None => crate::skills::all(),
        }
    }

    /// In a browser client: hand `cmd` to the desktop app and answer true.
    fn ask(&mut self, cmd: Value) -> bool {
        match self.asks.as_mut() {
            Some(q) => {
                q.push(cmd);
                true
            }
            None => false,
        }
    }

    /// Hand a tool call to the open conversation's agent loop.
    pub fn deliver(&self, call: ToolCall) {
        let _ = self.tool_tx.send(call);
    }

    /// Exchange the open conversation with `c` (switching tabs).
    pub fn swap_convo(&mut self, c: &mut Convo) {
        use std::mem::swap;
        swap(&mut self.open, &mut c.open);
        swap(&mut self.items, &mut c.items);
        swap(&mut self.input, &mut c.input);
        swap(&mut self.attachments, &mut c.attachments);
        swap(&mut self.skills, &mut c.skills);
        swap(&mut self.history, &mut c.history);
        swap(&mut self.session, &mut c.session);
        swap(&mut self.response, &mut c.response);
        swap(&mut self.convo_model, &mut c.convo_model);
        swap(&mut self.cancel, &mut c.cancel);
        swap(&mut self.running, &mut c.running);
        swap(&mut self.children, &mut c.children);
        swap(&mut self.cook, &mut c.cook);
        swap(&mut self.spawn_budget, &mut c.spawn_budget);
        swap(&mut self.tool_tx, &mut c.tool_tx);
        swap(&mut self.tool_rx, &mut c.tool_rx);
        swap(&mut self.msg_tx, &mut c.msg_tx);
        swap(&mut self.msg_rx, &mut c.msg_rx);
        swap(&mut self.img_tx, &mut c.img_tx);
        swap(&mut self.img_rx, &mut c.img_rx);
        swap(&mut self.pending_images, &mut c.pending_images);
        swap(&mut self.live, &mut c.live);
        swap(&mut self.active, &mut c.active);
        swap(&mut self.model_search, &mut c.model_search);
        swap(&mut self.last_agent, &mut c.last_agent);
        swap(&mut self.route, &mut c.route);
        swap(&mut self.chat_id, &mut c.chat_id);
        swap(&mut self.chats, &mut c.chats);
    }

    pub fn running(&self) -> bool {
        self.running > 0
    }

    pub fn push(&mut self, who: Option<String>, item: ChatItem) {
        self.items.push(Entry { who, key: None, item });
    }

    /// Append streamed text to the item with this key, or start it.
    pub fn stream(&mut self, who: Option<String>, key: String, delta: &str, thinking: bool) {
        if let Some(e) = self.items.iter_mut().rev().find(|e| e.who == who && e.key.as_deref() == Some(key.as_str())) {
            match &mut e.item {
                ChatItem::Assistant(t) | ChatItem::Thinking(t) => t.push_str(delta),
                _ => {}
            }
            return;
        }
        let item = if thinking { ChatItem::Thinking(delta.into()) } else { ChatItem::Assistant(delta.into()) };
        self.items.push(Entry { who, key: Some(key), item });
    }

    /// Update a tool line's text and/or outcome.
    pub fn tool_end(&mut self, who: &Option<String>, id: &str, label: Option<String>, ok: Option<bool>) {
        if let Some(e) = self.items.iter_mut().rev().find(|e| &e.who == who && e.key.as_deref() == Some(id)) {
            if let ChatItem::Tool { text, state } = &mut e.item {
                if let Some(l) = label {
                    *text = l;
                }
                if let Some(ok) = ok {
                    *state = if ok { ToolState::Ok } else { ToolState::Failed };
                }
            }
        }
    }

    /// An agent finished: its tool lines still running are settled.
    pub fn settle(&mut self, who: &Option<String>, ok: bool) {
        for e in self.items.iter_mut().filter(|e| &e.who == who) {
            if let ChatItem::Tool { state, .. } = &mut e.item {
                if *state == ToolState::Running {
                    *state = if ok { ToolState::Ok } else { ToolState::Failed };
                }
            }
        }
    }

    pub fn stop(&mut self) {
        if self.asks.is_some() && self.ask(json!({"cmd": "chat.stop"})) {
            return;
        }
        self.cancel.store(true, Ordering::SeqCst);
        self.cook = None;
        if let Ok(mut ch) = self.children.lock() {
            for c in ch.iter_mut() {
                let _ = c.kill();
            }
        }
    }

    /// Start a new conversation; the open one (if anything was said) joins the project's list.
    pub fn new_chat(&mut self) {
        if self.asks.is_some() && self.ask(json!({"cmd": "chat.new"})) {
            return;
        }
        self.stop();
        self.shelve_current();
        self.clear_current();
    }

    fn clear_current(&mut self) {
        self.items.clear();
        self.history.clear();
        self.session = None;
        self.response = None;
        self.convo_model = None;
        self.live.clear();
        self.chat_id = new_chat_id();
    }

    /// Put the open conversation in the list (newest first), unless nothing was said in it.
    fn shelve_current(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let c = self.current_saved();
        self.chats.retain(|s| s.id != c.id);
        self.chats.insert(0, c);
    }

    /// The open conversation's name.
    pub fn current_title(&self) -> String {
        chat_title(&self.items)
    }

    /// Open another of the project's conversations.
    pub fn open_chat(&mut self, id: u64) {
        if id == self.chat_id {
            return;
        }
        // (Ids travel as text: a browser's numbers don't hold all of a u64.)
        if self.asks.is_some() && self.ask(json!({"cmd": "chat.open", "id": id.to_string()})) {
            return;
        }
        let Some(i) = self.chats.iter().position(|s| s.id == id) else { return };
        self.stop();
        self.shelve_current();
        let i = self.chats.iter().position(|s| s.id == id).unwrap_or(i);
        let c = self.chats.remove(i);
        self.live.clear();
        self.chat_id = c.id;
        self.items = c.items;
        self.history = c.history;
        self.session = c.session;
        self.response = c.response;
        self.convo_model = c.convo_model;
    }

    /// Forget a conversation (the open one leaves an empty one in its place).
    pub fn delete_chat(&mut self, id: u64) {
        if self.asks.is_some() && self.ask(json!({"cmd": "chat.delete", "id": id.to_string()})) {
            return;
        }
        if id == self.chat_id {
            self.stop();
            self.clear_current();
        } else {
            self.chats.retain(|s| s.id != id);
        }
    }

    /// A fresh cancel flag for a new request.
    pub fn begin_request(&mut self) {
        self.cancel = Arc::new(AtomicBool::new(false));
        if self.convo_model.as_deref().map(provider_of) != Some(provider_of(&self.settings.model)) {
            self.history.clear();
            self.session = None;
            self.response = None;
        }
        self.convo_model = Some(self.settings.model.clone());
    }

    /// Start one agent on a background thread.
    pub fn start(&mut self, ctx: &egui::Context, job: Job) {
        self.running += 1;
        self.active.insert(job.who.clone().unwrap_or_else(|| "main".into()));
        let settings = self.settings.clone();
        let msg_tx = self.msg_tx.clone();
        let tool_tx = self.tool_tx.clone();
        let cancel = self.cancel.clone();
        let ctx = ctx.clone();
        let main = job.who.is_none();
        let history = if main { self.history.clone() } else { vec![] };
        let session = if main { self.session.clone() } else { None };
        let response = if main { self.response.clone() } else { None };
        let bridge = self.bridge.clone();
        let children = self.children.clone();
        let route = self.route;
        std::thread::spawn(move || {
            let who = job.who.clone();
            let out = Out { tx: msg_tx.clone(), who: who.clone(), ctx: ctx.clone(), run: RUN.fetch_add(1, Ordering::SeqCst) };
            let r = match (provider_of(&settings.model), settings.claude_via) {
                (Provider::Anthropic, ClaudeVia::ApiKey) => run_anthropic(&settings, history, &job, &tool_tx, &out, &cancel),
                (Provider::Anthropic, ClaudeVia::ClaudeCode) => run_claude_code(&settings, session, &job, bridge, route, &children, &out, &cancel),
                _ => run_openai(&settings, response, &job, &tool_tx, &out, &cancel),
            };
            let ok = r.is_ok() && !cancel.load(Ordering::SeqCst);
            if let Err(e) = r {
                out.item(ChatItem::Error(e));
            }
            let _ = msg_tx.send(AgentMsg::Finished { who, ok });
            ctx.request_repaint();
        });
    }
}

/// Numbers each agent run, so streamed items of different runs never share a key.
static RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Where an agent thread reports.
struct Out {
    tx: Sender<AgentMsg>,
    who: Option<String>,
    ctx: egui::Context,
    run: u64,
}

impl Out {
    fn post(&self, m: AgentMsg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }
    fn text(&self, key: String, delta: &str) {
        if !delta.is_empty() {
            self.post(AgentMsg::Text { who: self.who.clone(), key: format!("{}-{key}", self.run), delta: delta.into() });
        }
    }
    fn thinking(&self, key: String, delta: &str) {
        if !delta.is_empty() {
            self.post(AgentMsg::Thinking { who: self.who.clone(), key: format!("{}-{key}", self.run), delta: delta.into() });
        }
    }
    fn tool_start(&self, id: &str, label: String) {
        self.post(AgentMsg::ToolStart { who: self.who.clone(), id: id.into(), label });
    }
    fn tool_input(&self, id: &str, name: &str, delta: &str) {
        self.post(AgentMsg::ToolInput { who: self.who.clone(), id: id.into(), name: name.into(), delta: delta.into() });
    }
    fn tool_end(&self, id: &str, label: Option<String>, ok: Option<bool>) {
        self.post(AgentMsg::ToolEnd { who: self.who.clone(), id: id.into(), label, ok });
    }
    fn item(&self, i: ChatItem) {
        let _ = self.tx.send(AgentMsg::Item(self.who.clone(), i));
        self.ctx.request_repaint();
    }
    fn main(&self) -> bool {
        self.who.is_none()
    }
    fn send(&self, m: AgentMsg) {
        if self.main() {
            let _ = self.tx.send(m);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(600)))
        .build()
        .into()
}

#[cfg(not(target_arch = "wasm32"))]
fn read_json(resp: &mut ureq::http::Response<ureq::Body>) -> Result<Value, String> {
    resp.body_mut().with_config().limit(96 * 1024 * 1024).read_json::<Value>().map_err(|e| format!("Unreadable answer: {e}"))
}

/// In the browser client the agents and the image models run in the desktop app, which holds
/// the keys; these stand in until the chat is carried over to it.
#[cfg(target_arch = "wasm32")]
const ONLY_ON_DESKTOP: &str = "The chat isn't available from the browser yet. Use it in Plume on the desktop.";

#[cfg(target_arch = "wasm32")]
fn run_anthropic(_: &AiSettings, _: Vec<Value>, _: &Job, _: &Sender<ToolCall>, _: &Out, _: &AtomicBool) -> Result<(), String> {
    Err(ONLY_ON_DESKTOP.into())
}

#[cfg(target_arch = "wasm32")]
fn run_openai(_: &AiSettings, _: Option<String>, _: &Job, _: &Sender<ToolCall>, _: &Out, _: &AtomicBool) -> Result<(), String> {
    Err(ONLY_ON_DESKTOP.into())
}

#[cfg(target_arch = "wasm32")]
pub fn generate_image(_: &AiSettings, _: &str, _: f32) -> Result<Vec<u8>, String> {
    Err(ONLY_ON_DESKTOP.into())
}

#[cfg(not(target_arch = "wasm32"))]
fn error_message(body: &Value) -> String {
    body.pointer("/error/message").and_then(|m| m.as_str()).unwrap_or("no details").to_string()
}

#[cfg(not(target_arch = "wasm32"))]
fn api_error(service: &str, status: u16, body: &Value) -> String {
    let msg = error_message(body);
    let key_problem = status == 401 || status == 403 || (status == 400 && msg.to_lowercase().contains("api key"));
    match status {
        _ if key_problem => format!("{service} refused the API key ({status}): {msg}"),
        429 => format!("{service} is rate-limiting or out of credit ({status}): {msg}"),
        _ => format!("{service} error {status}: {msg}"),
    }
}

/// Whether a 400 is about one of these request fields (then the request is retried without them).
#[cfg(not(target_arch = "wasm32"))]
fn rejects(status: u16, body: &Value, words: &[&str]) -> bool {
    let msg = error_message(body).to_lowercase();
    status == 400 && words.iter().any(|w| msg.contains(w))
}

/// Ask the interface thread to run a tool and wait for its answer.
#[cfg(not(target_arch = "wasm32"))]
fn call_tool(tool_tx: &Sender<ToolCall>, out: &Out, name: &str, input: Value, preview: &str) -> Result<Value, String> {
    let ctx = &out.ctx;
    let (tx, rx) = mpsc::channel();
    tool_tx.send(ToolCall { name: name.into(), input, reply: tx, agent: out.who.clone(), preview: Some(preview.into()), route: None }).map_err(|_| "Plume closed".to_string())?;
    ctx.request_repaint();
    rx.recv_timeout(crate::mcp::REQUEST_TIMEOUT).map_err(|_| "The editor didn't answer in time".to_string())?
}

#[cfg(not(target_arch = "wasm32"))]
fn tool_text(r: &Result<Value, String>, name: &str) -> (String, bool) {
    match r {
        Ok(Value::String(s)) => (s.clone(), false),
        Ok(v) => (v.to_string(), false),
        Err(e) => (tools::failure_text(name, e), true),
    }
}

/// Read a server-sent event stream, handing each `data:` JSON to `f` until it returns false.
#[cfg(not(target_arch = "wasm32"))]
fn read_sse(resp: ureq::http::Response<ureq::Body>, cancel: &AtomicBool, mut f: impl FnMut(Value) -> Result<bool, String>) -> Result<(), String> {
    let reader = BufReader::new(resp.into_body().into_reader());
    for line in reader.lines() {
        let line = line.map_err(|e| format!("The answer stopped arriving: {e}"))?;
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Some(data) = line.strip_prefix("data:") else { continue };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
        if !f(v)? {
            break;
        }
    }
    Ok(())
}

fn str_at<'a>(v: &'a Value, ptr: &str) -> &'a str {
    v.pointer(ptr).and_then(|s| s.as_str()).unwrap_or("")
}

/// What a tool use is, in a line for the chat: Plume's tools by what they do, Claude Code's own
/// tools (skills, file reads, tool search) by name.
pub fn tool_label(name: &str, input: &Value) -> String {
    if let Some(short) = name.strip_prefix("mcp__plume__") {
        return tools::describe(short, input);
    }
    let s = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    match name {
        "Skill" => {
            let n = [s("skill"), s("command"), s("name")].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
            if n.is_empty() { "Skill".into() } else { format!("Skill · {n}") }
        }
        "Read" => {
            let p = s("file_path");
            match std::path::Path::new(&p).file_name().and_then(|f| f.to_str()) {
                Some(f) => format!("Read {f}"),
                None => "Read a file".into(),
            }
        }
        "ToolSearch" => "Searched for tools".into(),
        "TodoWrite" => "Updated the to-do list".into(),
        "Glob" | "Grep" | "LS" => "Searched files".into(),
        "WebSearch" => "Searched the web".into(),
        "WebFetch" => "Read a web page".into(),
        other if other.starts_with("mcp__") => other.trim_start_matches("mcp__").replace("__", " · "),
        other => other.to_string(),
    }
}

/// Whether a 400 is about reasoning that was sent back in a changed conversation.
#[cfg(not(target_arch = "wasm32"))]
fn refuses_reasoning(status: u16, body: &Value) -> bool {
    let msg = error_message(body).to_lowercase();
    status == 400 && msg.contains("signature") && msg.contains("thinking")
}

/// Take Claude's reasoning out of the conversation; false when there was none.
#[cfg(not(target_arch = "wasm32"))]
fn drop_reasoning(history: &mut Vec<Value>) -> bool {
    let mut dropped = false;
    history.retain_mut(|m| {
        let Some(content) = m.get_mut("content").and_then(|c| c.as_array_mut()) else { return true };
        let before = content.len();
        content.retain(|b| !matches!(str_at(b, "/type"), "thinking" | "redacted_thinking"));
        dropped |= content.len() != before;
        !content.is_empty()
    });
    dropped
}

/// Keep only a conversation that ends with a whole answer from Claude, so the next request is
/// valid: not with the person's message, nor with tool calls that were never answered.
#[cfg(not(target_arch = "wasm32"))]
fn trim_history(history: &mut Vec<Value>) {
    let whole = |m: &Value| {
        let calls = m.get("content").and_then(|c| c.as_array()).is_some_and(|c| c.iter().any(|b| str_at(b, "/type") == "tool_use"));
        str_at(m, "/role") == "assistant" && !calls
    };
    while history.last().is_some_and(|m| !whole(m)) {
        history.pop();
    }
}

/// The chat agent over the Anthropic Messages API: tool use in a loop until Claude stops asking
/// for tools. Answers stream (`stream: true`), so text, reasoning and tool input show as they
/// arrive. Effort and adaptive thinking are sent as `effort` and `thinking: {type: "adaptive"}`;
/// a model that refuses them gets the request without them.
#[cfg(not(target_arch = "wasm32"))]
fn run_anthropic(settings: &AiSettings, mut history: Vec<Value>, job: &Job, tool_tx: &Sender<ToolCall>, out: &Out, cancel: &AtomicBool) -> Result<(), String> {
    let key = settings.anthropic_key().ok_or("No Anthropic API key")?;
    let agent = http();
    let images = settings.images_on();
    let tools = tools::anthropic_tools(job.spawn, job.subagent, images);
    let system = json!([{ "type": "text", "text": crate::skills::system_prompt(&settings), "cache_control": {"type": "ephemeral"} }]);
    let mut content = vec![];
    for a in &job.images {
        if let Some((mime, b64)) = &a.image {
            content.push(json!({"type": "image", "source": {"type": "base64", "media_type": mime, "data": b64}}));
        }
    }
    content.push(json!({"type": "text", "text": job.prompt}));
    history.push(json!({"role": "user", "content": content}));
    let mut extras = true;
    let mut turn = 0;
    while turn < MAX_TURNS {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let mut body = json!({
            "model": settings.model,
            "max_tokens": 32000,
            "system": system,
            "tools": tools,
            "messages": history,
            "stream": true,
        });
        if extras {
            body["output_config"] = json!({"effort": settings.claude_effort});
            body["thinking"] = json!({"type": "adaptive"});
        }
        let mut resp = agent
            .post(&settings.anthropic_endpoint("/v1/messages"))
            .header("x-api-key", &key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .send_json(&body)
            .map_err(|e| format!("Couldn't reach Anthropic: {e}"))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            let v = read_json(&mut resp)?;
            // Newer models only take their reasoning back in the very conversation it came from,
            // and turning pictures or parallel agents on or off changes the instructions or the
            // tools. Then the conversation goes on without the earlier reasoning.
            if refuses_reasoning(status, &v) && drop_reasoning(&mut history) {
                continue;
            }
            if extras && rejects(status, &v, &["effort", "output_config", "thinking", "adaptive"]) {
                extras = false;
                continue;
            }
            return Err(api_error("Anthropic", status, &v));
        }
        turn += 1;
        let mut blocks: Vec<Value> = vec![];
        let mut inputs: Vec<String> = vec![];
        let mut stop = String::new();
        read_sse(resp, cancel, |e| {
            let i = e.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
            match str_at(&e, "/type") {
                "content_block_start" => {
                    while blocks.len() <= i {
                        blocks.push(json!({}));
                        inputs.push(String::new());
                    }
                    let b = e.get("content_block").cloned().unwrap_or(json!({}));
                    if str_at(&b, "/type") == "tool_use" {
                        out.tool_start(str_at(&b, "/id"), tools::describe(str_at(&b, "/name"), &json!({})));
                    }
                    blocks[i] = b;
                }
                "content_block_delta" if i < blocks.len() => {
                    let d = &e["delta"];
                    match str_at(d, "/type") {
                        "text_delta" => {
                            let t = str_at(d, "/text");
                            let old = str_at(&blocks[i], "/text").to_string();
                            blocks[i]["text"] = json!(old + t);
                            out.text(format!("{turn}-{i}"), t);
                        }
                        "thinking_delta" => {
                            let t = str_at(d, "/thinking");
                            let old = str_at(&blocks[i], "/thinking").to_string();
                            blocks[i]["thinking"] = json!(old + t);
                            out.thinking(format!("{turn}-{i}t"), t);
                        }
                        "signature_delta" => {
                            let old = str_at(&blocks[i], "/signature").to_string();
                            blocks[i]["signature"] = json!(old + str_at(d, "/signature"));
                        }
                        "input_json_delta" => {
                            let p = str_at(d, "/partial_json");
                            inputs[i].push_str(p);
                            out.tool_input(str_at(&blocks[i], "/id"), str_at(&blocks[i], "/name"), p);
                        }
                        _ => {}
                    }
                }
                "content_block_stop" if i < blocks.len() => {
                    if str_at(&blocks[i], "/type") == "tool_use" {
                        let text = inputs[i].trim();
                        blocks[i]["input"] = if text.is_empty() { json!({}) } else { serde_json::from_str(text).unwrap_or(json!({})) };
                    }
                }
                "message_delta" => {
                    if let Some(r) = e.pointer("/delta/stop_reason").and_then(|r| r.as_str()) {
                        stop = r.to_string();
                    }
                }
                "error" => return Err(format!("Anthropic error: {}", error_message(&e))),
                _ => {}
            }
            Ok(true)
        })?;
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if stop == "refusal" {
            // Nothing it asked for is run, and the turn isn't kept: sent back, it would be refused again.
            out.item(ChatItem::Error(format!("{} declined this request. Rephrase it, or pick another model.", model_name(&settings.model))));
            break;
        }
        // Empty text blocks aren't accepted back in the conversation.
        blocks.retain(|b| !(str_at(b, "/type") == "text" && str_at(b, "/text").trim().is_empty()) && b.get("type").is_some());
        history.push(json!({"role": "assistant", "content": blocks}));
        let mut results = Vec::new();
        for block in &blocks {
            if str_at(block, "/type") != "tool_use" {
                continue;
            }
            let name = str_at(block, "/name").to_string();
            let id = str_at(block, "/id").to_string();
            let input = block.get("input").cloned().unwrap_or(json!({}));
            let r = call_tool(tool_tx, out, &name, input.clone(), &id);
            out.tool_end(&id, Some(tools::describe(&name, &input)), Some(r.is_ok()));
            if let Some(blocks) = r.as_ref().ok().and_then(tools::content_blocks) {
                // A picture (view_nodes): Claude reads image blocks inside a tool result.
                let content: Vec<Value> = blocks
                    .iter()
                    .map(|b| match str_at(b, "/type") {
                        "image" => json!({"type": "image", "source": {"type": "base64", "media_type": str_at(b, "/mimeType"), "data": str_at(b, "/data")}}),
                        _ => json!({"type": "text", "text": str_at(b, "/text")}),
                    })
                    .collect();
                results.push(json!({"type": "tool_result", "tool_use_id": id, "content": content, "is_error": false}));
                continue;
            }
            let (text, is_error) = tool_text(&r, &name);
            results.push(json!({"type": "tool_result", "tool_use_id": id, "content": text, "is_error": is_error}));
        }
        if results.is_empty() || stop != "tool_use" {
            if stop == "max_tokens" {
                out.item(ChatItem::Error("Claude ran out of room for this answer; ask it to continue.".into()));
            }
            break;
        }
        history.push(json!({"role": "user", "content": results}));
    }
    trim_history(&mut history);
    out.send(AgentMsg::History(history));
    Ok(())
}

/// The chat agent over the OpenAI Responses API with function tools, continuing the conversation
/// with `previous_response_id`. Effort goes in `reasoning.effort`. Answers stream, so text and
/// tool arguments show as they arrive.
#[cfg(not(target_arch = "wasm32"))]
fn run_openai(settings: &AiSettings, previous: Option<String>, job: &Job, tool_tx: &Sender<ToolCall>, out: &Out, cancel: &AtomicBool) -> Result<(), String> {
    let key = settings.openai_key().ok_or("No OpenAI API key")?;
    let agent = http();
    let images = settings.images_on();
    let tools = tools::openai_tools(job.spawn, job.subagent, images);
    let instructions = crate::skills::system_prompt(&settings);
    let mut content = vec![json!({"type": "input_text", "text": job.prompt})];
    for a in &job.images {
        if let Some((mime, b64)) = &a.image {
            content.push(json!({"type": "input_image", "image_url": format!("data:{mime};base64,{b64}")}));
        }
    }
    let mut input = json!([{"role": "user", "content": content}]);
    let mut previous = previous;
    let mut reasoning = true;
    let mut turn = 0;
    while turn < MAX_TURNS {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let mut body = json!({"model": settings.model, "instructions": instructions, "input": input, "tools": tools, "stream": true});
        if let Some(p) = &previous {
            body["previous_response_id"] = json!(p);
        }
        if reasoning {
            body["reasoning"] = json!({"effort": settings.gpt_effort});
        }
        let mut resp = agent
            .post(&settings.openai_endpoint("/responses"))
            .header("authorization", &format!("Bearer {key}"))
            .header("content-type", "application/json")
            .send_json(&body)
            .map_err(|e| format!("Couldn't reach OpenAI: {e}"))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            let v = read_json(&mut resp)?;
            if reasoning && rejects(status, &v, &["reasoning", "effort"]) {
                reasoning = false;
                continue;
            }
            return Err(api_error("OpenAI", status, &v));
        }
        turn += 1;
        let mut done: Option<Value> = None;
        let mut calls: HashMap<String, (String, String)> = HashMap::new();
        read_sse(resp, cancel, |e| {
            match str_at(&e, "/type") {
                "response.output_text.delta" => out.text(format!("{turn}-{}", str_at(&e, "/item_id")), str_at(&e, "/delta")),
                "response.reasoning_summary_text.delta" => out.thinking(format!("{turn}-{}t", str_at(&e, "/item_id")), str_at(&e, "/delta")),
                "response.output_item.added" if str_at(&e, "/item/type") == "function_call" => {
                    let (id, call_id, name) = (str_at(&e, "/item/id"), str_at(&e, "/item/call_id"), str_at(&e, "/item/name"));
                    calls.insert(id.to_string(), (call_id.to_string(), name.to_string()));
                    out.tool_start(call_id, tools::describe(name, &json!({})));
                }
                "response.function_call_arguments.delta" => {
                    if let Some((call_id, name)) = calls.get(str_at(&e, "/item_id")) {
                        out.tool_input(call_id, name, str_at(&e, "/delta"));
                    }
                }
                "response.completed" | "response.incomplete" => {
                    done = e.get("response").cloned();
                    return Ok(false);
                }
                "response.failed" => return Err(format!("OpenAI error: {}", e.pointer("/response/error/message").and_then(|m| m.as_str()).unwrap_or("no details"))),
                "error" => return Err(format!("OpenAI error: {}", e.get("message").and_then(|m| m.as_str()).map(String::from).unwrap_or_else(|| error_message(&e)))),
                _ => {}
            }
            Ok(true)
        })?;
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let v = done.ok_or("OpenAI's answer stopped before it finished")?;
        let id = v.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string();
        let mut outputs = Vec::new();
        for item in v.get("output").and_then(|o| o.as_array()).cloned().unwrap_or_default() {
            if item.get("type").and_then(|t| t.as_str()) != Some("function_call") {
                continue;
            }
            let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let args = item.get("arguments").and_then(|a| a.as_str()).unwrap_or("{}");
            let input: Value = serde_json::from_str(args).unwrap_or(json!({}));
            let call_id = item.get("call_id").and_then(|c| c.as_str()).unwrap_or("").to_string();
            let r = call_tool(tool_tx, out, &name, input.clone(), &call_id);
            out.tool_end(&call_id, Some(tools::describe(&name, &input)), Some(r.is_ok()));
            if let Some(blocks) = r.as_ref().ok().and_then(tools::content_blocks) {
                // A picture (view_nodes): a function output may hold image parts.
                let parts: Vec<Value> = blocks
                    .iter()
                    .map(|b| match str_at(b, "/type") {
                        "image" => json!({"type": "input_image", "image_url": format!("data:{};base64,{}", str_at(b, "/mimeType"), str_at(b, "/data"))}),
                        _ => json!({"type": "input_text", "text": str_at(b, "/text")}),
                    })
                    .collect();
                outputs.push(json!({"type": "function_call_output", "call_id": call_id, "output": parts}));
                continue;
            }
            let (text, _) = tool_text(&r, &name);
            outputs.push(json!({"type": "function_call_output", "call_id": call_id, "output": text}));
        }
        previous = Some(id);
        if outputs.is_empty() {
            break;
        }
        input = Value::Array(outputs);
    }
    if let Some(p) = previous {
        out.send(AgentMsg::Response(p));
    }
    Ok(())
}

const CLAUDE_CODE_PROMPT: &str = "You are designing inside Plume, a design canvas. The open document is reached only through the `plume` MCP tools \
(`mcp__plume__*`). Do not write files or run commands. Answer the person in one or two plain sentences when done.";

/// How a `plume --mcp` started by this window finds it: the socket path (Unix), or the loopback
/// port and token (Windows).
fn bridge_env(b: &crate::mcp::Bridge) -> Value {
    match &b.token {
        None => json!({"PLUME_SOCKET": b.endpoint}),
        Some(t) => json!({"PLUME_BRIDGE": b.endpoint, "PLUME_TOKEN": t}),
    }
}

/// The chat agent through Claude Code (the engine behind Anthropic's Agent SDK), with Plume's MCP
/// server attached so its tools reach this window. Options: the model, `effort`, the skills
/// appended to the system prompt, strict MCP config, and only the design tools allowed.
fn run_claude_code(
    settings: &AiSettings,
    session: Option<String>,
    job: &Job,
    bridge: Option<crate::mcp::Bridge>,
    route: u64,
    children: &Arc<Mutex<Vec<Child>>>,
    out: &Out,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let claude = find_claude().ok_or("Claude Code isn't installed on this computer")?;
    let bridge = bridge.ok_or("Plume's tool bridge didn't start, so Claude Code can't reach the canvas")?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let agent_name = out.who.clone().unwrap_or_else(|| "Claude Code".into());
    // --route tags its calls with this tab, so they edit this tab's design even after the person
    // switches to another.
    let mut args = vec!["--mcp".to_string(), "--agent".into(), agent_name, "--route".into(), route.to_string()];
    if job.spawn {
        args.push("--enable_spawn_agents".into());
    }
    let mcp = json!({"mcpServers": {"plume": {
        "type": "stdio",
        "command": exe.display().to_string(),
        "args": args,
        "env": bridge_env(&bridge),
    }}});
    let mut disallowed = vec!["Bash", "Edit", "Write", "NotebookEdit", "Agent"];
    if job.subagent {
        disallowed.extend(["mcp__plume__get_app_state", "mcp__plume__spawn_agents"]);
    }
    let images = settings.images_on();
    if !images {
        disallowed.push("mcp__plume__generate_image");
    }
    let system = format!("{CLAUDE_CODE_PROMPT}\n\n{}", crate::skills::system_prompt(&settings));
    let mut cmd = Command::new(claude);
    no_window(&mut cmd);
    // The message goes in on standard input, not as an argument: an argument starting with "-"
    // (a message that opens with a bullet) is read as an unknown option, and arguments have a
    // size limit a long message with the editor's state can pass.
    cmd.arg("-p")
        .args(["--input-format", "text", "--output-format", "stream-json", "--verbose", "--include-partial-messages"])
        .arg("--mcp-config")
        .arg(mcp.to_string())
        .arg("--strict-mcp-config")
        .args(["--allowedTools", "mcp__plume,Read"])
        .arg("--disallowedTools")
        .arg(disallowed.join(","))
        .arg("--append-system-prompt")
        .arg(system)
        .args(["--model", &settings.model])
        .args(["--effort", &settings.claude_effort]);
    // Attached pictures are read from where they are.
    let mut dirs: Vec<PathBuf> = job.images.iter().filter_map(|a| a.path.parent().map(|d| d.to_path_buf())).collect();
    dirs.dedup();
    for d in dirs {
        cmd.arg("--add-dir").arg(d);
    }
    if let Some(s) = &session {
        cmd.args(["--resume", s]);
    }
    // Run in a scratch folder so Claude Code doesn't pick up project files from wherever Plume started.
    let work = std::env::temp_dir().join("plume-agent");
    let _ = std::fs::create_dir_all(&work);
    cmd.current_dir(&work).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = spawn_with_input(&mut cmd, &job.prompt).map_err(|e| format!("Couldn't start Claude Code: {e}"))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("no output from Claude Code")?;
    let stderr = child.stderr.take();
    if let Ok(mut slot) = children.lock() {
        slot.push(child);
    }
    let err_text = Arc::new(Mutex::new(String::new()));
    if let Some(se) = stderr {
        let err_text = err_text.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(se).lines().map_while(Result::ok) {
                if let Ok(mut t) = err_text.lock() {
                    if t.len() < 4000 {
                        t.push_str(&line);
                        t.push('\n');
                    }
                }
            }
        });
    }
    let mut got_result = false;
    // With partial messages on, text and tool input arrive as stream events; the full messages
    // that follow then only settle each tool's description.
    let mut streamed = false;
    let mut msg_no = 0u32;
    let mut open: HashMap<usize, (String, String)> = HashMap::new();
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(sid) = v.get("session_id").and_then(|s| s.as_str()) {
            out.send(AgentMsg::Session(sid.to_string()));
        }
        match v.get("type").and_then(|t| t.as_str()) {
            Some("stream_event") => {
                streamed = true;
                let e = &v["event"];
                let i = e.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                match str_at(e, "/type") {
                    "message_start" => {
                        msg_no += 1;
                        open.clear();
                    }
                    "content_block_start" if str_at(e, "/content_block/type") == "tool_use" => {
                        let (id, name) = (str_at(e, "/content_block/id"), str_at(e, "/content_block/name"));
                        open.insert(i, (id.to_string(), name.to_string()));
                        out.tool_start(id, tool_label(name, &json!({})));
                    }
                    "content_block_delta" => {
                        let d = &e["delta"];
                        match str_at(d, "/type") {
                            "text_delta" => out.text(format!("{msg_no}-{i}"), str_at(d, "/text")),
                            "thinking_delta" => out.thinking(format!("{msg_no}-{i}t"), str_at(d, "/thinking")),
                            "input_json_delta" => {
                                if let Some((id, name)) = open.get(&i) {
                                    if let Some(short) = name.strip_prefix("mcp__plume__") {
                                        out.tool_input(id, short, str_at(d, "/partial_json"));
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            Some("assistant") => {
                for block in v.pointer("/message/content").and_then(|c| c.as_array()).cloned().unwrap_or_default() {
                    match block.get("type").and_then(|t| t.as_str()) {
                        Some("text") if !streamed => {
                            let t = block.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().to_string();
                            if !t.is_empty() {
                                out.item(ChatItem::Assistant(t));
                            }
                        }
                        Some("tool_use") => {
                            let (id, name) = (str_at(&block, "/id"), str_at(&block, "/name"));
                            let input = block.get("input").cloned().unwrap_or(json!({}));
                            if !streamed {
                                out.tool_start(id, tool_label(name, &input));
                            }
                            out.tool_end(id, Some(tool_label(name, &input)), None);
                        }
                        _ => {}
                    }
                }
            }
            // Tool results come back in "user" messages: each settles its tool line.
            Some("user") => {
                for block in v.pointer("/message/content").and_then(|c| c.as_array()).cloned().unwrap_or_default() {
                    if str_at(&block, "/type") == "tool_result" {
                        let failed = block.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false);
                        out.tool_end(str_at(&block, "/tool_use_id"), None, Some(!failed));
                    }
                }
            }
            Some("result") => {
                got_result = true;
                if v.get("is_error").and_then(|b| b.as_bool()).unwrap_or(false) {
                    let t = v.get("result").and_then(|r| r.as_str()).unwrap_or("Claude Code stopped with an error").to_string();
                    out.item(ChatItem::Error(t));
                }
            }
            _ => {}
        }
    }
    let child = children.lock().ok().and_then(|mut s| s.iter().position(|c| c.id() == pid).map(|i| s.remove(i)));
    let status = child.map(|mut c| c.wait());
    if cancel.load(Ordering::SeqCst) {
        return Ok(());
    }
    if !got_result {
        let code = status.and_then(|s| s.ok()).map(|s| s.to_string()).unwrap_or_default();
        let err = err_text.lock().map(|t| t.trim().to_string()).unwrap_or_default();
        let hint = if signed_out(&err) { " Sign in by running `claude` once in a terminal." } else { "" };
        return Err(format!("Claude Code stopped ({code}). {}{hint}", if err.is_empty() { "No details." } else { err.as_str() }));
    }
    Ok(())
}

/// Start `cmd` and hand it `input` on standard input. It's written on its own thread so a long
/// message can't block on a full pipe, and the pipe is closed after it so the program knows the
/// message is complete.
pub fn spawn_with_input(cmd: &mut Command, input: &str) -> std::io::Result<Child> {
    let mut child = cmd.stdin(Stdio::piped()).spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        let input = input.to_string();
        std::thread::spawn(move || {
            use std::io::Write;
            let _ = stdin.write_all(input.as_bytes());
        });
    }
    Ok(child)
}

/// Whether Claude Code's error output says it isn't signed in. Only its own wording counts:
/// "auth" alone also matches words in the person's message when that is echoed back.
fn signed_out(err: &str) -> bool {
    let e = err.to_lowercase();
    ["not logged in", "/login", "please log in", "invalid api key", "authentication_error", "oauth token"].iter().any(|k| e.contains(k))
}

// ------------------------------------------------------------------ images

/// OpenAI's sizes closest to a node's shape.
#[cfg(not(target_arch = "wasm32"))]
fn openai_size(aspect: f32) -> &'static str {
    if aspect > 1.2 {
        "1536x1024"
    } else if aspect < 0.83 {
        "1024x1536"
    } else {
        "1024x1024"
    }
}

/// The Gemini aspect ratio closest to a node's shape.
#[cfg(not(target_arch = "wasm32"))]
fn gemini_aspect(aspect: f32) -> &'static str {
    const RATIOS: [(&str, f32); 10] = [
        ("21:9", 21.0 / 9.0),
        ("16:9", 16.0 / 9.0),
        ("3:2", 1.5),
        ("4:3", 4.0 / 3.0),
        ("5:4", 1.25),
        ("1:1", 1.0),
        ("4:5", 0.8),
        ("3:4", 0.75),
        ("2:3", 2.0 / 3.0),
        ("9:16", 9.0 / 16.0),
    ];
    let a = aspect.max(0.01).ln();
    RATIOS.iter().min_by(|x, y| (x.1.ln() - a).abs().total_cmp(&(y.1.ln() - a).abs())).map(|r| r.0).unwrap_or("1:1")
}

#[cfg(not(target_arch = "wasm32"))]
fn model_missing(status: u16, body: &Value) -> bool {
    let msg = error_message(body).to_lowercase();
    status == 404 || ((status == 400 || status == 403) && (msg.contains("model") && (msg.contains("not found") || msg.contains("does not exist") || msg.contains("not supported") || msg.contains("invalid"))))
}

/// The closest image model this key can use, when the preferred one isn't offered: Gemini models
/// with "image" in their name, or OpenAI's "gpt-image" models, preferring the hint, newest first.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_image_model(settings: &AiSettings, provider: Provider, key: &str, hint: &str) -> Option<String> {
    let agent = http();
    let mut resp = match provider {
        Provider::Google => agent.get(&settings.google_endpoint("/v1beta/models?pageSize=1000")).header("x-goog-api-key", key).call().ok()?,
        _ => agent.get(&settings.openai_endpoint("/models")).header("authorization", &format!("Bearer {key}")).call().ok()?,
    };
    let v = read_json(&mut resp).ok()?;
    let list = v.get("models").or_else(|| v.get("data")).and_then(|l| l.as_array())?;
    let mut ids: Vec<String> = list
        .iter()
        .filter_map(|m| m.get("name").or_else(|| m.get("id")).and_then(|n| n.as_str()))
        .map(|n| n.trim_start_matches("models/").to_string())
        .filter(|n| match provider {
            Provider::Google => n.contains("image") && n.starts_with("gemini"),
            _ => n.starts_with("gpt-image"),
        })
        .collect();
    ids.sort();
    ids.reverse();
    ids.iter().find(|n| n.contains(hint)).or_else(|| ids.first()).cloned()
}

/// Generate one picture and return its bytes, with the image model picked in the chat.
#[cfg(not(target_arch = "wasm32"))]
pub fn generate_image(settings: &AiSettings, prompt: &str, aspect: f32) -> Result<Vec<u8>, String> {
    let m = image_model(&settings.image_model);
    let key = settings.key_for(m.provider).ok_or_else(|| settings.image_not_ready().unwrap_or_default())?;
    let first = match m.provider {
        Provider::Google => gemini_image(settings, &key, m.api_model, prompt, aspect),
        _ => openai_image(settings, &key, m.api_model, prompt, aspect),
    };
    match first {
        Err((true, e)) => {
            let Some(other) = resolve_image_model(settings, m.provider, &key, m.hint) else { return Err(e) };
            match m.provider {
                Provider::Google => gemini_image(settings, &key, &other, prompt, aspect),
                _ => openai_image(settings, &key, &other, prompt, aspect),
            }
            .map_err(|(_, e)| e)
        }
        r => r.map_err(|(_, e)| e),
    }
}

/// Err((model_missing, message)).
#[cfg(not(target_arch = "wasm32"))]
fn openai_image(settings: &AiSettings, key: &str, model: &str, prompt: &str, aspect: f32) -> Result<Vec<u8>, (bool, String)> {
    use base64::Engine;
    let agent = http();
    let body = json!({"model": model, "prompt": prompt, "size": openai_size(aspect), "n": 1});
    let mut resp = agent
        .post(&settings.openai_endpoint("/images/generations"))
        .header("authorization", &format!("Bearer {key}"))
        .header("content-type", "application/json")
        .send_json(&body)
        .map_err(|e| (false, format!("Couldn't reach OpenAI: {e}")))?;
    let status = resp.status().as_u16();
    let v = read_json(&mut resp).map_err(|e| (false, e))?;
    if status >= 400 {
        return Err((model_missing(status, &v), api_error("OpenAI", status, &v)));
    }
    let item = v.pointer("/data/0").ok_or((false, "OpenAI returned no image".to_string()))?;
    if let Some(b) = item.get("b64_json").and_then(|b| b.as_str()) {
        return base64::engine::general_purpose::STANDARD.decode(b).map_err(|e| (false, format!("Bad image data: {e}")));
    }
    if let Some(url) = item.get("url").and_then(|u| u.as_str()) {
        let mut r = agent.get(url).call().map_err(|e| (false, format!("Couldn't download the image: {e}")))?;
        return r.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec().map_err(|e| (false, e.to_string()));
    }
    Err((false, "OpenAI returned no image".into()))
}

/// Nano Banana: Gemini `generateContent` asking for an image in the node's aspect ratio.
#[cfg(not(target_arch = "wasm32"))]
fn gemini_image(settings: &AiSettings, key: &str, model: &str, prompt: &str, aspect: f32) -> Result<Vec<u8>, (bool, String)> {
    use base64::Engine;
    let agent = http();
    let url = settings.google_endpoint(&format!("/v1beta/models/{model}:generateContent"));
    let mut with_ratio = true;
    loop {
        let mut config = json!({"responseModalities": ["IMAGE"]});
        if with_ratio {
            config["imageConfig"] = json!({"aspectRatio": gemini_aspect(aspect)});
        }
        let body = json!({"contents": [{"parts": [{"text": prompt}]}], "generationConfig": config});
        let mut resp = agent
            .post(&url)
            .header("x-goog-api-key", key)
            .header("content-type", "application/json")
            .send_json(&body)
            .map_err(|e| (false, format!("Couldn't reach Google: {e}")))?;
        let status = resp.status().as_u16();
        let v = read_json(&mut resp).map_err(|e| (false, e))?;
        if status >= 400 {
            if with_ratio && rejects(status, &v, &["imageconfig", "aspect"]) {
                with_ratio = false;
                continue;
            }
            return Err((model_missing(status, &v), api_error("Google", status, &v)));
        }
        let parts = v.pointer("/candidates/0/content/parts").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        for p in parts {
            if let Some(d) = p.get("inlineData").or_else(|| p.get("inline_data")).and_then(|d| d.get("data")).and_then(|d| d.as_str()) {
                return base64::engine::general_purpose::STANDARD.decode(d).map_err(|e| (false, format!("Bad image data: {e}")));
            }
        }
        let why = v.pointer("/candidates/0/finishReason").and_then(|r| r.as_str()).unwrap_or("no picture in the answer");
        return Err((false, format!("Google returned no image ({why})")));
    }
}

/// Where generated pictures go: an `images` folder beside a saved document (stored relative, so
/// the document can move with it), or Plume's own cache folder for an unsaved one.
pub fn image_target(doc_dir: Option<PathBuf>, name: &str) -> (PathBuf, String) {
    match doc_dir {
        Some(d) => (d.join("images").join(name), format!("images/{name}")),
        None => {
            let base = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
                .or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
                .unwrap_or_else(std::env::temp_dir)
                .join("plume")
                .join("images");
            let p = base.join(name);
            let url = p.display().to_string();
            (p, url)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_urls_replace_each_providers_address() {
        let mut s = AiSettings::default();
        assert_eq!(s.anthropic_endpoint("/v1/messages"), "https://api.anthropic.com/v1/messages");
        assert_eq!(s.openai_endpoint("/responses"), "https://api.openai.com/v1/responses");
        assert_eq!(s.google_endpoint("/v1beta/models"), "https://generativelanguage.googleapis.com/v1beta/models");
        s.apply_choices(&json!({"anthropic_url": " https://proxy.example/anthropic/ ", "openai_url": "http://localhost:11434/v1", "google_url": "https://gw.example"}));
        assert_eq!(s.anthropic_endpoint("/v1/messages"), "https://proxy.example/anthropic/v1/messages");
        assert_eq!(s.openai_endpoint("/images/generations"), "http://localhost:11434/v1/images/generations");
        assert_eq!(s.google_endpoint("/v1beta/models/m:generateContent"), "https://gw.example/v1beta/models/m:generateContent");
        // A browser client is told the URLs, and clearing one goes back to the default.
        let mut other = AiSettings::default();
        other.apply_choices(&s.choices());
        assert_eq!(other.openai_url, "http://localhost:11434/v1");
        s.apply_choices(&json!({"openai_url": ""}));
        assert_eq!(s.openai_endpoint("/responses"), "https://api.openai.com/v1/responses");
        assert_eq!(s.anthropic_url, "https://proxy.example/anthropic/", "what isn't named stays");
    }

    fn with_keys(f: impl FnOnce(&mut AiSettings)) -> AiSettings {
        let mut s = AiSettings { claude_via: ClaudeVia::ApiKey, ..AiSettings::default() };
        f(&mut s);
        s
    }

    /// These reach the providers with made-up keys: they prove the request, TLS and error reading
    /// work. They need the network, so they only run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn openai_image_reports_a_bad_key() {
        let s = with_keys(|s| {
            s.openai_key = "sk-plume-test-invalid".into();
            s.image_model = "openai_gpt_image_2".into();
        });
        let e = generate_image(&s, "a red square", 1.0).unwrap_err();
        assert!(e.contains("OpenAI refused the API key"), "{e}");
    }

    #[test]
    #[ignore]
    fn nano_banana_reports_a_bad_key() {
        let s = with_keys(|s| s.google_key = "AIza-plume-test-invalid".into());
        let e = generate_image(&s, "a red square", 1.0).unwrap_err();
        assert!(e.contains("Google refused the API key"), "{e}");
    }

    fn run(s: AiSettings) -> String {
        let (tool_tx, _tool_rx) = mpsc::channel();
        let (msg_tx, _msg_rx) = mpsc::channel();
        let out = Out { tx: msg_tx, who: None, ctx: egui::Context::default(), run: 0 };
        let job = Job { who: None, prompt: "hello".into(), images: vec![], spawn: false, subagent: false };
        let r = match provider_of(&s.model) {
            Provider::OpenAi => run_openai(&s, None, &job, &tool_tx, &out, &AtomicBool::new(false)),
            _ => run_anthropic(&s, vec![], &job, &tool_tx, &out, &AtomicBool::new(false)),
        };
        r.unwrap_err()
    }

    #[test]
    #[ignore]
    fn anthropic_reports_a_bad_key() {
        let e = run(with_keys(|s| s.anthropic_key = "sk-ant-plume-test-invalid".into()));
        assert!(e.contains("Anthropic refused the API key"), "{e}");
    }

    #[test]
    #[ignore]
    fn openai_chat_reports_a_bad_key() {
        let e = run(with_keys(|s| {
            s.openai_key = "sk-plume-test-invalid".into();
            s.model = DEFAULT_GPT.into();
        }));
        assert!(e.contains("OpenAI refused the API key"), "{e}");
    }

    #[test]
    fn image_shapes_pick_the_nearest_size() {
        assert_eq!(openai_size(16.0 / 9.0), "1536x1024");
        assert_eq!(openai_size(0.5), "1024x1536");
        assert_eq!(openai_size(1.0), "1024x1024");
        assert_eq!(gemini_aspect(1440.0 / 800.0), "16:9");
        assert_eq!(gemini_aspect(390.0 / 844.0), "9:16");
        assert_eq!(gemini_aspect(1.0), "1:1");
    }

    #[test]
    fn a_conversation_goes_on_without_reasoning_the_model_wont_take_back() {
        let refused = json!({"error": {"message": "messages.1.content.0: Invalid `signature` in `thinking` block. The block is bound to a different conversation."}});
        assert!(refuses_reasoning(400, &refused));
        assert!(!refuses_reasoning(400, &json!({"error": {"message": "thinking: adaptive is not supported"}})));
        let user = json!({"role": "user", "content": [{"type": "text", "text": "hi"}]});
        let mut h = vec![
            user.clone(),
            json!({"role": "assistant", "content": [{"type": "thinking", "thinking": "", "signature": "s"}, {"type": "text", "text": "hello"}]}),
            json!({"role": "assistant", "content": [{"type": "redacted_thinking", "data": "x"}]}),
        ];
        assert!(drop_reasoning(&mut h));
        assert_eq!(h, vec![user, json!({"role": "assistant", "content": [{"type": "text", "text": "hello"}]})]);
        assert!(!drop_reasoning(&mut h), "nothing left to drop, so no endless retry");
    }

    #[test]
    fn a_stopped_conversation_ends_with_a_whole_answer() {
        let say = |role: &str, block: Value| json!({"role": role, "content": [block]});
        let whole = vec![say("user", json!({"type": "text", "text": "hi"})), say("assistant", json!({"type": "text", "text": "hello"}))];
        let mut h = whole.clone();
        h.push(say("user", json!({"type": "text", "text": "a page"})));
        h.push(say("assistant", json!({"type": "tool_use", "id": "t", "name": "get_nodes", "input": {}})));
        h.push(say("user", json!({"type": "tool_result", "tool_use_id": "t", "content": "ok"})));
        trim_history(&mut h);
        assert_eq!(h, whole);
    }

    #[test]
    fn models_map_to_their_provider_and_effort() {
        let mut s = AiSettings::default();
        assert_eq!(provider_of("claude-opus-5-5"), Provider::Anthropic);
        assert_eq!(provider_of("gpt-6.1-sol"), Provider::OpenAi);
        assert_eq!(s.effort(), "high");
        s.model = DEFAULT_GPT.into();
        assert_eq!(s.effort(), "medium");
        assert_eq!(image_model("nano_banana").name, "Nano Banana 2.1");
        assert_eq!(effort_label("xhigh"), "Very high");
        assert_eq!(model_name("claude-opus-5-6"), "Claude Opus 5.6");
        assert_eq!(model_name("gpt-6-sol"), "GPT 6 Sol");
        assert_eq!(provider_of("claude-fable-5-2"), Provider::Anthropic);
    }
}

#[cfg(test)]
mod chat_store_tests {
    use super::*;

    #[test]
    fn conversations_survive_a_write_and_read() {
        let mut a = Convo::new(1);
        a.items.push(Entry { who: None, key: None, item: ChatItem::User("A pricing page".into()) });
        a.items.push(Entry { who: Some("main".into()), key: None, item: ChatItem::Tool { text: "Added Pricing".into(), state: ToolState::Ok } });
        a.session = Some("s1".into());
        let first = a.chat_id;
        // Shelve it as an older conversation and open a new one.
        let saved = a.current_saved();
        a.chats.insert(0, saved);
        a.items = vec![Entry { who: None, key: None, item: ChatItem::User("Second".into()) }];
        a.chat_id = new_chat_id();
        let second = a.chat_id;
        let v = a.chats_json();

        let mut b = Convo::new(2);
        b.load_chats(&v);
        assert_eq!(b.chat_id, second);
        assert_eq!(chat_title(&b.items), "Second");
        assert_eq!(b.chats.len(), 1);
        assert_eq!(b.chats[0].id, first);
        assert_eq!(b.chats[0].title, "A pricing page");
        assert_eq!(b.chats[0].session.as_deref(), Some("s1"));
        assert!(matches!(b.chats[0].items[1].item, ChatItem::Tool { state: ToolState::Ok, .. }));
    }

    #[test]
    #[cfg(unix)]
    fn a_message_starting_with_a_dash_reaches_claude_code_whole() {
        // The person's message that Claude Code once took for an unknown option.
        let msg = "- Remove essa mensagem de \"Ninguém acessa sem a sua autorização\".\n\n- Faz uma variante.\n".repeat(2000);
        let mut cmd = Command::new("cat");
        cmd.stdout(Stdio::piped());
        let child = spawn_with_input(&mut cmd, &msg).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8(out.stdout).unwrap(), msg);
        // Words in the message don't make a stop look like a sign-in problem.
        assert!(!signed_out("error: unknown option '- Remove essa mensagem de \"autorização\" oauth-ish author'"));
        assert!(signed_out("Invalid API key · Please run /login"));
    }

    #[test]
    fn layers_sent_with_a_message_survive_a_write_and_read() {
        let e = Entry { who: None, key: None, item: ChatItem::Nodes(vec![("n1".into(), "Header".into()), ("n2".into(), "Card".into())]) };
        let v = entry_json(&e);
        assert_eq!(v["kind"], "nodes");
        let back = entry_from(&v).unwrap();
        match back.item {
            ChatItem::Nodes(n) => assert_eq!(n, vec![("n1".to_string(), "Header".to_string()), ("n2".to_string(), "Card".to_string())]),
            _ => panic!("not read back as layers"),
        }
    }
}
