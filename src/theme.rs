//! Interface colours (light and dark).

use eframe::egui::{self, Color32, CornerRadius, Stroke};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub canvas: Color32,
    pub panel: Color32,
    pub island: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent_bg: Color32,
    pub selection: Color32,
}

/// Canvas overlay blue (selection, hover, handles).
pub const SELECTION: Color32 = Color32::from_rgb(0x3d, 0x99, 0xff);
/// Component (reusable layer) colour: magenta, picked by `app::ui_color`.
pub const COMPONENT: Color32 = Color32::from_rgb(0xd4, 0x80, 0xff);
/// Instance colour: purple.
pub const INSTANCE: Color32 = Color32::from_rgb(0x95, 0x80, 0xff);

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            dark,
            canvas: Color32::from_rgb(0x18, 0x18, 0x1b),
            panel: Color32::from_rgb(0x1f, 0x1f, 0x23),
            island: Color32::from_rgb(0x27, 0x27, 0x2a),
            border: Color32::from_rgb(0x3f, 0x3f, 0x46),
            text: Color32::from_rgb(0xf4, 0xf4, 0xf5),
            muted: Color32::from_rgb(0xa1, 0xa1, 0xaa),
            accent_bg: Color32::from_rgb(0x3f, 0x3f, 0x46),
            selection: SELECTION,
        }
    } else {
        Palette {
            dark,
            canvas: Color32::from_rgb(0xf6, 0xf6, 0xf6),
            panel: Color32::from_rgb(0xfa, 0xfa, 0xfa),
            island: Color32::WHITE,
            border: Color32::from_rgb(0xe4, 0xe4, 0xe7),
            text: Color32::from_rgb(0x18, 0x18, 0x1b),
            muted: Color32::from_rgb(0x71, 0x71, 0x7a),
            accent_bg: Color32::from_rgb(0xf4, 0xf4, 0xf5),
            selection: SELECTION,
        }
    }
}

pub fn apply(ctx: &egui::Context, p: &Palette) {
    let mut v = if p.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.panel;
    v.window_fill = p.island;
    v.extreme_bg_color = if p.dark { Color32::from_rgb(0x18, 0x18, 0x1b) } else { Color32::WHITE };
    v.faint_bg_color = p.accent_bg;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.override_text_color = Some(p.text);
    v.selection.bg_fill = p.selection.gamma_multiply(if p.dark { 0.6 } else { 0.25 });
    v.selection.stroke = Stroke::new(1.0, p.selection);
    v.hyperlink_color = p.selection;
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(6);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    v.widgets.inactive.weak_bg_fill = p.accent_bg;
    v.widgets.inactive.bg_fill = p.accent_bg;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.weak_bg_fill = if p.dark { Color32::from_rgb(0x34, 0x34, 0x3a) } else { Color32::from_rgb(0xe9, 0xe9, 0xec) };
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.border);
    v.widgets.active.weak_bg_fill = if p.dark { Color32::from_rgb(0x44, 0x44, 0x4c) } else { Color32::from_rgb(0xdd, 0xdd, 0xe2) };
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(7.0, 3.0);
        s.spacing.interact_size.y = 22.0;
        use egui::{FontFamily, FontId, TextStyle};
        s.text_styles.insert(TextStyle::Body, FontId::new(12.5, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Button, FontId::new(12.5, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Small, FontId::new(11.0, FontFamily::Proportional));
        s.text_styles.insert(TextStyle::Heading, FontId::new(14.0, FontFamily::Name("w500".into())));
        s.text_styles.insert(TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace));
    });
}

/// The interface font's file for a weight (400, 500 or 700): Noto Sans from the system, when
/// it is installed.
#[cfg(not(target_arch = "wasm32"))]
pub fn ui_font_file(weight: u16) -> Option<Vec<u8>> {
    let file = match weight {
        400 => "NotoSans-Regular.ttf",
        500 => "NotoSans-Medium.ttf",
        700 => "NotoSans-Bold.ttf",
        _ => return None,
    };
    let dirs = ["/usr/share/fonts/noto", "/usr/share/fonts/truetype/noto", "/usr/share/fonts/google-noto", "/usr/share/fonts/noto-fonts"];
    dirs.iter().find_map(|d| std::fs::read(std::path::Path::new(d).join(file)).ok())
}

/// The font set for the interface and for text without a family of its own: the three Noto
/// Sans weights where given, the built-in font for any that is missing.
pub fn font_definitions(regular: Option<Vec<u8>>, medium: Option<Vec<u8>>, bold: Option<Vec<u8>>) -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let mut have = |key: &str, bytes: Option<Vec<u8>>| -> bool {
        match bytes {
            Some(bytes) => {
                fonts.font_data.insert(key.into(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
                true
            }
            None => false,
        }
    };
    let reg = have("noto-400", regular);
    let med = have("noto-500", medium);
    let bold = have("noto-700", bold);
    let base: Vec<String> = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    if reg {
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "noto-400".into());
    }
    let mut fam = |name: &str, key: Option<&str>| {
        let mut list = Vec::new();
        if let Some(k) = key {
            list.push(k.to_string());
        } else if reg {
            list.push("noto-400".to_string());
        }
        list.extend(base.iter().cloned());
        fonts.families.insert(egui::FontFamily::Name(name.into()), list);
    };
    fam("w500", if med { Some("noto-500") } else { None });
    fam("w700", if bold { Some("noto-700") } else if med { Some("noto-500") } else { None });
    fonts
}

/// Load Noto Sans weights from the system when present; otherwise the built-in font serves every weight.
#[cfg(not(target_arch = "wasm32"))]
pub fn install_fonts(ctx: &egui::Context) {
    crate::fonts::install(ctx, font_definitions(ui_font_file(400), ui_font_file(500), ui_font_file(700)));
}

/// In the browser client: start with the built-in font, then take the interface fonts the
/// desktop app uses, so text without a family of its own is drawn (and measured) the same.
#[cfg(target_arch = "wasm32")]
pub fn install_fonts(ctx: &egui::Context) {
    use std::sync::{Arc, Mutex};
    crate::fonts::install(ctx, font_definitions(None, None, None));
    crate::fonts::expect_interface_fonts();
    let got: Arc<Mutex<Vec<(u16, Option<Vec<u8>>)>>> = Default::default();
    for weight in [400u16, 500, 700] {
        let got = got.clone();
        crate::client::get(&format!("uifont?weight={weight}"), move |r| {
            let bytes = r.ok().filter(|f| f.status == 200).map(|f| f.bytes);
            let Ok(mut got) = got.lock() else { return };
            got.push((weight, bytes));
            if got.len() == 3 {
                let mut take = |w: u16| got.iter_mut().find(|(x, _)| *x == w).and_then(|(_, b)| b.take());
                let (a, b, c) = (take(400), take(500), take(700));
                crate::fonts::rebase(font_definitions(a, b, c));
            }
        });
    }
}
