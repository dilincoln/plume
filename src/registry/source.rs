//! Where registry items come from: a registry on the web (with a disk cache), a folder of item
//! files, or items held in memory.
//!
//! A registry is addressed the way the shadcn CLI does it: a URL with `{name}` in it, or a
//! `@namespace` that the project's `components.json` (or the short list below) maps to one.

use serde_json::Value as J;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub trait Source {
    /// One registry item (`button`, `button-demo`, `registry` for the list of items).
    fn item(&mut self, name: &str) -> Option<J>;
    /// What to call the registry in the document.
    fn label(&self) -> String;
}

/// Registries known by namespace without any configuration.
const KNOWN: [(&str, &str); 2] = [("@shadcn", "https://ui.shadcn.com/r/styles/new-york-v4/{name}.json"), ("@magicui", "https://magicui.design/r/{name}.json")];

pub const DEFAULT: &str = "@shadcn";

/// How long a cached item is used without asking the registry again.
const FRESH: Duration = Duration::from_secs(24 * 60 * 60);

pub struct Web {
    template: String,
    headers: Vec<(String, String)>,
    cache: Option<PathBuf>,
    agent: ureq::Agent,
    /// Why the last item could not be read.
    pub last_error: Option<String>,
}

/// `${NAME}` replaced by the environment variable of that name.
fn expand_env(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find('}') {
            Some(end) => {
                out.push_str(&std::env::var(&rest[i + 2..i + 2 + end]).unwrap_or_default());
                rest = &rest[i + 3 + end..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out + rest
}

/// The registries a project's `components.json` declares: namespace → (URL, headers).
pub fn project_registries(components_json: &J) -> HashMap<String, (String, Vec<(String, String)>)> {
    let mut out = HashMap::new();
    let Some(map) = components_json.get("registries").and_then(|r| r.as_object()) else { return out };
    for (ns, v) in map {
        let entry = match v {
            J::String(url) => Some((expand_env(url), vec![])),
            J::Object(o) => o.get("url").and_then(|u| u.as_str()).map(|url| {
                let headers = o.get("headers").and_then(|h| h.as_object()).map(|h| h.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), expand_env(v)))).collect()).unwrap_or_default();
                (expand_env(url), headers)
            }),
            _ => None,
        };
        if let Some(e) = entry {
            out.insert(ns.clone(), e);
        }
    }
    out
}

impl Web {
    pub fn new(template: String, headers: Vec<(String, String)>) -> Self {
        let agent = ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(Duration::from_secs(30))).build().into();
        Web { template, headers, cache: crate::fonts::cache_dir().map(|d| d.join("registry")), agent, last_error: None }
    }

    fn url(&self, name: &str) -> String {
        self.template.replace("{name}", name)
    }

    fn cache_file(&self, url: &str) -> Option<PathBuf> {
        let safe: String = url.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
        self.cache.as_ref().map(|d| d.join(safe))
    }

    fn fetch(&self, url: &str) -> Result<String, String> {
        let mut req = self.agent.get(url).header("User-Agent", "plume");
        for (k, v) in &self.headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let mut resp = req.call().map_err(|e| format!("could not reach {url}: {e}"))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            return Err(format!("{url} answered {status}"));
        }
        resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string().map_err(|e| format!("could not read {url}: {e}"))
    }
}

impl Source for Web {
    fn item(&mut self, name: &str) -> Option<J> {
        let url = self.url(name);
        let file = self.cache_file(&url);
        let cached = || file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str::<J>(&t).ok());
        let fresh = file.as_ref().and_then(|f| f.metadata().ok()).and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|age| age < FRESH).unwrap_or(false);
        if fresh {
            if let Some(v) = cached() {
                return Some(v);
            }
        }
        match self.fetch(&url).and_then(|text| serde_json::from_str::<J>(&text).map(|v| (text, v)).map_err(|e| format!("{url} is not a registry item: {e}"))) {
            Ok((text, v)) => {
                if let Some(f) = &file {
                    if let Some(dir) = f.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(f, text);
                }
                Some(v)
            }
            Err(e) => {
                self.last_error = Some(e);
                // Offline, or the registry is down: what was read last time still serves.
                cached()
            }
        }
    }

    fn label(&self) -> String {
        self.template.split("/{name}").next().unwrap_or(&self.template).to_string()
    }
}

/// A folder holding one `<name>.json` per item.
pub struct Folder(pub PathBuf);

impl Source for Folder {
    fn item(&mut self, name: &str) -> Option<J> {
        std::fs::read_to_string(self.0.join(format!("{name}.json"))).ok().and_then(|t| serde_json::from_str(&t).ok())
    }
    fn label(&self) -> String {
        self.0.display().to_string()
    }
}

/// Items held in memory.
#[cfg(test)]
#[derive(Default)]
pub struct Memory(pub HashMap<String, J>);

#[cfg(test)]
impl Source for Memory {
    fn item(&mut self, name: &str) -> Option<J> {
        self.0.get(name).cloned()
    }
    fn label(&self) -> String {
        "memory".into()
    }
}

/// Opens the registry `spec` names: a `{name}` URL, a folder, or a `@namespace` looked up in
/// `components.json` under `project` first, then among the registries known by name.
pub fn open(spec: &str, project: &Path) -> Result<Box<dyn Source>, String> {
    if spec.starts_with("http://") || spec.starts_with("https://") {
        if !spec.contains("{name}") {
            return Err(format!("A registry address needs {{name}} where the item's name goes, e.g. {}", KNOWN[0].1));
        }
        return Ok(Box::new(Web::new(spec.to_string(), vec![])));
    }
    if let Some(ns) = spec.strip_prefix('@').map(|_| spec) {
        let declared = std::fs::read_to_string(project.join("components.json")).ok().and_then(|t| serde_json::from_str::<J>(&t).ok()).map(|j| project_registries(&j)).unwrap_or_default();
        if let Some((url, headers)) = declared.get(ns) {
            return Ok(Box::new(Web::new(url.clone(), headers.clone())));
        }
        return match KNOWN.iter().find(|(n, _)| *n == ns) {
            Some((_, url)) => Ok(Box::new(Web::new(url.to_string(), vec![]))),
            None => Err(format!("No registry is called {ns}: add it under \"registries\" in components.json, or give its address with {{name}} in it")),
        };
    }
    let dir = PathBuf::from(spec);
    if dir.is_dir() {
        return Ok(Box::new(Folder(dir)));
    }
    Err(format!("{spec} is not a registry: give a @namespace, an address with {{name}} in it, or a folder of item files"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_project_declares_its_registries_with_their_headers() {
        std::env::set_var("PLUME_TEST_REGISTRY_TOKEN", "s3cret");
        let got = project_registries(&json!({ "registries": {
            "@acme": "https://acme.com/r/{name}.json",
            "@internal": { "url": "https://internal.acme.com/{name}.json", "headers": { "Authorization": "Bearer ${PLUME_TEST_REGISTRY_TOKEN}" } }
        }}));
        assert_eq!(got["@acme"], ("https://acme.com/r/{name}.json".to_string(), vec![]));
        assert_eq!(got["@internal"].1, vec![("Authorization".to_string(), "Bearer s3cret".to_string())]);
    }
}
