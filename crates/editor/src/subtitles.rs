//! Subtitle import, ported from `apps/web/src/subtitles/`: SRT and ASS/SSA
//! parsing (`srt.ts`, `ass.ts`, `parse.ts`), turning each cue into a styled,
//! positioned text element (`build-subtitle-text-element.ts`) and inserting
//! them as a new text track (`insert.ts`).
//!
//! The web builder measures text with a canvas 2D context to wrap lines and
//! place the block. Here that is abstracted behind [`TextMeasurer`]; the
//! default [`ApproxTextMeasurer`] uses Helvetica/Arial advance widths, which
//! is what the default subtitle font (Arial) renders with.

use serde::{Deserialize, Serialize};

use crate::model::*;
use crate::timeline::insert_track;

// ---------------------------------------------------------------------------
// Types (types.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerticalAlign {
    Top,
    Middle,
    #[default]
    Bottom,
}

/// `SubtitlePlacementStyle`: where the block sits on the canvas. Margins are
/// ratios of the canvas width (left/right) or height (vertical).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitlePlacement {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical_align: Option<VerticalAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_left_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_right_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_vertical_ratio: Option<f64>,
}

/// Background override: `enabled` and `color` are required, the rest fall
/// back to the text defaults.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleBackground {
    pub enabled: bool,
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner_radius: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub padding_y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_y: Option<f64>,
}

/// `SubtitleStyleOverrides`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleStyle {
    /// Font size in app units (same space as `TextData::font_size`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size: Option<f64>,
    /// Font size as a fraction of the reference canvas height. Set by the ASS
    /// parser; takes precedence over `font_size`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_size_ratio_of_play_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<SubtitleBackground>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_align: Option<TextAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_weight: Option<FontWeight>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font_style: Option<FontStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_decoration: Option<TextDecoration>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letter_spacing: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<SubtitlePlacement>,
}

/// One caption: text plus timing in seconds.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SubtitleCue {
    pub text: String,
    pub start: f64,
    pub duration: f64,
    pub style: Option<SubtitleStyle>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseResult {
    pub captions: Vec<SubtitleCue>,
    /// Blocks/events that could not be turned into a cue.
    pub skipped: usize,
    pub warnings: Vec<String>,
}

// ---------------------------------------------------------------------------
// Dispatch (parse.ts)
// ---------------------------------------------------------------------------

/// Parses a subtitle file, picking the format from the file extension
/// (`.srt`, `.ass`, `.ssa`).
pub fn parse_subtitle_file(file_name: &str, input: &str) -> Result<ParseResult, String> {
    let extension = file_name.rsplit('.').next().unwrap_or("").to_lowercase();
    match extension.as_str() {
        "srt" => Ok(parse_srt(input)),
        // SSA (v4) uses the same layout; the parser accepts `[V4 Styles]`.
        "ass" | "ssa" => Ok(parse_ass(input)),
        _ => Err("Unsupported subtitle format".to_string()),
    }
}

// ---------------------------------------------------------------------------
// JS-compatible helpers
// ---------------------------------------------------------------------------

/// `\r\n` and lone `\r` become `\n`, then the whole input is trimmed.
fn normalize_newlines(input: &str) -> String {
    js_trim(&input.replace("\r\n", "\n").replace('\r', "\n")).to_string()
}

/// `String.prototype.trim`, which also strips the byte-order mark.
fn js_trim(input: &str) -> &str {
    input.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// `Number.parseFloat`: parses the longest numeric prefix after leading
/// whitespace; NaN when there is none.
fn js_parse_float(input: &str) -> f64 {
    let s = input.trim_start();
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    if s[i..].starts_with("Infinity") {
        return if bytes.first() == Some(&b'-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    let int_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i - int_start;
    if i < bytes.len() && bytes[i] == b'.' {
        let frac_start = i + 1;
        let mut j = frac_start;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        digits += j - frac_start;
        if digits > 0 {
            i = j;
        }
    }
    if digits == 0 {
        return f64::NAN;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let mut j = i + 1;
        if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < bytes.len() && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    s[..i].parse::<f64>().unwrap_or(f64::NAN)
}

/// `Number.parseInt(input, 10)` on an already-trimmed string.
fn js_parse_int(input: &str) -> Option<i64> {
    let bytes = input.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    // Saturate on overflow; only the sign matters to callers.
    Some(input[..i].parse::<i64>().unwrap_or(if bytes[0] == b'-' { i64::MIN } else { i64::MAX }))
}

/// `Math.round`: halves round towards +infinity. NaN stays NaN.
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

fn all_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `h:mm:ss` + fraction digits to seconds; the fraction is padded to
/// milliseconds (`"5"` is 500 ms).
fn hms_to_seconds(hours: &str, minutes: &str, seconds: &str, fraction: &str) -> f64 {
    let h: f64 = hours.parse().unwrap_or(f64::NAN);
    let m: f64 = minutes.parse().unwrap_or(f64::NAN);
    let s: f64 = seconds.parse().unwrap_or(f64::NAN);
    let ms: f64 = format!("{fraction:0<3}").parse().unwrap_or(f64::NAN);
    h * 3600.0 + m * 60.0 + s + ms / 1000.0
}

// ---------------------------------------------------------------------------
// SRT (srt.ts)
// ---------------------------------------------------------------------------

/// Matches `\d{2}:\d{2}:\d{2}[,.]\d{1,3}` at the start of `s`; returns the
/// byte length of the match.
fn match_srt_timestamp_prefix(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    if !(digit(0) && digit(1) && b.get(2) == Some(&b':') && digit(3) && digit(4) && b.get(5) == Some(&b':') && digit(6) && digit(7)) {
        return None;
    }
    if !matches!(b.get(8), Some(b',') | Some(b'.')) {
        return None;
    }
    let mut i = 9;
    while i < 12 && digit(i) {
        i += 1;
    }
    // Greedy `\d{1,3}` (the regex can backtrack, but nothing after it could
    // then match a digit, so greedy is equivalent).
    (i > 9).then_some(i)
}

/// `TIMESTAMP_PATTERN`: `^ts\s*-->\s*ts` (trailing text allowed).
fn is_srt_timestamp_line(line: &str) -> bool {
    let Some(first) = match_srt_timestamp_prefix(line) else {
        return false;
    };
    let rest = line[first..].trim_start();
    let Some(rest) = rest.strip_prefix("-->") else {
        return false;
    };
    match_srt_timestamp_prefix(rest.trim_start()).is_some()
}

fn parse_srt_timestamp(input: &str) -> f64 {
    let normalized = input.trim().replacen(',', ".", 1);
    let parts: Vec<&str> = normalized.split(':').collect();
    if parts.len() != 3 {
        return f64::NAN;
    }
    let Some((seconds, fraction)) = parts[2].split_once('.') else {
        return f64::NAN;
    };
    let valid = parts[0].len() == 2
        && all_ascii_digits(parts[0])
        && parts[1].len() == 2
        && all_ascii_digits(parts[1])
        && seconds.len() == 2
        && all_ascii_digits(seconds)
        && (1..=3).contains(&fraction.len())
        && all_ascii_digits(fraction);
    if !valid {
        return f64::NAN;
    }
    hms_to_seconds(parts[0], parts[1], seconds, fraction)
}

/// Parses SubRip. Blocks are separated by blank lines; the index line is
/// optional. Malformed blocks are counted in `skipped`.
pub fn parse_srt(input: &str) -> ParseResult {
    let normalized = normalize_newlines(input);
    let mut result = ParseResult::default();
    if normalized.is_empty() {
        return result;
    }

    for block in split_on_blank_lines(&normalized) {
        let lines: Vec<&str> = block.split('\n').map(js_trim).filter(|line| !line.is_empty()).collect();
        if lines.len() < 2 {
            result.skipped += 1;
            continue;
        }

        let timestamp_index = if lines[0].contains("-->") { 0 } else { 1 };
        let timestamp_line = lines[timestamp_index];
        if !is_srt_timestamp_line(timestamp_line) {
            result.skipped += 1;
            continue;
        }

        let text = lines[timestamp_index + 1..].join("\n").trim().to_string();
        if text.is_empty() {
            result.skipped += 1;
            continue;
        }

        let mut parts = timestamp_line.split("-->").map(str::trim);
        let (Some(raw_start), Some(raw_end)) = (parts.next(), parts.next()) else {
            result.skipped += 1;
            continue;
        };
        if raw_start.is_empty() || raw_end.is_empty() {
            result.skipped += 1;
            continue;
        }

        let start = parse_srt_timestamp(raw_start);
        let end = parse_srt_timestamp(raw_end);
        let duration = end - start;
        if !start.is_finite() || !end.is_finite() || duration.is_nan() || duration <= 0.0 {
            result.skipped += 1;
            continue;
        }

        result.captions.push(SubtitleCue { text, start, duration, style: None });
    }

    result
}

/// `split(/\n{2,}/)`.
fn split_on_blank_lines(input: &str) -> Vec<&str> {
    let mut blocks = Vec::new();
    let mut rest = input;
    while let Some(pos) = rest.find("\n\n") {
        blocks.push(&rest[..pos]);
        rest = rest[pos..].trim_start_matches('\n');
    }
    blocks.push(rest);
    blocks
}

// ---------------------------------------------------------------------------
// ASS / SSA (ass.ts)
// ---------------------------------------------------------------------------

const ASS_DEFAULT_PLAY_RES_X: f64 = 384.0;
const ASS_DEFAULT_PLAY_RES_Y: f64 = 288.0;

fn ass_alignment(code: f64) -> (TextAlign, VerticalAlign) {
    let rounded = js_round(code);
    let code = if rounded.is_finite() && (1.0..=9.0).contains(&rounded) { rounded as i32 } else { 2 };
    let text_align = match (code - 1) % 3 {
        0 => TextAlign::Left,
        1 => TextAlign::Center,
        _ => TextAlign::Right,
    };
    let vertical = match code {
        1..=3 => VerticalAlign::Bottom,
        4..=6 => VerticalAlign::Middle,
        _ => VerticalAlign::Top,
    };
    (text_align, vertical)
}

struct ScriptInfo {
    play_res_x: f64,
    play_res_y: f64,
}

/// A `Style:` or `Dialogue:` line keyed by its lowercased `Format:` field
/// names.
struct Record<'a> {
    fields: &'a [String],
    values: Vec<String>,
}

impl Record<'_> {
    /// Last field with this name wins, like assigning into a JS object.
    fn get(&self, key: &str) -> Option<&str> {
        self.fields.iter().rposition(|field| field == key).map(|index| self.values[index].as_str())
    }

    fn float(&self, key: &str) -> f64 {
        js_parse_float(self.get(key).unwrap_or(""))
    }
}

fn parse_ass_format(line: &str) -> Vec<String> {
    let after = line.split_once(':').map_or("", |(_, rest)| rest);
    after.split(',').map(|field| field.trim().to_lowercase()).collect()
}

/// Splits on the first `expected - 1` commas so the last field (the text)
/// keeps its commas.
fn split_ass_fields(value: &str, expected: usize) -> Vec<String> {
    if expected <= 1 {
        return vec![value.to_string()];
    }
    value.splitn(expected, ',').map(|field| field.trim().to_string()).collect()
}

fn parse_ass_timestamp(input: Option<&str>) -> f64 {
    let Some(input) = input else {
        return f64::NAN;
    };
    let parts: Vec<&str> = input.trim().split(':').collect();
    if parts.len() != 3 {
        return f64::NAN;
    }
    let Some((seconds, fraction)) = parts[2].split_once('.') else {
        return f64::NAN;
    };
    let valid = all_ascii_digits(parts[0])
        && parts[1].len() == 2
        && all_ascii_digits(parts[1])
        && seconds.len() == 2
        && all_ascii_digits(seconds)
        && (1..=3).contains(&fraction.len())
        && all_ascii_digits(fraction);
    if !valid {
        return f64::NAN;
    }
    hms_to_seconds(parts[0], parts[1], seconds, fraction)
}

/// Removes `{...}` override blocks and converts `\N`, `\n` (line breaks) and
/// `\h` (hard space). Returns the text and whether any block was removed.
fn strip_ass_text(input: &str) -> (String, bool) {
    let mut without_tags = String::with_capacity(input.len());
    let mut had_tags = false;
    let mut rest = input;
    while let Some(open) = rest.find('{') {
        match rest[open..].find('}') {
            Some(close) => {
                had_tags = true;
                without_tags.push_str(&rest[..open]);
                rest = &rest[open + close + 1..];
            }
            None => break,
        }
    }
    without_tags.push_str(rest);

    let mut text = String::with_capacity(without_tags.len());
    let mut chars = without_tags.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some('N') | Some('n') => {
                    chars.next();
                    text.push('\n');
                    continue;
                }
                Some('h') => {
                    chars.next();
                    text.push(' ');
                    continue;
                }
                _ => {}
            }
        }
        text.push(c);
    }
    (js_trim(&text).to_string(), had_tags)
}

fn parse_ass_boolean(input: Option<&str>) -> Option<bool> {
    let trimmed = input?.trim();
    if trimmed.is_empty() {
        return None;
    }
    js_parse_int(trimmed).map(|value| value != 0)
}

/// An ASS colour, `&HAABBGGRR` (alpha 00 = opaque), as CSS plus its opacity.
struct AssColor {
    css: String,
    alpha: f64,
}

fn parse_ass_color(input: Option<&str>) -> Option<AssColor> {
    let input = input?;
    if input.is_empty() {
        return None;
    }
    let trimmed = input.trim();
    let without_prefix = {
        let s = trimmed.strip_prefix('&').unwrap_or(trimmed);
        match s.strip_prefix('H').or_else(|| s.strip_prefix('h')) {
            Some(rest) => rest,
            None => trimmed,
        }
    };
    let hex = format!("{without_prefix:0>8}");
    if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).unwrap_or(0);
    let (alpha_byte, blue, green, red) = (byte(0..2), byte(2..4), byte(4..6), byte(6..8));
    let alpha = 1.0 - f64::from(alpha_byte) / 255.0;
    let css = if alpha >= 1.0 {
        format!("#{red:02x}{green:02x}{blue:02x}")
    } else {
        format!("rgba({red}, {green}, {blue}, {})", js_round(alpha * 1000.0) / 1000.0)
    };
    Some(AssColor { css, alpha })
}

/// Maps a `Style:` record to overrides. Also reports whether it uses
/// features we can't render (outline, shadow, rotation, scaling, ...).
fn map_ass_style(style: &Record, info: &ScriptInfo) -> (SubtitleStyle, bool) {
    let font_size = style.float("fontsize");
    let primary = parse_ass_color(style.get("primarycolour"));
    let back = parse_ass_color(style.get("backcolour"));
    let bold = parse_ass_boolean(style.get("bold"));
    let italic = parse_ass_boolean(style.get("italic"));
    let underline = parse_ass_boolean(style.get("underline"));
    let strike_out = parse_ass_boolean(style.get("strikeout"));
    let border_style = js_round(style.float("borderstyle"));
    let spacing = style.float("spacing");
    let alignment = style.float("alignment");
    let margin_left = style.float("marginl");
    let margin_right = style.float("marginr");
    let margin_vertical = style.float("marginv");

    let ratio = font_size.is_finite().then(|| js_round(font_size / info.play_res_y * 1000.0) / 1000.0);
    let (text_align, vertical_align) = ass_alignment(alignment);
    let finite = |value: f64| value.is_finite().then_some(value);
    let placement = (margin_left.is_finite()
        || margin_right.is_finite()
        || margin_vertical.is_finite()
        || vertical_align != VerticalAlign::Bottom)
        .then(|| SubtitlePlacement {
            vertical_align: Some(vertical_align),
            margin_left_ratio: finite(margin_left).map(|m| m / info.play_res_x),
            margin_right_ratio: finite(margin_right).map(|m| m / info.play_res_x),
            margin_vertical_ratio: finite(margin_vertical).map(|m| m / info.play_res_y),
        });

    let underline = underline == Some(true);
    let strike_out = strike_out == Some(true);
    let font_family = style.get("fontname").filter(|name| !name.is_empty()).map(|name| name.trim().to_string());

    let background = match back {
        Some(color) if border_style == 3.0 => Some(if color.alpha > 0.0 {
            SubtitleBackground { enabled: true, color: color.css, ..Default::default() }
        } else {
            SubtitleBackground { enabled: false, color: "transparent".into(), ..Default::default() }
        }),
        _ => None,
    };

    let overrides = SubtitleStyle {
        font_family,
        font_size_ratio_of_play_height: ratio.filter(|r| *r > 0.0),
        color: primary.map(|c| c.css),
        font_weight: bold.map(|b| if b { FontWeight::Bold } else { FontWeight::Normal }),
        font_style: italic.map(|i| if i { FontStyle::Italic } else { FontStyle::Normal }),
        text_decoration: (underline || strike_out).then_some(if underline {
            TextDecoration::Underline
        } else {
            TextDecoration::LineThrough
        }),
        letter_spacing: finite(spacing),
        text_align: Some(text_align),
        placement,
        background,
        ..Default::default()
    };

    let positive = |key: &str| {
        let value = style.float(key);
        !value.is_nan() && value > 0.0
    };
    let non_default_scale = |key: &str| {
        let value = style.float(key);
        value.is_finite() && value != 100.0
    };
    let angle = style.float("angle");
    let unsupported = if border_style != 1.0 && border_style != 3.0 {
        true
    } else {
        positive("outline")
            || positive("shadow")
            || (!angle.is_nan() && angle != 0.0)
            || non_default_scale("scalex")
            || non_default_scale("scaley")
            || (underline && strike_out)
    };

    (overrides, unsupported)
}

/// Parses Advanced SubStation Alpha (and SSA v4). Uses the script's play
/// resolution to express font size and margins as ratios, maps each style
/// to overrides, and strips inline override tags from dialogue text.
pub fn parse_ass(input: &str) -> ParseResult {
    let normalized = normalize_newlines(input);
    let mut result = ParseResult::default();
    if normalized.is_empty() {
        return result;
    }

    let mut info = ScriptInfo { play_res_x: ASS_DEFAULT_PLAY_RES_X, play_res_y: ASS_DEFAULT_PLAY_RES_Y };
    let mut styles: Vec<(String, SubtitleStyle)> = Vec::new();
    let mut current_section = String::new();
    let mut style_format: Option<Vec<String>> = None;
    let mut event_format: Option<Vec<String>> = None;
    let mut stripped_tag_cues = 0usize;
    let mut non_dialogue_events = 0usize;
    let mut ignored_effects = 0usize;
    let mut missing_style_cues = 0usize;
    let mut unsupported_styles = false;

    let find_style = |styles: &[(String, SubtitleStyle)], name: &str| {
        styles.iter().find(|(key, _)| key == name).map(|(_, style)| style.clone())
    };

    for raw_line in normalized.split('\n') {
        let line = js_trim(raw_line);
        if line.is_empty() || line.starts_with(';') {
            continue;
        }

        if line.len() > 2 && line.starts_with('[') && line.ends_with(']') {
            current_section = line[1..line.len() - 1].trim().to_lowercase();
            continue;
        }

        if current_section == "script info" {
            let mut parts = line.split(':');
            let raw_key = parts.next().unwrap_or("");
            let rest: Vec<&str> = parts.collect();
            if raw_key.is_empty() || rest.is_empty() {
                continue;
            }
            let key = raw_key.trim().to_lowercase();
            let value = js_parse_float(rest.join(":").trim());
            if !value.is_finite() || value <= 0.0 {
                continue;
            }
            match key.as_str() {
                "playresx" => info.play_res_x = value,
                "playresy" => info.play_res_y = value,
                _ => {}
            }
            continue;
        }

        if current_section == "v4 styles" || current_section == "v4+ styles" {
            if line.starts_with("Format:") {
                style_format = Some(parse_ass_format(line));
                continue;
            }
            if let (Some(body), Some(format)) = (line.strip_prefix("Style:"), style_format.as_ref()) {
                let values = split_ass_fields(body.trim(), format.len());
                if values.len() != format.len() {
                    continue;
                }
                let record = Record { fields: format, values };
                let Some(name) = record.get("name").filter(|name| !name.is_empty()).map(str::to_lowercase) else {
                    continue;
                };
                let (style, unsupported) = map_ass_style(&record, &info);
                unsupported_styles |= unsupported;
                match styles.iter_mut().find(|(key, _)| *key == name) {
                    Some(entry) => entry.1 = style,
                    None => styles.push((name, style)),
                }
            }
            continue;
        }

        if current_section != "events" {
            continue;
        }

        if line.starts_with("Format:") {
            event_format = Some(parse_ass_format(line));
            continue;
        }
        let Some(format) = event_format.as_ref() else {
            continue;
        };

        if let Some(body) = line.strip_prefix("Dialogue:") {
            let values = split_ass_fields(body.trim(), format.len());
            if values.len() != format.len() {
                result.skipped += 1;
                continue;
            }
            let record = Record { fields: format, values };
            let start = parse_ass_timestamp(record.get("start"));
            let end = parse_ass_timestamp(record.get("end"));
            let duration = end - start;
            if !start.is_finite() || !end.is_finite() || duration.is_nan() || duration <= 0.0 {
                result.skipped += 1;
                continue;
            }

            let (text, had_tags) = strip_ass_text(record.get("text").unwrap_or(""));
            if had_tags {
                stripped_tag_cues += 1;
            }
            if text.is_empty() {
                result.skipped += 1;
                continue;
            }

            if record.get("effect").is_some_and(|effect| !effect.trim().is_empty()) {
                ignored_effects += 1;
            }

            let referenced = record.get("style").map(|name| name.trim().to_lowercase()).filter(|name| !name.is_empty());
            let referenced_style = referenced.as_deref().and_then(|name| find_style(&styles, name));
            if referenced.is_some() && referenced_style.is_none() {
                missing_style_cues += 1;
            }
            let style = referenced_style.or_else(|| find_style(&styles, "default"));

            result.captions.push(SubtitleCue { text, start, duration, style });
            continue;
        }

        if line.contains(':') {
            non_dialogue_events += 1;
        }
    }

    if stripped_tag_cues > 0 {
        result
            .warnings
            .push(format!("Stripped unsupported ASS inline override tags from {stripped_tag_cues} subtitle cue(s)."));
    }
    if ignored_effects > 0 {
        result.warnings.push(format!("Ignored ASS event effects in {ignored_effects} subtitle cue(s)."));
    }
    if missing_style_cues > 0 {
        result.warnings.push(format!(
            "Fell back to default subtitle styling for {missing_style_cues} cue(s) that referenced missing ASS styles."
        ));
    }
    if non_dialogue_events > 0 {
        result.warnings.push(format!("Ignored {non_dialogue_events} non-dialogue ASS event(s)."));
    }
    if unsupported_styles {
        result
            .warnings
            .push("Ignored unsupported ASS style features such as outline, shadow, rotation, or scaling.".to_string());
    }

    result
}

// ---------------------------------------------------------------------------
// Text measurement
// ---------------------------------------------------------------------------

/// `FONT_SIZE_SCALE_REFERENCE` (text/typography.ts): a font size of `n`
/// renders at `n * canvas_height / 90` pixels.
pub const FONT_SIZE_SCALE_REFERENCE: f64 = 90.0;
/// Font size of the default text element; background padding scales with
/// `font_size / DEFAULT_TEXT_FONT_SIZE`.
const DEFAULT_TEXT_FONT_SIZE: f64 = 15.0;
const SUBTITLE_MAX_WIDTH_RATIO: f64 = 0.8;
const SUBTITLE_BOTTOM_MARGIN_RATIO: f64 = 0.05;
const SUBTITLE_FONT_SIZE: f64 = 5.0;

/// The font a line is measured with, in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasureFont<'a> {
    pub family: &'a str,
    pub size_px: f64,
    pub weight: FontWeight,
    pub style: FontStyle,
    pub letter_spacing_px: f64,
}

/// Measures the advance width of a single line, like canvas `measureText`.
pub trait TextMeasurer {
    fn line_width(&self, text: &str, font: &MeasureFont) -> f64;
}

/// Estimates widths from Helvetica/Arial advance widths (regular or bold),
/// ignoring the family. Unknown characters count as an average glyph; wide
/// (CJK) characters as a full em. Letter spacing is added after every
/// character, as canvas does.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApproxTextMeasurer;

/// Advance widths in 1/1000 em for ASCII 32..=126.
const HELVETICA_WIDTHS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, // ' '..'/'
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, // '0'..'9'
    278, 278, 584, 584, 584, 556, 1015, // ':'..'@'
    667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, // 'A'..'M'
    722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, // 'N'..'Z'
    278, 278, 278, 469, 556, 333, // '['..'`'
    556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, // 'a'..'m'
    556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, // 'n'..'z'
    334, 260, 334, 584, // '{'..'~'
];
const HELVETICA_BOLD_WIDTHS: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, // ' '..'/'
    556, 556, 556, 556, 556, 556, 556, 556, 556, 556, // '0'..'9'
    333, 333, 584, 584, 584, 611, 975, // ':'..'@'
    722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, // 'A'..'M'
    722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, // 'N'..'Z'
    333, 278, 333, 584, 556, 333, // '['..'`'
    556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, // 'a'..'m'
    611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, // 'n'..'z'
    389, 280, 389, 584, // '{'..'~'
];

fn is_wide(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD)
}

impl TextMeasurer for ApproxTextMeasurer {
    fn line_width(&self, text: &str, font: &MeasureFont) -> f64 {
        let table = match font.weight {
            FontWeight::Bold => &HELVETICA_BOLD_WIDTHS,
            FontWeight::Normal => &HELVETICA_WIDTHS,
        };
        let mut units = 0.0;
        let mut count = 0usize;
        for c in text.chars() {
            count += 1;
            units += match c as u32 {
                code @ 32..=126 => f64::from(table[(code - 32) as usize]),
                _ if is_wide(c) => 1000.0,
                _ => 556.0,
            };
        }
        units / 1000.0 * font.size_px + count as f64 * font.letter_spacing_px
    }
}

// ---------------------------------------------------------------------------
// Element building (build-subtitle-text-element.ts)
// ---------------------------------------------------------------------------

struct ResolvedStyle {
    font_family: String,
    font_size: f64,
    color: String,
    text_align: TextAlign,
    font_weight: FontWeight,
    font_style: FontStyle,
    text_decoration: TextDecoration,
    letter_spacing: f64,
    line_height: f64,
    background: TextBackground,
    placement: SubtitlePlacement,
}

fn resolve_style(style: Option<&SubtitleStyle>) -> ResolvedStyle {
    let defaults = TextData::default();
    let font_size = match style {
        Some(SubtitleStyle { font_size_ratio_of_play_height: Some(ratio), .. }) => ratio * FONT_SIZE_SCALE_REFERENCE,
        _ => style.and_then(|s| s.font_size).unwrap_or(SUBTITLE_FONT_SIZE),
    };
    let mut background = TextBackground { enabled: false, ..defaults.background.clone() };
    if let Some(bg) = style.and_then(|s| s.background.as_ref()) {
        background.enabled = bg.enabled;
        background.color = bg.color.clone();
        background.corner_radius = bg.corner_radius.unwrap_or(background.corner_radius);
        background.padding_x = bg.padding_x.unwrap_or(background.padding_x);
        background.padding_y = bg.padding_y.unwrap_or(background.padding_y);
        background.offset_x = bg.offset_x.unwrap_or(background.offset_x);
        background.offset_y = bg.offset_y.unwrap_or(background.offset_y);
    }
    let placement = style.and_then(|s| s.placement).unwrap_or_default();
    ResolvedStyle {
        font_family: style.and_then(|s| s.font_family.clone()).unwrap_or(defaults.font_family),
        font_size,
        color: style.and_then(|s| s.color.clone()).unwrap_or(defaults.color),
        text_align: style.and_then(|s| s.text_align).unwrap_or(TextAlign::Center),
        font_weight: style.and_then(|s| s.font_weight).unwrap_or(FontWeight::Bold),
        font_style: style.and_then(|s| s.font_style).unwrap_or(defaults.font_style),
        text_decoration: style.and_then(|s| s.text_decoration).unwrap_or(defaults.text_decoration),
        letter_spacing: style.and_then(|s| s.letter_spacing).unwrap_or(0.0),
        line_height: style.and_then(|s| s.line_height).unwrap_or(1.2),
        background,
        placement: SubtitlePlacement {
            vertical_align: Some(placement.vertical_align.unwrap_or_default()),
            ..placement
        },
    }
}

/// Greedy word wrap of each paragraph to `max_width`.
fn wrap_text(measurer: &dyn TextMeasurer, font: &MeasureFont, text: &str, max_width: f64) -> String {
    let normalized = text.trim().replace("\r\n", "\n");
    let mut paragraphs = Vec::new();
    for paragraph in normalized.split('\n') {
        let mut words = paragraph.split_whitespace();
        let Some(first) = words.next() else {
            paragraphs.push(String::new());
            continue;
        };
        let mut lines = Vec::new();
        let mut current = first.to_string();
        for word in words {
            let next = format!("{current} {word}");
            if measurer.line_width(&next, font) <= max_width {
                current = next;
            } else {
                lines.push(std::mem::replace(&mut current, word.to_string()));
            }
        }
        lines.push(current);
        paragraphs.push(lines.join("\n"));
    }
    paragraphs.join("\n")
}

/// A rectangle in canvas pixels relative to the text element's anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rect {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

/// `getTextVisualRect`: the text block, grown to include its background box
/// when one is visible.
fn text_visual_rect(text_align: TextAlign, max_width: f64, height: f64, background: &TextBackground, font_size_ratio: f64) -> Rect {
    let left = match text_align {
        TextAlign::Left => 0.0,
        TextAlign::Right => -max_width,
        TextAlign::Center => -max_width / 2.0,
    };
    let text = Rect { left, top: -height / 2.0, width: max_width, height };
    let visible = background.enabled && !background.color.is_empty() && background.color != "transparent";
    if !visible {
        return text;
    }
    let padding_x = background.padding_x * font_size_ratio;
    let padding_y = background.padding_y * font_size_ratio;
    let bg = Rect {
        left: text.left - padding_x + background.offset_x,
        top: text.top - padding_y + background.offset_y,
        width: text.width + padding_x * 2.0,
        height: text.height + padding_y * 2.0,
    };
    let left = text.left.min(bg.left);
    let top = text.top.min(bg.top);
    let right = (text.left + text.width).max(bg.left + bg.width);
    let bottom = (text.top + text.height).max(bg.top + bg.height);
    Rect { left, top, width: right - left, height: bottom - top }
}

fn target_width(canvas_width: f64, placement: &SubtitlePlacement) -> f64 {
    let left = placement.margin_left_ratio.unwrap_or(0.0);
    let right = placement.margin_right_ratio.unwrap_or(0.0);
    if left <= 0.0 && right <= 0.0 {
        return canvas_width * SUBTITLE_MAX_WIDTH_RATIO;
    }
    (canvas_width * (1.0 - left - right)).max(0.0)
}

fn position_x(canvas_width: f64, text_align: TextAlign, placement: &SubtitlePlacement, rect: &Rect) -> f64 {
    let left_margin = canvas_width * placement.margin_left_ratio.unwrap_or(0.0);
    let right_margin = canvas_width * placement.margin_right_ratio.unwrap_or(0.0);
    let center = canvas_width / 2.0;
    match text_align {
        TextAlign::Left => left_margin - rect.left - center,
        TextAlign::Right => canvas_width - right_margin - (rect.left + rect.width) - center,
        TextAlign::Center => {
            let available = canvas_width - left_margin - right_margin;
            let target = left_margin + available / 2.0;
            target - (rect.left + rect.width / 2.0) - center
        }
    }
}

fn position_y(canvas_height: f64, placement: &SubtitlePlacement, rect: &Rect) -> f64 {
    let margin = canvas_height * placement.margin_vertical_ratio.unwrap_or(SUBTITLE_BOTTOM_MARGIN_RATIO);
    let center = canvas_height / 2.0;
    match placement.vertical_align.unwrap_or_default() {
        VerticalAlign::Top => margin - rect.top - center,
        VerticalAlign::Middle => center - (rect.top + rect.height / 2.0) - center,
        VerticalAlign::Bottom => canvas_height - margin - (rect.top + rect.height) - center,
    }
}

/// Builds the text element for one cue (named `Caption {index + 1}`),
/// wrapped and positioned for `canvas` using [`ApproxTextMeasurer`].
pub fn build_subtitle_text_element(index: usize, cue: &SubtitleCue, canvas: CanvasSize) -> Element {
    build_subtitle_text_element_with(index, cue, canvas, &ApproxTextMeasurer)
}

/// [`build_subtitle_text_element`] with a caller-supplied text measurer
/// (e.g. one backed by the real font).
pub fn build_subtitle_text_element_with(index: usize, cue: &SubtitleCue, canvas: CanvasSize, measurer: &dyn TextMeasurer) -> Element {
    let style = resolve_style(cue.style.as_ref());
    let canvas_width = f64::from(canvas.width);
    let canvas_height = f64::from(canvas.height);
    let scaled_font_size = style.font_size * (canvas_height / FONT_SIZE_SCALE_REFERENCE);
    let font = MeasureFont {
        family: &style.font_family,
        size_px: scaled_font_size,
        weight: style.font_weight,
        style: style.font_style,
        letter_spacing_px: style.letter_spacing,
    };

    let max_width = target_width(canvas_width, &style.placement);
    let content = wrap_text(measurer, &font, &cue.text, max_width);
    let line_height_px = style.line_height * scaled_font_size;
    let lines: Vec<&str> = content.split('\n').collect();
    let block_width = lines.iter().map(|line| measurer.line_width(line, &font)).fold(0.0, f64::max);
    let block_height = lines.len() as f64 * line_height_px;
    let rect = text_visual_rect(style.text_align, block_width, block_height, &style.background, style.font_size / DEFAULT_TEXT_FONT_SIZE);

    let x = position_x(canvas_width, style.text_align, &style.placement, &rect);
    let y = position_y(canvas_height, &style.placement, &rect);

    let text = TextData {
        content,
        font_size: style.font_size,
        font_family: style.font_family,
        color: style.color,
        background: style.background,
        text_align: style.text_align,
        font_weight: style.font_weight,
        font_style: style.font_style,
        text_decoration: style.text_decoration,
        letter_spacing: Some(style.letter_spacing),
        line_height: Some(style.line_height),
        visual: Visual {
            transform: Transform { position: Vec2 { x, y }, ..Transform::default() },
            ..Visual::default()
        },
    };
    Element::new(format!("Caption {}", index + 1), secs(cue.start), secs(cue.duration), ElementKind::Text(text))
}

// ---------------------------------------------------------------------------
// Insertion (insert.ts)
// ---------------------------------------------------------------------------

/// Adds a new text track at the top (ordered index 0) holding one element per
/// cue; returns its id (None if no cues).
pub fn insert_captions(tracks: &mut SceneTracks, cues: &[SubtitleCue], canvas: CanvasSize) -> Option<String> {
    insert_captions_with(tracks, cues, canvas, &ApproxTextMeasurer)
}

/// [`insert_captions`] with a caller-supplied text measurer.
///
/// Like the web's explicit-track placement, cues go onto the new track even
/// when they overlap in time (ASS files often stack simultaneous lines).
pub fn insert_captions_with(tracks: &mut SceneTracks, cues: &[SubtitleCue], canvas: CanvasSize, measurer: &dyn TextMeasurer) -> Option<String> {
    if cues.is_empty() {
        return None;
    }
    let track_id = insert_track(tracks, TrackType::Text, 0);
    let elements: Vec<Element> =
        cues.iter().enumerate().map(|(index, cue)| build_subtitle_text_element_with(index, cue, canvas, measurer)).collect();
    let track = tracks.track_mut(&track_id)?;
    track.name = "Captions".into();
    track.elements.extend(elements);
    track.elements.sort_by_key(|element| element.start_time);
    Some(track_id)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const HD: CanvasSize = CanvasSize { width: 1920, height: 1080 };

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn text_of(element: &Element) -> &TextData {
        match &element.kind {
            ElementKind::Text(text) => text,
            other => panic!("expected text, got {other:?}"),
        }
    }

    /// Every character is `size_px * 0.5` wide: makes positions easy to
    /// compute by hand.
    struct FixedMeasurer;
    impl TextMeasurer for FixedMeasurer {
        fn line_width(&self, text: &str, font: &MeasureFont) -> f64 {
            text.chars().count() as f64 * (font.size_px * 0.5 + font.letter_spacing_px)
        }
    }

    // --- helpers ----------------------------------------------------------

    #[test]
    fn js_parse_float_matches_js() {
        assert_eq!(js_parse_float("12"), 12.0);
        assert_eq!(js_parse_float("  -3.5px"), -3.5);
        assert_eq!(js_parse_float(".5"), 0.5);
        assert_eq!(js_parse_float("5."), 5.0);
        assert_eq!(js_parse_float("1e3"), 1000.0);
        assert_eq!(js_parse_float("2e"), 2.0);
        assert!(js_parse_float("").is_nan());
        assert!(js_parse_float("abc").is_nan());
        assert!(js_parse_float(".").is_nan());
        assert_eq!(js_parse_float("Infinity"), f64::INFINITY);
    }

    #[test]
    fn js_round_rounds_halves_up() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert!(js_round(f64::NAN).is_nan());
    }

    // --- dispatch ---------------------------------------------------------

    #[test]
    fn dispatches_on_extension() {
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nHi";
        assert_eq!(parse_subtitle_file("movie.en.SRT", srt).unwrap().captions.len(), 1);
        let ass = "[Events]\nFormat: Start, End, Text\nDialogue: 0:00:01.00,0:00:02.00,Hi";
        assert_eq!(parse_subtitle_file("a.ass", ass).unwrap().captions.len(), 1);
        assert_eq!(parse_subtitle_file("a.ssa", ass).unwrap().captions.len(), 1);
        assert_eq!(parse_subtitle_file("a.vtt", "").unwrap_err(), "Unsupported subtitle format");
        assert!(parse_subtitle_file("noextension", "").is_err());
    }

    // --- SRT --------------------------------------------------------------

    #[test]
    fn srt_basic_with_comma_and_dot_millis() {
        let input = "1\n00:00:01,500 --> 00:00:03,000\nHello\n\n2\n00:01:02.25 --> 00:01:04.5\nWorld";
        let result = parse_srt(input);
        assert_eq!(result.skipped, 0);
        assert!(result.warnings.is_empty());
        assert_eq!(result.captions.len(), 2);
        assert_eq!(result.captions[0].text, "Hello");
        assert!(approx(result.captions[0].start, 1.5));
        assert!(approx(result.captions[0].duration, 1.5));
        assert!(result.captions[0].style.is_none());
        // ".25" is 250 ms and ".5" 500 ms (padded, not scaled).
        assert!(approx(result.captions[1].start, 62.25));
        assert!(approx(result.captions[1].duration, 2.25));
    }

    #[test]
    fn srt_hours() {
        let result = parse_srt("01:02:03,004 --> 01:02:04,000\nx");
        assert!(approx(result.captions[0].start, 3723.004));
    }

    #[test]
    fn srt_missing_index_line() {
        let result = parse_srt("00:00:01,000 --> 00:00:02,000\nNo index");
        assert_eq!(result.captions.len(), 1);
        assert_eq!(result.captions[0].text, "No index");
    }

    #[test]
    fn srt_crlf_and_cr() {
        let result = parse_srt("1\r\n00:00:01,000 --> 00:00:02,000\r\nA\r\nB\r\n\r\n2\r00:00:03,000 --> 00:00:04,000\rC\r");
        assert_eq!(result.captions.len(), 2);
        assert_eq!(result.captions[0].text, "A\nB");
        assert_eq!(result.captions[1].text, "C");
    }

    #[test]
    fn srt_multiline_text_is_trimmed_per_line() {
        let result = parse_srt("1\n00:00:01,000 --> 00:00:02,000\n  first line  \nsecond line\n\n\n\n");
        assert_eq!(result.captions[0].text, "first line\nsecond line");
    }

    #[test]
    fn srt_tight_arrow_and_extra_spaces() {
        let result = parse_srt("00:00:01,000-->00:00:02,000\nA\n\n00:00:03,000    -->   00:00:04,000\nB");
        assert_eq!(result.captions.len(), 2);
    }

    #[test]
    fn srt_invalid_blocks_are_skipped() {
        let input = [
            "1\n00:00:01,000 --> 00:00:02,000\nGood",
            "lonely line",
            "2\nnot a timestamp\ntext",
            "3\n00:00:05,000 --> 00:00:04,000\nnegative",
            "4\n00:00:05,000 --> 00:00:05,000\nzero",
            "5\n00:00:06,000 --> 00:00:07,000",
            "6\n0:00:06,000 --> 00:00:07,000\nsingle digit hour",
            // Trailing position data after the end time makes the split fail.
            "7\n00:00:06,000 --> 00:00:07,000 X1:10\npositioned",
        ]
        .join("\n\n");
        let result = parse_srt(&input);
        assert_eq!(result.captions.len(), 1);
        assert_eq!(result.skipped, 7);
    }

    #[test]
    fn srt_whitespace_only_line_does_not_split_blocks() {
        // `\n \n` is not `\n{2,}`, so the blocks merge; the merged block keeps
        // the second timestamp line as text.
        let result = parse_srt("00:00:01,000 --> 00:00:02,000\nA\n \n00:00:03,000 --> 00:00:04,000\nB");
        assert_eq!(result.captions.len(), 1);
        assert_eq!(result.captions[0].text, "A\n00:00:03,000 --> 00:00:04,000\nB");
    }

    #[test]
    fn srt_empty_input() {
        assert_eq!(parse_srt("  \n\r\n "), ParseResult::default());
    }

    // --- ASS --------------------------------------------------------------

    const ASS_SAMPLE: &str = "\u{feff}[Script Info]
; comment
Title: Test
PlayResX: 1920
PlayResY: 1080

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,Roboto,54,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,0,0,2,96,96,54,1
Style: Top,Arial,108,&H0000FFFF,&H000000FF,&H00000000,&H00102030,0,1,1,0,100,100,2.5,0,3,0,0,8,0,0,108,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Comment: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,ignored comment
Dialogue: 0,0:00:01.00,0:00:03.50,Default,,0,0,0,,{\\i1}Hello{\\i0}, world\\Nsecond line
Dialogue: 0,0:00:04.00,0:00:05.00,Top,,0,0,0,,Top\\hline
Dialogue: 0,0:00:06.00,0:00:07.00,Missing,,0,0,0,Scroll up,fallback
";

    #[test]
    fn ass_parses_events_text_and_warnings() {
        let result = parse_ass(ASS_SAMPLE);
        assert_eq!(result.skipped, 0);
        assert_eq!(result.captions.len(), 3);

        let first = &result.captions[0];
        assert_eq!(first.text, "Hello, world\nsecond line");
        assert!(approx(first.start, 1.0));
        assert!(approx(first.duration, 2.5));
        assert_eq!(result.captions[1].text, "Top line");

        assert_eq!(
            result.warnings,
            vec![
                "Stripped unsupported ASS inline override tags from 1 subtitle cue(s).".to_string(),
                "Ignored ASS event effects in 1 subtitle cue(s).".to_string(),
                "Fell back to default subtitle styling for 1 cue(s) that referenced missing ASS styles.".to_string(),
                "Ignored 1 non-dialogue ASS event(s).".to_string(),
            ]
        );
    }

    #[test]
    fn ass_maps_default_style() {
        let result = parse_ass(ASS_SAMPLE);
        let style = result.captions[0].style.as_ref().unwrap();
        assert_eq!(style.font_family.as_deref(), Some("Roboto"));
        assert_eq!(style.font_size_ratio_of_play_height, Some(0.05));
        assert_eq!(style.font_size, None);
        assert_eq!(style.color.as_deref(), Some("#ffffff"));
        assert_eq!(style.font_weight, Some(FontWeight::Bold));
        assert_eq!(style.font_style, Some(FontStyle::Normal));
        assert_eq!(style.text_decoration, None);
        assert_eq!(style.letter_spacing, Some(0.0));
        assert_eq!(style.text_align, Some(TextAlign::Center));
        // BorderStyle 1: no background box.
        assert_eq!(style.background, None);
        let placement = style.placement.unwrap();
        assert_eq!(placement.vertical_align, Some(VerticalAlign::Bottom));
        assert!(approx(placement.margin_left_ratio.unwrap(), 0.05));
        assert!(approx(placement.margin_right_ratio.unwrap(), 0.05));
        assert!(approx(placement.margin_vertical_ratio.unwrap(), 0.05));
        // Missing style falls back to Default.
        assert_eq!(result.captions[2].style.as_ref(), Some(style));
    }

    #[test]
    fn ass_maps_opaque_box_style() {
        let result = parse_ass(ASS_SAMPLE);
        let style = result.captions[1].style.as_ref().unwrap();
        assert_eq!(style.font_family.as_deref(), Some("Arial"));
        assert_eq!(style.font_size_ratio_of_play_height, Some(0.1));
        // &H0000FFFF: BGR 00 FF FF -> yellow.
        assert_eq!(style.color.as_deref(), Some("#ffff00"));
        assert_eq!(style.font_weight, Some(FontWeight::Normal));
        assert_eq!(style.font_style, Some(FontStyle::Italic));
        assert_eq!(style.text_decoration, Some(TextDecoration::Underline));
        assert_eq!(style.letter_spacing, Some(2.5));
        assert_eq!(style.text_align, Some(TextAlign::Center));
        assert_eq!(style.placement.unwrap().vertical_align, Some(VerticalAlign::Top));
        let background = style.background.as_ref().unwrap();
        assert!(background.enabled);
        assert_eq!(background.color, "#302010");
        assert_eq!(background.padding_x, None);
    }

    #[test]
    fn ass_colors() {
        let c = parse_ass_color(Some("&H80000000")).unwrap();
        assert_eq!(c.css, "rgba(0, 0, 0, 0.498)");
        let c = parse_ass_color(Some("&HFF0000FF")).unwrap();
        assert_eq!(c.css, "rgba(255, 0, 0, 0)");
        assert_eq!(c.alpha, 0.0);
        // Short values are zero-padded on the left (opaque).
        assert_eq!(parse_ass_color(Some("&HFF")).unwrap().css, "#ff0000");
        assert_eq!(parse_ass_color(Some("h00aabbcc")).unwrap().css, "#ccbbaa");
        assert_eq!(parse_ass_color(Some("00aabbcc")).unwrap().css, "#ccbbaa");
        assert!(parse_ass_color(Some("&H00FFFFFF&")).is_none());
        assert!(parse_ass_color(Some("&HZZ")).is_none());
        assert!(parse_ass_color(Some("")).is_none());
        assert!(parse_ass_color(None).is_none());
    }

    fn style_line(alignment: &str, border_style: &str, back: &str, extra: &str) -> String {
        format!(
            "[Script Info]\nPlayResX: 640\nPlayResY: 480\n[V4+ Styles]\nFormat: Name, Fontsize, BackColour, BorderStyle, Alignment{}\nStyle: S,24,{back},{border_style},{alignment}{}\n[Events]\nFormat: Start, End, Style, Text\nDialogue: 0:00:00.00,0:00:01.00,S,x",
            if extra.is_empty() { "" } else { ", Outline" },
            if extra.is_empty() { String::new() } else { format!(",{extra}") },
        )
    }

    #[test]
    fn ass_alignment_numpad_codes() {
        let cases = [
            ("1", TextAlign::Left, VerticalAlign::Bottom),
            ("2", TextAlign::Center, VerticalAlign::Bottom),
            ("3", TextAlign::Right, VerticalAlign::Bottom),
            ("4", TextAlign::Left, VerticalAlign::Middle),
            ("5", TextAlign::Center, VerticalAlign::Middle),
            ("6", TextAlign::Right, VerticalAlign::Middle),
            ("7", TextAlign::Left, VerticalAlign::Top),
            ("8", TextAlign::Center, VerticalAlign::Top),
            ("9", TextAlign::Right, VerticalAlign::Top),
            ("0", TextAlign::Center, VerticalAlign::Bottom),
            ("abc", TextAlign::Center, VerticalAlign::Bottom),
        ];
        for (code, align, vertical) in cases {
            let result = parse_ass(&style_line(code, "1", "&H00000000", ""));
            let style = result.captions[0].style.clone().unwrap();
            assert_eq!(style.text_align, Some(align), "code {code}");
            // Placement only when not bottom (no margins in this format).
            match vertical {
                VerticalAlign::Bottom => assert_eq!(style.placement, None, "code {code}"),
                _ => assert_eq!(style.placement.unwrap().vertical_align, Some(vertical), "code {code}"),
            }
            // 24 / 480
            assert_eq!(style.font_size_ratio_of_play_height, Some(0.05));
        }
    }

    #[test]
    fn ass_border_style_three_background() {
        let style = parse_ass(&style_line("2", "3", "&H80112233", "")).captions[0].style.clone().unwrap();
        let background = style.background.unwrap();
        assert!(background.enabled);
        assert_eq!(background.color, "rgba(51, 34, 17, 0.498)");

        let style = parse_ass(&style_line("2", "3", "&HFF112233", "")).captions[0].style.clone().unwrap();
        let background = style.background.unwrap();
        assert!(!background.enabled);
        assert_eq!(background.color, "transparent");
    }

    #[test]
    fn ass_unsupported_style_warning() {
        let warning = "Ignored unsupported ASS style features such as outline, shadow, rotation, or scaling.";
        assert!(!parse_ass(&style_line("2", "1", "&H0", "")).warnings.iter().any(|w| w == warning));
        assert!(parse_ass(&style_line("2", "1", "&H0", "2")).warnings.iter().any(|w| w == warning));
        // Unknown border style.
        assert!(parse_ass(&style_line("2", "4", "&H0", "")).warnings.iter().any(|w| w == warning));
    }

    #[test]
    fn ass_default_play_res_scaling() {
        let input = "[V4+ Styles]\nFormat: Name, Fontsize, MarginL, MarginR, MarginV\nStyle: Default,28.8,38.4,0,14.4\n[Events]\nFormat: Start, End, Text\nDialogue: 0:00:00.00,0:00:01.00,x";
        let result = parse_ass(input);
        let style = result.captions[0].style.clone().unwrap();
        // 384x288 defaults.
        assert_eq!(style.font_size_ratio_of_play_height, Some(0.1));
        let placement = style.placement.unwrap();
        assert!(approx(placement.margin_left_ratio.unwrap(), 0.1));
        assert!(approx(placement.margin_right_ratio.unwrap(), 0.0));
        assert!(approx(placement.margin_vertical_ratio.unwrap(), 0.05));
    }

    #[test]
    fn ass_v4_styles_section_and_strikeout() {
        let input = "[V4 Styles]\nFormat: Name, Underline, StrikeOut\nStyle: Default,0,1\n[Events]\nFormat: Start, End, Text\nDialogue: 0:00:00.00,0:00:01.00,x";
        let style = parse_ass(input).captions[0].style.clone().unwrap();
        assert_eq!(style.text_decoration, Some(TextDecoration::LineThrough));
    }

    #[test]
    fn ass_text_keeps_commas_and_strips_tags() {
        assert_eq!(strip_ass_text("{\\an8}a{\\b1}b"), ("ab".to_string(), true));
        assert_eq!(strip_ass_text("a\\nb\\Nc\\hd"), ("a\nb\nc d".to_string(), false));
        assert_eq!(strip_ass_text("open { never closed"), ("open { never closed".to_string(), false));
        assert_eq!(strip_ass_text("  {\\pos(1,2)}  "), (String::new(), true));

        let input = "[Events]\nFormat: Start, End, Text\nDialogue: 0:00:00.00,0:00:01.00,one, two, three";
        assert_eq!(parse_ass(input).captions[0].text, "one, two, three");
    }

    #[test]
    fn ass_timestamps() {
        assert!(approx(parse_ass_timestamp(Some("1:02:03.45")), 3723.45));
        assert!(approx(parse_ass_timestamp(Some("0:00:01.5")), 1.5));
        assert!(approx(parse_ass_timestamp(Some("10:00:00.123")), 36000.123));
        assert!(parse_ass_timestamp(Some("0:0:01.00")).is_nan());
        assert!(parse_ass_timestamp(Some("0:00:01")).is_nan());
        assert!(parse_ass_timestamp(Some("0:00:01.1234")).is_nan());
        assert!(parse_ass_timestamp(None).is_nan());
    }

    #[test]
    fn ass_skips_bad_events() {
        let input = "[Events]
Dialogue: 0:00:00.00,0:00:01.00,before format is ignored
Format: Start, End, Text
Dialogue: 0:00:02.00,0:00:01.00,negative
Dialogue: bad,0:00:01.00,bad start
Dialogue: 0:00:00.00,0:00:01.00,{\\b1}
Dialogue: 0:00:00.00,0:00:01.00,ok";
        let result = parse_ass(input);
        assert_eq!(result.captions.len(), 1);
        assert_eq!(result.skipped, 3);
        assert!(result.captions[0].style.is_none());
    }

    #[test]
    fn ass_short_dialogue_is_skipped() {
        let input = "[Events]\nFormat: Start, End, Style, Text\nDialogue: 0:00:00.00,0:00:01.00";
        assert_eq!(parse_ass(input).skipped, 1);
    }

    #[test]
    fn ass_style_lookup_is_case_insensitive_and_crlf() {
        let input = "[v4+ styles]\r\nFormat: Name, Bold\r\nStyle: MyStyle,1\r\n[EVENTS]\r\nFormat: Start, End, Style, Text\r\nDialogue: 0:00:00.00,0:00:01.00,mystyle,x\r\n";
        let result = parse_ass(input);
        assert_eq!(result.captions[0].style.as_ref().unwrap().font_weight, Some(FontWeight::Bold));
        // No missing-style warning; a style without BorderStyle counts as
        // using unsupported features, as on the web.
        assert_eq!(result.warnings, vec!["Ignored unsupported ASS style features such as outline, shadow, rotation, or scaling.".to_string()]);
    }

    #[test]
    fn ass_script_info_after_styles_does_not_rescale() {
        let input = "[V4+ Styles]\nFormat: Name, Fontsize\nStyle: Default,28.8\n[Script Info]\nPlayResY: 1080\n[Events]\nFormat: Start, End, Text\nDialogue: 0:00:00.00,0:00:01.00,x";
        assert_eq!(parse_ass(input).captions[0].style.as_ref().unwrap().font_size_ratio_of_play_height, Some(0.1));
    }

    // --- element building -------------------------------------------------

    fn cue(text: &str, style: Option<SubtitleStyle>) -> SubtitleCue {
        SubtitleCue { text: text.into(), start: 1.5, duration: 2.25, style }
    }

    #[test]
    fn element_defaults_and_timing() {
        let element = build_subtitle_text_element_with(2, &cue("Hi", None), HD, &FixedMeasurer);
        assert_eq!(element.name, "Caption 3");
        assert_eq!(element.start_time.as_ticks(), 180_000);
        assert_eq!(element.duration.as_ticks(), 270_000);
        assert_eq!(element.trim_start, MediaTime::ZERO);
        let text = text_of(&element);
        assert_eq!(text.content, "Hi");
        assert_eq!(text.font_size, 5.0);
        assert_eq!(text.font_family, "Arial");
        assert_eq!(text.color, "#ffffff");
        assert_eq!(text.font_weight, FontWeight::Bold);
        assert_eq!(text.text_align, TextAlign::Center);
        assert_eq!(text.letter_spacing, Some(0.0));
        assert_eq!(text.line_height, Some(1.2));
        assert!(!text.background.enabled);
        assert_eq!(text.visual.opacity, 1.0);

        // 5 * 1080 / 90 = 60 px font, one 72 px line. Bottom margin 54 px:
        // y = 1080 - 54 - 36 - 540 = 450. Centered: x = 0.
        let position = text.visual.transform.position;
        assert!(approx(position.x, 0.0));
        assert!(approx(position.y, 450.0));
    }

    #[test]
    fn element_font_size_scales_from_play_height_ratio() {
        let style = SubtitleStyle { font_size_ratio_of_play_height: Some(0.05), font_size: Some(99.0), ..Default::default() };
        let element = build_subtitle_text_element_with(0, &cue("x", Some(style)), HD, &FixedMeasurer);
        assert!(approx(text_of(&element).font_size, 4.5));

        let style = SubtitleStyle { font_size: Some(12.0), ..Default::default() };
        let element = build_subtitle_text_element_with(0, &cue("x", Some(style)), HD, &FixedMeasurer);
        assert_eq!(text_of(&element).font_size, 12.0);
    }

    #[test]
    fn element_wraps_to_eighty_percent_width() {
        // 60 px font -> 30 px per char; max width 1536 -> 51 chars per line.
        let words = ["abcdefghij"; 10].join(" ");
        let element = build_subtitle_text_element_with(0, &cue(&words, None), HD, &FixedMeasurer);
        let text = text_of(&element);
        let lines: Vec<&str> = text.content.split('\n').collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], ["abcdefghij"; 4].join(" "));
        // Three 72 px lines: y = 1080 - 54 - 108 - 540.
        assert!(approx(text.visual.transform.position.y, 378.0));
    }

    #[test]
    fn element_wrap_keeps_explicit_breaks_and_blank_paragraphs() {
        let element = build_subtitle_text_element_with(0, &cue("  a  b\n\nc  ", None), HD, &FixedMeasurer);
        assert_eq!(text_of(&element).content, "a b\n\nc");
    }

    #[test]
    fn element_top_alignment_with_margins() {
        let style = SubtitleStyle {
            text_align: Some(TextAlign::Left),
            placement: Some(SubtitlePlacement {
                vertical_align: Some(VerticalAlign::Top),
                margin_left_ratio: Some(0.1),
                margin_right_ratio: Some(0.1),
                margin_vertical_ratio: Some(0.1),
            }),
            ..Default::default()
        };
        let element = build_subtitle_text_element_with(0, &cue("abcd", Some(style)), HD, &FixedMeasurer);
        let position = text_of(&element).visual.transform.position;
        // Left: rect.left = 0, x = 192 - 0 - 960.
        assert!(approx(position.x, -768.0));
        // Top: rect.top = -36, y = 108 + 36 - 540.
        assert!(approx(position.y, -396.0));
    }

    #[test]
    fn element_right_and_middle_alignment() {
        let style = SubtitleStyle {
            text_align: Some(TextAlign::Right),
            placement: Some(SubtitlePlacement { vertical_align: Some(VerticalAlign::Middle), ..Default::default() }),
            ..Default::default()
        };
        let element = build_subtitle_text_element_with(0, &cue("abcd", Some(style)), HD, &FixedMeasurer);
        let position = text_of(&element).visual.transform.position;
        // Right: rect spans [-120, 0]; x = 1920 - 0 - 0 - 960.
        assert!(approx(position.x, 960.0));
        assert!(approx(position.y, 0.0));
    }

    #[test]
    fn element_margins_narrow_the_wrap_width() {
        let style = SubtitleStyle {
            placement: Some(SubtitlePlacement { margin_left_ratio: Some(0.45), margin_right_ratio: Some(0.45), ..Default::default() }),
            ..Default::default()
        };
        // Width 192 px = 6.4 chars of 30 px.
        let element = build_subtitle_text_element_with(0, &cue("ab cd ef", Some(style)), HD, &FixedMeasurer);
        assert_eq!(text_of(&element).content, "ab cd\nef");
    }

    #[test]
    fn element_background_box_grows_the_visual_rect() {
        let style = SubtitleStyle {
            background: Some(SubtitleBackground { enabled: true, color: "#000000".into(), ..Default::default() }),
            ..Default::default()
        };
        let element = build_subtitle_text_element_with(0, &cue("Hi", Some(style)), HD, &FixedMeasurer);
        let text = text_of(&element);
        assert!(text.background.enabled);
        assert_eq!(text.background.color, "#000000");
        assert_eq!(text.background.padding_x, 30.0);
        assert_eq!(text.background.padding_y, 42.0);
        // Padding scales by 5 / 15: paddingY 14 px. Visual rect: top -50,
        // height 100 -> y = 1080 - 54 - 50 - 540.
        assert!(approx(text.visual.transform.position.y, 436.0));

        // A transparent box doesn't count.
        let style = SubtitleStyle {
            background: Some(SubtitleBackground { enabled: true, color: "transparent".into(), ..Default::default() }),
            ..Default::default()
        };
        let element = build_subtitle_text_element_with(0, &cue("Hi", Some(style)), HD, &FixedMeasurer);
        assert!(approx(text_of(&element).visual.transform.position.y, 450.0));
    }

    #[test]
    fn element_from_ass_cue() {
        let result = parse_ass(ASS_SAMPLE);
        let element = build_subtitle_text_element(1, &result.captions[1], HD);
        let text = text_of(&element);
        assert!(approx(text.font_size, 9.0));
        assert_eq!(text.font_family, "Arial");
        assert_eq!(text.color, "#ffff00");
        assert_eq!(text.font_style, FontStyle::Italic);
        assert_eq!(text.font_weight, FontWeight::Normal);
        assert_eq!(text.text_decoration, TextDecoration::Underline);
        assert_eq!(text.letter_spacing, Some(2.5));
        assert!(text.background.enabled);
        assert_eq!(text.background.color, "#302010");
        assert_eq!(element.start_time, secs(4.0));
        // Top-aligned: above the canvas center.
        assert!(text.visual.transform.position.y < 0.0);
    }

    #[test]
    fn approx_measurer_widths() {
        let font = MeasureFont { family: "Arial", size_px: 100.0, weight: FontWeight::Normal, style: FontStyle::Normal, letter_spacing_px: 0.0 };
        assert!(approx(ApproxTextMeasurer.line_width("Hi", &font), 72.2 + 22.2));
        let bold = MeasureFont { weight: FontWeight::Bold, letter_spacing_px: 2.0, ..font };
        assert!(approx(ApproxTextMeasurer.line_width("Hi", &bold), 72.2 + 27.8 + 4.0));
        assert!(approx(ApproxTextMeasurer.line_width("日本", &font), 200.0));
        assert_eq!(ApproxTextMeasurer.line_width("", &font), 0.0);
    }

    // --- insertion --------------------------------------------------------

    #[test]
    fn insert_captions_adds_top_text_track() {
        let mut tracks = SceneTracks::default();
        tracks.overlay.push(Track::new(TrackType::Graphic, "Graphic"));
        assert_eq!(insert_captions(&mut tracks, &[], HD), None);
        assert_eq!(tracks.len(), 7, "six default tracks plus the graphic one");

        let cues = vec![
            SubtitleCue { text: "b".into(), start: 2.0, duration: 1.0, style: None },
            SubtitleCue { text: "a".into(), start: 0.0, duration: 3.0, style: None },
        ];
        let id = insert_captions(&mut tracks, &cues, HD).unwrap();
        let track = tracks.track_at(0).unwrap();
        assert_eq!(track.id, id);
        assert_eq!(track.track_type, TrackType::Video);
        assert_eq!(track.name, "Captions");
        // Overlapping cues all land on the new track, sorted by start.
        assert_eq!(track.elements.len(), 2);
        assert_eq!(track.elements[0].name, "Caption 2");
        assert_eq!(track.elements[1].name, "Caption 1");
        assert_eq!(tracks.len(), 8);
    }
}
