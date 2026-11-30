//! Icon layers (`"type": "icon"` with `icon` and `library`; the older `icon_font` with
//! `iconFontName` and `iconFontFamily` reads the same). An icon is one glyph of an icon font:
//!
//! - the glyph is laid out at 14 px with a line exactly as tall as the font size, the leading
//!   split above and below (`heightMultiplier: 1, halfLeading`), in a box as wide as its advance;
//! - that box is scaled by min(width, height) / min(advance, 14) and centred in the layer;
//! - it is filled with the layer's fill; variable icon fonts get `wght` = the layer's `weight`
//!   (200 when it has none).
//!
//! Six families, in four sets: lucide (bundled: lucide-static 0.563.0, ISC licence in
//! assets/lucide-LICENSE.txt), phosphor, feather and Material Symbols Outlined / Rounded / Sharp,
//! downloaded the first time they are used and cached.
//! Glyphs are rasterised into coverage masks at the size they appear on screen and kept as
//! textures, so holes and curves come out as the font draws them.

use ab_glyph::{Font, FontVec, PxScale, VariableFont};
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

const LUCIDE_WOFF2: &[u8] = include_bytes!("../assets/lucide.woff2");
const SETS: &str = include_str!("../assets/icon-sets.txt");

/// The families the Icon section offers, in its order.
pub const FAMILIES: [&str; 6] = ["Material Symbols Outlined", "Material Symbols Rounded", "Material Symbols Sharp", "feather", "lucide", "phosphor"];
/// What a new icon is: 24 × 24, "heart" from lucide.
pub const DEFAULT_FAMILY: &str = "lucide";
pub const DEFAULT_NAME: &str = "heart";
pub const DEFAULT_SIZE: f32 = 24.0;
/// The weight variable icon fonts are drawn at when the layer gives none.
pub const DEFAULT_WEIGHT: f32 = 200.0;
/// Masks are made at whole pixel sizes up to this; bigger icons scale the biggest mask up.
const MAX_PX: u32 = 512;

fn font_url(family: &str) -> Option<&'static str> {
    Some(match family {
        "lucide" => "bundled",
        "phosphor" => "https://unpkg.com/phosphor-icons@1.4.2/src/fonts/Phosphor.woff2",
        "feather" => "https://hctfc8iexhqk0x3o.public.blob.vercel-storage.com/feather.ttf",
        "Material Symbols Outlined" => "https://fonts.gstatic.com/s/materialsymbolsoutlined/v290/kJEhBvYX7BgnkSrUwT8OhrdQw4oELdPIeeII9v6oFsfjAOVZBgs.ttf",
        "Material Symbols Rounded" => "https://fonts.gstatic.com/s/materialsymbolsrounded/v291/sykg-zNym6YjUruM-QrEh7-nyTnjDwKNJ_190Fjzb6kLCeA_PQ.ttf",
        "Material Symbols Sharp" => "https://fonts.gstatic.com/s/materialsymbolssharp/v287/gNMVW2J8Roq16WD5tFNRaeLQk6-SHQ_R00k4aWTSTGlMyd8.ttf",
        _ => return None,
    })
}

/// One icon set: its icons (name, code point) in the list's order, and the families drawing them.
pub struct IconSet {
    pub families: Vec<&'static str>,
    pub icons: Vec<(&'static str, char)>,
    index: HashMap<&'static str, char>,
}

pub fn sets() -> &'static [IconSet] {
    static S: OnceLock<Vec<IconSet>> = OnceLock::new();
    S.get_or_init(|| {
        let mut out: Vec<IconSet> = Vec::new();
        for line in SETS.lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            if let Some(h) = line.strip_prefix('@') {
                let (_, fams) = h.split_once('|').unwrap_or((h, ""));
                out.push(IconSet { families: fams.split(',').filter(|f| !f.is_empty()).collect(), icons: Vec::new(), index: HashMap::new() });
                continue;
            }
            let (Some(set), Some((name, hex))) = (out.last_mut(), line.split_once(' ')) else { continue };
            if let Some(c) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32) {
                set.icons.push((name, c));
                set.index.insert(name, c);
            }
        }
        out
    })
}

/// The family name as the list spells it (names are matched without regard to case).
pub fn canonical(family: &str) -> Option<&'static str> {
    FAMILIES.iter().copied().find(|f| f.eq_ignore_ascii_case(family.trim()))
}

/// The set a family draws.
pub fn set_for(family: &str) -> Option<&'static IconSet> {
    let fam = canonical(family)?;
    sets().iter().find(|s| s.families.contains(&fam))
}

/// Whether an icon of this family and name exists.
#[cfg(test)]
pub fn known(family: &str, name: &str) -> bool {
    set_for(family).is_some_and(|s| s.index.contains_key(name))
}

/// Icons of a family whose names hold `query` (any case), in the list's order.
pub fn search(family: &str, query: &str) -> Vec<&'static str> {
    let Some(set) = set_for(family) else { return Vec::new() };
    let q = query.trim().to_lowercase();
    set.icons.iter().filter(|(n, _)| q.is_empty() || n.contains(q.as_str())).map(|(n, _)| *n).collect()
}

enum FontState {
    Loading,
    Ready(Arc<Vec<u8>>),
    Failed,
}

#[derive(Default)]
struct Store {
    fonts: HashMap<&'static str, FontState>,
    /// A face per (family, weight), with its variation set.
    faces: HashMap<(&'static str, u32), Option<FontVec>>,
    masks: HashMap<(&'static str, &'static str, u32, u32), Option<(TextureHandle, f32)>>,
}

fn store() -> &'static Mutex<Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Store::default()))
}

fn lock() -> std::sync::MutexGuard<'static, Store> {
    store().lock().unwrap_or_else(|e| e.into_inner())
}

/// Some icon font is still downloading.
pub fn busy() -> bool {
    lock().fonts.values().any(|f| matches!(f, FontState::Loading))
}

/// The font file of a family: ready, or asked for (downloaded on a background thread).
fn font_bytes(st: &mut Store, fam: &'static str, ctx: &egui::Context) -> Option<Arc<Vec<u8>>> {
    match st.fonts.get(fam) {
        Some(FontState::Ready(b)) => return Some(b.clone()),
        Some(_) => return None,
        None => {}
    }
    let url = font_url(fam)?;
    if url == "bundled" {
        let b = crate::fonts::to_sfnt(LUCIDE_WOFF2.to_vec()).map(Arc::new);
        st.fonts.insert(fam, match &b {
            Ok(b) => FontState::Ready(b.clone()),
            Err(e) => {
                eprintln!("icon font {fam}: {e}");
                FontState::Failed
            }
        });
        return b.ok();
    }
    st.fonts.insert(fam, FontState::Loading);
    let ctx = ctx.clone();
    let done = move |res: Result<Vec<u8>, String>| {
        lock().fonts.insert(fam, match res {
            Ok(b) => FontState::Ready(Arc::new(b)),
            Err(e) => {
                eprintln!("icon font {fam}: {e}");
                FontState::Failed
            }
        });
        ctx.request_repaint();
    };
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::spawn(move || done(crate::fonts::url_file(url)));
    // In the browser the desktop app has (or downloads) the file.
    #[cfg(target_arch = "wasm32")]
    {
        let _ = url;
        crate::client::get(&format!("iconfont?family={}", crate::wire::pct_encode(fam)), move |r| done(r.map(|r| r.bytes)));
    }
    None
}

/// An icon family's font file for a browser client, waiting for a download when needed.
#[cfg(not(target_arch = "wasm32"))]
pub fn font_file(family: &str) -> Option<Arc<Vec<u8>>> {
    font_bytes_now(canonical(family)?)
}

/// What an icon looks like now.
pub enum Look {
    /// A white coverage mask of the glyph's box and that box's width / height.
    Mask(TextureHandle, f32),
    /// Its font is still on its way.
    Loading,
    /// No such family or icon, or its font failed.
    Missing,
}

/// The pixel size a mask is made at for an icon `px` pixels across (its shorter side) on screen:
/// exact while small, in coarser steps above 64 (zooming doesn't make a texture per frame).
pub fn mask_size(px: f32) -> u32 {
    let p = px.ceil().max(1.0) as u32;
    if p <= 64 {
        p
    } else {
        let step = (p / 8).next_power_of_two().max(8);
        p.div_ceil(step) * step
    }
    .min(MAX_PX)
}

/// The icon as a mask whose shorter side is `px` pixels.
pub fn look(ctx: &egui::Context, family: &str, name: &str, weight: f32, px: u32) -> Look {
    let Some(fam) = canonical(family) else { return Look::Missing };
    let Some(set) = set_for(fam) else { return Look::Missing };
    let Some((name, ch)) = set.index.get_key_value(name).map(|(n, c)| (*n, *c)) else { return Look::Missing };
    let w = weight.round().clamp(1.0, 1000.0) as u32;
    let key = (fam, name, w, px);
    let mut st = lock();
    if let Some(m) = st.masks.get(&key) {
        return m.clone().map(|(t, a)| Look::Mask(t, a)).unwrap_or(Look::Missing);
    }
    let Some(bytes) = font_bytes(&mut st, fam, ctx) else {
        return if matches!(st.fonts.get(fam), Some(FontState::Loading)) { Look::Loading } else { Look::Missing };
    };
    let face = st.faces.entry((fam, w)).or_insert_with(|| {
        let mut f = FontVec::try_from_vec((*bytes).clone()).ok()?;
        f.set_variation(b"wght", w as f32);
        Some(f)
    });
    let made = face.as_ref().and_then(|f| render(f, ch, px)).map(|(img, aspect)| (ctx.load_texture(format!("icon:{fam}:{name}:{w}:{px}"), img, TextureOptions::LINEAR), aspect));
    st.masks.insert(key, made.clone());
    made.map(|(t, a)| Look::Mask(t, a)).unwrap_or(Look::Missing)
}

/// The glyph's box (advance × one line at the layout size, half-leading) rasterised with its
/// shorter side `px` pixels: the image and the box's width / height.
fn render(font: &FontVec, ch: char, px: u32) -> Option<(ColorImage, f32)> {
    let id = font.glyph_id(ch);
    if id.0 == 0 {
        return None;
    }
    let upem = font.units_per_em()?;
    let (asc, desc) = (font.ascent_unscaled(), font.descent_unscaled());
    let adv = font.h_advance_unscaled(id).max(1.0);
    // In font units: the line is one em tall; the baseline sits under half the leading plus
    // the ascent.
    let baseline = (upem - (asc - desc)) / 2.0 + asc;
    let short = adv.min(upem);
    let k = px as f32 / short; // pixels per unit
    let (wpx, hpx) = ((adv * k).round().max(1.0) as usize, (upem * k).round().max(1.0) as usize);
    let scale = PxScale::from(k * font.height_unscaled());
    let glyph = id.with_scale_and_position(scale, ab_glyph::point(0.0, baseline * k));
    let outline = font.outline_glyph(glyph)?;
    let b = outline.px_bounds();
    let mut alpha = vec![0u8; wpx * hpx];
    outline.draw(|x, y, c| {
        let (xx, yy) = (b.min.x as i32 + x as i32, b.min.y as i32 + y as i32);
        if xx >= 0 && yy >= 0 && (xx as usize) < wpx && (yy as usize) < hpx {
            let a = &mut alpha[yy as usize * wpx + xx as usize];
            *a = (*a).max((c.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    });
    let pixels = alpha.into_iter().map(|a| Color32::from_rgba_premultiplied(a, a, a, a)).collect();
    Some((ColorImage::new([wpx, hpx], pixels), adv / upem))
}

/// The font file of a family for an export, waiting for it when needed: bundled, already
/// loaded, in the download cache, or downloaded now.
fn font_bytes_now(fam: &'static str) -> Option<Arc<Vec<u8>>> {
    if let Some(FontState::Ready(b)) = lock().fonts.get(fam) {
        return Some(b.clone());
    }
    let url = font_url(fam)?;
    let b = Arc::new(if url == "bundled" { crate::fonts::to_sfnt(LUCIDE_WOFF2.to_vec()).ok()? } else { crate::fonts::url_file(url).ok()? });
    lock().fonts.insert(fam, FontState::Ready(b.clone()));
    Some(b)
}

/// The icon's outline as SVG path data in a `w` × `h` layer's own coordinates, placed as the
/// canvas draws it, for an `<svg>` with `viewBox="0 0 w h"`. None when there's no such icon or its font can't be had.
pub fn svg_path(family: &str, name: &str, weight: f32, w: f32, h: f32) -> Option<String> {
    use std::fmt::Write;
    let fam = canonical(family)?;
    let ch = *set_for(fam)?.index.get(name)?;
    let bytes = font_bytes_now(fam)?;
    let mut font = FontVec::try_from_vec((*bytes).clone()).ok()?;
    font.set_variation(b"wght", weight.round().clamp(1.0, 1000.0));
    let id = font.glyph_id(ch);
    if id.0 == 0 {
        return None;
    }
    let upem = font.units_per_em()?;
    let (asc, desc) = (font.ascent_unscaled(), font.descent_unscaled());
    let adv = font.h_advance_unscaled(id).max(1.0);
    let baseline = (upem - (asc - desc)) / 2.0 + asc;
    let (size, off) = placement(w, h, adv / upem);
    let k = size.y / upem;
    let outline = font.outline(id)?;
    let pt = |p: ab_glyph::Point| (off.x + p.x * k, off.y + (baseline - p.y) * k);
    let n = |v: f32| {
        let s = format!("{v:.3}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s == "-0" { "0".to_string() } else { s.to_string() }
    };
    let mut d = String::new();
    let mut last: Option<ab_glyph::Point> = None;
    for c in &outline.curves {
        let (start, end) = match c {
            ab_glyph::OutlineCurve::Line(a, b) => (*a, *b),
            ab_glyph::OutlineCurve::Quad(a, _, b) => (*a, *b),
            ab_glyph::OutlineCurve::Cubic(a, _, _, b) => (*a, *b),
        };
        if last.is_none_or(|l| (l.x - start.x).abs() > 1e-3 || (l.y - start.y).abs() > 1e-3) {
            if last.is_some() {
                d.push('Z');
            }
            let (x, y) = pt(start);
            let _ = write!(d, "M{} {}", n(x), n(y));
        }
        match c {
            ab_glyph::OutlineCurve::Line(_, b) => {
                let (x, y) = pt(*b);
                let _ = write!(d, "L{} {}", n(x), n(y));
            }
            ab_glyph::OutlineCurve::Quad(_, c1, b) => {
                let ((x1, y1), (x, y)) = (pt(*c1), pt(*b));
                let _ = write!(d, "Q{} {} {} {}", n(x1), n(y1), n(x), n(y));
            }
            ab_glyph::OutlineCurve::Cubic(_, c1, c2, b) => {
                let ((x1, y1), (x2, y2), (x, y)) = (pt(*c1), pt(*c2), pt(*b));
                let _ = write!(d, "C{} {} {} {} {} {}", n(x1), n(y1), n(x2), n(y2), n(x), n(y));
            }
        }
        last = Some(end);
    }
    if last.is_some() {
        d.push('Z');
    }
    Some(d)
}

/// Draw an icon into a screen rectangle of the app's own interface (toolbar, layer list, icon
/// picker), in `color`. Draws nothing while its font loads; false when there's no such icon.
pub fn paint_ui(p: &egui::Painter, r: egui::Rect, family: &str, name: &str, color: Color32) -> bool {
    let ppp = p.ctx().pixels_per_point();
    let px = mask_size(r.width().min(r.height()) * ppp);
    match look(p.ctx(), family, name, DEFAULT_WEIGHT, px) {
        Look::Mask(tex, aspect) => {
            let (size, off) = placement(r.width(), r.height(), aspect);
            let rect = egui::Rect::from_min_size(r.min + off, size);
            p.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), color);
            true
        }
        Look::Loading => true,
        Look::Missing => false,
    }
}

/// Where the glyph's box goes in a `w` × `h` layer: its size and offset.
pub fn placement(w: f32, h: f32, aspect: f32) -> (eframe::egui::Vec2, eframe::egui::Vec2) {
    // The box is `aspect` × 1 in ems (the 14 px line), scaled so its shorter side
    // matches the layer's.
    let em = w.min(h) / aspect.min(1.0).max(1e-6);
    let size = eframe::egui::vec2(aspect * em, em);
    (size, eframe::egui::vec2((w - size.x) / 2.0, (h - size.y) / 2.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_load_with_their_families() {
        let s = sets();
        assert_eq!(s.len(), 4);
        assert_eq!(set_for("lucide").unwrap().icons.len(), 1668);
        assert!(known("lucide", "radio-tower"));
        assert!(known("LUCIDE", "bone"));
        assert!(known("Material Symbols Rounded", "search"));
        assert!(known("phosphor", "activity-thin"));
        assert!(known("feather", "box"));
        assert!(!known("lucide", "no-such-icon"));
        assert_eq!(search("lucide", "radio").first(), Some(&"radio"));
    }

    #[test]
    fn glyph_fills_the_em_square() {
        // radio-tower spans the font's units 41..959 across and 38..958 down (of 1000): at
        // 100 px the ink starts about 4 px in from the left and the top (M3.121 .625 in a 16 px
        // box).
        let bytes = crate::fonts::to_sfnt(LUCIDE_WOFF2.to_vec()).unwrap();
        let f = FontVec::try_from_vec(bytes).unwrap();
        let ch = set_for("lucide").unwrap().index["radio-tower"];
        let (img, aspect) = render(&f, ch, 100).expect("rendered");
        assert!((aspect - 1.0).abs() < 1e-3);
        assert_eq!(img.size, [100, 100]);
        let ink = |x: usize, y: usize| img.pixels[y * 100 + x].a() > 128;
        let left = (0..100).find(|&x| (0..100).any(|y| ink(x, y))).unwrap();
        let top = (0..100).find(|&y| (0..100).any(|x| ink(x, y))).unwrap();
        assert!((3..=6).contains(&left), "left {left}");
        assert!((3..=6).contains(&top), "top {top}");
    }

    #[test]
    fn lucide_icons_export_as_paths_inside_their_box() {
        let d = svg_path("lucide", "radio-tower", 200.0, 16.0, 16.0).unwrap();
        assert!(d.starts_with('M') && d.ends_with('Z'), "{d}");
        let nums: Vec<f32> = d.split(|c: char| c.is_ascii_alphabetic() || c == ' ').filter_map(|t| t.parse().ok()).collect();
        assert!(nums.iter().all(|v| (-0.5..=16.5).contains(v)), "{d}");
        assert!(svg_path("lucide", "no-such-icon", 200.0, 16.0, 16.0).is_none());
    }

    #[test]
    fn placement_centres_the_box() {
        let (s, o) = placement(16.0, 16.0, 1.0);
        assert_eq!((s.x, s.y, o.x, o.y), (16.0, 16.0, 0.0, 0.0));
        let (s, o) = placement(40.0, 20.0, 1.0);
        assert_eq!((s.x, s.y, o.x, o.y), (20.0, 20.0, 10.0, 0.0));
    }
}
