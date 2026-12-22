//! Which Claude models the chat offers. The provider is asked, so a model released after this
//! Plume was built shows up by itself:
//!
//! - with an API key, the Models API (`GET /v1/models`), at the custom URL when there is one;
//! - through Claude Code, the list it gives when a session is initialized. No message is sent, so
//!   nothing is spent.
//!
//! Until the answer comes, or when there is none (offline, a refused key, a gateway without the
//! endpoint, an older Claude Code), the picker shows `BUILT_IN`.

#[cfg(any(test, not(target_arch = "wasm32")))]
use serde_json::json;
use serde_json::Value;

#[cfg(not(target_arch = "wasm32"))]
use crate::ai::{AiSettings, ClaudeVia};
#[cfg(not(target_arch = "wasm32"))]
use std::{
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

/// How long a list is good for, and how soon to ask again when there was no answer.
#[cfg(not(target_arch = "wasm32"))]
const FRESH: Duration = Duration::from_secs(6 * 3600);
#[cfg(not(target_arch = "wasm32"))]
const RETRY: Duration = Duration::from_secs(5 * 60);
/// The longest wait for an answer.
#[cfg(not(target_arch = "wasm32"))]
const PATIENCE: Duration = Duration::from_secs(30);

/// Model families in the order the picker lists them, with what each is for.
const FAMILIES: &[(&str, &str)] = &[
    ("fable", "Deepest reasoning, highest cost"),
    ("mythos", "Deepest reasoning, for verified organizations"),
    ("opus", "Highly capable, moderate cost"),
    ("sonnet", "Fast, balanced performance"),
    ("haiku", "Fastest, lowest cost"),
];

/// The models known when this Plume was built.
const BUILT_IN: &[&str] = &[
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-fable-5",
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-opus-4-8",
    "claude-opus-4-7",
    "claude-opus-4-6",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
    "claude-sonnet-5",
    "claude-sonnet-4-6",
    "claude-haiku-5-5",
    "claude-haiku-4-5",
];

#[derive(Clone, PartialEq, Debug)]
pub struct ClaudeModel {
    pub id: String,
    pub name: String,
}

impl ClaudeModel {
    /// What the model is for, in a few words ("" for a family Plume doesn't know).
    pub fn note(&self) -> &'static str {
        let (family, _) = family_version(&self.id);
        FAMILIES.iter().find(|(f, _)| *f == family).map(|(_, note)| *note).unwrap_or("")
    }
}

pub fn built_in() -> Vec<ClaudeModel> {
    BUILT_IN.iter().map(|id| ClaudeModel { id: id.to_string(), name: name_of(id) }).collect()
}

/// An id without its release date: `claude-haiku-4-5-20251001` is `claude-haiku-4-5`.
fn undated(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((rest, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => id,
    }
}

/// Whether two ids name the same model, one of them perhaps with its release date.
pub fn same_model(a: &str, b: &str) -> bool {
    undated(a) == undated(b)
}

/// ("opus", [5, 6]) for `claude-opus-5-6`; an empty family for an id that isn't a Claude model's.
fn family_version(id: &str) -> (&str, Vec<u32>) {
    let id = undated(id);
    let Some(at) = id.find("claude-") else { return ("", vec![]) };
    let parts = id[at + "claude-".len()..].split('-');
    let family = parts.clone().find(|p| p.starts_with(|c: char| c.is_ascii_alphabetic())).unwrap_or("");
    (family, parts.filter_map(|p| p.parse().ok()).collect())
}

/// "Claude Opus 5.6" for `claude-opus-5-6`; an id that isn't a Claude model's stays as it is.
pub fn name_of(id: &str) -> String {
    let (family, version) = family_version(id);
    let mut letters = family.chars();
    let Some(first) = letters.next() else { return id.to_string() };
    let version: Vec<String> = version.iter().map(|n| n.to_string()).collect();
    format!("Claude {}{} {}", first.to_ascii_uppercase(), letters.as_str(), version.join(".")).trim_end().to_string()
}

/// Put a provider's list in the picker's order (by family, newest first), each model once.
/// What isn't a Claude model (a gateway may serve others) comes last, in the order given.
#[cfg(not(target_arch = "wasm32"))]
fn arrange(models: Vec<ClaudeModel>) -> Vec<ClaudeModel> {
    let mut list: Vec<ClaudeModel> = vec![];
    for m in models {
        // A "gpt-" id would be sent to OpenAI (see `ai::provider_of`).
        if !m.id.is_empty() && !m.id.starts_with("gpt-") && !list.iter().any(|l| same_model(&l.id, &m.id)) {
            list.push(m);
        }
    }
    list.sort_by_cached_key(|m| {
        let (family, version) = family_version(&m.id);
        let rank = FAMILIES.iter().position(|(f, _)| *f == family).unwrap_or(FAMILIES.len() + family.is_empty() as usize);
        (rank, std::cmp::Reverse(version))
    });
    list
}

/// The models in a Models API answer.
#[cfg(not(target_arch = "wasm32"))]
fn from_api(v: &Value) -> Vec<ClaudeModel> {
    let text = |m: &Value, k: &str| m.get(k).and_then(|t| t.as_str()).filter(|t| !t.is_empty()).map(String::from);
    let list = v.get("data").and_then(|d| d.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
    arrange(list.iter().filter_map(|m| { let id = text(m, "id")?; Some(ClaudeModel { name: text(m, "display_name").unwrap_or_else(|| name_of(&id)), id }) }).collect())
}

/// The models in Claude Code's answer to `initialize`. Its entries can be aliases ("opus") that
/// move to newer models; the model each stands for now is what's kept. Entries that don't say,
/// and variants such as `[1m]` that only Claude Code understands, are left out.
#[cfg(not(target_arch = "wasm32"))]
fn from_claude_code(v: &Value) -> Vec<ClaudeModel> {
    let list = v.pointer("/response/response/models").and_then(|m| m.as_array()).map(|a| a.as_slice()).unwrap_or(&[]);
    arrange(
        list.iter()
            .filter_map(|m| m.get("resolvedModel").and_then(|r| r.as_str()))
            .filter(|id| !id.contains('['))
            .map(|id| ClaudeModel { id: id.to_string(), name: name_of(id) })
            .collect(),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn ask_api(url: &str, key: &str) -> Option<Vec<ClaudeModel>> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(PATIENCE)).build().into();
    let mut resp = agent.get(url).header("x-api-key", key).header("anthropic-version", "2023-06-01").call().ok()?;
    Some(from_api(&resp.body_mut().read_json().ok()?))
}

#[cfg(not(target_arch = "wasm32"))]
fn ask_claude_code() -> Option<Vec<ClaudeModel>> {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(crate::ai::find_claude()?);
    let work = std::env::temp_dir().join("plume-agent");
    let _ = std::fs::create_dir_all(&work);
    // Leaves no trace: no hooks of the person's, no MCP servers, no saved session.
    crate::ai::no_window(&mut cmd)
        .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
        .args(["--strict-mcp-config", "--no-session-persistence", "--settings", r#"{"disableAllHooks":true}"#])
        .current_dir(&work)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let ask = json!({"type": "control_request", "request_id": "models", "request": {"subtype": "initialize"}});
    let mut child = crate::ai::spawn_with_input(&mut cmd, &format!("{ask}\n")).ok()?;
    let (tx, rx) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        // Read on its own thread, so a Claude Code that never answers can be given up on.
        std::thread::spawn(move || {
            let answer = BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
                .filter_map(|l| serde_json::from_str::<Value>(&l).ok())
                .find(|v| v.get("type").and_then(|t| t.as_str()) == Some("control_response"));
            let _ = tx.send(answer);
        });
    }
    let answer = rx.recv_timeout(PATIENCE).ok().flatten();
    let _ = child.kill();
    let _ = child.wait();
    Some(from_claude_code(&answer?))
}

/// Where a list comes from. Another key or address can offer other models.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, PartialEq)]
enum Source {
    ClaudeCode,
    Api { url: String, key: String },
}

/// The list the picker shows, and the asking behind it.
pub struct ClaudeModels {
    pub list: Vec<ClaudeModel>,
    #[cfg(not(target_arch = "wasm32"))]
    source: Option<Source>,
    #[cfg(not(target_arch = "wasm32"))]
    ask_again: Option<Instant>,
    #[cfg(not(target_arch = "wasm32"))]
    answer: Option<Receiver<Vec<ClaudeModel>>>,
}

impl ClaudeModels {
    pub fn new() -> Self {
        ClaudeModels {
            list: built_in(),
            #[cfg(not(target_arch = "wasm32"))]
            source: None,
            #[cfg(not(target_arch = "wasm32"))]
            ask_again: None,
            #[cfg(not(target_arch = "wasm32"))]
            answer: None,
        }
    }

    /// Once a frame in the desktop app: ask on a background thread when the way to Claude
    /// changed or the list is old, and take the answer when it comes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn refresh(&mut self, settings: &AiSettings, ctx: &eframe::egui::Context) {
        // A test never reaches for the person's account.
        if cfg!(test) || settings.desk.is_some() {
            return;
        }
        let source = match settings.claude_via {
            ClaudeVia::ClaudeCode => Some(Source::ClaudeCode),
            ClaudeVia::ApiKey => settings.anthropic_key().map(|key| Source::Api { url: settings.anthropic_endpoint("/v1/models?limit=1000"), key }),
        };
        if source != self.source {
            *self = ClaudeModels { source, ..ClaudeModels::new() };
        }
        if let Some(rx) = &self.answer {
            let list = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                answer => answer.unwrap_or_default(),
            };
            self.answer = None;
            self.ask_again = Some(Instant::now() + if list.is_empty() { RETRY } else { FRESH });
            // No answer keeps the list there was.
            if !list.is_empty() {
                self.list = list;
            }
        }
        let Some(source) = self.source.clone().filter(|_| self.ask_again.is_none_or(|at| Instant::now() >= at)) else { return };
        let (tx, rx) = mpsc::channel();
        self.answer = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let list = match &source {
                Source::ClaudeCode => ask_claude_code(),
                Source::Api { url, key } => ask_api(url, key),
            };
            let _ = tx.send(list.unwrap_or_default());
            ctx.request_repaint();
        });
    }

    /// The list as a browser client is told it.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn json(&self) -> Value {
        self.list.iter().map(|m| json!({"id": m.id, "name": m.name})).collect()
    }

    /// In a browser client: show the desktop app's list.
    pub fn take_json(&mut self, v: &Value) {
        let text = |m: &Value, k: &str| m.get(k).and_then(|t| t.as_str()).map(String::from);
        let list: Vec<ClaudeModel> = v.as_array().map(|a| a.iter().filter_map(|m| Some(ClaudeModel { id: text(m, "id")?, name: text(m, "name")? })).collect()).unwrap_or_default();
        if !list.is_empty() {
            self.list = list;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[ClaudeModel]) -> Vec<&str> {
        list.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn the_built_in_list_is_in_the_pickers_order() {
        let list = built_in();
        assert_eq!(arrange(list.clone()), list);
        assert_eq!(list[0].name, "Claude Fable 5.2");
        assert!(list.iter().all(|m| !m.note().is_empty()));
    }

    #[test]
    fn names_come_from_ids() {
        assert_eq!(name_of("claude-opus-5-6"), "Claude Opus 5.6");
        assert_eq!(name_of("claude-sonnet-5"), "Claude Sonnet 5");
        assert_eq!(name_of("claude-haiku-4-5-20251001"), "Claude Haiku 4.5");
        assert_eq!(name_of("glm-9"), "glm-9");
        assert!(same_model("claude-haiku-4-5", "claude-haiku-4-5-20251001"));
        assert!(!same_model("claude-opus-5", "claude-opus-5-5"));
    }

    #[test]
    fn the_models_api_answer_becomes_the_list() {
        let list = from_api(&json!({"data": [
            {"type": "model", "id": "claude-haiku-4-5-20251001", "display_name": "Claude Haiku 4.5"},
            {"id": "other-model"},
            {"id": "gpt-6-sol"},
            {"id": "claude-novel-1", "display_name": "Claude Novel 1"},
            {"id": "claude-opus-5", "display_name": "Claude Opus 5"},
            {"id": "claude-opus-6", "display_name": "Claude Opus 6"},
            {"id": "claude-opus-5-6"},
            {"id": "claude-fable-5-2", "display_name": "Claude Fable 5.2"},
        ], "has_more": false}));
        assert_eq!(ids(&list), ["claude-fable-5-2", "claude-opus-6", "claude-opus-5-6", "claude-opus-5", "claude-haiku-4-5-20251001", "claude-novel-1", "other-model"]);
        assert_eq!(list[2].name, "Claude Opus 5.6");
        assert!(from_api(&json!({"error": {"message": "no"}})).is_empty());
    }

    #[test]
    fn claude_codes_answer_becomes_the_list() {
        let list = from_claude_code(&json!({"type": "control_response", "response": {"response": {"models": [
            {"value": "default", "resolvedModel": "claude-opus-5-6", "displayName": "Default (recommended)"},
            {"value": "sonnet", "resolvedModel": "claude-sonnet-5-6", "displayName": "Sonnet 5.6"},
            {"value": "opus", "resolvedModel": "claude-opus-5-6", "displayName": "Opus 5.6"},
            {"value": "opus[1m]", "resolvedModel": "claude-opus-4-6[1m]", "displayName": "Opus (1M)"},
            {"value": "haiku", "displayName": "Haiku"},
        ]}}}));
        assert_eq!(list, [ClaudeModel { id: "claude-opus-5-6".into(), name: "Claude Opus 5.6".into() }, ClaudeModel { id: "claude-sonnet-5-6".into(), name: "Claude Sonnet 5.6".into() }]);
    }

    /// Asks the Claude Code on this computer: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn claude_code_lists_its_models() {
        let list = ask_claude_code().unwrap();
        println!("{list:#?}");
        assert!(list.iter().any(|m| m.id.starts_with("claude-opus-")));
    }
}
