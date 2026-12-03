//! CSS colour parsing and the linear-light conversions animation uses
//! (`animation/binding-values.ts`).

/// Parses any CSS colour into non-linear sRGB `[r, g, b, a]` in 0..=1.
pub fn parse_color(color: &str) -> Option<[f64; 4]> {
    let color = color.trim();
    if color.eq_ignore_ascii_case("transparent") {
        return Some([0.0, 0.0, 0.0, 0.0]);
    }
    let parsed = csscolorparser::parse(color).ok()?;
    Some([parsed.r as f64, parsed.g as f64, parsed.b as f64, parsed.a as f64])
}

/// Parses a colour into 8-bit RGBA, falling back to `fallback` when it
/// doesn't parse.
pub fn parse_rgba8(color: &str, fallback: [u8; 4]) -> [u8; 4] {
    parse_color(color)
        .map(|[r, g, b, a]| [to_u8(r), to_u8(g), to_u8(b), to_u8(a)])
        .unwrap_or(fallback)
}

fn to_u8(value: f64) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub fn srgb_to_linear(value: f64) -> f64 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

pub fn linear_to_srgb(value: f64) -> f64 {
    let value = value.clamp(0.0, 1.0);
    if value <= 0.0031308 { value * 12.92 } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 }
}

pub fn parse_color_linear(color: &str) -> Option<[f64; 4]> {
    let [r, g, b, a] = parse_color(color)?;
    Some([srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b), a.clamp(0.0, 1.0)])
}

pub fn format_linear_rgba([r, g, b, a]: [f64; 4]) -> String {
    let (r, g, b) = (to_u8(linear_to_srgb(r)), to_u8(linear_to_srgb(g)), to_u8(linear_to_srgb(b)));
    let a = a.clamp(0.0, 1.0);
    if a < 1.0 {
        format!("#{r:02x}{g:02x}{b:02x}{:02x}", to_u8(a))
    } else {
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

pub fn format_hex(rgba: [u8; 4]) -> String {
    if rgba[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", rgba[0], rgba[1], rgba[2], rgba[3])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_forms() {
        assert_eq!(parse_rgba8("#ff0000", [0; 4]), [255, 0, 0, 255]);
        assert_eq!(parse_rgba8("rgba(0, 0, 255, 0.5)", [0; 4]), [0, 0, 255, 128]);
        assert_eq!(parse_rgba8("white", [0; 4]), [255, 255, 255, 255]);
        assert_eq!(parse_rgba8("transparent", [9; 4]), [0, 0, 0, 0]);
        assert_eq!(parse_rgba8("nonsense", [9; 4]), [9; 4]);
    }

    #[test]
    fn linear_round_trip() {
        let linear = parse_color_linear("#336699").unwrap();
        assert_eq!(format_linear_rgba(linear), "#336699");
    }
}
