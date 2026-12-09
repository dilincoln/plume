//! CSS colours as registries write them (`oklch(...)`, bare HSL triplets, hex) into the hex
//! strings a design document holds.

/// Red, green, blue and alpha, each 0..1.
pub type Rgba = [f32; 4];

fn number(t: &str, percent_of: f32) -> Option<f32> {
    let t = t.trim();
    match t.strip_suffix('%') {
        Some(p) => p.trim().parse::<f32>().ok().map(|v| v / 100.0 * percent_of),
        None => t.trim_end_matches("deg").parse::<f32>().ok(),
    }
}

fn gamma(linear: f32) -> f32 {
    let v = linear.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn oklch(l: f32, c: f32, h: f32) -> [f32; 3] {
    let (a, b) = (c * h.to_radians().cos(), c * h.to_radians().sin());
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        gamma(4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_),
        gamma(-1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_),
        gamma(-0.004_196_086_4 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_),
    ]
}

fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m]
}

/// Reads one CSS colour. None for what is not a plain colour (`var(...)`, keywords, gradients).
pub fn parse(css: &str) -> Option<Rgba> {
    let t = css.trim();
    if let Some(hex) = t.strip_prefix('#') {
        let digits: Vec<u32> = hex.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;
        let byte = |i: usize| (digits[i] * 16 + digits[i + 1]) as f32 / 255.0;
        return match digits.len() {
            3 | 4 => Some([digits[0] as f32 / 15.0, digits[1] as f32 / 15.0, digits[2] as f32 / 15.0, digits.get(3).map(|a| *a as f32 / 15.0).unwrap_or(1.0)]),
            6 => Some([byte(0), byte(2), byte(4), 1.0]),
            8 => Some([byte(0), byte(2), byte(4), byte(6)]),
            _ => None,
        };
    }
    match t {
        "white" => return Some([1.0, 1.0, 1.0, 1.0]),
        "black" => return Some([0.0, 0.0, 0.0, 1.0]),
        "transparent" => return Some([0.0, 0.0, 0.0, 0.0]),
        _ => {}
    }
    let (func, body) = match t.find('(') {
        Some(i) => (&t[..i], t[i + 1..].strip_suffix(')')?),
        // A bare `H S% L%` triplet, the older registry form.
        None => ("hsl", t),
    };
    let (channels, alpha) = match body.split_once('/') {
        Some((c, a)) => (c, number(a, 1.0)?),
        None => (body, 1.0),
    };
    let parts: Vec<&str> = channels.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).collect();
    let (rgb, alpha) = match (func, parts.as_slice()) {
        ("oklch", [l, c, h]) => (oklch(number(l, 1.0)?, number(c, 0.4)?, number(h, 360.0)?), alpha),
        ("hsl" | "hsla", [h, s, l, rest @ ..]) => (hsl(number(h, 360.0)?, number(s, 1.0)?, number(l, 1.0)?), rest.first().and_then(|a| number(a, 1.0)).unwrap_or(alpha)),
        ("rgb" | "rgba", [r, g, b, rest @ ..]) => ([number(r, 255.0)? / 255.0, number(g, 255.0)? / 255.0, number(b, 255.0)? / 255.0], rest.first().and_then(|a| number(a, 1.0)).unwrap_or(alpha)),
        _ => return None,
    };
    Some([rgb[0], rgb[1], rgb[2], alpha.clamp(0.0, 1.0)])
}

/// `#RRGGBB`, or `#RRGGBBAA` when the colour is not opaque.
pub fn hex(c: Rgba) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if b(c[3]) == 255 {
        format!("#{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]))
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", b(c[0]), b(c[1]), b(c[2]), b(c[3]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_colours_become_hex() {
        assert_eq!(hex(parse("oklch(1 0 0)").unwrap()), "#ffffff");
        assert_eq!(hex(parse("oklch(0.145 0 0)").unwrap()), "#0a0a0a");
        assert_eq!(hex(parse("oklch(0.577 0.245 27.325)").unwrap()), "#e7000b");
        assert_eq!(hex(parse("oklch(1 0 0 / 10%)").unwrap()), "#ffffff1a");
        assert_eq!(hex(parse("oklch(63.7% 0.237 25.331)").unwrap()), "#fb2c36");
        assert_eq!(hex(parse("0 0% 3.9%").unwrap()), "#0a0a0a");
        assert_eq!(hex(parse("#FFF").unwrap()), "#ffffff");
        assert!(parse("var(--x)").is_none());
    }
}
