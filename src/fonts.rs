//! Fonts for text layers. A family can come from three places, looked up in this order:
//!
//! 1. the document's own `fonts` list (files imported in the Custom Fonts window, kept beside
//!    the design file, or web addresses);
//! 2. the fonts installed on this computer (scanned once in the background at start);
//! 3. Google Fonts: every family in `assets/google-fonts.txt`. A style is downloaded the first
//!    time a layer uses it and cached on disk, so it works offline afterwards.
//!
//! Faces load on background threads and join egui as named families (`pf:<source>:<weight>:<i>`).
//! Until a face is ready its text is drawn with the built-in font; when it arrives the
//! generation number changes and the canvas lays the text out again.

use eframe::egui::{
    self,
    epaint::text::{FontData, FontDefinitions, VariationCoords},
    FontFamily,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

const GOOGLE: &str = include_str!("../assets/google-fonts.txt");
/// Google families that ship as one variable file: the canvas loads that file and sets
/// only its weight, so every other axis (an optical size, a width) stays at the file's own
/// default. The per-weight files the CSS API hands out are cut at other values (Big Shoulders'
/// at its smallest optical size, about 6% wider), so those families use this file.
const GOOGLE_VARIABLE: &str = include_str!("../assets/google-variable-fonts.txt");

/// Where a family comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Document,
    System,
    Google,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Document => "document",
            Source::System => "system",
            Source::Google => "google",
        }
    }
}

/// One family as the font list shows it.
#[derive(Clone, Debug)]
pub struct Family {
    pub name: String,
    pub source: Source,
    /// sans, serif, display, handwriting, mono (Google's categories); empty when unknown.
    pub category: &'static str,
    /// Weights and italics it has. A variable font lists every weight its range covers.
    pub styles: Vec<(u16, bool)>,
}

/// What a font file says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceInfo {
    pub family: String,
    pub weight: u16,
    pub italic: bool,
    /// The `wght` axis range of a variable font.
    pub wght: Option<(f32, f32)>,
    /// Every variation axis: (tag, min, max).
    pub axes: Vec<(String, f32, f32)>,
}

#[derive(Clone, Debug)]
struct SysFace {
    info: FaceInfo,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    path: PathBuf,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    index: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct DocStyle {
    family: String,
    url: String,
    weight: u16,
    italic: bool,
    wght: Option<(f32, f32)>,
}

#[derive(Clone, Debug)]
#[cfg(not(target_arch = "wasm32"))]
enum Load {
    Google { family: String, weight: u16, italic: bool },
    File { path: PathBuf, index: u32, weight: u16 },
    Url { url: String, weight: u16 },
}

#[derive(Clone, Debug)]
#[cfg(not(target_arch = "wasm32"))]
struct Choice {
    key: String,
    load: Load,
    fake_italic: bool,
}

#[derive(Clone, Debug)]
enum Res {
    Face { key: String, fake_italic: bool },
    Default,
}

type Want = (String, u16, bool);

#[derive(Default)]
struct Reg {
    defs: Option<FontDefinitions>,
    /// The built-in fallback chain every loaded face is followed by.
    fallback: Vec<String>,
    dirty: bool,
    google: Vec<(String, &'static str, Vec<(u16, bool)>)>,
    google_idx: HashMap<String, usize>,
    /// (lower-case family, italic) → (variable file address, its wght range).
    google_vf: HashMap<(String, bool), (String, Option<(f32, f32)>)>,
    system: Option<Vec<SysFace>>,
    sys_rx: Option<mpsc::Receiver<Vec<SysFace>>>,
    doc: Vec<DocStyle>,
    doc_key: String,
    resolved: HashMap<Want, Res>,
    wanted: HashSet<Want>,
    /// In the browser client: styles the desktop app has been asked for and hasn't answered yet.
    asked: HashSet<Want>,
    jobs: HashSet<String>,
    loaded: HashSet<String>,
    failed: HashMap<String, String>,
    tx: Option<mpsc::Sender<(String, Result<FontData, String>)>>,
    rx: Option<mpsc::Receiver<(String, Result<FontData, String>)>>,
    active: HashSet<String>,
    generation: u64,
    ctx: Option<egui::Context>,
    /// The font list, built again when the generation changes.
    list: Option<(u64, Arc<Vec<Family>>)>,
}

fn reg() -> &'static Mutex<Reg> {
    static R: OnceLock<Mutex<Reg>> = OnceLock::new();
    R.get_or_init(|| {
        let mut r = Reg::default();
        for line in GOOGLE.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let mut it = line.split('|');
            let (Some(name), Some(cat), Some(st)) = (it.next(), it.next(), it.next()) else { continue };
            let cat = match cat {
                "r" => "serif",
                "d" => "display",
                "h" => "handwriting",
                "m" => "mono",
                _ => "sans",
            };
            let styles: Vec<(u16, bool)> = st
                .split(',')
                .filter_map(|s| {
                    let it = s.ends_with('i');
                    s.trim_end_matches('i').parse::<u16>().ok().map(|w| (w, it))
                })
                .collect();
            r.google_idx.insert(name.to_lowercase(), r.google.len());
            r.google.push((name.to_string(), cat, styles));
        }
        for line in GOOGLE_VARIABLE.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            let f: Vec<&str> = line.split('|').collect();
            if f.len() < 4 {
                continue;
            }
            let wght = f[3].split(',').find_map(|a| {
                let mut p = a.split(':');
                (p.next() == Some("wght")).then(|| Some((p.next()?.parse::<f32>().ok()?, p.next()?.parse::<f32>().ok()?))).flatten()
            });
            r.google_vf.insert((f[0].to_lowercase(), f[1] == "i"), (f[2].to_string(), wght));
        }
        let (tx, rx) = mpsc::channel();
        r.tx = Some(tx);
        r.rx = Some(rx);
        Mutex::new(r)
    })
}

fn lock() -> std::sync::MutexGuard<'static, Reg> {
    reg().lock().unwrap_or_else(|e| e.into_inner())
}

/// Install the app's base fonts and start scanning the computer's fonts.
pub fn install(ctx: &egui::Context, defs: FontDefinitions) {
    let mut r = lock();
    r.fallback = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    r.defs = Some(defs.clone());
    r.ctx = Some(ctx.clone());
    #[cfg(not(target_arch = "wasm32"))]
    if r.sys_rx.is_none() && r.system.is_none() {
        let (tx, rx) = mpsc::channel();
        r.sys_rx = Some(rx);
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(scan_system());
            c.request_repaint();
        });
    }
    // A browser has no fonts to scan: the desktop app answers for its own (see `frame`).
    #[cfg(target_arch = "wasm32")]
    if r.system.is_none() {
        r.system = Some(Vec::new());
    }
    drop(r);
    ctx.set_fonts(defs);
}

/// In the browser client the interface fonts arrive after the first frame (`rebase`): until
/// then text counts as waiting for its font, so the canvas keeps its loading cover.
#[cfg(target_arch = "wasm32")]
pub fn expect_interface_fonts() {
    lock().asked.insert(interface_fonts());
}

#[cfg(target_arch = "wasm32")]
fn interface_fonts() -> Want {
    ("\u{0}interface".to_string(), 0, false)
}

/// Swap the base font set for another, keeping every face loaded since (each follows the new
/// fallback chain), and lay text out again.
#[cfg(target_arch = "wasm32")]
pub fn rebase(mut defs: FontDefinitions) {
    let mut r = lock();
    let fallback = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some(old) = &r.defs {
        for key in r.loaded.iter() {
            if let Some(data) = old.font_data.get(key) {
                defs.font_data.insert(key.clone(), data.clone());
                let mut list = vec![key.clone()];
                list.extend(fallback.iter().cloned());
                defs.families.insert(FontFamily::Name(key.as_str().into()), list);
            }
        }
    }
    r.fallback = fallback;
    r.defs = Some(defs);
    r.dirty = true;
    r.asked.remove(&interface_fonts());
    r.generation += 1;
    if let Some(ctx) = &r.ctx {
        ctx.request_repaint();
    }
}

/// The family (and whether to slant it by hand) for a text style. Asks for the face when it
/// isn't loaded yet and answers with the built-in font meanwhile.
pub fn face(family: &str, weight: u32, italic: bool) -> (FontFamily, bool) {
    let fam = family.trim();
    if !fam.is_empty() {
        let want: Want = (fam.to_lowercase(), weight.clamp(1, 1000) as u16, italic);
        let mut r = lock();
        match r.resolved.get(&want) {
            Some(Res::Face { key, fake_italic }) => {
                if r.active.contains(key) {
                    return (FontFamily::Name(key.as_str().into()), *fake_italic);
                }
            }
            Some(Res::Default) => {}
            None => {
                r.wanted.insert(want);
            }
        }
    }
    (default_family(fam, weight), italic)
}

/// The built-in stand-in: monospace for code-like names, else the bundled sans in three weights.
fn default_family(family: &str, weight: u32) -> FontFamily {
    let f = family.to_ascii_lowercase();
    if f.contains("mono") || f.contains("code") || f.contains("courier") {
        return FontFamily::Monospace;
    }
    if weight >= 600 {
        FontFamily::Name("w700".into())
    } else if weight >= 500 {
        FontFamily::Name("w500".into())
    } else {
        FontFamily::Proportional
    }
}

/// Changes whenever a face becomes ready (or the document's fonts change): text is measured again.
pub fn generation() -> u64 {
    lock().generation
}

/// Faces are still being found or downloaded.
pub fn busy() -> bool {
    let r = lock();
    r.system.is_none() || !r.jobs.is_empty() || !r.wanted.is_empty() || !r.asked.is_empty()
}

/// Text on screen is still waiting for its font: asked for but not looked up yet, or found
/// but not loaded (or not handed to egui) yet. Faces that failed don't count.
pub fn text_waiting() -> bool {
    let r = lock();
    !r.wanted.is_empty()
        || !r.asked.is_empty()
        || r.resolved.values().any(|v| match v {
            Res::Face { key, .. } => !r.active.contains(key) && !r.failed.contains_key(key),
            Res::Default => false,
        })
}

/// Once a frame, before anything is drawn: take in the document's fonts, finished loads and new
/// requests, and hand the font set to egui when it changed.
pub fn frame(ctx: &egui::Context, doc: &crate::doc::Document) {
    sync_document(doc);
    let mut r = lock();
    r.ctx = Some(ctx.clone());
    // The computer's fonts.
    if let Some(rx) = &r.sys_rx {
        if let Ok(list) = rx.try_recv() {
            r.system = Some(list);
            r.sys_rx = None;
            r.resolved.retain(|_, v| !matches!(v, Res::Default));
            r.generation += 1;
        }
    }
    // Finished loads.
    let mut done = Vec::new();
    if let Some(rx) = &r.rx {
        while let Ok(m) = rx.try_recv() {
            done.push(m);
        }
    }
    for (key, res) in done {
        r.jobs.remove(&key);
        match res {
            Ok(data) => {
                let fb = r.fallback.clone();
                if let Some(defs) = r.defs.as_mut() {
                    defs.font_data.insert(key.clone(), Arc::new(data));
                    let mut list = vec![key.clone()];
                    list.extend(fb);
                    defs.families.insert(FontFamily::Name(key.as_str().into()), list);
                }
                r.loaded.insert(key);
                r.dirty = true;
            }
            Err(e) => {
                eprintln!("font {key}: {e}");
                r.failed.insert(key, e);
                r.generation += 1;
            }
        }
    }
    // In the browser the desktop app chooses and sends the file (`remote_face_done` takes it in).
    #[cfg(target_arch = "wasm32")]
    {
        let wanted: Vec<Want> = r.wanted.drain().collect();
        for w in wanted {
            if !r.resolved.contains_key(&w) && r.asked.insert(w.clone()) {
                crate::client::fetch_face(w);
            }
        }
    }
    // New requests (once the computer's fonts are known, so an installed copy wins).
    #[cfg(not(target_arch = "wasm32"))]
    if r.system.is_some() && !r.wanted.is_empty() {
        let wanted: Vec<Want> = r.wanted.drain().collect();
        for w in wanted {
            let res = match choose(&r, &w.0, w.1, w.2) {
                Some(c) => {
                    if !r.loaded.contains(&c.key) && !r.jobs.contains(&c.key) && !r.failed.contains_key(&c.key) {
                        r.jobs.insert(c.key.clone());
                        spawn_load(c.key.clone(), c.load.clone(), r.tx.clone(), ctx.clone());
                    }
                    Res::Face { key: c.key, fake_italic: c.fake_italic }
                }
                None => Res::Default,
            };
            r.resolved.insert(w, res);
        }
    }
    if r.dirty {
        r.dirty = false;
        if let Some(defs) = r.defs.clone() {
            ctx.set_fonts(defs);
        }
    }
    // Which faces egui can draw right now.
    let now: HashSet<String> = ctx.fonts(|f| {
        f.definitions()
            .families
            .keys()
            .filter_map(|k| match k {
                FontFamily::Name(n) if n.starts_with("pf:") => Some(n.to_string()),
                _ => None,
            })
            .collect()
    });
    if now != r.active {
        r.active = now;
        r.generation += 1;
    }
    if r.system.is_none() || !r.jobs.is_empty() || !r.wanted.is_empty() || !r.asked.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
    }
}

/// A font file as the desktop app hands it to a browser client: what `choose` picked for a
/// style, read (or downloaded) the way a text layer's face is.
#[cfg(not(target_arch = "wasm32"))]
pub struct FaceFile {
    pub key: String,
    pub fake_italic: bool,
    pub index: u32,
    pub weight: u16,
    pub bytes: Arc<Vec<u8>>,
}

/// The font file for a text style, or None when no source has the family (the built-in font
/// stands in). Waits for the scan of the computer's fonts and for a download.
#[cfg(not(target_arch = "wasm32"))]
pub fn face_file(family: &str, weight: u32, italic: bool) -> Result<Option<FaceFile>, String> {
    ensure_system();
    let choice = {
        let r = lock();
        choose(&r, &family.trim().to_lowercase(), weight.clamp(1, 1000) as u16, italic)
    };
    let Some(c) = choice else { return Ok(None) };
    let (bytes, index, weight) = load_bytes(&c.load)?;
    Ok(Some(FaceFile { key: c.key, fake_italic: c.fake_italic, index, weight, bytes }))
}

/// In the browser client: the desktop app's answer for a style. `face` is the registry key,
/// whether to slant by hand, the face's number in its file, the weight to set and the file.
#[cfg(target_arch = "wasm32")]
pub fn remote_face_done(want: (String, u16, bool), face: Result<Option<(String, bool, u32, u16, Vec<u8>)>, String>) {
    let mut r = lock();
    r.asked.remove(&want);
    let res = match face {
        Ok(Some((key, fake_italic, index, weight, bytes))) => {
            if !r.loaded.contains(&key) && !r.jobs.contains(&key) && !r.failed.contains_key(&key) {
                match make_face(Arc::new(bytes), index, weight) {
                    Ok(data) => {
                        r.jobs.insert(key.clone());
                        if let Some(tx) = &r.tx {
                            let _ = tx.send((key.clone(), Ok(data)));
                        }
                    }
                    Err(e) => {
                        r.failed.insert(key.clone(), e);
                    }
                }
            }
            Res::Face { key, fake_italic }
        }
        Ok(None) => Res::Default,
        Err(e) => {
            // The built-in font stands in; the style is asked for again with the next document.
            r.failed.insert(format!("{} {}{}", want.0, want.1, if want.2 { " italic" } else { "" }), e);
            Res::Default
        }
    };
    r.resolved.insert(want, res);
    r.generation += 1;
    if let Some(ctx) = &r.ctx {
        ctx.request_repaint();
    }
}

/// Take in the document's own `fonts` list when it changed.
pub fn sync_document(doc: &crate::doc::Document) {
    let mut r = lock();
    let base = doc.path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let key = format!("{:?}|{}", base, doc.json.get("fonts").map(|v| v.to_string()).unwrap_or_default());
    if key != r.doc_key {
        r.doc_key = key;
        r.doc = doc_styles(doc.json.get("fonts"), base.as_deref());
        r.resolved.clear();
        r.generation += 1;
    }
}

/// Wait for (or run) the scan of this computer's fonts, for answers that need the full list.
pub fn ensure_system() {
    let rx = {
        let mut r = lock();
        if r.system.is_some() {
            return;
        }
        r.sys_rx.take()
    };
    let list = match rx {
        Some(rx) => rx.recv().unwrap_or_default(),
        None => scan_system(),
    };
    let mut r = lock();
    if r.system.is_none() {
        r.system = Some(list);
        r.resolved.retain(|_, v| !matches!(v, Res::Default));
        r.generation += 1;
    }
}

/// The nearest style to (weight, italic): same slant first, then the closest weight (heavier
/// wins a tie above 500, lighter below, as browsers do).
fn nearest(styles: &[(u16, bool)], weight: u16, italic: bool) -> Option<(u16, bool)> {
    let pool: Vec<(u16, bool)> = if styles.iter().any(|s| s.1 == italic) { styles.iter().copied().filter(|s| s.1 == italic).collect() } else { styles.to_vec() };
    pool.into_iter().min_by_key(|(w, _)| {
        let d = (*w as i32 - weight as i32).abs() * 2;
        let lean = if weight > 500 { (*w < weight) as i32 } else { (*w > weight) as i32 };
        d + lean
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn choose(r: &Reg, family: &str, weight: u16, italic: bool) -> Option<Choice> {
    // 1. The document's fonts.
    let docs: Vec<&DocStyle> = r.doc.iter().filter(|d| d.family.to_lowercase() == family).collect();
    if !docs.is_empty() {
        let styles: Vec<(u16, bool)> = docs.iter().map(|d| (d.weight, d.italic)).collect();
        let (w, it) = nearest(&styles, weight, italic)?;
        let d = docs.iter().find(|d| d.weight == w && d.italic == it)?;
        let wanted_w = d.wght.map(|(a, b)| (weight as f32).clamp(a, b) as u16).unwrap_or(d.weight);
        let key = format!("pf:doc:{}:{}:{}", d.url, wanted_w, it as u8);
        let load = if d.url.starts_with("http://") || d.url.starts_with("https://") {
            Load::Url { url: d.url.clone(), weight: wanted_w }
        } else {
            Load::File { path: PathBuf::from(&d.url), index: 0, weight: wanted_w }
        };
        return Some(Choice { key, load, fake_italic: italic && !it });
    }
    // 2. The computer's fonts.
    if let Some(sys) = &r.system {
        let faces: Vec<&SysFace> = sys.iter().filter(|f| f.info.family.to_lowercase() == family).collect();
        if !faces.is_empty() {
            // A variable face covers every weight in its range.
            let var = faces.iter().filter(|f| f.info.italic == italic).find(|f| f.info.wght.map(|(a, b)| (weight as f32) >= a && (weight as f32) <= b).unwrap_or(false));
            let f = match var {
                Some(f) => *f,
                None => {
                    let styles: Vec<(u16, bool)> = faces.iter().map(|f| (f.info.weight, f.info.italic)).collect();
                    let (w, it) = nearest(&styles, weight, italic)?;
                    faces.iter().find(|f| f.info.weight == w && f.info.italic == it)?
                }
            };
            let wanted_w = f.info.wght.map(|(a, b)| (weight as f32).clamp(a, b) as u16).unwrap_or(f.info.weight);
            let key = format!("pf:sys:{}#{}:{}:{}", f.path.display(), f.index, wanted_w, f.info.italic as u8);
            return Some(Choice { key, load: Load::File { path: f.path.clone(), index: f.index, weight: wanted_w }, fake_italic: italic && !f.info.italic });
        }
    }
    // 3. Google Fonts.
    let i = *r.google_idx.get(family)?;
    let (name, _, styles) = &r.google[i];
    let (w, it) = nearest(styles, weight, italic)?;
    if let Some((url, wght)) = r.google_vf.get(&(family.to_string(), it)) {
        let wanted_w = wght.map(|(a, b)| (weight as f32).clamp(a, b) as u16).unwrap_or(w);
        let key = format!("pf:gv:{}:{}:{}", name, wanted_w, it as u8);
        return Some(Choice { key, load: Load::Url { url: url.clone(), weight: wanted_w }, fake_italic: italic && !it });
    }
    let key = format!("pf:g:{}:{}:{}", name, w, it as u8);
    Some(Choice { key, load: Load::Google { family: name.clone(), weight: w, italic: it }, fake_italic: italic && !it })
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_load(key: String, load: Load, tx: Option<mpsc::Sender<(String, Result<FontData, String>)>>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let res = load_bytes(&load).and_then(|(bytes, index, weight)| make_face(bytes, index, weight));
        if let Some(tx) = tx {
            let _ = tx.send((key, res));
        }
        ctx.request_repaint();
    });
}

/// The font file a choice points at, its face number in that file and the weight wanted of it.
#[cfg(not(target_arch = "wasm32"))]
fn load_bytes(load: &Load) -> Result<(Arc<Vec<u8>>, u32, u16), String> {
    Ok(match load {
        Load::Google { family, weight, italic } => (google_file(family, *weight, *italic)?, 0, *weight),
        Load::File { path, index, weight } => (read_shared(path)?, *index, *weight),
        Load::Url { url, weight } => (Arc::new(url_file(url)?) as Arc<Vec<u8>>, 0, *weight),
    })
}

/// A face egui can draw from a font file, a variable font set to the weight.
fn make_face(bytes: Arc<Vec<u8>>, index: u32, weight: u16) -> Result<FontData, String> {
    let blob: egui::epaint::text::Blob = bytes;
    let mut data = FontData::from_blob(blob, index);
    // Check egui can read it before handing it over.
    let axes = data.variation_axes();
    if !face_parses(data.bytes(), index) {
        return Err("not a font egui can draw".into());
    }
    if let Some(ax) = axes.iter().find(|a| a.tag == egui::epaint::text::Tag::new(b"wght")) {
        let v = (weight as f32).clamp(ax.range.min, ax.range.max);
        let mut t = data.tweak.clone();
        t.coords = VariationCoords::new([("wght", v)]);
        data = data.tweak(t);
    }
    Ok(data)
}

fn face_parses(bytes: &[u8], index: u32) -> bool {
    describe_bytes(bytes, index).is_some()
}

/// Font files are read once and shared between the weights cut from them.
#[cfg(not(target_arch = "wasm32"))]
fn read_shared(path: &Path) -> Result<Arc<Vec<u8>>, String> {
    static FILES: OnceLock<Mutex<HashMap<PathBuf, Arc<Vec<u8>>>>> = OnceLock::new();
    let m = FILES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(b) = m.lock().unwrap_or_else(|e| e.into_inner()).get(path) {
        return Ok(b.clone());
    }
    let raw = std::fs::read(path).map_err(|e| format!("couldn't read {}: {e}", path.display()))?;
    let b = Arc::new(to_sfnt(raw)?);
    m.lock().unwrap_or_else(|e| e.into_inner()).insert(path.to_path_buf(), b.clone());
    Ok(b)
}

/// WOFF and WOFF2 files unpacked to plain TrueType/OpenType; others as they are.
pub fn to_sfnt(raw: Vec<u8>) -> Result<Vec<u8>, String> {
    match raw.get(0..4) {
        Some(b"wOFF") => wuff::decompress_woff1(&raw).map_err(|e| format!("bad WOFF file: {e:?}")),
        Some(b"wOF2") => wuff::decompress_woff2(&raw).map_err(|e| format!("bad WOFF2 file: {e:?}")),
        _ => Ok(raw),
    }
}

// ------------------------------------------------------------------ downloads

#[cfg(not(target_arch = "wasm32"))]
pub fn cache_dir() -> Option<PathBuf> {
    if let Ok(x) = std::env::var("XDG_CACHE_HOME") {
        if !x.is_empty() {
            return Some(PathBuf::from(x).join("plume"));
        }
    }
    if let Ok(a) = std::env::var("LOCALAPPDATA") {
        return Some(PathBuf::from(a).join("plume").join("cache"));
    }
    let home = std::env::var("HOME").ok()?;
    if cfg!(target_os = "macos") {
        return Some(PathBuf::from(home).join("Library").join("Caches").join("plume"));
    }
    Some(PathBuf::from(home).join(".cache").join("plume"))
}

#[cfg(not(target_arch = "wasm32"))]
fn http() -> ureq::Agent {
    ureq::Agent::config_builder().http_status_as_error(false).timeout_global(Some(std::time::Duration::from_secs(60))).build().into()
}

#[cfg(not(target_arch = "wasm32"))]
fn slug(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect()
}

/// One style of a Google family as a TrueType file, from the disk cache or downloaded into it.
/// The CSS API answers an old browser with `.ttf` links (a newer one gets WOFF2), one static
/// file per weight even for variable families.
#[cfg(not(target_arch = "wasm32"))]
fn google_file(family: &str, weight: u16, italic: bool) -> Result<Arc<Vec<u8>>, String> {
    let dir = cache_dir().ok_or("no cache folder")?.join("fonts").join("google").join(slug(family));
    let file = dir.join(format!("{weight}{}.ttf", if italic { "i" } else { "" }));
    if let Ok(b) = std::fs::read(&file) {
        return Ok(Arc::new(b));
    }
    let agent = http();
    let fam = family.replace(' ', "+");
    let css_url = format!("https://fonts.googleapis.com/css2?family={fam}:ital,wght@{},{weight}", italic as u8);
    let mut resp = agent.get(&css_url).header("User-Agent", "Mozilla/4.0").call().map_err(|e| format!("couldn't reach Google Fonts: {e}"))?;
    if resp.status().as_u16() >= 400 {
        return Err(format!("Google Fonts answered {} for {family} {weight}", resp.status().as_u16()));
    }
    let css = resp.body_mut().read_to_string().map_err(|e| e.to_string())?;
    let url = css.split("url(").nth(1).and_then(|s| s.split(')').next()).ok_or("Google Fonts sent no file")?.trim_matches(|c| c == '\'' || c == '"').to_string();
    let mut r = agent.get(&url).call().map_err(|e| format!("couldn't download {family}: {e}"))?;
    if r.status().as_u16() >= 400 {
        return Err(format!("download of {family} failed ({})", r.status().as_u16()));
    }
    let bytes = to_sfnt(r.body_mut().with_config().limit(32 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?)?;
    let _ = std::fs::create_dir_all(&dir);
    let tmp = dir.join(format!(".{weight}{}.part", if italic { "i" } else { "" }));
    if std::fs::write(&tmp, &bytes).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
    Ok(Arc::new(bytes))
}

/// A font a document points at on the web, cached by its address.
#[cfg(not(target_arch = "wasm32"))]
pub fn url_file(url: &str) -> Result<Vec<u8>, String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let dir = cache_dir().ok_or("no cache folder")?.join("fonts").join("web");
    let file = dir.join(format!("{:016x}", h.finish()));
    if let Ok(b) = std::fs::read(&file) {
        return to_sfnt(b);
    }
    let mut r = http().get(url).call().map_err(|e| format!("couldn't download {url}: {e}"))?;
    if r.status().as_u16() >= 400 {
        return Err(format!("download of {url} failed ({})", r.status().as_u16()));
    }
    let raw = r.body_mut().with_config().limit(32 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())?;
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&file, &raw);
    to_sfnt(raw)
}

/// In the browser client font files come from the desktop app, which has the disk cache.
#[cfg(target_arch = "wasm32")]
pub fn url_file(_url: &str) -> Result<Vec<u8>, String> {
    Err("font files are fetched by the desktop app".into())
}

// ------------------------------------------------------------------ the document's fonts

/// Where a document font's `url` points: web addresses as they are, `file://` and relative paths
/// as files (relative to the design file's folder).
pub fn resolve_url(url: &str, base: Option<&Path>) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        return url.to_string();
    }
    let p = url.strip_prefix("file://").unwrap_or(url);
    let path = PathBuf::from(p);
    if path.is_absolute() {
        return path.display().to_string();
    }
    match base {
        Some(b) => b.join(path).display().to_string(),
        None => path.display().to_string(),
    }
}

fn doc_styles(v: Option<&Value>, base: Option<&Path>) -> Vec<DocStyle> {
    let mut out = Vec::new();
    for f in v.and_then(|v| v.as_array()).into_iter().flatten() {
        let Some(name) = f.get("name").and_then(|n| n.as_str()) else { continue };
        for s in f.get("styles").and_then(|s| s.as_array()).into_iter().flatten() {
            let Some(url) = s.get("url").and_then(|u| u.as_str()).filter(|u| !u.is_empty()) else { continue };
            let wght = s.get("axes").and_then(|a| a.as_array()).and_then(|a| {
                a.iter().find(|x| x.get("tag").and_then(|t| t.as_str()) == Some("wght")).and_then(|x| Some((x.get("start")?.as_f64()? as f32, x.get("end")?.as_f64()? as f32)))
            });
            out.push(DocStyle {
                family: name.to_string(),
                url: resolve_url(url, base),
                weight: s.get("weight").and_then(|w| w.as_u64()).unwrap_or(400) as u16,
                italic: s.get("italic").and_then(|i| i.as_bool()).unwrap_or(false),
                wght,
            });
        }
    }
    out
}

/// Read a font file (TrueType, OpenType, WOFF or WOFF2) and say what it is.
pub fn inspect_file(path: &Path) -> Result<FaceInfo, String> {
    let raw = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let bytes = to_sfnt(raw)?;
    describe_bytes(&bytes, 0).ok_or_else(|| "Not a font file".to_string())
}

/// A downloaded web font, the same way.
pub fn inspect_url(url: &str) -> Result<FaceInfo, String> {
    let bytes = url_file(url)?;
    describe_bytes(&bytes, 0).ok_or_else(|| "Not a font file".to_string())
}

// ------------------------------------------------------------------ the font list

/// Every family the font list offers: the document's, the computer's and Google's, by name.
pub fn families() -> Arc<Vec<Family>> {
    let mut r = lock();
    if let Some((g, l)) = &r.list {
        if *g == r.generation {
            return l.clone();
        }
    }
    let l = Arc::new(build_families(&r));
    r.list = Some((r.generation, l.clone()));
    l
}

fn build_families(r: &Reg) -> Vec<Family> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<Family> = Vec::new();
    let mut docs: Vec<Family> = Vec::new();
    for d in &r.doc {
        match docs.iter_mut().find(|f| f.name == d.family) {
            Some(f) => f.styles.push((d.weight, d.italic)),
            None => docs.push(Family { name: d.family.clone(), source: Source::Document, category: "", styles: vec![(d.weight, d.italic)] }),
        }
    }
    for f in docs {
        seen.insert(f.name.to_lowercase());
        out.push(f);
    }
    let mut sys: Vec<Family> = Vec::new();
    for f in r.system.iter().flatten() {
        let lower = f.info.family.to_lowercase();
        if seen.contains(&lower) && !sys.iter().any(|s| s.name.to_lowercase() == lower) {
            continue;
        }
        let styles: Vec<(u16, bool)> = match f.info.wght {
            Some((a, b)) => (1..=9u16).map(|k| k * 100).filter(|w| (*w as f32) >= a && (*w as f32) <= b).map(|w| (w, f.info.italic)).collect(),
            None => vec![(f.info.weight, f.info.italic)],
        };
        match sys.iter_mut().find(|s| s.name.to_lowercase() == lower) {
            Some(s) => s.styles.extend(styles),
            None => sys.push(Family { name: f.info.family.clone(), source: Source::System, category: "", styles }),
        }
    }
    for f in &mut sys {
        f.styles.sort();
        f.styles.dedup();
        if let Some(i) = r.google_idx.get(&f.name.to_lowercase()) {
            f.category = r.google[*i].1;
        }
        seen.insert(f.name.to_lowercase());
    }
    out.extend(sys);
    for (name, cat, styles) in &r.google {
        if !seen.contains(&name.to_lowercase()) {
            out.push(Family { name: name.clone(), source: Source::Google, category: cat, styles: styles.clone() });
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// The weights a family has (upright and italic merged), when it is known.
pub fn weights_for(family: &str) -> Option<Vec<u16>> {
    let lower = family.trim().to_lowercase();
    let all = families();
    let f = all.iter().find(|f| f.name.to_lowercase() == lower)?;
    let mut w: Vec<u16> = f.styles.iter().map(|s| s.0).collect();
    w.sort();
    w.dedup();
    (!w.is_empty()).then_some(w)
}

/// Where a family name would come from, if anywhere.
pub fn source_of(family: &str) -> Option<Source> {
    let lower = family.trim().to_lowercase();
    families().iter().find(|f| f.name.to_lowercase() == lower).map(|f| f.source)
}

/// Families whose name contains `query` (any case), best first: exact, then prefix, then the rest.
pub fn search(query: &str, category: Option<&str>, limit: usize) -> Vec<Family> {
    let q = query.trim().to_lowercase();
    let mut v: Vec<Family> = families().iter().cloned().filter(|f| f.name.to_lowercase().contains(&q)).filter(|f| category.map(|c| f.category == c).unwrap_or(true)).collect();
    v.sort_by_key(|f| {
        let n = f.name.to_lowercase();
        (if n == q { 0 } else if n.starts_with(&q) { 1 } else { 2 }, n.len())
    });
    v.truncate(limit);
    v
}

/// The Google Fonts stylesheet address for the Google styles among `used` (family, weight,
/// italic): families sorted by name; a family with a
/// variable font asks for its whole weight range (`wght@100..900`), others for the nearest
/// weights it has, as the canvas draws them; `ital,wght` with `0,`/`1,` pairs only when an
/// italic is used. The query is encoded like a URLSearchParams (`:` as `%3A`, `@` as `%40`...).
/// Families found in the document or on this computer are left out.
pub fn google_css_url(used: &[(String, u16, bool)]) -> Option<String> {
    let r = lock();
    let mut fams: Vec<(String, Vec<(u16, bool)>)> = Vec::new();
    for (fam, w, it) in used {
        let lower = fam.trim().to_lowercase();
        if r.doc.iter().any(|d| d.family.to_lowercase() == lower) || r.system.iter().flatten().any(|f| f.info.family.to_lowercase() == lower) {
            continue;
        }
        let Some(i) = r.google_idx.get(&lower) else { continue };
        let (name, _, styles) = &r.google[*i];
        let Some(st) = nearest(styles, *w, *it) else { continue };
        match fams.iter_mut().find(|f| &f.0 == name) {
            Some(f) => {
                if !f.1.contains(&st) {
                    f.1.push(st)
                }
            }
            None => fams.push((name.clone(), vec![st])),
        }
    }
    if fams.is_empty() {
        return None;
    }
    fams.sort_by(|a, b| a.0.cmp(&b.0));
    let range = |name: &str, it: bool| -> Option<String> {
        let (_, wr) = r.google_vf.get(&(name.to_lowercase(), it))?;
        wr.map(|(a, b)| format!("{}..{}", a.round() as i32, b.round() as i32))
    };
    let enc = |s: &str| s.replace(' ', "+").replace(':', "%3A").replace('@', "%40").replace(',', "%2C").replace(';', "%3B");
    let parts: Vec<String> = fams
        .into_iter()
        .map(|(name, st)| {
            let italic = st.iter().any(|s| s.1);
            let mut specs: Vec<(u8, f32, String)> = Vec::new();
            for (w, it) in &st {
                let wpart = range(&name, *it).unwrap_or_else(|| w.to_string());
                let lead: f32 = wpart.split("..").next().and_then(|v| v.parse().ok()).unwrap_or(*w as f32);
                let spec = if italic { format!("{},{wpart}", *it as u8) } else { wpart };
                if !specs.iter().any(|s| s.2 == spec) {
                    specs.push((*it as u8, lead, spec));
                }
            }
            specs.sort_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap_or(std::cmp::Ordering::Equal));
            let axes = if italic { "ital,wght" } else { "wght" };
            let list: Vec<String> = specs.into_iter().map(|s| s.2).collect();
            format!("family={}", enc(&format!("{name}:{axes}@{}", list.join(";"))))
        })
        .collect();
    Some(format!("https://fonts.googleapis.com/css2?{}&display=swap", parts.join("&")))
}

// ------------------------------------------------------------------ the computer's fonts

fn font_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    let home = std::env::var("HOME").ok().map(PathBuf::from);
    if cfg!(target_os = "windows") {
        let win = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        v.push(PathBuf::from(win).join("Fonts"));
        if let Ok(l) = std::env::var("LOCALAPPDATA") {
            v.push(PathBuf::from(l).join("Microsoft").join("Windows").join("Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        v.push("/System/Library/Fonts".into());
        v.push("/Library/Fonts".into());
        if let Some(h) = &home {
            v.push(h.join("Library").join("Fonts"));
        }
    } else {
        v.push("/usr/share/fonts".into());
        v.push("/usr/local/share/fonts".into());
        if let Ok(x) = std::env::var("XDG_DATA_HOME") {
            v.push(PathBuf::from(x).join("fonts"));
        }
        if let Some(h) = &home {
            v.push(h.join(".local").join("share").join("fonts"));
            v.push(h.join(".fonts"));
        }
    }
    v
}

fn scan_system() -> Vec<SysFace> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for d in font_dirs() {
        walk(&d, 0, &mut out, &mut seen);
    }
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<SysFace>, seen: &mut HashSet<PathBuf>) {
    if depth > 8 || out.len() > 20000 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() || (ft.is_symlink() && p.is_dir()) {
            walk(&p, depth + 1, out, seen);
            continue;
        }
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc") {
            continue;
        }
        let real = std::fs::canonicalize(&p).unwrap_or(p.clone());
        if !seen.insert(real) {
            continue;
        }
        let Ok(mut f) = std::fs::File::open(&p) else { continue };
        let mut read = |off: u64, len: usize| -> Option<Vec<u8>> {
            f.seek(SeekFrom::Start(off)).ok()?;
            let mut b = vec![0u8; len];
            f.read_exact(&mut b).ok()?;
            Some(b)
        };
        for (index, off) in face_offsets(&mut read).into_iter().enumerate() {
            if let Some(info) = describe(&mut read, off) {
                if info.family.starts_with('.') || info.family.is_empty() {
                    continue;
                }
                out.push(SysFace { info, path: p.clone(), index: index as u32 });
            }
        }
    }
}

// ------------------------------------------------------------------ reading font headers

fn be16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(o)?, *b.get(o + 1)?]))
}

fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*b.get(o)?, *b.get(o + 1)?, *b.get(o + 2)?, *b.get(o + 3)?]))
}

fn fixed(b: &[u8], o: usize) -> Option<f32> {
    Some(be32(b, o)? as i32 as f32 / 65536.0)
}

/// Where each face of a file starts (a collection holds several).
fn face_offsets(read: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>) -> Vec<u64> {
    let Some(h) = read(0, 12) else { return vec![] };
    if &h[0..4] == b"ttcf" {
        let n = be32(&h, 8).unwrap_or(0).min(64) as usize;
        let Some(t) = read(12, n * 4) else { return vec![] };
        return (0..n).filter_map(|i| be32(&t, i * 4).map(|o| o as u64)).collect();
    }
    if matches!(&h[0..4], [0, 1, 0, 0] | b"OTTO" | b"true") {
        return vec![0];
    }
    vec![]
}

fn describe_bytes(bytes: &[u8], index: u32) -> Option<FaceInfo> {
    let mut read = |off: u64, len: usize| -> Option<Vec<u8>> {
        let s = off as usize;
        bytes.get(s..s.checked_add(len)?).map(|b| b.to_vec())
    };
    let offs = face_offsets(&mut read);
    let off = *offs.get(index as usize)?;
    describe(&mut read, off)
}

/// The family, weight, slant and variation axes of the face at `off`, from its `name`, `OS/2`
/// and `fvar` tables only.
fn describe(read: &mut dyn FnMut(u64, usize) -> Option<Vec<u8>>, off: u64) -> Option<FaceInfo> {
    let h = read(off, 12)?;
    let n = be16(&h, 4)? as usize;
    if n == 0 || n > 512 {
        return None;
    }
    let dir = read(off + 12, n * 16)?;
    let mut tables: HashMap<[u8; 4], (u64, usize)> = HashMap::new();
    for i in 0..n {
        let o = i * 16;
        let tag: [u8; 4] = dir.get(o..o + 4)?.try_into().ok()?;
        tables.insert(tag, (be32(&dir, o + 8)? as u64, be32(&dir, o + 12)? as usize));
    }
    let (no, nl) = *tables.get(b"name")?;
    let name = read(no, nl.min(1 << 20))?;
    let family = name_string(&name, 16).or_else(|| name_string(&name, 1))?;
    let sub = name_string(&name, 17).or_else(|| name_string(&name, 2)).unwrap_or_default().to_lowercase();
    let (mut weight, mut italic) = (400u16, false);
    if let Some(&(oo, ol)) = tables.get(b"OS/2") {
        if let Some(os2) = read(oo, ol.min(128)) {
            weight = be16(&os2, 4).unwrap_or(400).clamp(1, 1000);
            let sel = be16(&os2, 62).unwrap_or(0);
            italic = sel & 1 != 0 || sel & (1 << 9) != 0;
        }
    }
    if sub.contains("italic") || sub.contains("oblique") {
        italic = true;
    }
    let mut axes = Vec::new();
    if let Some(&(fo, fl)) = tables.get(b"fvar") {
        if let Some(fv) = read(fo, fl.min(1 << 16)) {
            let ao = be16(&fv, 4).unwrap_or(16) as usize;
            let count = be16(&fv, 8).unwrap_or(0) as usize;
            let size = be16(&fv, 10).unwrap_or(20) as usize;
            for i in 0..count.min(64) {
                let o = ao + i * size;
                let Some(tag) = fv.get(o..o + 4) else { break };
                let (Some(min), Some(max)) = (fixed(&fv, o + 4), fixed(&fv, o + 12)) else { break };
                let hidden = be16(&fv, o + 16).unwrap_or(0) & 1 != 0;
                if !hidden {
                    axes.push((String::from_utf8_lossy(tag).to_string(), min, max));
                }
            }
        }
    }
    let wght = axes.iter().find(|a| a.0 == "wght").map(|a| (a.1, a.2));
    Some(FaceInfo { family: family.trim().to_string(), weight, italic, wght, axes })
}

/// A name-table string: Windows/Unicode English first, then any Unicode one, then Mac Roman.
fn name_string(t: &[u8], id: u16) -> Option<String> {
    let count = be16(t, 2)? as usize;
    let storage = be16(t, 4)? as usize;
    let mut best: Option<(u8, String)> = None;
    for i in 0..count {
        let o = 6 + i * 12;
        let (Some(pid), Some(lang), Some(nid), Some(len), Some(off)) = (be16(t, o), be16(t, o + 4), be16(t, o + 6), be16(t, o + 8), be16(t, o + 10)) else { break };
        if nid != id {
            continue;
        }
        let Some(raw) = t.get(storage + off as usize..storage + off as usize + len as usize) else { continue };
        let (rank, s) = match pid {
            3 | 0 => {
                let u: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                (if lang == 0x409 || pid == 0 { 0 } else { 1 }, String::from_utf16_lossy(&u))
            }
            1 => (2, raw.iter().map(|&b| if b < 128 { b as char } else { '?' }).collect()),
            _ => continue,
        };
        if s.trim().is_empty() {
            continue;
        }
        if best.as_ref().map(|b| rank < b.0).unwrap_or(true) {
            best = Some((rank, s));
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_weight_follows_css() {
        let s = [(300, false), (400, false), (700, false), (400, true)];
        assert_eq!(nearest(&s, 400, false), Some((400, false)));
        assert_eq!(nearest(&s, 600, false), Some((700, false)));
        assert_eq!(nearest(&s, 350, false), Some((300, false)));
        assert_eq!(nearest(&s, 700, true), Some((400, true)));
    }

    #[test]
    fn google_catalogue_reads() {
        let r = lock();
        assert!(r.google.len() > 1500);
        let i = r.google_idx["big shoulders stencil"];
        assert!(r.google[i].2.contains(&(800, false)));
        assert_eq!(r.google[r.google_idx["jetbrains mono"]].1, "mono");
    }

    #[test]
    fn google_stylesheet_lists_the_used_styles() {
        // Variable families ask for their whole range, others for the weights used, by name.
        let url = google_css_url(&[("JetBrains Mono".into(), 700, false), ("Big Shoulders Stencil".into(), 800, false), ("Big Shoulders Stencil".into(), 900, false), ("Barlow Condensed".into(), 700, false), ("Nope Sans".into(), 400, false)]).unwrap();
        assert_eq!(url, "https://fonts.googleapis.com/css2?family=Barlow+Condensed%3Awght%40700&family=Big+Shoulders+Stencil%3Awght%40100..900&family=JetBrains+Mono%3Awght%40100..800&display=swap");
        // A missing italic falls back to the upright style, as on the canvas.
        let url = google_css_url(&[("Barlow Condensed".into(), 700, false), ("Barlow Condensed".into(), 600, true)]).unwrap();
        assert!(url.contains("ital%2Cwght%400%2C700%3B1%2C600"), "{url}");
        assert!(google_css_url(&[("Nope Sans".into(), 400, false)]).is_none());
    }

    #[test]
    fn relative_urls_resolve_beside_the_file() {
        assert_eq!(resolve_url("fonts/a.ttf", Some(Path::new("/tmp/x"))), "/tmp/x/fonts/a.ttf");
        assert_eq!(resolve_url("file:///abs/a.ttf", Some(Path::new("/tmp/x"))), "/abs/a.ttf");
        assert_eq!(resolve_url("https://e.com/a.woff2", None), "https://e.com/a.woff2");
    }

    #[test]
    fn reads_a_system_font_header() {
        // Any installed TrueType face will do; skip quietly on machines without one.
        let faces = scan_system();
        if let Some(f) = faces.first() {
            assert!(!f.info.family.is_empty());
            assert!(f.info.weight >= 1 && f.info.weight <= 1000);
        }
    }
}
