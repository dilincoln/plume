//! Turns a shadcn-style component registry into a Plume library document.
//!
//! `plume --library @shadcn -o shadcn.plm` reads the registry (see [`source`]), runs each
//! component's source and example as a first paint ([`eval`], with [`radix`] standing in for
//! the headless parts), reads the Tailwind classes that come out ([`tailwind`]) into Plume
//! layers ([`nodes`]), and gathers them with the theme into one document ([`library`]). [`aliases`]
//! maps the ids of other tools' libraries onto the ones this builds.
pub mod aliases;
pub mod color;
pub mod eval;
pub mod library;
pub mod nodes;
pub mod pencil;
pub mod radix;
pub mod source;
pub mod tailwind;
pub mod tsx;

use std::path::PathBuf;

pub const USAGE: &str = "plume --library --translate their.lib.pen [-o out.plm] [--dictionary ids.json]\n               write a library drawn in Pencil as a Plume one: the same document with ids that say what\n               each layer is, and the dictionary from their ids to ours. Plume ships the pair, so a\n               document that imports their library opens as it is\nplume --library [REGISTRY] [-o out.plm] [--only item[,item...]] [--adopt design.pen]\n               build a component library from a shadcn-style registry: a @namespace (@shadcn by default,\n               or one from ./components.json), an address with {name} in it, or a folder of item files.\n               --adopt writes, instead, a copy of a document drawn with another tool's library of the\n               same registry (Pencil's shadcn one), standing on this library; the document is left as it is";

/// The `--library` command. Returns the process's exit code.
pub fn cli(args: &[String]) -> i32 {
    let mut spec: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut opts = library::Options::default();
    let mut adopt: Option<PathBuf> = None;
    let (mut theirs, mut dictionary): (Option<PathBuf>, Option<PathBuf>) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-o" | "--out" => out = it.next().map(PathBuf::from),
            "--adopt" => match it.next() {
                Some(p) => adopt = Some(PathBuf::from(p)),
                None => {
                    eprintln!("--adopt needs the document to adopt\n{USAGE}");
                    return 2;
                }
            },
            "--translate" => match it.next() {
                Some(p) => theirs = Some(PathBuf::from(p)),
                None => {
                    eprintln!("--translate needs the library to translate\n{USAGE}");
                    return 2;
                }
            },
            "--dictionary" => dictionary = it.next().map(PathBuf::from),
            "--only" => opts.only = it.next().map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()).unwrap_or_default(),
            other if spec.is_none() && !other.starts_with('-') => spec = Some(other.to_string()),
            other => {
                eprintln!("--library does not take {other}\n{USAGE}");
                return 2;
            }
        }
    }
    if let Some(theirs) = theirs {
        if adopt.is_some() {
            eprintln!("--translate does not take --adopt: a document that imports the library opens as it is\n{USAGE}");
            return 2;
        }
        return translated(&theirs, out, dictionary);
    }
    let spec = spec.unwrap_or_else(|| source::DEFAULT.to_string());
    let project = std::env::current_dir().unwrap_or_default();
    let mut src = match source::open(&spec, &project) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    // Registries built on shadcn use its theme without shipping one.
    let lender = if spec == source::DEFAULT { None } else { source::open(source::DEFAULT, &project).ok() };
    let built = library::build(src.as_mut(), lender, &opts, &mut |item| eprintln!("  {item}"));
    let (doc, report) = match built {
        Ok(b) => b,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if let Some(theirs) = adopt {
        let mut library = crate::doc::Document { json: doc, path: None };
        place(&mut library);
        let Some(aliases) = aliases::Aliases::for_registry(&spec).into_iter().find(|a| imports(&theirs).contains(&a.from)) else {
            eprintln!("{} imports no library that {spec} is known to stand for", theirs.display());
            return 1;
        };
        return adopted(&theirs, out, &aliases, &library);
    }
    let out = out.unwrap_or_else(|| PathBuf::from(format!("{}.lib.{}", spec.trim_start_matches('@').chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect::<String>(), crate::doc::EXT)));
    let mut document = crate::doc::Document { json: doc, path: None };
    place(&mut document);
    if let Err(e) = document.save_to(&out) {
        eprintln!("{e}");
        return 1;
    }
    println!("{}: {} components from {} items", out.display(), report.components, report.items);
    for (item, why) in &report.skipped {
        println!("  skipped {item}: {why}");
    }
    // Dictionaries from other tools' libraries name this library's ids: say when one fell behind.
    if opts.only.is_empty() {
        for a in aliases::Aliases::for_registry(&spec) {
            let stale = a.stale(document.children());
            println!("  {}: {} of its {} components have one of ours standing for them{}", a.from, a.mapped(), a.components.len(), if stale.is_empty() { String::new() } else { format!("; ids no longer in the library: {}", stale.join(", ")) });
        }
    }
    if !report.unknown.is_empty() {
        let shown: Vec<String> = report.unknown.iter().take(30).map(|(c, n)| format!("{c} ({n})")).collect();
        println!("  classes not understood ({} in all): {}", report.unknown.len(), shown.join(", "));
    }
    0
}

/// Puts the library's components where they do not overlap, from the sizes they really take
/// once laid out (most hug their content, so the document alone does not say).
fn place(document: &mut crate::doc::Document) {
    use eframe::egui;
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    // Nothing draws this frame; it only makes the fonts ready to measure text with.
    ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    let sizes: std::collections::HashMap<String, (f32, f32)> = {
        let theme = document.themes().into_iter().filter_map(|(axis, values)| Some((axis, values.first()?.clone()))).collect();
        let mut bc = crate::model::BuildCtx::new(document);
        let mut tree = bc.build_list(document.children(), &theme, None, 0);
        let mut measure = |t: &crate::model::TextSpec, wrap: Option<f32>| crate::render::measure_text(&ctx, t, wrap);
        crate::layout::Layouter::new(&mut measure).layout_roots(&mut tree);
        tree.iter().filter_map(|n| Some((n.doc_id.clone()?, (n.size.x, n.size.y)))).collect()
    };
    library::arrange(document.children_mut(), &|n| n.get("id").and_then(|i| i.as_str()).and_then(|i| sizes.get(i)).copied().unwrap_or((180.0, 120.0)));
}

/// The libraries a document imports, as it names them (`pencil:shadcn.lib.pen`).
fn imports(document: &std::path::Path) -> Vec<String> {
    let json = crate::doc::Document::load(document).map(|d| d.json).unwrap_or_default();
    json.get("imports").and_then(|i| i.as_object()).into_iter().flatten().filter_map(|(_, v)| v.as_str().map(String::from)).collect()
}

/// `--translate`: a library drawn in Pencil written as a Plume one, with the dictionary from
/// their ids to ours beside it.
fn translated(theirs: &std::path::Path, out: Option<PathBuf>, dictionary: Option<PathBuf>) -> i32 {
    let file = theirs.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let name = crate::doc::stem(&file).trim_end_matches(".lib").to_string();
    let source = match crate::doc::Document::load(theirs) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let t = match pencil::translate(&source.json, &format!("pencil:{file}"), &format!("pencil-{name}")) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{}: {e}", theirs.display());
            return 1;
        }
    };
    let mut library = crate::doc::Document { json: t.library, path: None };
    let out = out.unwrap_or_else(|| PathBuf::from(format!("pencil-{name}.lib.{}", crate::doc::EXT)));
    let dictionary = dictionary.unwrap_or_else(|| out.with_file_name(format!("pencil-{name}.ids.json")));
    let same = |a: &std::path::Path, b: &std::path::Path| a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b);
    if same(&out, theirs) || same(&dictionary, theirs) {
        eprintln!("{} is the library being translated: give the copy another name with -o", theirs.display());
        return 2;
    }
    let text = serde_json::to_string_pretty(&t.dictionary).unwrap_or_default();
    if let Err(e) = library.save_to(&out).and_then(|_| std::fs::write(&dictionary, text + "\n").map_err(|e| format!("Could not save {}: {e}", dictionary.display()))) {
        eprintln!("{e}");
        return 1;
    }
    println!("{}: {} with nothing but the ids changed, {} components", out.display(), theirs.display(), t.dictionary["components"].as_object().map_or(0, |c| c.len()));
    println!("{}: {} of their ids and ours", dictionary.display(), t.dictionary["components"].as_object().map_or(0, |c| c.len()) + t.dictionary["layers"].as_object().map_or(0, |c| c.len()));
    0
}

/// The `--adopt` half of the command: `theirs` written again as a document standing on
/// `library`. The file itself is only read.
fn adopted(theirs: &std::path::Path, out: Option<PathBuf>, aliases: &aliases::Aliases, library: &crate::doc::Document) -> i32 {
    let mut document = match crate::doc::Document::load(theirs) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let name = theirs.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let out = out.unwrap_or_else(|| PathBuf::from(format!("{}.{}", crate::doc::stem(&name), crate::doc::EXT)));
    let same = |a: &std::path::Path, b: &std::path::Path| a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(a, b)| a == b);
    if same(&out, theirs) {
        eprintln!("{} is the document being adopted: give the copy another name with -o", out.display());
        return 2;
    }
    let lost = aliases.adopt(&mut document.json, &library.json);
    if let Err(e) = document.save_to(&out) {
        eprintln!("{e}");
        return 1;
    }
    println!("{}: {} standing on the {} library instead of {}", out.display(), theirs.display(), aliases.to, aliases.from);
    for l in &lost {
        println!("  not carried over: {l}");
    }
    0
}
