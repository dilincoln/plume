//! Runs a registry component's source the way React would for its first paint, without a
//! browser: modules are evaluated, components are called with their props, and what comes out is
//! a plain tree of elements with their final class names ([`El`]).
//!
//! Only what a first paint needs is understood. Anything else (effects, refs, event handlers,
//! data fetched at run time) evaluates to [`V::Unknown`], which draws nothing.

use super::radix;
use serde_json::Value as J;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// A JavaScript value, as far as a first paint needs one.
#[derive(Clone)]
pub enum V {
    Undef,
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Rc<Vec<V>>),
    Obj(Rc<Vec<(String, V)>>),
    Fn(Rc<Closure>),
    Cva(Rc<Cva>),
    /// A function this reader implements itself (`cn`, `cva`, React's hooks...).
    Builtin(&'static str),
    /// Something imported from a package whose source is not in the registry: the package and
    /// the path taken into it (`radix-ui`, `["Avatar", "Root"]`).
    Prim(Rc<(String, Vec<String>)>),
    /// A JSX element not rendered yet: its tag and props (children under `children`).
    Jsx(Rc<(V, Vec<(String, V)>)>),
    Unknown,
}

pub struct Closure {
    /// The function's syntax node.
    pub func: Rc<J>,
    scope: Rc<Scope>,
    /// For a component declared at the top of a registry file: the item and the name it has there.
    pub origin: Option<(String, String)>,
}

/// What `cva(base, { variants, defaultVariants, compoundVariants })` holds.
pub struct Cva {
    pub base: String,
    pub variants: Vec<(String, Vec<(String, String)>)>,
    pub defaults: Vec<(String, String)>,
    compound: Vec<(Vec<(String, V)>, String)>,
}

struct Scope {
    vars: RefCell<HashMap<String, V>>,
    parent: Option<Rc<Scope>>,
}

impl Scope {
    fn child(parent: &Rc<Scope>) -> Rc<Scope> {
        Rc::new(Scope { vars: RefCell::new(HashMap::new()), parent: Some(parent.clone()) })
    }
    fn get(&self, name: &str) -> Option<V> {
        match self.vars.borrow().get(name) {
            Some(v) => Some(v.clone()),
            None => self.parent.as_ref().and_then(|p| p.get(name)),
        }
    }
    fn set(&self, name: &str, v: V) {
        self.vars.borrow_mut().insert(name.to_string(), v);
    }
}

/// One rendered element.
#[derive(Clone, Debug, Default)]
pub struct El {
    pub tag: String,
    pub class: String,
    /// String-like props: `data-*`, `aria-*`, `placeholder`, `value`...
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
    /// The registry components whose calls produced this element, innermost first: a `Card`
    /// returned by `CardDemo` carries both.
    pub comps: Vec<CompUse>,
    /// For an icon: its name in the icon set (`arrow-up`).
    pub icon: Option<String>,
}

impl El {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Debug)]
pub enum Node {
    El(El),
    Text(String),
}

/// A call of a registry component: which one, and the value of each of its design props
/// (the props it declares with a default, like `variant = "default"`).
#[derive(Clone, Debug, PartialEq)]
pub struct CompUse {
    pub item: String,
    pub export: String,
    pub axes: Vec<(String, String)>,
}

pub struct Module {
    pub exports: Vec<(String, V)>,
}

impl Module {
    pub fn export(&self, name: &str) -> Option<&V> {
        self.exports.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }
}

/// Gives the source of a registry item's main file, by item name.
pub type Resolver<'a> = Box<dyn FnMut(&str) -> Option<String> + 'a>;

pub struct Interp<'a> {
    resolver: Resolver<'a>,
    modules: HashMap<String, Option<Rc<Module>>>,
    /// The props each registry component was called with, first calls first:
    /// `(item, export)` → calls.
    pub samples: HashMap<(String, String), Vec<Vec<(String, V)>>>,
    /// What surrounds the element being rendered, for parts that read their root's state.
    ctx: Vec<radix::Frame>,
    depth: usize,
    /// Render menus, dialogs and other floating content as if open.
    pub open_overlays: bool,
}

const MAX_DEPTH: usize = 80;
const MAX_SAMPLES: usize = 12;

pub fn truthy(v: &V) -> bool {
    match v {
        V::Undef | V::Null | V::Unknown => false,
        V::Bool(b) => *b,
        V::Num(n) => *n != 0.0 && !n.is_nan(),
        V::Str(s) => !s.is_empty(),
        _ => true,
    }
}

/// A value as the text an attribute would hold.
pub fn text_of(v: &V) -> Option<String> {
    match v {
        V::Str(s) => Some(s.clone()),
        V::Num(n) => Some(if n.fract() == 0.0 { format!("{}", *n as i64) } else { n.to_string() }),
        V::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn s<'j>(n: &'j J, key: &str) -> &'j str {
    n.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn list<'j>(n: &'j J, key: &str) -> &'j [J] {
    n.get(key).and_then(|v| v.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

fn obj_get(o: &[(String, V)], key: &str) -> V {
    o.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or(V::Undef)
}

fn obj_set(o: &mut Vec<(String, V)>, key: &str, v: V) {
    match o.iter_mut().find(|(k, _)| k == key) {
        Some(slot) => slot.1 = v,
        None => o.push((key.to_string(), v)),
    }
}

/// The name of a property key or JSX attribute.
fn key_name(k: &J) -> Option<String> {
    match s(k, "type") {
        "Identifier" | "JSXIdentifier" => Some(s(k, "name").to_string()),
        "Literal" => k.get("value").and_then(|v| v.as_str().map(String::from).or_else(|| v.as_f64().map(|f| f.to_string()))),
        "JSXNamespacedName" => Some(format!("{}:{}", s(&k["namespace"], "name"), s(&k["name"], "name"))),
        _ => None,
    }
}

/// `class` strings, arrays and `{ "class": condition }` objects flattened the way `clsx` does.
fn class_join(args: &[V], out: &mut Vec<String>) {
    for a in args {
        match a {
            V::Str(st) => out.extend(st.split_whitespace().map(String::from)),
            V::Arr(items) => class_join(items, out),
            V::Obj(props) => {
                for (k, v) in props.iter() {
                    if truthy(v) {
                        out.extend(k.split_whitespace().map(String::from));
                    }
                }
            }
            _ => {}
        }
    }
}

fn decode_entities(t: &str) -> String {
    if !t.contains('&') {
        return t.to_string();
    }
    let mut out = String::new();
    let mut rest = t;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let ch = end.and_then(|e| {
            let name = &rest[1..e];
            match name {
                "apos" => Some('\''),
                "quot" => Some('"'),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "nbsp" => Some('\u{a0}'),
                "rarr" => Some('→'),
                "larr" => Some('←'),
                "middot" => Some('·'),
                "copy" => Some('©'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                _ => name.strip_prefix("#x").and_then(|h| u32::from_str_radix(h, 16).ok()).or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok())).and_then(char::from_u32),
            }
        });
        match (ch, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// JSX's own whitespace rule: text on one line is kept; across lines, each line is trimmed and
/// the non-empty ones are joined with one space.
fn jsx_text(raw: &str) -> String {
    if !raw.contains('\n') {
        return decode_entities(raw);
    }
    let lines: Vec<&str> = raw.lines().collect();
    let last = lines.len().saturating_sub(1);
    let mut parts = vec![];
    for (i, l) in lines.iter().enumerate() {
        let mut t = *l;
        if i != 0 {
            t = t.trim_start();
        }
        if i != last {
            t = t.trim_end();
        }
        if !t.is_empty() {
            parts.push(t);
        }
    }
    decode_entities(&parts.join(" "))
}

/// `ArrowUpIcon` or `ArrowUp` → `arrow-up`, the name icon sets use.
pub fn icon_name(component: &str) -> String {
    let base = component.strip_suffix("Icon").filter(|b| !b.is_empty()).unwrap_or(component);
    let base = base.strip_prefix("Lucide").filter(|b| !b.is_empty()).unwrap_or(base);
    let mut out = String::new();
    let chars: Vec<char> = base.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let boundary = match prev {
            Some(p) => (c.is_uppercase() && !p.is_uppercase()) || (c.is_ascii_digit() && !p.is_ascii_digit()),
            None => false,
        };
        if boundary {
            out.push('-');
        }
        out.extend(c.to_lowercase());
    }
    out
}

const ICON_PACKAGES: [&str; 4] = ["lucide-react", "@tabler/icons-react", "@radix-ui/react-icons", "@phosphor-icons/react"];

impl<'a> Interp<'a> {
    pub fn new(resolver: Resolver<'a>) -> Self {
        Interp { resolver, modules: HashMap::new(), samples: HashMap::new(), ctx: vec![], depth: 0, open_overlays: false }
    }

    /// The evaluated module of a registry item (None when the registry has no such source).
    pub fn module(&mut self, item: &str) -> Option<Rc<Module>> {
        if let Some(m) = self.modules.get(item) {
            return m.clone();
        }
        // Marks the item as being loaded, so two files importing each other end.
        self.modules.insert(item.to_string(), None);
        let loaded = (self.resolver)(item).and_then(|src| super::tsx::parse(&src).ok()).map(|program| Rc::new(self.load(item, &program)));
        self.modules.insert(item.to_string(), loaded.clone());
        loaded
    }

    /// Evaluates source that is not a registry item of its own (an example given as text).
    #[cfg(test)]
    pub fn module_from_source(&mut self, item: &str, source: &str) -> Result<Rc<Module>, String> {
        let program = super::tsx::parse(source)?;
        Ok(Rc::new(self.load(item, &program)))
    }

    fn import(&mut self, source: &str, imported: Option<&str>) -> V {
        let name = imported.unwrap_or("");
        match source {
            "react" => return if imported.is_some() && name != "default" { self.react_member(name) } else { V::Builtin("React") },
            "class-variance-authority" => return if name == "cva" { V::Builtin("cva") } else { V::Builtin("cn") },
            "clsx" | "tailwind-merge" | "cn" | "classnames" => return V::Builtin("cn"),
            _ => {}
        }
        if matches!(name, "cn" | "clsx" | "twMerge" | "cx") {
            return V::Builtin("cn");
        }
        if source.starts_with('@') && !source.starts_with("@/") || !source.starts_with(['.', '@', '~', '#']) {
            return V::Prim(Rc::new((source.to_string(), imported.map(|n| vec![n.to_string()]).unwrap_or_default())));
        }
        // A path into the project: the registry item named like the file.
        let item = source.rsplit('/').next().unwrap_or(source).trim_end_matches(".tsx").trim_end_matches(".ts");
        match (self.module(item), imported) {
            (Some(m), Some(n)) => m.export(n).cloned().unwrap_or(V::Unknown),
            (Some(m), None) => V::Obj(Rc::new(m.exports.clone())),
            (None, _) => V::Unknown,
        }
    }

    fn react_member(&self, name: &str) -> V {
        match name {
            "useState" | "useReducer" => V::Builtin("useState"),
            "useMemo" => V::Builtin("useMemo"),
            "useCallback" | "forwardRef" | "memo" => V::Builtin("identity"),
            "useId" => V::Builtin("useId"),
            "useRef" => V::Builtin("useRef"),
            "Fragment" => V::Builtin("Fragment"),
            _ => V::Unknown,
        }
    }

    fn load(&mut self, item: &str, program: &J) -> Module {
        let scope = Rc::new(Scope { vars: RefCell::new(HashMap::new()), parent: None });
        let mut exports: Vec<(String, V)> = vec![];
        let body = list(program, "body");
        // Function declarations exist before any statement runs.
        for st in body {
            let decl = match s(st, "type") {
                "ExportNamedDeclaration" | "ExportDefaultDeclaration" => st.get("declaration").unwrap_or(&J::Null),
                _ => st,
            };
            if s(decl, "type") == "FunctionDeclaration" {
                let name = s(&decl["id"], "name").to_string();
                let f = V::Fn(Rc::new(Closure { func: Rc::new(decl.clone()), scope: scope.clone(), origin: Some((item.to_string(), name.clone())) }));
                scope.set(&name, f);
            }
        }
        for st in body {
            match s(st, "type") {
                "ImportDeclaration" => {
                    if s(st, "importKind") == "type" {
                        continue;
                    }
                    let source = s(&st["source"], "value").to_string();
                    for sp in list(st, "specifiers") {
                        let local = s(&sp["local"], "name").to_string();
                        let v = match s(sp, "type") {
                            "ImportSpecifier" => self.import(&source, key_name(&sp["imported"]).as_deref()),
                            "ImportDefaultSpecifier" => self.import(&source, Some("default")),
                            _ => self.import(&source, None),
                        };
                        scope.set(&local, v);
                    }
                }
                "VariableDeclaration" => self.declare(st, &scope, Some(item)),
                "ExportNamedDeclaration" => {
                    let decl = &st["declaration"];
                    match s(decl, "type") {
                        "VariableDeclaration" => {
                            self.declare(decl, &scope, Some(item));
                            for d in list(decl, "declarations") {
                                if let Some(n) = d["id"].get("name").and_then(|n| n.as_str()) {
                                    exports.push((n.to_string(), scope.get(n).unwrap_or(V::Undef)));
                                }
                            }
                        }
                        "FunctionDeclaration" => {
                            let n = s(&decl["id"], "name");
                            exports.push((n.to_string(), scope.get(n).unwrap_or(V::Undef)));
                        }
                        _ => {}
                    }
                    for sp in list(st, "specifiers") {
                        let (Some(local), Some(exported)) = (key_name(&sp["local"]), key_name(&sp["exported"])) else { continue };
                        exports.push((exported, scope.get(&local).unwrap_or(V::Undef)));
                    }
                }
                "ExportDefaultDeclaration" => {
                    let decl = &st["declaration"];
                    let v = match s(decl, "type") {
                        "FunctionDeclaration" if decl["id"].is_object() => scope.get(s(&decl["id"], "name")).unwrap_or(V::Undef),
                        "FunctionDeclaration" => V::Fn(Rc::new(Closure { func: Rc::new(decl.clone()), scope: scope.clone(), origin: Some((item.to_string(), "default".into())) })),
                        _ => self.eval(decl, &scope),
                    };
                    exports.push(("default".into(), v));
                }
                _ => {}
            }
        }
        Module { exports }
    }

    /// Runs a `const` / `let` declaration. At the top of a registry file (`item` given), a
    /// function it declares is one of the item's components.
    fn declare(&mut self, decl: &J, scope: &Rc<Scope>, item: Option<&str>) {
        for d in list(decl, "declarations") {
            let mut v = match d.get("init") {
                Some(init) if !init.is_null() => self.eval(init, scope),
                _ => V::Undef,
            };
            if let (Some(item), V::Fn(c), Some(name)) = (item, &v, d["id"].get("name").and_then(|n| n.as_str())) {
                if c.origin.is_none() {
                    v = V::Fn(Rc::new(Closure { func: c.func.clone(), scope: c.scope.clone(), origin: Some((item.to_string(), name.to_string())) }));
                }
            }
            self.bind(&d["id"], v, scope);
        }
    }

    fn bind(&mut self, pat: &J, v: V, scope: &Rc<Scope>) {
        match s(pat, "type") {
            "Identifier" => scope.set(s(pat, "name"), v),
            "AssignmentPattern" => {
                let v = if matches!(v, V::Undef) { self.eval(&pat["right"], scope) } else { v };
                self.bind(&pat["left"], v, scope);
            }
            "ObjectPattern" => {
                let props: Vec<(String, V)> = match &v {
                    V::Obj(o) => o.as_ref().clone(),
                    _ => vec![],
                };
                let unknown = matches!(v, V::Unknown);
                let mut taken: Vec<String> = vec![];
                for p in list(pat, "properties") {
                    if s(p, "type") == "RestElement" {
                        let rest: Vec<(String, V)> = props.iter().filter(|(k, _)| !taken.contains(k)).cloned().collect();
                        self.bind(&p["argument"], V::Obj(Rc::new(rest)), scope);
                        continue;
                    }
                    let Some(k) = key_name(&p["key"]) else { continue };
                    let got = obj_get(&props, &k);
                    let got = if unknown && matches!(got, V::Undef) && s(&p["value"], "type") != "AssignmentPattern" { V::Unknown } else { got };
                    taken.push(k);
                    self.bind(&p["value"], got, scope);
                }
            }
            "ArrayPattern" => {
                let items: Vec<V> = match &v {
                    V::Arr(a) => a.as_ref().clone(),
                    _ => vec![],
                };
                for (i, e) in list(pat, "elements").iter().enumerate() {
                    if e.is_null() {
                        continue;
                    }
                    if s(e, "type") == "RestElement" {
                        self.bind(&e["argument"], V::Arr(Rc::new(items.iter().skip(i).cloned().collect())), scope);
                    } else {
                        self.bind(e, items.get(i).cloned().unwrap_or(V::Undef), scope);
                    }
                }
            }
            _ => {}
        }
    }

    /// Runs statements until one returns.
    fn exec(&mut self, stmts: &[J], scope: &Rc<Scope>) -> Option<V> {
        for st in stmts {
            if s(st, "type") == "FunctionDeclaration" {
                scope.set(s(&st["id"], "name"), V::Fn(Rc::new(Closure { func: Rc::new(st.clone()), scope: scope.clone(), origin: None })));
            }
        }
        for st in stmts {
            match s(st, "type") {
                "VariableDeclaration" => self.declare(st, scope, None),
                "ReturnStatement" => {
                    return Some(match st.get("argument") {
                        Some(a) if !a.is_null() => self.eval(a, scope),
                        _ => V::Undef,
                    })
                }
                "IfStatement" => {
                    let test = self.eval(&st["test"], scope);
                    let branch = if truthy(&test) { st.get("consequent") } else { st.get("alternate") };
                    if let Some(b) = branch.filter(|b| !b.is_null()) {
                        let inner = Scope::child(scope);
                        let r = match s(b, "type") {
                            "BlockStatement" => self.exec(list(b, "body"), &inner),
                            _ => self.exec(std::slice::from_ref(b), &inner),
                        };
                        if r.is_some() {
                            return r;
                        }
                    }
                }
                "BlockStatement" => {
                    let inner = Scope::child(scope);
                    if let Some(r) = self.exec(list(st, "body"), &inner) {
                        return Some(r);
                    }
                }
                _ => {}
            }
        }
        None
    }

    pub fn call(&mut self, f: &V, args: &[V]) -> V {
        if self.depth >= MAX_DEPTH {
            return V::Unknown;
        }
        match f {
            V::Fn(c) => {
                self.depth += 1;
                let scope = Scope::child(&c.scope);
                for (i, p) in list(&c.func, "params").iter().enumerate() {
                    if s(p, "type") == "RestElement" {
                        self.bind(&p["argument"], V::Arr(Rc::new(args.iter().skip(i).cloned().collect())), &scope);
                    } else {
                        self.bind(p, args.get(i).cloned().unwrap_or(V::Undef), &scope);
                    }
                }
                let body = &c.func["body"];
                let out = if s(body, "type") == "BlockStatement" { self.exec(list(body, "body"), &scope).unwrap_or(V::Undef) } else { self.eval(body, &scope) };
                self.depth -= 1;
                out
            }
            V::Cva(c) => {
                let props: Vec<(String, V)> = match args.first() {
                    Some(V::Obj(o)) => o.as_ref().clone(),
                    _ => vec![],
                };
                let mut out: Vec<String> = c.base.split_whitespace().map(String::from).collect();
                let mut chosen: Vec<(String, V)> = vec![];
                for (axis, values) in &c.variants {
                    let given = match obj_get(&props, axis) {
                        V::Undef | V::Null | V::Unknown => c.defaults.iter().find(|(k, _)| k == axis).map(|(_, v)| V::Str(v.clone())).unwrap_or(V::Undef),
                        v => v,
                    };
                    if let Some(key) = text_of(&given) {
                        if let Some((_, class)) = values.iter().find(|(k, _)| *k == key) {
                            out.extend(class.split_whitespace().map(String::from));
                        }
                    }
                    chosen.push((axis.clone(), given));
                }
                for (when, class) in &c.compound {
                    let hit = when.iter().all(|(k, want)| {
                        let got = text_of(&obj_get(&chosen, k));
                        match want {
                            V::Arr(any) => any.iter().any(|w| text_of(w) == got),
                            w => text_of(w) == got,
                        }
                    });
                    if hit {
                        out.extend(class.split_whitespace().map(String::from));
                    }
                }
                class_join(&[obj_get(&props, "className"), obj_get(&props, "class")], &mut out);
                V::Str(out.join(" "))
            }
            V::Builtin(name) => match *name {
                "cn" => {
                    let mut out = vec![];
                    class_join(args, &mut out);
                    V::Str(out.join(" "))
                }
                "cva" => {
                    let mut base = vec![];
                    class_join(&args[..args.len().min(1)], &mut base);
                    let cfg: Vec<(String, V)> = match args.get(1) {
                        Some(V::Obj(o)) => o.as_ref().clone(),
                        _ => vec![],
                    };
                    let class_of = |v: &V| {
                        let mut out = vec![];
                        class_join(std::slice::from_ref(v), &mut out);
                        out.join(" ")
                    };
                    let mut variants = vec![];
                    if let V::Obj(axes) = obj_get(&cfg, "variants") {
                        for (axis, values) in axes.iter() {
                            if let V::Obj(values) = values {
                                variants.push((axis.clone(), values.iter().map(|(k, v)| (k.clone(), class_of(v))).collect()));
                            }
                        }
                    }
                    let mut defaults = vec![];
                    if let V::Obj(d) = obj_get(&cfg, "defaultVariants") {
                        defaults = d.iter().filter_map(|(k, v)| text_of(v).map(|t| (k.clone(), t))).collect();
                    }
                    let mut compound = vec![];
                    if let V::Arr(items) = obj_get(&cfg, "compoundVariants") {
                        for it in items.iter() {
                            if let V::Obj(o) = it {
                                let class = class_of(&V::Arr(Rc::new(vec![obj_get(o, "className"), obj_get(o, "class")])));
                                let when = o.iter().filter(|(k, _)| k != "className" && k != "class").cloned().collect();
                                compound.push((when, class));
                            }
                        }
                    }
                    V::Cva(Rc::new(Cva { base: base.join(" "), variants, defaults, compound }))
                }
                "useState" => {
                    let init = match args.first() {
                        Some(f @ V::Fn(_)) => self.call(f, &[]),
                        Some(v) => v.clone(),
                        None => V::Undef,
                    };
                    V::Arr(Rc::new(vec![init, V::Builtin("noop")]))
                }
                "useMemo" => match args.first() {
                    Some(f) => self.call(f, &[]),
                    None => V::Undef,
                },
                "identity" => args.first().cloned().unwrap_or(V::Undef),
                "useId" => V::Str("id".into()),
                "useRef" => V::Obj(Rc::new(vec![("current".into(), args.first().cloned().unwrap_or(V::Null))])),
                "Array" => match args {
                    [V::Num(n)] => V::Arr(Rc::new(vec![V::Undef; (*n as usize).min(200)])),
                    _ => V::Arr(Rc::new(args.to_vec())),
                },
                "noop" => V::Undef,
                _ => V::Unknown,
            },
            _ => V::Unknown,
        }
    }

    fn method(&mut self, target: &V, name: &str, args: &[V]) -> V {
        match (target, name) {
            (V::Arr(a), "map") | (V::Arr(a), "flatMap") => {
                let Some(f) = args.first() else { return V::Unknown };
                let mut out = vec![];
                for (i, it) in a.iter().enumerate() {
                    match (self.call(f, &[it.clone(), V::Num(i as f64)]), name) {
                        (V::Arr(inner), "flatMap") => out.extend(inner.iter().cloned()),
                        (v, _) => out.push(v),
                    }
                }
                V::Arr(Rc::new(out))
            }
            (V::Arr(a), "filter") => {
                let Some(f) = args.first() else { return V::Unknown };
                let mut out = vec![];
                for (i, it) in a.iter().enumerate() {
                    let keep = match f {
                        V::Builtin("Boolean") => truthy(it),
                        _ => truthy(&self.call(f, &[it.clone(), V::Num(i as f64)])),
                    };
                    if keep {
                        out.push(it.clone());
                    }
                }
                V::Arr(Rc::new(out))
            }
            (V::Arr(a), "fill") => V::Arr(Rc::new(vec![args.first().cloned().unwrap_or(V::Undef); a.len()])),
            (V::Arr(a), "slice") => {
                let at = |v: Option<&V>, default: usize| match v {
                    Some(V::Num(n)) if *n < 0.0 => a.len().saturating_sub((-*n) as usize),
                    Some(V::Num(n)) => (*n as usize).min(a.len()),
                    _ => default,
                };
                let (from, to) = (at(args.first(), 0), at(args.get(1), a.len()));
                V::Arr(Rc::new(a.iter().skip(from).take(to.saturating_sub(from)).cloned().collect()))
            }
            (V::Arr(a), "join") => {
                let sep = args.first().and_then(text_of).unwrap_or_else(|| ",".into());
                V::Str(a.iter().filter_map(text_of).collect::<Vec<_>>().join(&sep))
            }
            (V::Arr(a), "includes") => V::Bool(args.first().and_then(text_of).map(|w| a.iter().any(|x| text_of(x).as_deref() == Some(w.as_str()))).unwrap_or(false)),
            (V::Str(t), "toUpperCase") => V::Str(t.to_uppercase()),
            (V::Str(t), "toLowerCase") => V::Str(t.to_lowercase()),
            (V::Str(t), "trim") => V::Str(t.trim().to_string()),
            (V::Str(t), "slice") | (V::Str(t), "substring") => {
                let chars: Vec<char> = t.chars().collect();
                let from = match args.first() {
                    Some(V::Num(n)) => (*n as usize).min(chars.len()),
                    _ => 0,
                };
                let to = match args.get(1) {
                    Some(V::Num(n)) => (*n as usize).min(chars.len()),
                    _ => chars.len(),
                };
                V::Str(chars[from..to.max(from)].iter().collect())
            }
            (V::Str(t), "split") => {
                let sep = args.first().and_then(text_of).unwrap_or_default();
                let parts: Vec<V> = if sep.is_empty() { t.chars().map(|c| V::Str(c.to_string())).collect() } else { t.split(&sep).map(|p| V::Str(p.to_string())).collect() };
                V::Arr(Rc::new(parts))
            }
            (V::Num(n), "toString") | (V::Num(n), "toFixed") => text_of(&V::Num(*n)).map(V::Str).unwrap_or(V::Unknown),
            (V::Num(n), "toLocaleString") => {
                let digits = format!("{}", n.abs().trunc() as i64);
                let mut out = String::new();
                for (i, c) in digits.chars().enumerate() {
                    if i > 0 && (digits.len() - i) % 3 == 0 {
                        out.push(',');
                    }
                    out.push(c);
                }
                V::Str(if *n < 0.0 { format!("-{out}") } else { out })
            }
            (V::Builtin("Object"), "keys") | (V::Builtin("Object"), "values") | (V::Builtin("Object"), "entries") => match args.first() {
                Some(V::Obj(o)) => V::Arr(Rc::new(
                    o.iter()
                        .map(|(k, v)| match name {
                            "keys" => V::Str(k.clone()),
                            "values" => v.clone(),
                            _ => V::Arr(Rc::new(vec![V::Str(k.clone()), v.clone()])),
                        })
                        .collect(),
                )),
                _ => V::Unknown,
            },
            (V::Builtin("Array"), "from") => match args {
                [V::Arr(a)] => V::Arr(a.clone()),
                [V::Obj(o), rest @ ..] => {
                    let n = match obj_get(o, "length") {
                        V::Num(n) => (n as usize).min(200),
                        _ => 0,
                    };
                    let mut out = vec![];
                    for i in 0..n {
                        out.push(match rest.first() {
                            Some(f) => self.call(f, &[V::Undef, V::Num(i as f64)]),
                            None => V::Undef,
                        });
                    }
                    V::Arr(Rc::new(out))
                }
                _ => V::Unknown,
            },
            _ => {
                let f = self.member(target, name);
                self.call(&f, args)
            }
        }
    }

    fn member(&self, target: &V, name: &str) -> V {
        match target {
            V::Obj(o) => obj_get(o, name),
            V::Arr(a) => match name {
                "length" => V::Num(a.len() as f64),
                _ => name.parse::<usize>().ok().and_then(|i| a.get(i).cloned()).unwrap_or(V::Undef),
            },
            V::Str(t) if name == "length" => V::Num(t.chars().count() as f64),
            V::Prim(p) => {
                let mut path = p.1.clone();
                path.push(name.to_string());
                V::Prim(Rc::new((p.0.clone(), path)))
            }
            V::Builtin("React") => self.react_member(name),
            V::Unknown => V::Unknown,
            _ => V::Undef,
        }
    }

    fn eval(&mut self, n: &J, scope: &Rc<Scope>) -> V {
        match s(n, "type") {
            "Literal" => match n.get("value") {
                Some(J::String(t)) => V::Str(t.clone()),
                Some(J::Number(x)) => V::Num(x.as_f64().unwrap_or(0.0)),
                Some(J::Bool(b)) => V::Bool(*b),
                Some(J::Null) if n.get("regex").is_none() => V::Null,
                _ => V::Unknown,
            },
            "TemplateLiteral" => {
                let mut out = String::new();
                let exprs = list(n, "expressions");
                for (i, q) in list(n, "quasis").iter().enumerate() {
                    out.push_str(q["value"].get("cooked").and_then(|c| c.as_str()).unwrap_or(""));
                    if let Some(e) = exprs.get(i) {
                        out.push_str(&text_of(&self.eval(e, scope)).unwrap_or_default());
                    }
                }
                V::Str(out)
            }
            "Identifier" => match s(n, "name") {
                "undefined" => V::Undef,
                "Array" => V::Builtin("Array"),
                "Object" => V::Builtin("Object"),
                "Boolean" => V::Builtin("Boolean"),
                name => scope.get(name).unwrap_or(V::Unknown),
            },
            "ParenthesizedExpression" | "TSAsExpression" | "TSNonNullExpression" | "TSSatisfiesExpression" | "TSTypeAssertion" | "ChainExpression" | "JSXExpressionContainer" => self.eval(&n["expression"], scope),
            "MemberExpression" => {
                let target = self.eval(&n["object"], scope);
                let key = if n.get("computed").and_then(|c| c.as_bool()).unwrap_or(false) { text_of(&self.eval(&n["property"], scope)) } else { key_name(&n["property"]) };
                match key {
                    Some(k) => self.member(&target, &k),
                    None => V::Unknown,
                }
            }
            "CallExpression" => {
                let mut args = vec![];
                for a in list(n, "arguments") {
                    if s(a, "type") == "SpreadElement" {
                        if let V::Arr(items) = self.eval(&a["argument"], scope) {
                            args.extend(items.iter().cloned());
                        }
                    } else {
                        args.push(self.eval(a, scope));
                    }
                }
                let callee = &n["callee"];
                if s(callee, "type") == "MemberExpression" && !callee.get("computed").and_then(|c| c.as_bool()).unwrap_or(false) {
                    let target = self.eval(&callee["object"], scope);
                    let name = key_name(&callee["property"]).unwrap_or_default();
                    return self.method(&target, &name, &args);
                }
                let f = self.eval(callee, scope);
                self.call(&f, &args)
            }
            "ConditionalExpression" => {
                let test = self.eval(&n["test"], scope);
                self.eval(if truthy(&test) { &n["consequent"] } else { &n["alternate"] }, scope)
            }
            "LogicalExpression" => {
                let left = self.eval(&n["left"], scope);
                let take_right = match s(n, "operator") {
                    "&&" => truthy(&left),
                    "||" => !truthy(&left),
                    _ => matches!(left, V::Undef | V::Null | V::Unknown),
                };
                if take_right {
                    self.eval(&n["right"], scope)
                } else {
                    left
                }
            }
            "UnaryExpression" => {
                let v = self.eval(&n["argument"], scope);
                match (s(n, "operator"), &v) {
                    ("!", _) => V::Bool(!truthy(&v)),
                    ("-", V::Num(x)) => V::Num(-x),
                    ("+", V::Num(x)) => V::Num(*x),
                    ("typeof", V::Str(_)) => V::Str("string".into()),
                    ("typeof", V::Num(_)) => V::Str("number".into()),
                    _ => V::Unknown,
                }
            }
            "BinaryExpression" => {
                let (l, r) = (self.eval(&n["left"], scope), self.eval(&n["right"], scope));
                let same = || match (&l, &r) {
                    (V::Undef | V::Null, V::Undef | V::Null) => true,
                    _ => text_of(&l).is_some() && text_of(&l) == text_of(&r),
                };
                match (s(n, "operator"), &l, &r) {
                    ("===" | "==", ..) => V::Bool(same()),
                    ("!==" | "!=", ..) => V::Bool(!same()),
                    ("+", V::Num(a), V::Num(b)) => V::Num(a + b),
                    ("+", ..) => match (text_of(&l), text_of(&r)) {
                        (Some(a), Some(b)) => V::Str(a + &b),
                        _ => V::Unknown,
                    },
                    ("-", V::Num(a), V::Num(b)) => V::Num(a - b),
                    ("*", V::Num(a), V::Num(b)) => V::Num(a * b),
                    ("/", V::Num(a), V::Num(b)) => V::Num(a / b),
                    ("%", V::Num(a), V::Num(b)) => V::Num(a % b),
                    (">", V::Num(a), V::Num(b)) => V::Bool(a > b),
                    ("<", V::Num(a), V::Num(b)) => V::Bool(a < b),
                    (">=", V::Num(a), V::Num(b)) => V::Bool(a >= b),
                    ("<=", V::Num(a), V::Num(b)) => V::Bool(a <= b),
                    _ => V::Unknown,
                }
            }
            "ObjectExpression" => {
                let mut out: Vec<(String, V)> = vec![];
                for p in list(n, "properties") {
                    if s(p, "type") == "SpreadElement" {
                        if let V::Obj(o) = self.eval(&p["argument"], scope) {
                            for (k, v) in o.iter() {
                                obj_set(&mut out, k, v.clone());
                            }
                        }
                        continue;
                    }
                    let key = if p.get("computed").and_then(|c| c.as_bool()).unwrap_or(false) { text_of(&self.eval(&p["key"], scope)) } else { key_name(&p["key"]) };
                    if let Some(k) = key {
                        let v = self.eval(&p["value"], scope);
                        obj_set(&mut out, &k, v);
                    }
                }
                V::Obj(Rc::new(out))
            }
            "ArrayExpression" => {
                let mut out = vec![];
                for e in list(n, "elements") {
                    if s(e, "type") == "SpreadElement" {
                        if let V::Arr(items) = self.eval(&e["argument"], scope) {
                            out.extend(items.iter().cloned());
                        }
                    } else {
                        out.push(self.eval(e, scope));
                    }
                }
                V::Arr(Rc::new(out))
            }
            "ArrowFunctionExpression" | "FunctionExpression" => V::Fn(Rc::new(Closure { func: Rc::new(n.clone()), scope: scope.clone(), origin: None })),
            "JSXFragment" => V::Arr(Rc::new(self.jsx_children(list(n, "children"), scope))),
            "JSXElement" => {
                let open = &n["openingElement"];
                let tag = self.jsx_tag(&open["name"], scope);
                let mut props: Vec<(String, V)> = vec![];
                for a in list(open, "attributes") {
                    if s(a, "type") == "JSXSpreadAttribute" {
                        if let V::Obj(o) = self.eval(&a["argument"], scope) {
                            for (k, v) in o.iter() {
                                obj_set(&mut props, k, v.clone());
                            }
                        }
                        continue;
                    }
                    let Some(k) = key_name(&a["name"]) else { continue };
                    let v = match a.get("value") {
                        Some(v) if !v.is_null() => self.eval(v, scope),
                        _ => V::Bool(true),
                    };
                    obj_set(&mut props, &k, v);
                }
                let mut kids = self.jsx_children(list(n, "children"), scope);
                if !kids.is_empty() {
                    let v = if kids.len() == 1 { kids.remove(0) } else { V::Arr(Rc::new(kids)) };
                    obj_set(&mut props, "children", v);
                }
                V::Jsx(Rc::new((tag, props)))
            }
            "JSXText" => V::Str(jsx_text(s(n, "value"))),
            "JSXEmptyExpression" => V::Undef,
            _ => V::Unknown,
        }
    }

    fn jsx_tag(&mut self, name: &J, scope: &Rc<Scope>) -> V {
        match s(name, "type") {
            "JSXIdentifier" => {
                let n = s(name, "name");
                if n.chars().next().map(|c| c.is_lowercase()).unwrap_or(false) {
                    V::Str(n.to_string())
                } else {
                    scope.get(n).unwrap_or(V::Unknown)
                }
            }
            "JSXMemberExpression" => {
                let target = self.jsx_tag(&name["object"], scope);
                // `motion.div` and the like: an element of that tag.
                let target = match (&name["object"], target) {
                    (o, V::Str(_)) if s(o, "type") == "JSXIdentifier" => scope.get(s(o, "name")).unwrap_or(V::Unknown),
                    (_, t) => t,
                };
                self.member(&target, s(&name["property"], "name"))
            }
            _ => V::Unknown,
        }
    }

    fn jsx_children(&mut self, kids: &[J], scope: &Rc<Scope>) -> Vec<V> {
        let mut out = vec![];
        for k in kids {
            let v = match s(k, "type") {
                "JSXSpreadChild" => self.eval(&k["expression"], scope),
                _ => self.eval(k, scope),
            };
            match &v {
                V::Str(t) if t.is_empty() => {}
                V::Undef => {}
                _ => out.push(v),
            }
        }
        out
    }

    /// Renders a value into elements, top down, calling components as it meets them.
    pub fn render(&mut self, v: &V) -> Vec<Node> {
        let mut out = vec![];
        self.render_into(v, &mut out);
        out
    }

    fn render_into(&mut self, v: &V, out: &mut Vec<Node>) {
        match v {
            V::Str(t) => push_text(out, t),
            V::Num(_) => push_text(out, &text_of(v).unwrap_or_default()),
            V::Arr(items) => {
                for it in items.iter() {
                    self.render_into(it, out);
                }
            }
            V::Jsx(j) => self.render_jsx(&j.0, &j.1, out),
            _ => {}
        }
    }

    fn render_jsx(&mut self, tag: &V, props: &[(String, V)], out: &mut Vec<Node>) {
        if self.depth >= MAX_DEPTH {
            return;
        }
        match tag {
            V::Str(t) => out.push(Node::El(self.element(t, props, &[]))),
            V::Builtin("Fragment") => self.render_into(&obj_get(props, "children"), out),
            V::Fn(c) => {
                if let Some(origin) = &c.origin {
                    let calls = self.samples.entry(origin.clone()).or_default();
                    if calls.len() < MAX_SAMPLES {
                        calls.push(props.to_vec());
                    }
                }
                let result = self.call(tag, &[V::Obj(Rc::new(props.to_vec()))]);
                let before = out.len();
                self.depth += 1;
                self.render_into(&result, out);
                self.depth -= 1;
                if let (Some((item, export)), [Node::El(el)]) = (&c.origin, &mut out[before..]) {
                    el.comps.push(CompUse { item: item.clone(), export: export.clone(), axes: design_axes(&c.func, props) });
                }
            }
            V::Prim(p) => self.render_prim(&p.0, &p.1, props, out),
            // A component this reader has no source for: its children, in a plain box.
            _ => out.push(Node::El(self.element("div", props, &[]))),
        }
    }

    /// An element of `tag` from its props; `extra` attributes come first, so props win.
    fn element(&mut self, tag: &str, props: &[(String, V)], extra: &[(String, String)]) -> El {
        let mut el = El { tag: tag.to_string(), attrs: extra.to_vec(), ..Default::default() };
        let mut classes = vec![];
        for (k, v) in props {
            match k.as_str() {
                "className" | "class" => class_join(std::slice::from_ref(v), &mut classes),
                "children" | "key" | "ref" | "style" => {}
                _ => match v {
                    V::Bool(false) => el.attrs.retain(|(name, _)| name != k),
                    V::Bool(true) => el.attrs.push((k.clone(), String::new())),
                    _ => {
                        if let Some(t) = text_of(v) {
                            el.attrs.push((k.clone(), t));
                        }
                    }
                },
            }
        }
        el.class = classes.join(" ");
        self.depth += 1;
        self.render_into(&obj_get(props, "children"), &mut el.children);
        self.depth -= 1;
        el
    }

    fn render_prim(&mut self, package: &str, path: &[String], props: &[(String, V)], out: &mut Vec<Node>) {
        let last = path.last().map(|p| p.as_str()).unwrap_or("");
        if ICON_PACKAGES.contains(&package) {
            let mut el = self.element("svg", props, &[]);
            el.children.clear();
            el.icon = Some(icon_name(last));
            out.push(Node::El(el));
            return;
        }
        let (family, part) = radix::family_and_part(package, path);
        let look = |k: &str| obj_get(props, k);
        let part_of = radix::Part { family: &family, part: &part };
        let outcome = radix::behave(&part_of, &look, &self.ctx, self.open_overlays);
        match outcome {
            radix::Outcome::Hidden => {}
            radix::Outcome::Text(t) => {
                let mut el = self.element("span", props, &[]);
                el.children = vec![Node::Text(t)];
                out.push(Node::El(el));
            }
            radix::Outcome::Show { tag, attrs, frame } => {
                let pushed = frame.is_some();
                if let Some(f) = frame {
                    self.ctx.push(f);
                }
                let as_child = truthy(&look("asChild")) || family == "Slot";
                let mut el = self.element(&tag, props, &attrs);
                // A class the part itself brings (its own inline style, in the real thing).
                if let Some(own) = el.attr("data-plume-class").map(String::from) {
                    el.class = format!("{own} {}", el.class).trim().to_string();
                }
                el.attrs.retain(|(k, _)| k != "asChild" && k != "data-plume-class");
                if pushed {
                    self.ctx.pop();
                }
                // A root that draws nothing of its own: its children stand where it does.
                if tag == "fragment" {
                    out.extend(el.children);
                    return;
                }
                // `asChild`: the part lends its classes and attributes to its only child.
                if as_child && matches!(el.children.as_slice(), [Node::El(_)]) {
                    let Some(Node::El(mut child)) = el.children.pop() else { return };
                    child.class = format!("{} {}", el.class, child.class).trim().to_string();
                    let mut attrs = el.attrs;
                    attrs.extend(child.attrs);
                    child.attrs = attrs;
                    out.push(Node::El(child));
                } else {
                    out.push(Node::El(el));
                }
            }
        }
    }
}

fn push_text(out: &mut Vec<Node>, t: &str) {
    if t.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(Node::Text(prev)) => prev.push_str(t),
        _ => out.push(Node::Text(t.to_string())),
    }
}

/// A component's design props and the value each has in this call: the props its signature
/// gives a text default (`variant = "default"`), plus the on/off state props it reads.
pub fn design_axes(func: &J, props: &[(String, V)]) -> Vec<(String, String)> {
    let mut out = vec![];
    let Some(pattern) = list(func, "params").first() else { return out };
    for p in list(pattern, "properties") {
        let value = &p["value"];
        if s(value, "type") != "AssignmentPattern" {
            continue;
        }
        let Some(default) = value["right"].get("value").and_then(|v| v.as_str()) else { continue };
        let Some(name) = key_name(&p["key"]) else { continue };
        let given = text_of(&obj_get(props, &name)).unwrap_or_else(|| default.to_string());
        out.push((name, given));
    }
    for state in radix::STATE_PROPS {
        let on = [*state, &format!("default{}{}", state[..1].to_uppercase(), &state[1..])].iter().any(|k| truthy(&obj_get(props, k)));
        if on {
            out.push((state.to_string(), "true".into()));
        }
    }
    out
}

/// The values a design prop can take, read from the component's signature: the literal union
/// its type declares (`size?: "default" | "sm" | "lg"`).
pub fn declared_values(func: &J, prop: &str) -> Vec<String> {
    fn walk(t: &J, prop: &str, out: &mut Vec<String>) {
        match s(t, "type") {
            "TSIntersectionType" | "TSUnionType" => list(t, "types").iter().for_each(|x| walk(x, prop, out)),
            "TSTypeLiteral" => {
                for m in list(t, "members") {
                    if key_name(&m["key"]).as_deref() != Some(prop) {
                        continue;
                    }
                    let ty = &m["typeAnnotation"]["typeAnnotation"];
                    let options: Vec<&J> = if s(ty, "type") == "TSUnionType" { list(ty, "types").iter().collect() } else { vec![ty] };
                    for o in options {
                        if let Some(v) = o["literal"].get("value").and_then(|v| v.as_str()) {
                            out.push(v.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    if let Some(pattern) = list(func, "params").first() {
        walk(&pattern["typeAnnotation"]["typeAnnotation"], prop, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BUTTON: &str = r#"
import { cva } from "class-variance-authority"
import { cn } from "@/lib/utils"
const buttonVariants = cva("inline-flex text-sm", {
  variants: { variant: { default: "bg-primary", outline: "border" }, size: { default: "h-9", lg: "h-10" } },
  defaultVariants: { variant: "default", size: "default" },
})
function Button({ className, variant = "default", size = "default", ...props }: { size?: "default" | "lg" }) {
  return <button data-slot="button" data-variant={variant} className={cn(buttonVariants({ variant, size, className }))} {...props} />
}
export { Button }
"#;

    fn render(demo: &str) -> Vec<Node> {
        let mut it = Interp::new(Box::new(|name| (name == "button").then(|| BUTTON.to_string())));
        let m = it.module_from_source("demo", demo).unwrap();
        let root = V::Jsx(Rc::new((m.export("default").unwrap().clone(), vec![])));
        it.render(&root)
    }

    #[test]
    fn a_component_call_resolves_its_variant_classes_and_keeps_its_children() {
        let out = render(
            r#"import { Button } from "@/components/ui/button"
import { ArrowUpIcon } from "lucide-react"
export default function Demo() {
  return <div className="flex">{["a", "b"].map((t) => <Button key={t} variant="outline" className="w-full">Go {t}<ArrowUpIcon /></Button>)}</div>
}"#,
        );
        let [Node::El(root)] = out.as_slice() else { panic!("one root") };
        assert_eq!(root.children.len(), 2);
        let Node::El(b) = &root.children[1] else { panic!("an element") };
        assert_eq!(b.tag, "button");
        assert_eq!(b.class, "inline-flex text-sm border h-9 w-full");
        assert_eq!(b.attr("data-variant"), Some("outline"));
        let comp = b.comps.first().unwrap();
        assert_eq!((comp.item.as_str(), comp.export.as_str()), ("button", "Button"));
        assert_eq!(comp.axes, vec![("variant".to_string(), "outline".to_string()), ("size".to_string(), "default".to_string())]);
        assert!(matches!(&b.children[0], Node::Text(t) if t == "Go b"));
        assert!(matches!(&b.children[1], Node::El(i) if i.icon.as_deref() == Some("arrow-up")));
    }

    #[test]
    fn a_signature_lists_the_values_a_prop_takes() {
        let program = crate::registry::tsx::parse(BUTTON).unwrap();
        let func = program["body"].as_array().unwrap().iter().find(|n| n["type"] == "FunctionDeclaration").unwrap();
        assert_eq!(declared_values(func, "size"), vec!["default", "lg"]);
    }

    #[test]
    fn icon_components_are_named_like_their_icon() {
        assert_eq!(icon_name("ArrowUpIcon"), "arrow-up");
        assert_eq!(icon_name("Trash2"), "trash-2");
        assert_eq!(icon_name("ChevronsUpDownIcon"), "chevrons-up-down");
    }

    #[test]
    fn text_across_lines_is_joined_like_jsx_does() {
        assert_eq!(jsx_text("\n   Click save when you&apos;re\n   done.\n  "), "Click save when you're done.");
        assert_eq!(jsx_text(" a "), " a ");
    }
}
