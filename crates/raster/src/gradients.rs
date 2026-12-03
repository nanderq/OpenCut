//! Project background colours and CSS gradients (`apps/web/src/gradients/`,
//! `data/colors/`). The web parses the CSS `background` value and paints it
//! with Canvas 2D gradients (`drawCssBackground`); here every layer is
//! rasterised per pixel so repeating and conic gradients work too.
//!
//! Supported: comma-separated layers (the first one on top), plain colours,
//! `linear-`, `radial-` and `conic-gradient` plus their `repeating-` forms
//! (vendor prefixes are ignored). Linear: angles in `deg`/`grad`/`rad`/`turn`
//! and `to <side>`/`to <corner>` (corners follow the CSS "magic corner" rule).
//! Radial: `circle`/`ellipse`, extent keywords (`closest-side`, ...,
//! `contain`, `cover`), explicit radii and `at <position>`. Conic:
//! `from <angle>` and `at <position>`. Stops: one or two positions in `%`,
//! `px`, `em`/`rem` (16px; angles for conic) and interpolation hints.
//! Colours interpolate in premultiplied sRGB like CSS, and the result is
//! ordered-dithered to avoid banding.
//!
//! Not supported (the whole value fails to parse): `var()`, `calc()`,
//! `background-size`/`-position`/`-repeat` syntax inside the value,
//! 3/4-value positions with offsets and `in <colorspace>` interpolation.

use editor::color::parse_color;
use tiny_skia::Pixmap;

/// Paints a CSS background value (colour or gradient layers) at
/// width x height. None if it can't be parsed.
pub fn render_css_background(css: &str, width: u32, height: u32) -> Option<Pixmap> {
    let layers = parse_background(css)?;
    let mut pixmap = Pixmap::new(width, height)?;
    let (w, h) = (width as f32, height as f32);
    // CSS lists the top layer first; paint bottom-up.
    let painters: Vec<Painter> = layers
        .iter()
        .rev()
        .map(|layer| Painter::new(layer, w, h))
        .collect();
    let dither = painters
        .iter()
        .any(|p| !matches!(p.geometry, Geometry::Solid(_)));

    let mut row = vec![[0f32; 4]; width as usize];
    let stride = width as usize * 4;
    for (y, out) in pixmap.data_mut().chunks_exact_mut(stride).enumerate() {
        row.fill([0.0; 4]);
        let py = y as f32 + 0.5;
        for painter in &painters {
            painter.paint_row(&mut row, py);
        }
        for (x, (px, rgba)) in out.as_chunks_mut::<4>().0.iter_mut().zip(&row).enumerate() {
            let a = (rgba[3] * 255.0).round().clamp(0.0, 255.0);
            let d = if dither { BAYER[y & 3][x & 3] } else { 0.0 };
            for c in 0..3 {
                px[c] = (rgba[c] * 255.0 + d).round().clamp(0.0, a) as u8;
            }
            px[3] = a as u8;
        }
    }
    Some(pixmap)
}

/// Whether the value is a gradient (the compositor's `/gradient\(/i` test);
/// anything else is painted as a plain colour.
pub fn is_gradient(css: &str) -> bool {
    css.to_ascii_lowercase().contains("gradient(")
}

/// The solid swatches of the background picker (`data/colors/solid.ts`).
pub const SOLID_COLORS: &[&str] = &[
    "#ffffff", "#000000", "#ffe2e2", "#ffc9c9", "#ffa2a2", "#ff6467", "#fb2c36", "#e7000b",
    "#c10007", "#9f0712", "#82181a", "#460809", "#fff7ed", "#ffedd4", "#ffd6a7", "#ffb86a",
    "#ff8904", "#ff6900", "#f54900", "#ca3500", "#9f2d00", "#7e2a0c", "#441306", "#fffbeb",
    "#fef3c6", "#fee685", "#ffd230", "#ffb900", "#fe9a00", "#e17100", "#bb4d00", "#973c00",
    "#7b3306", "#461901", "#fefce8", "#fef9c2", "#fff085", "#ffdf20", "#fdc700", "#f0b100",
    "#d08700", "#a65f00", "#894b00", "#733e0a", "#432004", "#f7fee7", "#ecfcca", "#d8f999",
    "#bbf451", "#9ae600", "#7ccf00", "#5ea500", "#497d00", "#3c6300", "#35530e", "#192e03",
    "#f0fdf4", "#dcfce7", "#b9f8cf", "#7bf1a8", "#05df72", "#00c950", "#00a63e", "#008236",
    "#016630", "#0d542b", "#032e15", "#ecfdf5", "#d0fae5", "#a4f4cf", "#5ee9b5", "#00d492",
    "#00bc7d", "#009966", "#007a55", "#006045", "#004f3b", "#002c22", "#f0fdfa", "#cbfbf1",
    "#96f7e4", "#46ecd5", "#00d5be", "#00bba7", "#009689", "#00786f", "#005f5a", "#0b4f4a",
    "#022f2e", "#ecfeff", "#cefafe", "#a2f4fd", "#53eafd", "#00d3f2", "#00b8db", "#0092b8",
    "#007595", "#005f78", "#104e64", "#053345", "#f0f9ff", "#dff2fe", "#b8e6fe", "#74d4ff",
    "#00bcff", "#00a6f4", "#0084d1", "#0069a8", "#00598a", "#024a70", "#052f4a", "#eff6ff",
    "#dbeafe", "#bedbff", "#8ec5ff", "#51a2ff", "#2b7fff", "#155dfc", "#1447e6", "#193cb8",
    "#1c398e", "#162456", "#eef2ff", "#e0e7ff", "#c6d2ff", "#a3b3ff", "#7c86ff", "#615fff",
    "#4f39f6", "#432dd7", "#372aac", "#312c85", "#1e1a4d", "#f5f3ff", "#ede9fe", "#ddd6ff",
    "#c4b4ff", "#a684ff", "#8e51ff", "#7f22fe", "#7008e7", "#5d0ec0", "#4d179a", "#2f0d68",
    "#faf5ff", "#f3e8ff", "#e9d4ff", "#dab2ff", "#c27aff", "#ad46ff", "#9810fa", "#8200db",
    "#6e11b0", "#59168b", "#3c0366", "#fdf4ff", "#fae8ff", "#f6cfff", "#f4a8ff", "#ed6aff",
    "#e12afb", "#c800de", "#a800b7", "#8a0194", "#721378", "#4b004f", "#fdf2f8", "#fce7f3",
    "#fccee8", "#fda5d5", "#fb64b6", "#f6339a", "#e60076", "#c6005c", "#a3004c", "#861043",
    "#510424", "#fff1f2", "#ffe4e6", "#ffccd3", "#ffa1ad", "#ff637e", "#ff2056", "#ec003f",
    "#c70036", "#a50036", "#8b0836", "#4d0218", "#f8fafc", "#f1f5f9", "#e2e8f0", "#cad5e2",
    "#90a1b9", "#62748e", "#45556c", "#314158", "#1d293d", "#0f172b", "#020618", "#f9fafb",
    "#f3f4f6", "#e5e7eb", "#d1d5dc", "#99a1af", "#6a7282", "#4a5565", "#364153", "#1e2939",
    "#101828", "#030712", "#fafafa", "#f4f4f5", "#e4e4e7", "#d4d4d8", "#9f9fa9", "#71717b",
    "#52525c", "#3f3f46", "#27272a", "#18181b", "#09090b", "#f5f5f5", "#e5e5e5", "#d4d4d4",
    "#a1a1a1", "#737373", "#525252", "#404040", "#262626", "#171717", "#0a0a0a", "#fafaf9",
    "#f5f5f4", "#e7e5e4", "#d6d3d1", "#a6a09b", "#79716b", "#57534d", "#44403b", "#292524",
    "#1c1917", "#0c0a09",
];

/// A Pattern Craft background preset (`data/colors/pattern-craft.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatternPreset {
    pub name: &'static str,
    pub css: &'static str,
}

/// The "Pattern craft" section of the background picker, in picker order.
pub fn pattern_presets() -> Vec<PatternPreset> {
    PATTERN_PRESETS.to_vec()
}

// ---------------------------------------------------------------------------
// Parsed model
// ---------------------------------------------------------------------------

/// Premultiplied sRGB RGBA in 0..=1.
type Rgba = [f32; 4];

#[derive(Debug, Clone, PartialEq)]
enum Layer {
    Solid(Rgba),
    Gradient(Gradient),
}

#[derive(Debug, Clone, PartialEq)]
struct Gradient {
    kind: GradientKind,
    repeating: bool,
    stops: Vec<StopItem>,
}

#[derive(Debug, Clone, PartialEq)]
enum GradientKind {
    Linear(LinearDir),
    Radial(RadialSpec),
    Conic { from_deg: f32, at: Position },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum LinearDir {
    /// CSS angle: 0deg points up, clockwise.
    Angle(f32),
    /// `to <side>`/`to <corner>` as signs: x -1 left / 1 right, y -1 top / 1 bottom.
    Sides(i8, i8),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Length {
    Percent(f32),
    Px(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Position {
    x: Length,
    y: Length,
}

const CENTER: Position = Position {
    x: Length::Percent(50.0),
    y: Length::Percent(50.0),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extent {
    ClosestSide,
    FarthestSide,
    ClosestCorner,
    FarthestCorner,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RadialSize {
    Extent(Extent),
    Circle(Length),
    Ellipse(Length, Length),
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RadialSpec {
    circle: bool,
    size: RadialSize,
    at: Position,
}

#[derive(Debug, Clone, PartialEq)]
enum StopItem {
    /// A colour with zero, one or two positions (conic angles are stored as
    /// percentages of a turn).
    Color { color: Rgba, positions: Vec<Length> },
    /// A bare position between two colour stops: the colour midpoint.
    Hint(Length),
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

fn parse_background(css: &str) -> Option<Vec<Layer>> {
    let css = css.trim().to_ascii_lowercase();
    let css = css.strip_suffix(';').unwrap_or(&css);
    let layers: Vec<&str> = split_top_level(css, ',')?;
    if layers.is_empty() {
        return None;
    }
    layers.into_iter().map(parse_layer).collect()
}

fn parse_layer(layer: &str) -> Option<Layer> {
    if layer.is_empty() {
        return None;
    }
    if is_gradient(layer) {
        return parse_gradient(layer).map(Layer::Gradient);
    }
    parse_rgba(layer).map(Layer::Solid)
}

fn parse_rgba(color: &str) -> Option<Rgba> {
    let [r, g, b, a] = parse_color(color)?;
    let a = a.clamp(0.0, 1.0) as f32;
    Some([r as f32 * a, g as f32 * a, b as f32 * a, a])
}

/// Splits on `sep` outside parentheses, trimming each part. None when the
/// parentheses don't balance.
fn split_top_level(s: &str, sep: char) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            c if c == sep && depth == 0 => {
                parts.push(s[start..i].trim());
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    parts.push(s[start..].trim());
    Some(parts)
}

/// Whitespace-separated tokens outside parentheses.
fn tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (i, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if ch.is_whitespace() && depth == 0 {
            if let Some(st) = start.take() {
                out.push(&s[st..i]);
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(st) = start {
        out.push(&s[st..]);
    }
    out
}

fn parse_gradient(layer: &str) -> Option<Gradient> {
    let open = layer.find('(')?;
    let inner = layer.strip_suffix(')')?.get(open + 1..)?;
    // The opening paren must close at the very end.
    split_top_level(inner, ',')?;
    let mut name = layer[..open].trim();
    for prefix in ["-webkit-", "-moz-", "-ms-", "-o-"] {
        name = name.strip_prefix(prefix).unwrap_or(name);
    }
    let (repeating, base) = match name.strip_prefix("repeating-") {
        Some(base) => (true, base),
        None => (false, name),
    };
    let args = split_top_level(inner, ',')?;
    if args.iter().any(|a| a.is_empty()) {
        return None;
    }
    let first = args[0];
    let conic = base == "conic-gradient";
    let (kind, stop_args) = match base {
        "linear-gradient" => match parse_linear_prelude(first) {
            Some(dir) => (GradientKind::Linear(dir), &args[1..]),
            None => (GradientKind::Linear(LinearDir::Angle(180.0)), &args[..]),
        },
        "radial-gradient" => match parse_radial_prelude(first) {
            Some(spec) => (GradientKind::Radial(spec), &args[1..]),
            None => (
                GradientKind::Radial(RadialSpec {
                    circle: false,
                    size: RadialSize::Extent(Extent::FarthestCorner),
                    at: CENTER,
                }),
                &args[..],
            ),
        },
        "conic-gradient" => match parse_conic_prelude(first) {
            Some((from_deg, at)) => (GradientKind::Conic { from_deg, at }, &args[1..]),
            None => (
                GradientKind::Conic {
                    from_deg: 0.0,
                    at: CENTER,
                },
                &args[..],
            ),
        },
        _ => return None,
    };
    let stops = stop_args
        .iter()
        .map(|arg| parse_stop(arg, conic))
        .collect::<Option<Vec<_>>>()?;
    validate_stops(&stops)?;
    Some(Gradient {
        kind,
        repeating,
        stops,
    })
}

fn validate_stops(stops: &[StopItem]) -> Option<()> {
    let is_hint = |s: &StopItem| matches!(s, StopItem::Hint(_));
    if stops.is_empty() || is_hint(&stops[0]) || is_hint(&stops[stops.len() - 1]) {
        return None;
    }
    if stops.windows(2).any(|w| is_hint(&w[0]) && is_hint(&w[1])) {
        return None;
    }
    Some(())
}

fn parse_number(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|v| v.is_finite())
}

/// `deg`, `grad`, `rad`, `turn` or a unitless zero, in degrees.
fn parse_angle(tok: &str) -> Option<f32> {
    if let Some(v) = tok.strip_suffix("deg") {
        return parse_number(v);
    }
    if let Some(v) = tok.strip_suffix("grad") {
        return parse_number(v).map(|g| g * 0.9);
    }
    if let Some(v) = tok.strip_suffix("rad") {
        return parse_number(v).map(f32::to_degrees);
    }
    if let Some(v) = tok.strip_suffix("turn") {
        return parse_number(v).map(|t| t * 360.0);
    }
    (parse_number(tok) == Some(0.0)).then_some(0.0)
}

/// `%`, `px`, `em`/`rem` (16px, like the web) or a unitless zero.
fn parse_length(tok: &str) -> Option<Length> {
    if let Some(v) = tok.strip_suffix('%') {
        return parse_number(v).map(Length::Percent);
    }
    if let Some(v) = tok.strip_suffix("px") {
        return parse_number(v).map(Length::Px);
    }
    if let Some(v) = tok.strip_suffix("rem").or_else(|| tok.strip_suffix("em")) {
        return parse_number(v).map(|v| Length::Px(v * 16.0));
    }
    (parse_number(tok) == Some(0.0)).then_some(Length::Px(0.0))
}

fn parse_linear_prelude(arg: &str) -> Option<LinearDir> {
    let toks = tokens(arg);
    if let [tok] = toks.as_slice()
        && let Some(angle) = parse_angle(tok)
    {
        return Some(LinearDir::Angle(angle));
    }
    // `to right`, or the legacy bare `right` the web parser also accepts.
    let sides = match toks.first() {
        Some(&"to") => &toks[1..],
        _ => &toks[..],
    };
    if sides.is_empty() || sides.len() > 2 {
        return None;
    }
    let (mut sx, mut sy) = (0i8, 0i8);
    for side in sides {
        let (slot, value) = match *side {
            "left" => (&mut sx, -1),
            "right" => (&mut sx, 1),
            "top" => (&mut sy, -1),
            "bottom" => (&mut sy, 1),
            _ => return None,
        };
        if *slot != 0 {
            return None;
        }
        *slot = value;
    }
    Some(LinearDir::Sides(sx, sy))
}

fn parse_extent(tok: &str) -> Option<Extent> {
    Some(match tok {
        "closest-side" | "contain" => Extent::ClosestSide,
        "farthest-side" => Extent::FarthestSide,
        "closest-corner" => Extent::ClosestCorner,
        "farthest-corner" | "cover" => Extent::FarthestCorner,
        _ => return None,
    })
}

fn parse_radial_prelude(arg: &str) -> Option<RadialSpec> {
    let toks = tokens(arg);
    let (size_toks, at) = match toks.iter().position(|t| *t == "at") {
        Some(i) => (&toks[..i], parse_position(&toks[i + 1..])?),
        None => (&toks[..], CENTER),
    };
    let mut shape: Option<bool> = None;
    let mut extent = None;
    let mut lengths = Vec::new();
    for tok in size_toks {
        match *tok {
            "circle" | "ellipse" if shape.is_none() => shape = Some(*tok == "circle"),
            _ => {
                if let Some(e) = parse_extent(tok).filter(|_| extent.is_none()) {
                    extent = Some(e);
                } else {
                    lengths.push(parse_length(tok).filter(|_| lengths.len() < 2)?);
                }
            }
        }
    }
    if extent.is_some() && !lengths.is_empty() {
        return None;
    }
    let circle = shape.unwrap_or(lengths.len() == 1);
    let size = match (extent, lengths.as_slice()) {
        (Some(e), _) => RadialSize::Extent(e),
        (None, []) => RadialSize::Extent(Extent::FarthestCorner),
        // `ellipse 40px` is invalid CSS; the web draws it as a circle.
        (None, [r]) => RadialSize::Circle(*r),
        (None, [rx, ry]) if !circle => RadialSize::Ellipse(*rx, *ry),
        _ => return None,
    };
    Some(RadialSpec { circle, size, at })
}

fn parse_conic_prelude(arg: &str) -> Option<(f32, Position)> {
    let toks = tokens(arg);
    let mut rest = &toks[..];
    let mut from = 0.0;
    if rest.first() == Some(&"from") {
        from = parse_angle(rest.get(1)?)?;
        rest = &rest[2..];
    }
    let at = match rest {
        [] if toks.first() == Some(&"from") => CENTER,
        ["at", pos @ ..] => parse_position(pos)?,
        _ => return None,
    };
    Some((from, at))
}

#[derive(Clone, Copy, PartialEq)]
enum PosToken {
    Horizontal(f32),
    Vertical(f32),
    Center,
    Len(Length),
}

fn parse_position(toks: &[&str]) -> Option<Position> {
    let classify = |tok: &str| -> Option<PosToken> {
        Some(match tok {
            "left" => PosToken::Horizontal(0.0),
            "right" => PosToken::Horizontal(100.0),
            "top" => PosToken::Vertical(0.0),
            "bottom" => PosToken::Vertical(100.0),
            "center" => PosToken::Center,
            _ => PosToken::Len(parse_length(tok)?),
        })
    };
    let to_len = |t: PosToken| match t {
        PosToken::Horizontal(p) | PosToken::Vertical(p) => Length::Percent(p),
        PosToken::Center => Length::Percent(50.0),
        PosToken::Len(l) => l,
    };
    match toks {
        [one] => {
            let t = classify(one)?;
            Some(match t {
                PosToken::Vertical(_) => Position {
                    x: Length::Percent(50.0),
                    y: to_len(t),
                },
                _ => Position {
                    x: to_len(t),
                    y: Length::Percent(50.0),
                },
            })
        }
        [a, b] => {
            let (mut x, mut y) = (classify(a)?, classify(b)?);
            if matches!(x, PosToken::Vertical(_)) || matches!(y, PosToken::Horizontal(_)) {
                std::mem::swap(&mut x, &mut y);
            }
            if matches!(x, PosToken::Vertical(_)) || matches!(y, PosToken::Horizontal(_)) {
                return None;
            }
            Some(Position {
                x: to_len(x),
                y: to_len(y),
            })
        }
        _ => None,
    }
}

fn parse_stop(arg: &str, conic: bool) -> Option<StopItem> {
    let mut color = None;
    let mut positions = Vec::new();
    for tok in tokens(arg) {
        let position = if conic {
            parse_angle(tok)
                .map(|deg| Length::Percent(deg / 3.6))
                .or_else(|| parse_length(tok).filter(|l| matches!(l, Length::Percent(_))))
        } else {
            parse_length(tok)
        };
        match position {
            Some(p) if positions.len() < 2 => positions.push(p),
            Some(_) => return None,
            None if color.is_none() => color = Some(parse_rgba(tok)?),
            None => return None,
        }
    }
    match (color, positions.as_slice()) {
        (Some(color), _) => Some(StopItem::Color { color, positions }),
        (None, [hint]) => Some(StopItem::Hint(*hint)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Stops and colour ramp
// ---------------------------------------------------------------------------

struct ResolvedStops {
    /// Positions as fractions of the gradient line, non-decreasing.
    stops: Vec<(f32, Rgba)>,
    /// Hint position (same units) for the segment after each stop.
    hints: Vec<Option<f32>>,
}

fn resolve_stops(items: &[StopItem], to_fraction: impl Fn(Length) -> f32) -> ResolvedStops {
    let mut raw: Vec<(Option<f32>, Rgba)> = Vec::new();
    let mut hints: Vec<Option<f32>> = Vec::new();
    let mut pending_hint = None;
    for item in items {
        match item {
            StopItem::Hint(l) => pending_hint = Some(to_fraction(*l)),
            StopItem::Color { color, positions } => {
                let mut push = |pos: Option<f32>| {
                    if !raw.is_empty() {
                        hints.push(pending_hint.take());
                    }
                    raw.push((pos, *color));
                };
                if positions.is_empty() {
                    push(None);
                }
                for p in positions {
                    push(Some(to_fraction(*p)));
                }
            }
        }
    }

    let last = raw.len() - 1;
    raw[0].0.get_or_insert(0.0);
    raw[last].0.get_or_insert(1.0);
    // A stop before an earlier one moves up to it.
    let mut max = f32::NEG_INFINITY;
    for (pos, _) in &mut raw {
        if let Some(p) = pos {
            *p = p.max(max);
            max = *p;
        }
    }
    // Unpositioned runs spread evenly between their neighbours.
    let mut i = 0;
    while i < raw.len() {
        if raw[i].0.is_some() {
            i += 1;
            continue;
        }
        let start = i - 1;
        let end = (i..raw.len()).find(|&j| raw[j].0.is_some()).unwrap_or(last);
        let (p0, p1) = (raw[start].0.unwrap_or(0.0), raw[end].0.unwrap_or(1.0));
        let gap = (end - start) as f32;
        for (k, stop) in raw.iter_mut().enumerate().take(end).skip(start + 1) {
            stop.0 = Some(p0 + (p1 - p0) * (k - start) as f32 / gap);
        }
        i = end;
    }
    let stops: Vec<(f32, Rgba)> = raw
        .into_iter()
        .map(|(p, c)| (p.unwrap_or(0.0), c))
        .collect();
    let hints = hints
        .into_iter()
        .enumerate()
        .map(|(i, h)| h.map(|h| h.clamp(stops[i].0, stops[i + 1].0)))
        .collect();
    ResolvedStops { stops, hints }
}

fn lerp(a: Rgba, b: Rgba, f: f32) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f)
}

fn color_at(resolved: &ResolvedStops, t: f32) -> Rgba {
    let stops = &resolved.stops;
    let Some(i) = stops.iter().rposition(|(p, _)| *p <= t) else {
        return stops[0].1;
    };
    if i == stops.len() - 1 {
        return stops[i].1;
    }
    let ((p0, c0), (p1, c1)) = (stops[i], stops[i + 1]);
    let mut f = (t - p0) / (p1 - p0);
    if let Some(hint) = resolved.hints[i] {
        let h = (hint - p0) / (p1 - p0);
        f = if h <= 0.0 {
            1.0
        } else if h >= 1.0 {
            0.0
        } else {
            f.powf(0.5f32.ln() / h.ln())
        };
    }
    lerp(c0, c1, f)
}

const RAMP_SIZE: usize = 4096;

/// Colours along the gradient line, sampled into a table.
struct Ramp {
    start: f32,
    inv_span: f32,
    repeating: bool,
    table: Vec<Rgba>,
}

impl Ramp {
    fn new(resolved: &ResolvedStops, repeating: bool) -> Self {
        let stops = &resolved.stops;
        let (first, last) = (stops[0].0, stops[stops.len() - 1].0);
        let span = last - first;
        let solid = |color: Rgba| Ramp {
            start: 0.0,
            inv_span: 0.0,
            repeating: false,
            table: vec![color],
        };
        if stops.len() == 1 {
            return solid(stops[0].1);
        }
        if span <= 1e-6 {
            if repeating {
                // CSS: a zero-length repeating gradient paints its average colour.
                let n = stops.len() as f32;
                let sum = stops.iter().fold([0.0; 4], |acc: Rgba, (_, c)| {
                    std::array::from_fn(|i| acc[i] + c[i])
                });
                return solid(sum.map(|v| v / n));
            }
            return Ramp {
                start: first - 0.5e-6,
                inv_span: 1e6,
                repeating: false,
                table: vec![stops[0].1, stops[stops.len() - 1].1],
            };
        }
        let table = (0..RAMP_SIZE)
            .map(|i| color_at(resolved, first + span * i as f32 / (RAMP_SIZE - 1) as f32))
            .collect();
        Ramp {
            start: first,
            inv_span: 1.0 / span,
            repeating,
            table,
        }
    }

    #[inline]
    fn sample(&self, t: f32) -> Rgba {
        let n = self.table.len();
        if n == 1 {
            return self.table[0];
        }
        let mut u = (t - self.start) * self.inv_span;
        u = if self.repeating {
            u - u.floor()
        } else {
            u.clamp(0.0, 1.0)
        };
        let idx = (u * (n - 1) as f32 + 0.5) as usize;
        self.table[idx.min(n - 1)]
    }
}

// ---------------------------------------------------------------------------
// Painting
// ---------------------------------------------------------------------------

/// 4x4 ordered dither offsets in -0.5..0.5 of an 8-bit step.
const BAYER: [[f32; 4]; 4] = {
    const M: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let mut out = [[0.0; 4]; 4];
    let mut y = 0;
    while y < 4 {
        let mut x = 0;
        while x < 4 {
            out[y][x] = (M[y][x] as f32 + 0.5) / 16.0 - 0.5;
            x += 1;
        }
        y += 1;
    }
    out
};

enum Geometry {
    Solid(Rgba),
    /// t = (p - origin) . dir, already divided by the line length.
    Linear {
        ox: f32,
        oy: f32,
        dx: f32,
        dy: f32,
    },
    Radial {
        cx: f32,
        cy: f32,
        inv_rx: f32,
        inv_ry: f32,
    },
    /// t in turns from `from` (turns), clockwise from up.
    Conic {
        cx: f32,
        cy: f32,
        from: f32,
    },
}

struct Painter {
    geometry: Geometry,
    ramp: Option<Ramp>,
}

fn resolve_axis(length: Length, size: f32) -> f32 {
    match length {
        Length::Percent(p) => p / 100.0 * size,
        Length::Px(v) => v,
    }
}

fn radial_radii(spec: &RadialSpec, cx: f32, cy: f32, w: f32, h: f32) -> (f32, f32) {
    let (left, right, top, bottom) = (cx.abs(), (w - cx).abs(), cy.abs(), (h - cy).abs());
    let corners = [(left, top), (right, top), (left, bottom), (right, bottom)];
    let pick_corner = |farthest: bool| {
        let dist = |c: &&(f32, f32)| c.0.hypot(c.1);
        let pick = if farthest {
            corners.iter().max_by(|a, b| dist(a).total_cmp(&dist(b)))
        } else {
            corners.iter().min_by(|a, b| dist(a).total_cmp(&dist(b)))
        };
        pick.copied().unwrap_or((0.0, 0.0))
    };
    match spec.size {
        RadialSize::Circle(len) => {
            let r = match len {
                // Percentage circle radii are invalid CSS; the web uses the larger side.
                Length::Percent(p) => p / 100.0 * w.max(h),
                Length::Px(v) => v,
            };
            (r, r)
        }
        RadialSize::Ellipse(rx, ry) => (resolve_axis(rx, w), resolve_axis(ry, h)),
        RadialSize::Extent(extent) if spec.circle => {
            let r = match extent {
                Extent::ClosestSide => left.min(right).min(top).min(bottom),
                Extent::FarthestSide => left.max(right).max(top).max(bottom),
                Extent::ClosestCorner => {
                    let (x, y) = pick_corner(false);
                    x.hypot(y)
                }
                Extent::FarthestCorner => {
                    let (x, y) = pick_corner(true);
                    x.hypot(y)
                }
            };
            (r, r)
        }
        RadialSize::Extent(extent) => {
            let closest = (left.min(right), top.min(bottom));
            let farthest = (left.max(right), top.max(bottom));
            match extent {
                Extent::ClosestSide => closest,
                Extent::FarthestSide => farthest,
                Extent::ClosestCorner | Extent::FarthestCorner => {
                    // Same aspect ratio as the matching side extent, scaled to pass
                    // through the corner.
                    let far = extent == Extent::FarthestCorner;
                    let (sx, sy) = if far { farthest } else { closest };
                    if sx <= 0.0 || sy <= 0.0 {
                        return (0.0, 0.0);
                    }
                    let (dx, dy) = pick_corner(far);
                    let k = (dx / sx).hypot(dy / sy);
                    (sx * k, sy * k)
                }
            }
        }
    }
}

impl Painter {
    fn new(layer: &Layer, w: f32, h: f32) -> Self {
        let gradient = match layer {
            Layer::Solid(color) => {
                return Painter {
                    geometry: Geometry::Solid(*color),
                    ramp: None,
                };
            }
            Layer::Gradient(g) => g,
        };
        let (geometry, resolved) = match &gradient.kind {
            GradientKind::Linear(dir) => {
                let (dx, dy) = match *dir {
                    LinearDir::Angle(deg) => {
                        let r = deg.to_radians();
                        (r.sin(), -r.cos())
                    }
                    LinearDir::Sides(sx, sy) if sx != 0 && sy != 0 => {
                        // Perpendicular to the diagonal through the two neighbouring corners.
                        let (x, y) = (sx as f32 * h, sy as f32 * w);
                        let len = x.hypot(y);
                        (x / len, y / len)
                    }
                    LinearDir::Sides(sx, sy) => (sx as f32, sy as f32),
                };
                let len = (w * dx).abs() + (h * dy).abs();
                let len = len.max(1e-6);
                let (ox, oy) = (w / 2.0 - dx * len / 2.0, h / 2.0 - dy * len / 2.0);
                let resolved = resolve_stops(&gradient.stops, |l| match l {
                    Length::Percent(p) => p / 100.0,
                    Length::Px(v) => v / len,
                });
                (
                    Geometry::Linear {
                        ox,
                        oy,
                        dx: dx / len,
                        dy: dy / len,
                    },
                    resolved,
                )
            }
            GradientKind::Radial(spec) => {
                let (cx, cy) = (resolve_axis(spec.at.x, w), resolve_axis(spec.at.y, h));
                let (rx, ry) = radial_radii(spec, cx, cy, w, h);
                let (rx, ry) = (rx.max(1e-3), ry.max(1e-3));
                let resolved = resolve_stops(&gradient.stops, |l| match l {
                    Length::Percent(p) => p / 100.0,
                    Length::Px(v) => v / rx,
                });
                (
                    Geometry::Radial {
                        cx,
                        cy,
                        inv_rx: 1.0 / rx,
                        inv_ry: 1.0 / ry,
                    },
                    resolved,
                )
            }
            GradientKind::Conic { from_deg, at } => {
                let (cx, cy) = (resolve_axis(at.x, w), resolve_axis(at.y, h));
                let resolved = resolve_stops(&gradient.stops, |l| match l {
                    Length::Percent(p) => p / 100.0,
                    Length::Px(_) => 0.0,
                });
                (
                    Geometry::Conic {
                        cx,
                        cy,
                        from: from_deg / 360.0,
                    },
                    resolved,
                )
            }
        };
        Painter {
            geometry,
            ramp: Some(Ramp::new(&resolved, gradient.repeating)),
        }
    }

    fn paint_row(&self, row: &mut [Rgba], py: f32) {
        #[inline]
        fn over(dst: &mut Rgba, src: Rgba) {
            let k = 1.0 - src[3];
            for i in 0..4 {
                dst[i] = src[i] + dst[i] * k;
            }
        }
        let ramp = self.ramp.as_ref();
        let sample = |t: f32| ramp.map_or([0.0; 4], |r| r.sample(t));
        match self.geometry {
            Geometry::Solid(color) => row.iter_mut().for_each(|px| over(px, color)),
            Geometry::Linear { ox, oy, dx, dy } => {
                let base = (0.5 - ox) * dx + (py - oy) * dy;
                for (x, px) in row.iter_mut().enumerate() {
                    over(px, sample(base + x as f32 * dx));
                }
            }
            Geometry::Radial {
                cx,
                cy,
                inv_rx,
                inv_ry,
            } => {
                let ny = (py - cy) * inv_ry;
                let ny2 = ny * ny;
                for (x, px) in row.iter_mut().enumerate() {
                    let nx = (x as f32 + 0.5 - cx) * inv_rx;
                    over(px, sample((nx * nx + ny2).sqrt()));
                }
            }
            Geometry::Conic { cx, cy, from } => {
                let dy = py - cy;
                for (x, px) in row.iter_mut().enumerate() {
                    let dx = x as f32 + 0.5 - cx;
                    let turns = dx.atan2(-dy) / std::f32::consts::TAU;
                    over(px, sample((turns - from).rem_euclid(1.0)));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Presets
// ---------------------------------------------------------------------------

/// Gradients from Pattern Craft (https://patterncraft.fun/).
const PATTERN_PRESETS: &[PatternPreset] = &[
    PatternPreset {
        name: "Dreamy Sky Pink Glow",
        css: "radial-gradient(circle at 30% 70%, rgba(173, 216, 230, 0.35), transparent 60%), radial-gradient(circle at 70% 30%, rgba(255, 182, 193, 0.4), transparent 60%), white",
    },
    PatternPreset {
        name: "Soft Warm Pastel Texture",
        css: "radial-gradient(circle at 20% 80%, rgba(255, 182, 153, 0.3) 0%, transparent 50%), radial-gradient(circle at 80% 20%, rgba(255, 244, 214, 0.5) 0%, transparent 50%), radial-gradient(circle at 40% 40%, rgba(255, 182, 153, 0.1) 0%, transparent 50%), #fff8f0",
    },
    PatternPreset {
        name: "Warm Soft Coral & Cream",
        css: "radial-gradient(circle at 20% 80%, rgba(255, 160, 146, 0.25) 0%, transparent 50%), radial-gradient(circle at 80% 20%, rgba(255, 244, 228, 0.3) 0%, transparent 50%), radial-gradient(circle at 40% 40%, rgba(255, 160, 146, 0.15) 0%, transparent 50%), #fef9f7",
    },
    PatternPreset {
        name: "Soft Green Glow",
        css: "radial-gradient(circle at center, #8FFFB0, transparent), white",
    },
    PatternPreset {
        name: "Purple Glow Right",
        css: "radial-gradient(circle at top right, rgba(173, 109, 244, 0.5), transparent 70%), white",
    },
    PatternPreset {
        name: "Teal Glow Right",
        css: "radial-gradient(circle at top right, rgba(56, 193, 182, 0.5), transparent 70%), white",
    },
    PatternPreset {
        name: "Warm Orange Glow Right",
        css: "radial-gradient(circle at top right, rgba(255, 140, 60, 0.5), transparent 70%), white",
    },
    PatternPreset {
        name: "Cool Blue Glow Right",
        css: "radial-gradient(circle at top right, rgba(70, 130, 180, 0.5), transparent 70%), white",
    },
    PatternPreset {
        name: "Purple Glow Left",
        css: "radial-gradient(circle at top left, rgba(173, 109, 244, 0.5), transparent 70%), white",
    },
    PatternPreset {
        name: "Pastel Wave",
        css: "linear-gradient(120deg, #d5c5ff 0%, #a7f3d0 50%, #f0f0f0 100%)",
    },
    PatternPreset {
        name: "Aurora Dream Corner Whispers",
        css: "radial-gradient(ellipse 85% 65% at 8% 8%, rgba(175, 109, 255, 0.42), transparent 60%), radial-gradient(ellipse 75% 60% at 75% 35%, rgba(255, 235, 170, 0.55), transparent 62%), radial-gradient(ellipse 70% 60% at 15% 80%, rgba(255, 100, 180, 0.40), transparent 62%), radial-gradient(ellipse 70% 60% at 92% 92%, rgba(120, 190, 255, 0.45), transparent 62%), linear-gradient(180deg, #f7eaff 0%, #fde2ea 100%)",
    },
    PatternPreset {
        name: "Aurora Dream Vivid Bloom",
        css: "radial-gradient(ellipse 80% 60% at 70% 20%, rgba(175, 109, 255, 0.85), transparent 68%), radial-gradient(ellipse 70% 60% at 20% 80%, rgba(255, 100, 180, 0.75), transparent 68%), radial-gradient(ellipse 60% 50% at 60% 65%, rgba(255, 235, 170, 0.98), transparent 68%), radial-gradient(ellipse 65% 40% at 50% 60%, rgba(120, 190, 255, 0.3), transparent 68%), linear-gradient(180deg, #f7eaff 0%, #fde2ea 100%)",
    },
    PatternPreset {
        name: "Soft Pastel Dream Gradient",
        css: "linear-gradient(135deg, #F8BBD9 0%, #FDD5B4 25%, #FFF2CC 50%, #E1F5FE 75%, #BBDEFB 100%)",
    },
    PatternPreset {
        name: "Dreamy Sunset Gradient Background",
        css: "linear-gradient(180deg, rgba(245,245,220,1) 0%, rgba(255,223,186,0.8) 25%, rgba(255,182,193,0.6) 50%, rgba(147,112,219,0.7) 75%, rgba(72,61,139,0.9) 100%), radial-gradient(circle at 30% 20%, rgba(255,255,224,0.4) 0%, transparent 50%), radial-gradient(circle at 70% 80%, rgba(72,61,139,0.6) 0%, transparent 70%), radial-gradient(circle at 50% 60%, rgba(147,112,219,0.3) 0%, transparent 60%)",
    },
    PatternPreset {
        name: "Cotton Candy Sky Gradient",
        css: "linear-gradient(45deg, #FFB3D9 0%, #FFD1DC 20%, #FFF0F5 40%, #E6F3FF 60%, #D1E7FF 80%, #C7E9F1 100%)",
    },
    PatternPreset {
        name: "Rose Gold Whisper Gradient",
        css: "linear-gradient(270deg, #FFECB3 0%, #FFE0B2 20%, #FFCDD2 40%, #F8BBD9 60%, #E1BEE7 80%, #D1C4E9 100%)",
    },
    PatternPreset {
        name: "Ember Glow Background",
        css: "radial-gradient(circle at 50% 100%, rgba(255, 69, 0, 0.6) 0%, transparent 60%), radial-gradient(circle at 50% 100%, rgba(255, 140, 0, 0.4) 0%, transparent 70%), radial-gradient(circle at 50% 100%, rgba(255, 215, 0, 0.3) 0%, transparent 80%)",
    },
    PatternPreset {
        name: "Cosmic Aurora",
        css: "radial-gradient(ellipse at 20% 30%, rgba(56, 189, 248, 0.4) 0%, transparent 60%), radial-gradient(ellipse at 80% 70%, rgba(139, 92, 246, 0.3) 0%, transparent 70%), radial-gradient(ellipse at 60% 20%, rgba(236, 72, 153, 0.25) 0%, transparent 50%), radial-gradient(ellipse at 40% 80%, rgba(34, 197, 94, 0.2) 0%, transparent 65%), #000000",
    },
    PatternPreset {
        name: "Deep Ocean Glow",
        css: "radial-gradient(70% 55% at 50% 50%, #2a5d77 0%, #184058 18%, #0f2a43 34%, #0a1b30 50%, #071226 66%, #040d1c 80%, #020814 92%, #01040d 97%, #000309 100%), radial-gradient(160% 130% at 10% 10%, rgba(0,0,0,0) 38%, #000309 76%, #000208 100%), radial-gradient(160% 130% at 90% 90%, rgba(0,0,0,0) 38%, #000309 76%, #000208 100%)",
    },
    PatternPreset {
        name: "Crimson Core Glow",
        css: "linear-gradient(0deg, rgba(0,0,0,0.6), rgba(0,0,0,0.6)), radial-gradient(68% 58% at 50% 50%, #c81e3a 0%, #a51d35 16%, #7d1a2f 32%, #591828 46%, #3c1722 60%, #2a151d 72%, #1f1317 84%, #141013 94%, #0a0a0a 100%), radial-gradient(90% 75% at 50% 50%, rgba(228,42,66,0.06) 0%, rgba(228,42,66,0) 55%), radial-gradient(150% 120% at 8% 8%, rgba(0,0,0,0) 42%, #0b0a0a 82%, #070707 100%), radial-gradient(150% 120% at 92% 92%, rgba(0,0,0,0) 42%, #0b0a0a 82%, #070707 100%), radial-gradient(60% 50% at 50% 60%, rgba(240,60,80,0.06), rgba(0,0,0,0) 60%), #050505",
    },
    PatternPreset {
        name: "Northern Aurora",
        css: "radial-gradient(ellipse 70% 55% at 50% 50%, rgba(255, 20, 147, 0.15), transparent 50%), radial-gradient(ellipse 160% 130% at 10% 10%, rgba(0, 255, 255, 0.12), transparent 60%), radial-gradient(ellipse 160% 130% at 90% 90%, rgba(138, 43, 226, 0.18), transparent 65%), radial-gradient(ellipse 110% 50% at 80% 30%, rgba(255, 215, 0, 0.08), transparent 40%), #000000",
    },
    PatternPreset {
        name: "Royal Purple Background",
        css: "radial-gradient(circle at 50% 50%, rgba(147, 51, 234, 0.2) 0%, rgba(147, 51, 234, 0.12) 25%, rgba(147, 51, 234, 0.05) 35%, transparent 50%), #000000",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(css: &str) -> Gradient {
        match parse_background(css).expect("parses").as_slice() {
            [Layer::Gradient(g)] => g.clone(),
            other => panic!("expected one gradient layer, got {other:?}"),
        }
    }

    fn linear_dir(css: &str) -> LinearDir {
        match gradient(css).kind {
            GradientKind::Linear(dir) => dir,
            other => panic!("not linear: {other:?}"),
        }
    }

    fn radial(css: &str) -> RadialSpec {
        match gradient(css).kind {
            GradientKind::Radial(spec) => spec,
            other => panic!("not radial: {other:?}"),
        }
    }

    /// Straight (unpremultiplied) RGBA of a pixel.
    fn pixel(pixmap: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let c = pixmap.pixel(x, y).unwrap().demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    }

    fn assert_near(actual: [u8; 4], expected: [u8; 4], tolerance: u8) {
        for i in 0..4 {
            assert!(
                actual[i].abs_diff(expected[i]) <= tolerance,
                "{actual:?} vs {expected:?} (±{tolerance})"
            );
        }
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn angles_in_every_unit() {
        let angle = |css: &str| match linear_dir(css) {
            LinearDir::Angle(a) => a,
            other => panic!("{other:?}"),
        };
        assert!(approx(angle("linear-gradient(90deg, red, blue)"), 90.0));
        assert!(approx(angle("linear-gradient(0.25turn, red, blue)"), 90.0));
        assert!(approx(angle("linear-gradient(100grad, red, blue)"), 90.0));
        assert!(approx(
            angle("linear-gradient(1.5707964rad, red, blue)"),
            90.0
        ));
        assert!(approx(angle("linear-gradient(-45deg, red, blue)"), -45.0));
        assert!(approx(angle("linear-gradient(0, red, blue)"), 0.0));
        // No direction: to bottom.
        assert_eq!(
            linear_dir("linear-gradient(red, blue)"),
            LinearDir::Angle(180.0)
        );
        assert!(parse_background("linear-gradient(90px, red, blue)").is_none());
    }

    #[test]
    fn side_and_corner_keywords() {
        assert_eq!(
            linear_dir("linear-gradient(to right, red, blue)"),
            LinearDir::Sides(1, 0)
        );
        assert_eq!(
            linear_dir("linear-gradient(to top left, red, blue)"),
            LinearDir::Sides(-1, -1)
        );
        assert_eq!(
            linear_dir("linear-gradient(to left top, red, blue)"),
            LinearDir::Sides(-1, -1)
        );
        assert_eq!(
            linear_dir("LINEAR-GRADIENT(TO BOTTOM RIGHT, red, blue)"),
            LinearDir::Sides(1, 1)
        );
        assert_eq!(
            linear_dir("-webkit-linear-gradient(left, red, blue)"),
            LinearDir::Sides(-1, 0)
        );
        assert!(parse_background("linear-gradient(to left right, red, blue)").is_none());
        assert!(parse_background("linear-gradient(to, red, blue)").is_none());
    }

    #[test]
    fn colour_stops_with_and_without_positions() {
        let g = gradient(
            "linear-gradient(red, rgba(0, 0, 255, 0.5) 30%, #0f0 40px 60%, 25%, hsl(0 0% 100%))",
        );
        assert_eq!(g.stops.len(), 5);
        assert!(
            matches!(&g.stops[0], StopItem::Color { positions, color } if positions.is_empty() && *color == [1.0, 0.0, 0.0, 1.0])
        );
        match &g.stops[1] {
            StopItem::Color { color, positions } => {
                assert_eq!(positions, &[Length::Percent(30.0)]);
                assert!(
                    approx(color[2], 0.5) && approx(color[3], 0.5),
                    "premultiplied: {color:?}"
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(
            matches!(&g.stops[2], StopItem::Color { positions, .. } if positions == &[Length::Px(40.0), Length::Percent(60.0)])
        );
        assert_eq!(g.stops[3], StopItem::Hint(Length::Percent(25.0)));
        assert!(matches!(&g.stops[4], StopItem::Color { color, .. } if *color == [1.0; 4]));

        // Missing positions spread evenly; positions never go backwards.
        let r = resolve_stops(
            &gradient("linear-gradient(red, lime, blue 80%, white 50%, black)").stops,
            |l| match l {
                Length::Percent(p) => p / 100.0,
                Length::Px(v) => v / 100.0,
            },
        );
        let positions: Vec<f32> = r.stops.iter().map(|s| s.0).collect();
        let expected = [0.0, 0.4, 0.8, 0.8, 1.0];
        assert!(
            positions.iter().zip(expected).all(|(a, b)| approx(*a, b)),
            "{positions:?}"
        );

        assert!(
            parse_background("linear-gradient(red, 50%)").is_none(),
            "trailing hint"
        );
        assert!(
            parse_background("linear-gradient(to right)").is_none(),
            "no stops"
        );
        assert!(parse_background("linear-gradient(red, notacolour)").is_none());
        assert!(parse_background("linear-gradient(red, var(--x))").is_none());
    }

    #[test]
    fn hints_are_parsed_between_stops() {
        let g = gradient("linear-gradient(red, 25%, blue)");
        assert_eq!(g.stops[1], StopItem::Hint(Length::Percent(25.0)));
        let r = resolve_stops(&g.stops, |l| match l {
            Length::Percent(p) => p / 100.0,
            Length::Px(v) => v,
        });
        // At the hint the colour is halfway.
        let c = color_at(&r, 0.25);
        assert!(approx(c[0], 0.5) && approx(c[2], 0.5), "{c:?}");
    }

    #[test]
    fn radial_shapes_and_extents() {
        let spec = radial("radial-gradient(red, blue)");
        assert_eq!(
            spec,
            RadialSpec {
                circle: false,
                size: RadialSize::Extent(Extent::FarthestCorner),
                at: CENTER
            }
        );

        let spec = radial("radial-gradient(circle at top right, red, blue)");
        assert!(spec.circle);
        assert_eq!(
            spec.at,
            Position {
                x: Length::Percent(100.0),
                y: Length::Percent(0.0)
            }
        );

        let spec = radial("radial-gradient(circle closest-side at 30% 70%, red, blue)");
        assert_eq!(spec.size, RadialSize::Extent(Extent::ClosestSide));
        assert_eq!(
            spec.at,
            Position {
                x: Length::Percent(30.0),
                y: Length::Percent(70.0)
            }
        );

        let spec = radial("radial-gradient(ellipse farthest-side, red, blue)");
        assert!(!spec.circle);
        assert_eq!(spec.size, RadialSize::Extent(Extent::FarthestSide));

        let spec = radial("radial-gradient(70% 55% at 50% 50%, red, blue)");
        assert!(!spec.circle);
        assert_eq!(
            spec.size,
            RadialSize::Ellipse(Length::Percent(70.0), Length::Percent(55.0))
        );

        let spec = radial("radial-gradient(40px, red, blue)");
        assert!(spec.circle);
        assert_eq!(spec.size, RadialSize::Circle(Length::Px(40.0)));

        assert_eq!(
            radial("radial-gradient(cover at left, red, blue)").size,
            RadialSize::Extent(Extent::FarthestCorner)
        );
        assert_eq!(
            radial("radial-gradient(at bottom, red, blue)").at,
            Position {
                x: Length::Percent(50.0),
                y: Length::Percent(100.0)
            }
        );
        assert!(parse_background("radial-gradient(circle 10px 20px, red, blue)").is_none());
        assert!(parse_background("radial-gradient(circle at, red, blue)").is_none());

        // Ellipse corner extents keep the side aspect ratio (CSS): sqrt(2) x half size when centred.
        let (rx, ry) = radial_radii(
            &radial("radial-gradient(red, blue)"),
            50.0,
            25.0,
            100.0,
            50.0,
        );
        assert!(
            approx(rx, 50.0 * std::f32::consts::SQRT_2)
                && approx(ry, 25.0 * std::f32::consts::SQRT_2)
        );
    }

    #[test]
    fn conic_prelude() {
        let g = gradient("conic-gradient(from 0.25turn at 25% 75%, red 90deg, blue 50%)");
        assert_eq!(
            g.kind,
            GradientKind::Conic {
                from_deg: 90.0,
                at: Position {
                    x: Length::Percent(25.0),
                    y: Length::Percent(75.0)
                }
            }
        );
        assert!(
            matches!(&g.stops[0], StopItem::Color { positions, .. } if positions == &[Length::Percent(25.0)])
        );
        assert!(parse_background("conic-gradient(red 10px, blue)").is_none());
    }

    #[test]
    fn multiple_layers() {
        let layers = parse_background(
            "radial-gradient(circle at 30% 70%, rgba(173, 216, 230, 0.35), transparent 60%), linear-gradient(red, blue), white;",
        )
        .unwrap();
        assert_eq!(layers.len(), 3);
        assert!(matches!(
            layers[0],
            Layer::Gradient(Gradient {
                kind: GradientKind::Radial(_),
                ..
            })
        ));
        assert!(matches!(
            layers[1],
            Layer::Gradient(Gradient {
                kind: GradientKind::Linear(_),
                ..
            })
        ));
        assert_eq!(layers[2], Layer::Solid([1.0; 4]));
        assert!(parse_background("").is_none());
        assert!(parse_background("linear-gradient(red, blue").is_none());
        assert!(parse_background("red,").is_none());
    }

    #[test]
    fn is_gradient_matches_the_web_test() {
        assert!(is_gradient("linear-gradient(red, blue)"));
        assert!(is_gradient("white, Radial-Gradient(red, blue)"));
        assert!(!is_gradient("#ff0000"));
    }

    #[test]
    fn solid_colour() {
        let p = render_css_background("#336699", 4, 4).unwrap();
        assert_eq!(pixel(&p, 2, 2), [0x33, 0x66, 0x99, 255]);
        let p = render_css_background("rgba(255, 0, 0, 0.5)", 2, 2).unwrap();
        assert_eq!(p.pixel(0, 0).unwrap().red(), 128);
        assert!(render_css_background("nonsense", 4, 4).is_none());
        assert!(render_css_background("red", 0, 4).is_none());
    }

    #[test]
    fn horizontal_linear() {
        let p =
            render_css_background("linear-gradient(to right, #ff0000, #0000ff)", 200, 10).unwrap();
        assert_near(pixel(&p, 0, 5), [254, 0, 1, 255], 2);
        assert_near(pixel(&p, 199, 5), [1, 0, 254, 255], 2);
        assert_near(pixel(&p, 100, 5), [127, 0, 128, 255], 2);
        // Same as 90deg.
        let q = render_css_background("linear-gradient(90deg, #ff0000, #0000ff)", 200, 10).unwrap();
        assert_eq!(p.data(), q.data());
        // to top left: bottom-right is the start colour.
        let c = render_css_background("linear-gradient(to top left, red, blue)", 60, 30).unwrap();
        assert_near(pixel(&c, 59, 29), [255, 0, 0, 255], 8);
        assert_near(pixel(&c, 0, 0), [0, 0, 255, 255], 8);
        // Magic corners: the other two corners sit on the 50% line.
        assert_near(pixel(&c, 59, 0), pixel(&c, 0, 29), 3);
    }

    #[test]
    fn transparent_stops_do_not_go_grey() {
        let p =
            render_css_background("linear-gradient(to right, red, transparent)", 100, 1).unwrap();
        let mid = pixel(&p, 50, 0);
        assert!(mid[0] >= 250 && mid[1] <= 3 && mid[2] <= 3, "{mid:?}");
        assert!(mid[3].abs_diff(126) <= 3);
    }

    #[test]
    fn radial_centre_and_edge() {
        let p = render_css_background(
            "radial-gradient(circle closest-side, white, black)",
            101,
            101,
        )
        .unwrap();
        assert_near(pixel(&p, 50, 50), [255, 255, 255, 255], 3);
        assert_near(pixel(&p, 0, 50), [0, 0, 0, 255], 3);
        assert_near(pixel(&p, 75, 50), [128, 128, 128, 255], 4);
        // Off-centre position.
        let p = render_css_background(
            "radial-gradient(circle 20px at 10px 10px, red, red 50%, blue 50%)",
            100,
            100,
        )
        .unwrap();
        assert_near(pixel(&p, 10, 10), [255, 0, 0, 255], 1);
        assert_near(pixel(&p, 40, 40), [0, 0, 255, 255], 1);
    }

    #[test]
    fn conic_quadrants() {
        let css = "conic-gradient(red 0 25%, lime 0 50%, blue 0 75%, white 0)";
        let p = render_css_background(css, 100, 100).unwrap();
        assert_near(pixel(&p, 75, 25), [255, 0, 0, 255], 1); // top right
        assert_near(pixel(&p, 75, 75), [0, 255, 0, 255], 1); // bottom right
        assert_near(pixel(&p, 25, 75), [0, 0, 255, 255], 1); // bottom left
        assert_near(pixel(&p, 25, 25), [255, 255, 255, 255], 1); // top left
        // `from 90deg` rotates everything a quarter turn clockwise.
        let p = render_css_background(
            "conic-gradient(from 90deg, red 0 25%, lime 0 50%, blue 0 75%, white 0)",
            100,
            100,
        )
        .unwrap();
        assert_near(pixel(&p, 75, 75), [255, 0, 0, 255], 1);
    }

    #[test]
    fn repeating_patterns_repeat() {
        let p = render_css_background(
            "repeating-linear-gradient(to right, black 0 10px, white 10px 20px)",
            100,
            2,
        )
        .unwrap();
        for x in [5, 25, 45, 65, 85] {
            assert_near(pixel(&p, x, 0), [0, 0, 0, 255], 1);
            assert_near(pixel(&p, x + 10, 0), [255, 255, 255, 255], 1);
        }
        let p = render_css_background(
            "repeating-radial-gradient(circle, red 0 5px, blue 5px 10px)",
            100,
            100,
        )
        .unwrap();
        for r in [2, 12, 22, 32] {
            assert_near(pixel(&p, 50 + r, 50), [255, 0, 0, 255], 1);
            assert_near(pixel(&p, 50 + r + 5, 50), [0, 0, 255, 255], 1);
        }
        let p = render_css_background(
            "repeating-conic-gradient(black 0 25%, white 0 50%)",
            100,
            100,
        )
        .unwrap();
        assert_eq!(pixel(&p, 75, 25), pixel(&p, 25, 75));
        assert_eq!(pixel(&p, 75, 75), pixel(&p, 25, 25));
        assert_ne!(pixel(&p, 75, 25), pixel(&p, 75, 75));
        // Zero-length repeating gradient: the average colour.
        let p = render_css_background("repeating-linear-gradient(black 10px, white 10px)", 4, 4)
            .unwrap();
        assert_near(pixel(&p, 1, 1), [128, 128, 128, 255], 1);
    }

    #[test]
    fn layers_paint_first_on_top() {
        let p = render_css_background(
            "linear-gradient(to right, red 50%, transparent 50%), blue",
            10,
            1,
        )
        .unwrap();
        assert_eq!(pixel(&p, 2, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(&p, 7, 0), [0, 0, 255, 255]);
    }

    #[test]
    fn presets_parse_and_render() {
        assert_eq!(SOLID_COLORS.len(), 242);
        for color in SOLID_COLORS {
            assert!(!is_gradient(color));
            assert!(render_css_background(color, 2, 2).is_some(), "{color}");
        }
        let presets = pattern_presets();
        assert_eq!(presets.len(), 22);
        for preset in &presets {
            assert!(is_gradient(preset.css), "{}", preset.name);
            assert!(
                parse_background(preset.css).is_some(),
                "{} doesn't parse",
                preset.name
            );
            let p = render_css_background(preset.css, 64, 36).unwrap();
            assert_eq!((p.width(), p.height()), (64, 36));
        }
    }

    /// Writes a few backgrounds to `target/raster-samples/` for eyeballing.
    #[test]
    fn dump_samples() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/raster-samples");
        std::fs::create_dir_all(&dir).unwrap();
        let samples: Vec<(String, String)> = pattern_presets()
            .iter()
            .map(|p| (p.name.to_lowercase().replace([' ', '&'], "-").replace("--", "-"), p.css.to_string()))
            .chain([
                ("linear-corner".into(), "linear-gradient(to top left, #f43f5e, #6366f1 60%, #22d3ee)".into()),
                ("conic".into(), "conic-gradient(from 45deg at 40% 50%, red, yellow, lime, aqua, blue, magenta, red)".into()),
                (
                    "repeating".into(),
                    "repeating-linear-gradient(45deg, #111 0 12px, #333 12px 24px), white".into(),
                ),
                ("repeating-radial".into(), "repeating-radial-gradient(ellipse at 30% 40%, #fde68a 0 10px, #f59e0b 20px, #fde68a 30px)".into()),
            ])
            .collect();
        for (name, css) in samples {
            let p = render_css_background(&css, 320, 180).unwrap();
            p.save_png(dir.join(format!("gradient-{name}.png")))
                .unwrap();
        }
    }
}
