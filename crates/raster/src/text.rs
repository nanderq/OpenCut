//! Text layout and rendering, ported from the web editor's Canvas 2D text
//! code (`text/primitives.ts`, `text/layout.ts`, `text/measure-element.ts`,
//! `services/renderer/nodes/text-node.ts`, `masks/definitions/text.ts`).
//!
//! Behaviour mirrors what `CanvasRenderingContext2D` does for the web:
//! - the font size scales with the canvas height (`fontSize * h / 90`);
//! - content splits on `\n` only, there is no wrapping;
//! - each line is `lineHeight * fontSize` tall and the block is centred
//!   vertically on the anchor, lines drawn with `textBaseline = "middle"`;
//! - `letterSpacing` adds after every character (trailing one included,
//!   which is also counted in the measured width, like Chrome);
//! - alignment anchors the line at its left edge / centre / right edge;
//! - the anchor is the canvas centre plus `transform.position`, then the
//!   block is scaled and rotated around it.
//!
//! Fonts come from the system (`fontdb`), shaped with `rustybuzz` and drawn
//! as `tiny_skia` paths. Missing families fall back to a sans-serif like
//! the web's `"<family>", sans-serif` font string; characters missing from
//! the chosen face fall back per character to any face that has them.
//! Missing bold/italic faces are synthesised like Skia does (outline
//! emboldening, 1/4 skew).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use editor::color::parse_rgba8;
use editor::{
    FontStyle, FontWeight, MaskParams, TextAlign, TextBackground, TextData, TextDecoration,
    Transform as ElementTransform,
};
use fontdb::{Database, Family, ID, Query};
use rustybuzz::ttf_parser;
use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, Pixmap, Rect, Stroke, Transform};

/// Higher value: smaller text (`text/typography.ts`).
pub const FONT_SIZE_SCALE_REFERENCE: f32 = 90.0;
/// `DEFAULTS.text.element.fontSize`; padding scales relative to it.
const DEFAULT_FONT_SIZE: f32 = 15.0;
const DEFAULT_LINE_HEIGHT: f32 = 1.2;
const DEFAULT_LETTER_SPACING: f32 = 0.0;
const DEFAULT_FONT_FAMILY: &str = "Arial";
const TEXT_DECORATION_THICKNESS_RATIO: f32 = 0.07;
const STRIKETHROUGH_VERTICAL_RATIO: f32 = 0.35;
const CORNER_RADIUS_MIN: f64 = 0.0;
const CORNER_RADIUS_MAX: f64 = 100.0;
/// Skia's fake-italic skew.
const FAKE_ITALIC_SKEW: f32 = 0.25;

/// Values animation resolves per frame (see `resolveTextNode`); everything
/// else comes from `text`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedText {
    pub transform: ElementTransform,
    pub color: String,
    pub background_color: String,
    pub background: TextBackground,
}

impl ResolvedText {
    /// The un-animated values straight from the element.
    pub fn from_text(text: &TextData) -> Self {
        Self {
            transform: text.visual.transform,
            color: text.color.clone(),
            background_color: text.background.color.clone(),
            background: text.background.clone(),
        }
    }
}

/// On-canvas bounds of the text block (incl. background box), before
/// rotation, in canvas pixels relative to the canvas centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBounds {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// The full-canvas text layer texture (`canvas_width` x `canvas_height`,
/// transparent elsewhere), like `renderTextToContext`.
pub fn render_text_layer(
    text: &TextData,
    resolved: &ResolvedText,
    canvas_width: u32,
    canvas_height: u32,
) -> Pixmap {
    let mut pixmap = new_pixmap(canvas_width, canvas_height);
    let layout = layout_text(&TextStyle::from_text(text), canvas_height as f32);
    let t = &resolved.transform;
    let base = Transform::from_translate(
        t.position.x as f32 + canvas_width as f32 / 2.0,
        t.position.y as f32 + canvas_height as f32 / 2.0,
    )
    .pre_scale(t.scale_x as f32, t.scale_y as f32)
    .pre_concat(Transform::from_rotate(t.rotate as f32));

    let text_color = parse_rgba8(&resolved.color, [0, 0, 0, 255]);
    let background = visible_background(&resolved.background, &resolved.background_color)
        .map(|color| (&resolved.background, color));
    draw_layout(&mut pixmap, &layout, base, text_color, background);
    pixmap
}

/// On-canvas bounds of the text block (incl. background box), before
/// rotation (`measureTextElement`'s `visualRect`, placed by the transform).
pub fn measure_text(
    text: &TextData,
    transform: &ElementTransform,
    canvas_height: u32,
) -> TextBounds {
    let layout = layout_text(&TextStyle::from_text(text), canvas_height as f32);
    let rect = visual_rect(&layout, &text.background, &text.background.color);
    let (sx, sy) = (transform.scale_x as f32, transform.scale_y as f32);
    let (x0, x1) = (rect.left * sx, (rect.left + rect.width) * sx);
    let (y0, y1) = (rect.top * sy, (rect.top + rect.height) * sy);
    TextBounds {
        left: transform.position.x as f32 + x0.min(x1),
        top: transform.position.y as f32 + y0.min(y1),
        width: (x1 - x0).abs(),
        height: (y1 - y0).abs(),
    }
}

/// Renders a text mask's glyphs (white, opaque) into a `width` x `height`
/// element-space pixmap (`masks/definitions/text.ts` `renderMask`).
pub fn render_text_mask(params: &MaskParams, width: u32, height: u32) -> Pixmap {
    let mut pixmap = new_pixmap(width, height);
    let Some(style) = TextStyle::from_mask(params) else {
        return pixmap;
    };
    let layout = layout_text(&style, height as f32);
    draw_layout(
        &mut pixmap,
        &layout,
        mask_transform(params, width, height),
        [255; 4],
        None,
    );
    pixmap
}

/// The text mask's glyph outlines in element space, for stroking
/// (`renderStroke`). `None` when the mask has no visible glyphs.
pub fn text_mask_path(params: &MaskParams, width: u32, height: u32) -> Option<Path> {
    let style = TextStyle::from_mask(params)?;
    let layout = layout_text(&style, height as f32);
    let base = mask_transform(params, width, height);
    let mut builder = PathBuilder::new();
    for (index, line) in layout.lines.iter().enumerate() {
        let Some(fill) = &line.fill else { continue };
        let line_y = layout.line_y(index);
        let x = line_x_start(layout.align, line.width);
        let placed = fill.clone().transform(base.pre_translate(x, line_y))?;
        builder.push_path(&placed);
    }
    builder.finish()
}

/// Families available for the font picker (system fonts, deduplicated,
/// sorted case-insensitively).
pub fn font_families() -> Vec<String> {
    let mut families: Vec<String> = FONTS
        .db
        .faces()
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        .collect();
    families.sort_by_key(|name| name.to_lowercase());
    families.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    families
}

// ---------------------------------------------------------------------------
// Style and layout
// ---------------------------------------------------------------------------

struct TextStyle<'a> {
    content: &'a str,
    font_size: f32,
    font_family: &'a str,
    bold: bool,
    italic: bool,
    align: TextAlign,
    decoration: TextDecoration,
    letter_spacing: f32,
    line_height: f32,
}

impl<'a> TextStyle<'a> {
    fn from_text(text: &'a TextData) -> Self {
        Self {
            content: &text.content,
            font_size: text.font_size as f32,
            font_family: &text.font_family,
            bold: text.font_weight == FontWeight::Bold,
            italic: text.font_style == FontStyle::Italic,
            align: text.text_align,
            decoration: text.text_decoration,
            letter_spacing: text
                .letter_spacing
                .map_or(DEFAULT_LETTER_SPACING, |v| v as f32),
            line_height: text.line_height.map_or(DEFAULT_LINE_HEIGHT, |v| v as f32),
        }
    }

    /// `None` when the mask is inactive (blank content).
    fn from_mask(params: &'a MaskParams) -> Option<Self> {
        let content = params.content.as_deref().filter(|c| !c.trim().is_empty())?;
        Some(Self {
            content,
            font_size: params.font_size.map_or(DEFAULT_FONT_SIZE, |v| v as f32),
            font_family: params.font_family.as_deref().unwrap_or(DEFAULT_FONT_FAMILY),
            bold: params.font_weight == Some(FontWeight::Bold),
            italic: params.font_style == Some(FontStyle::Italic),
            // Text masks always use the default alignment.
            align: TextAlign::Center,
            // TODO: `MaskParams` has no `textDecoration` yet.
            decoration: TextDecoration::None,
            letter_spacing: params
                .letter_spacing
                .map_or(DEFAULT_LETTER_SPACING, |v| v as f32),
            line_height: params.line_height.map_or(DEFAULT_LINE_HEIGHT, |v| v as f32),
        })
    }
}

/// One line's glyphs in line-local space: x from the line's left edge, y
/// relative to the line's "middle" baseline.
struct LineLayout {
    fill: Option<Path>,
    /// Outlines of glyphs that need synthetic bold, and the stroke width.
    embolden: Option<(Path, f32)>,
    /// Advance width including letter spacing (`TextMetrics.width`).
    width: f32,
    /// `actualBoundingBoxAscent` / `Descent` relative to the middle baseline.
    ascent: f32,
    descent: f32,
}

struct TextLayout {
    scaled_font_size: f32,
    line_height_px: f32,
    font_size_ratio: f32,
    align: TextAlign,
    decoration: TextDecoration,
    lines: Vec<LineLayout>,
    max_width: f32,
    height: f32,
    visual_center_offset: f32,
}

impl TextLayout {
    fn line_y(&self, index: usize) -> f32 {
        index as f32 * self.line_height_px - self.visual_center_offset
    }
}

#[derive(Clone, Copy)]
struct LocalRect {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

fn layout_text(style: &TextStyle, canvas_height: f32) -> TextLayout {
    let scaled_font_size = style.font_size * (canvas_height / FONT_SIZE_SCALE_REFERENCE);
    let line_height_px = scaled_font_size * style.line_height;
    let font = FONTS.resolve(style.font_family, style.bold, style.italic);
    let lines: Vec<LineLayout> = style
        .content
        .split('\n')
        .map(|line| layout_line(line, &font, scaled_font_size, style.letter_spacing))
        .collect();
    let max_width = lines.iter().fold(0.0f32, |acc, line| acc.max(line.width));
    let count = lines.len() as f32;
    TextLayout {
        scaled_font_size,
        line_height_px,
        font_size_ratio: style.font_size / DEFAULT_FONT_SIZE,
        align: style.align,
        decoration: style.decoration,
        lines,
        max_width,
        height: count * line_height_px,
        visual_center_offset: (count - 1.0) * line_height_px / 2.0,
    }
}

fn line_x_start(align: TextAlign, width: f32) -> f32 {
    match align {
        TextAlign::Left => 0.0,
        TextAlign::Center => -width / 2.0,
        TextAlign::Right => -width,
    }
}

fn text_rect(layout: &TextLayout) -> LocalRect {
    LocalRect {
        left: line_x_start(layout.align, layout.max_width),
        top: -layout.height / 2.0,
        width: layout.max_width,
        height: layout.height,
    }
}

/// The background colour when the box should be drawn
/// (`isTextBackgroundVisible`).
fn visible_background(background: &TextBackground, color: &str) -> Option<[u8; 4]> {
    let color = color.trim();
    if !background.enabled || color.is_empty() || color.eq_ignore_ascii_case("transparent") {
        return None;
    }
    Some(parse_rgba8(color, [0, 0, 0, 255]))
}

/// `getTextBackgroundRect`: padding scales with the font size, offsets don't.
fn background_rect(layout: &TextLayout, background: &TextBackground) -> LocalRect {
    let text = text_rect(layout);
    let padding_x = background.padding_x as f32 * layout.font_size_ratio;
    let padding_y = background.padding_y as f32 * layout.font_size_ratio;
    LocalRect {
        left: text.left - padding_x + background.offset_x as f32,
        top: text.top - padding_y + background.offset_y as f32,
        width: text.width + padding_x * 2.0,
        height: text.height + padding_y * 2.0,
    }
}

/// `getTextVisualRect`: the text rect united with the background box.
fn visual_rect(layout: &TextLayout, background: &TextBackground, color: &str) -> LocalRect {
    let text = text_rect(layout);
    if visible_background(background, color).is_none() {
        return text;
    }
    let bg = background_rect(layout, background);
    let left = text.left.min(bg.left);
    let top = text.top.min(bg.top);
    let right = (text.left + text.width).max(bg.left + bg.width);
    let bottom = (text.top + text.height).max(bg.top + bg.height);
    LocalRect {
        left,
        top,
        width: right - left,
        height: bottom - top,
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn new_pixmap(width: u32, height: u32) -> Pixmap {
    Pixmap::new(width.max(1), height.max(1)).expect("non-zero size")
}

fn mask_transform(params: &MaskParams, width: u32, height: u32) -> Transform {
    let (w, h) = (width as f32, height as f32);
    let scale = params.scale.unwrap_or(1.0) as f32;
    Transform::from_translate(
        w / 2.0 + params.center_x as f32 * w,
        h / 2.0 + params.center_y as f32 * h,
    )
    .pre_scale(scale, scale)
    .pre_concat(Transform::from_rotate(params.rotation as f32))
}

fn paint_for(rgba: [u8; 4]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]));
    paint.anti_alias = true;
    paint
}

/// `drawMeasuredTextLayout`.
fn draw_layout(
    pixmap: &mut Pixmap,
    layout: &TextLayout,
    base: Transform,
    color: [u8; 4],
    background: Option<(&TextBackground, [u8; 4])>,
) {
    if let Some((background, bg_color)) = background {
        let rect = background_rect(layout, background);
        let p = background
            .corner_radius
            .clamp(CORNER_RADIUS_MIN, CORNER_RADIUS_MAX) as f32
            / 100.0;
        let radius = rect.width.min(rect.height) / 2.0 * p;
        if let Some(path) = rounded_rect(rect, radius) {
            pixmap.fill_path(&path, &paint_for(bg_color), FillRule::Winding, base, None);
        }
    }

    let paint = paint_for(color);
    let thickness = (layout.scaled_font_size * TEXT_DECORATION_THICKNESS_RATIO).max(1.0);
    for (index, line) in layout.lines.iter().enumerate() {
        let line_y = layout.line_y(index);
        let x = line_x_start(layout.align, line.width);
        let transform = base.pre_translate(x, line_y);
        if let Some(fill) = &line.fill {
            pixmap.fill_path(fill, &paint, FillRule::Winding, transform, None);
        }
        if let Some((outline, width)) = &line.embolden {
            let stroke = Stroke {
                width: *width,
                ..Stroke::default()
            };
            pixmap.stroke_path(outline, &paint, &stroke, transform, None);
        }

        // `drawTextDecoration`
        let decoration_y = match layout.decoration {
            TextDecoration::None => continue,
            TextDecoration::Underline => line_y + line.descent + thickness,
            TextDecoration::LineThrough => {
                line_y - (line.ascent - line.descent) * STRIKETHROUGH_VERTICAL_RATIO
            }
        };
        if let Some(rect) = Rect::from_xywh(x, decoration_y, line.width, thickness) {
            pixmap.fill_rect(rect, &paint, base, None);
        }
    }
}

/// `ctx.roundRect` with one radius (already at most half the short side).
fn rounded_rect(rect: LocalRect, radius: f32) -> Option<Path> {
    let LocalRect {
        left,
        top,
        width,
        height,
    } = rect;
    if radius <= 0.0 {
        return Rect::from_xywh(left, top, width, height).map(PathBuilder::from_rect);
    }
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let r = radius.min(width / 2.0).min(height / 2.0);
    let (right, bottom) = (left + width, top + height);
    // Cubic approximation of a quarter circle.
    let k = r * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(left + r, top);
    pb.line_to(right - r, top);
    pb.cubic_to(right - r + k, top, right, top + r - k, right, top + r);
    pb.line_to(right, bottom - r);
    pb.cubic_to(
        right,
        bottom - r + k,
        right - r + k,
        bottom,
        right - r,
        bottom,
    );
    pb.line_to(left + r, bottom);
    pb.cubic_to(left + r - k, bottom, left, bottom - r + k, left, bottom - r);
    pb.line_to(left, top + r);
    pb.cubic_to(left, top + r - k, left + r - k, top, left + r, top);
    pb.close();
    pb.finish()
}

// ---------------------------------------------------------------------------
// Fonts
// ---------------------------------------------------------------------------

static FONTS: LazyLock<FontSystem> = LazyLock::new(FontSystem::load);

/// Metric-compatible / close substitutes, like fontconfig's aliases.
const SANS_SUBSTITUTES: &[&str] = &[
    "Liberation Sans",
    "Arimo",
    "Arial",
    "Helvetica",
    "Nimbus Sans",
    "DejaVu Sans",
    "Noto Sans",
    "Segoe UI",
    "Roboto",
    "Ubuntu",
    "Cantarell",
    "Lato",
];
const SERIF_SUBSTITUTES: &[&str] = &[
    "Liberation Serif",
    "Tinos",
    "Times New Roman",
    "Times",
    "Nimbus Roman",
    "DejaVu Serif",
    "Noto Serif",
    "Georgia",
];
const MONO_SUBSTITUTES: &[&str] = &[
    "Liberation Mono",
    "Cousine",
    "Courier New",
    "Courier",
    "Nimbus Mono PS",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Menlo",
    "Consolas",
];

fn substitutes(family: &str) -> &'static [&'static str] {
    match family.trim().to_lowercase().as_str() {
        "serif" | "times new roman" | "times" | "georgia" => SERIF_SUBSTITUTES,
        "monospace" | "courier new" | "courier" => MONO_SUBSTITUTES,
        _ => SANS_SUBSTITUTES,
    }
}

struct FontSystem {
    db: Database,
    /// Lower-cased family name to the name fontdb knows it by.
    families: HashMap<String, String>,
    data: Mutex<HashMap<ID, Arc<Vec<u8>>>>,
    resolved: Mutex<HashMap<(String, bool, bool), Option<ID>>>,
    fallback: Mutex<HashMap<(char, bool, bool), Option<ID>>>,
}

/// The faces a text style draws with.
struct ResolvedFont {
    primary: Option<ID>,
    bold: bool,
    italic: bool,
}

impl FontSystem {
    fn load() -> Self {
        let mut db = Database::new();
        db.load_system_fonts();
        let mut families = HashMap::new();
        for face in db.faces() {
            for (name, _) in &face.families {
                families
                    .entry(name.to_lowercase())
                    .or_insert_with(|| name.clone());
            }
        }
        Self {
            db,
            families,
            data: Mutex::new(HashMap::new()),
            resolved: Mutex::new(HashMap::new()),
            fallback: Mutex::new(HashMap::new()),
        }
    }

    fn face_data(&self, id: ID) -> Option<(Arc<Vec<u8>>, u32)> {
        let index = self.db.face(id)?.index;
        let mut cache = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(data) = cache.get(&id) {
            return Some((data.clone(), index));
        }
        let data = Arc::new(self.db.with_face_data(id, |data, _| data.to_vec())?);
        cache.insert(id, data.clone());
        Some((data, index))
    }

    fn query(&self, name: &str, bold: bool, italic: bool) -> Option<ID> {
        let exact = self.families.get(&name.trim().to_lowercase())?;
        self.db.query(&Query {
            families: &[Family::Name(exact)],
            weight: if bold {
                fontdb::Weight::BOLD
            } else {
                fontdb::Weight::NORMAL
            },
            style: if italic {
                fontdb::Style::Italic
            } else {
                fontdb::Style::Normal
            },
            ..Query::default()
        })
    }

    /// `"<family>", sans-serif`: the family itself, then close substitutes,
    /// then any sans, then whatever face exists.
    fn resolve(&self, family: &str, bold: bool, italic: bool) -> ResolvedFont {
        let key = (family.to_lowercase(), bold, italic);
        let cached = self
            .resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .copied();
        let primary = cached.unwrap_or_else(|| {
            let found = self
                .query(family, bold, italic)
                .or_else(|| {
                    substitutes(family)
                        .iter()
                        .find_map(|n| self.query(n, bold, italic))
                })
                .or_else(|| {
                    SANS_SUBSTITUTES
                        .iter()
                        .find_map(|n| self.query(n, bold, italic))
                })
                .or_else(|| self.db.faces().next().map(|face| face.id));
            self.resolved
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, found);
            found
        });
        ResolvedFont {
            primary,
            bold,
            italic,
        }
    }

    fn has_glyph(&self, id: ID, ch: char) -> bool {
        self.face_data(id)
            .and_then(|(data, index)| {
                ttf_parser::Face::parse(&data, index)
                    .ok()
                    .map(|f| f.glyph_index(ch).is_some())
            })
            .unwrap_or(false)
    }

    /// A face that has `ch`, preferring the sans substitutes.
    fn fallback_for(&self, ch: char, bold: bool, italic: bool) -> Option<ID> {
        let key = (ch, bold, italic);
        if let Some(found) = self
            .fallback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            return *found;
        }
        let found = SANS_SUBSTITUTES
            .iter()
            .filter_map(|name| self.query(name, bold, italic))
            .chain(self.db.faces().map(|face| face.id))
            .find(|id| self.has_glyph(*id, ch));
        self.fallback
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, found);
        found
    }
}

/// Skia's fake-bold outline width as a fraction of the text size.
fn fake_bold_width(size: f32) -> f32 {
    let t = ((size - 9.0) / (36.0 - 9.0)).clamp(0.0, 1.0);
    size * (1.0 / 24.0 + t * (1.0 / 32.0 - 1.0 / 24.0))
}

/// Maps font-unit outlines into a `PathBuilder` at a pen position.
struct OutlineSink<'a> {
    builder: &'a mut PathBuilder,
    x: f32,
    y: f32,
    scale: f32,
    skew: f32,
}

impl OutlineSink<'_> {
    fn map(&self, fx: f32, fy: f32) -> (f32, f32) {
        (
            self.x + self.scale * (fx + self.skew * fy),
            self.y - self.scale * fy,
        )
    }
}

impl ttf_parser::OutlineBuilder for OutlineSink<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.map(x, y);
        self.builder.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.map(x, y);
        self.builder.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (x1, y1) = self.map(x1, y1);
        let (x, y) = self.map(x, y);
        self.builder.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (x1, y1) = self.map(x1, y1);
        let (x2, y2) = self.map(x2, y2);
        let (x, y) = self.map(x, y);
        self.builder.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.builder.close();
    }
}

/// Splits a line into runs of characters drawn with the same face.
fn segment_runs(line: &str, font: &ResolvedFont) -> Vec<(Option<ID>, std::ops::Range<usize>)> {
    let mut runs: Vec<(Option<ID>, std::ops::Range<usize>)> = Vec::new();
    for (start, ch) in line.char_indices() {
        let end = start + ch.len_utf8();
        let previous = runs.last().and_then(|(id, _)| *id);
        let face = match font.primary {
            Some(primary) if FONTS.has_glyph(primary, ch) => Some(primary),
            // Keep combining marks etc. with the run they belong to.
            _ if previous.is_some_and(|id| FONTS.has_glyph(id, ch)) => previous,
            _ if ch.is_control() || ch.is_whitespace() => font.primary.or(previous),
            _ => FONTS
                .fallback_for(ch, font.bold, font.italic)
                .or(font.primary),
        };
        match runs.last_mut() {
            Some((id, range)) if *id == face => range.end = end,
            _ => runs.push((face, start..end)),
        }
    }
    runs
}

fn layout_line(line: &str, font: &ResolvedFont, size: f32, letter_spacing: f32) -> LineLayout {
    // The "middle" baseline sits (ascent - descent) / 2 above the alphabetic
    // one, from the primary font's metrics.
    let baseline = font
        .primary
        .and_then(|id| FONTS.face_data(id))
        .and_then(|(data, index)| {
            let face = ttf_parser::Face::parse(&data, index).ok()?;
            let upem = face.units_per_em() as f32;
            let ascent = face.ascender() as f32 / upem * size;
            let descent = -(face.descender() as f32) / upem * size;
            Some((ascent - descent) / 2.0)
        })
        .unwrap_or(size * 0.3);

    // Chrome turns ligatures off when letter-spacing is set.
    let features: Vec<rustybuzz::Feature> = if letter_spacing != 0.0 {
        [b"liga", b"clig", b"dlig", b"calt"]
            .iter()
            .map(|tag| rustybuzz::Feature::new(ttf_parser::Tag::from_bytes(tag), 0, ..))
            .collect()
    } else {
        Vec::new()
    };

    let mut fill = PathBuilder::new();
    let mut embolden = PathBuilder::new();
    let mut pen = 0.0f32;
    for (face_id, range) in segment_runs(line, font) {
        let text = &line[range];
        let Some((data, index)) = face_id.and_then(|id| FONTS.face_data(id)) else {
            continue;
        };
        let Some(face) = rustybuzz::Face::from_slice(&data, index) else {
            continue;
        };
        let info = face_id.and_then(|id| FONTS.db.face(id));
        let synth_bold = font.bold && info.is_some_and(|i| i.weight.0 < 600);
        let synth_italic = font.italic && info.is_some_and(|i| i.style == fontdb::Style::Normal);
        let scale = size / face.units_per_em() as f32;

        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let shaped = rustybuzz::shape(&face, &features, buffer);
        let infos = shaped.glyph_infos();
        let positions = shaped.glyph_positions();
        for (i, (glyph, pos)) in infos.iter().zip(positions).enumerate() {
            let mut sink = OutlineSink {
                builder: if synth_bold { &mut embolden } else { &mut fill },
                x: pen + pos.x_offset as f32 * scale,
                y: baseline - pos.y_offset as f32 * scale,
                scale,
                skew: if synth_italic { FAKE_ITALIC_SKEW } else { 0.0 },
            };
            face.outline_glyph(ttf_parser::GlyphId(glyph.glyph_id as u16), &mut sink);
            pen += pos.x_advance as f32 * scale;
            // Spacing goes after every character (cluster).
            let cluster_ends = infos
                .get(i + 1)
                .is_none_or(|next| next.cluster != glyph.cluster);
            if cluster_ends {
                pen += letter_spacing;
            }
        }
    }

    let fill = fill.finish();
    let embolden = embolden.finish();
    // Synthetic bold: fill the outlines and stroke them.
    let stroke_width = fake_bold_width(size);
    let mut fill_all = fill;
    if let Some(bold) = &embolden {
        let mut merged = PathBuilder::new();
        if let Some(existing) = &fill_all {
            merged.push_path(existing);
        }
        merged.push_path(bold);
        fill_all = merged.finish();
    }

    let mut bounds: Option<(f32, f32)> = fill_all
        .as_ref()
        .map(|path| (path.bounds().top(), path.bounds().bottom()));
    if let Some(bold) = &embolden {
        let b = bold.bounds();
        let (top, bottom) = (
            b.top() - stroke_width / 2.0,
            b.bottom() + stroke_width / 2.0,
        );
        bounds = Some(bounds.map_or((top, bottom), |(t, bt)| (t.min(top), bt.max(bottom))));
    }
    let (ascent, descent) = bounds.map_or((0.0, 0.0), |(top, bottom)| (-top, bottom));

    LineLayout {
        fill: fill_all,
        embolden: embolden.map(|path| (path, stroke_width)),
        width: pen,
        ascent,
        descent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor::Vec2;

    const W: u32 = 640;
    const H: u32 = 360;

    fn sample(content: &str) -> TextData {
        TextData {
            content: content.into(),
            font_size: 15.0,
            ..TextData::default()
        }
    }

    fn render(text: &TextData) -> Pixmap {
        render_text_layer(text, &ResolvedText::from_text(text), W, H)
    }

    /// Bounding box of pixels with alpha above a threshold.
    fn ink_bounds(pixmap: &Pixmap) -> Option<(u32, u32, u32, u32)> {
        let mut out: Option<(u32, u32, u32, u32)> = None;
        for y in 0..pixmap.height() {
            for x in 0..pixmap.width() {
                if pixmap.pixel(x, y).unwrap().alpha() > 128 {
                    out = Some(match out {
                        None => (x, y, x, y),
                        Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x), d.max(y)),
                    });
                }
            }
        }
        out
    }

    fn save(pixmap: &Pixmap, name: &str) {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/raster-samples");
        std::fs::create_dir_all(&dir).unwrap();
        // Over a dark backdrop so white text is visible.
        let mut out = Pixmap::new(pixmap.width(), pixmap.height()).unwrap();
        out.fill(Color::from_rgba8(40, 40, 48, 255));
        out.draw_pixmap(
            0,
            0,
            pixmap.as_ref(),
            &Default::default(),
            Transform::identity(),
            None,
        );
        out.save_png(dir.join(format!("text-{name}.png"))).unwrap();
    }

    #[test]
    fn alignment_places_glyphs_around_the_anchor() {
        let cx = W / 2;
        for (align, name) in [
            (TextAlign::Left, "left"),
            (TextAlign::Center, "center"),
            (TextAlign::Right, "right"),
        ] {
            let text = TextData {
                text_align: align,
                ..sample("Hello")
            };
            let pixmap = render(&text);
            let (x0, y0, x1, y1) = ink_bounds(&pixmap).expect("glyphs drawn");
            match align {
                TextAlign::Left => assert!(x0 >= cx - 2 && x1 > cx + 20, "{x0}..{x1}"),
                TextAlign::Right => assert!(x1 <= cx + 2 && x0 < cx - 20, "{x0}..{x1}"),
                TextAlign::Center => {
                    let mid = (x0 + x1) as i32 / 2;
                    assert!((mid - cx as i32).abs() <= 4, "{x0}..{x1}");
                }
            }
            // Vertically centred on the canvas middle.
            assert!(y0 < H / 2 && y1 > H / 2 - 10, "{y0}..{y1}");
            save(&pixmap, name);
        }
    }

    #[test]
    fn colour_matches() {
        let text = TextData {
            color: "#ff0000".into(),
            ..sample("IIII")
        };
        let pixmap = render(&text);
        let solid = pixmap
            .pixels()
            .iter()
            .find(|p| p.alpha() == 255)
            .expect("fully covered pixel");
        assert_eq!((solid.red(), solid.green(), solid.blue()), (255, 0, 0));
    }

    #[test]
    fn background_box_is_drawn_with_padding() {
        let mut text = sample("Box");
        text.background = TextBackground {
            enabled: true,
            color: "#0000ff".into(),
            corner_radius: 30.0,
            ..TextBackground::default()
        };
        let pixmap = render(&text);
        save(&pixmap, "background");
        let bounds = measure_text(&text, &text.visual.transform, H);
        let without = measure_text(&sample("Box"), &text.visual.transform, H);
        assert!((bounds.width - (without.width + 60.0)).abs() < 0.01);
        assert!((bounds.height - (without.height + 84.0)).abs() < 0.01);
        // Inside the padding, left of the glyphs, the box is blue.
        let px = pixmap
            .pixel((W as f32 / 2.0 + bounds.left + 10.0) as u32, H / 2)
            .unwrap();
        assert_eq!(
            (px.red(), px.green(), px.blue(), px.alpha()),
            (0, 0, 255, 255)
        );
        // Outside the box: transparent.
        let outside = pixmap
            .pixel((W as f32 / 2.0 + bounds.left - 3.0) as u32, H / 2)
            .unwrap();
        assert_eq!(outside.alpha(), 0);
    }

    #[test]
    fn transform_moves_and_scales_bounds() {
        let text = sample("Move");
        let base = measure_text(&text, &ElementTransform::default(), H);
        let moved = ElementTransform {
            position: Vec2 { x: 100.0, y: -50.0 },
            scale_x: 2.0,
            scale_y: 2.0,
            rotate: 0.0,
        };
        let bounds = measure_text(&text, &moved, H);
        assert!((bounds.width - base.width * 2.0).abs() < 0.01);
        assert!((bounds.left - (100.0 + base.left * 2.0)).abs() < 0.01);
        assert!((bounds.top - (-50.0 + base.top * 2.0)).abs() < 0.01);

        // Rendering follows the transform.
        let resolved = ResolvedText {
            transform: moved,
            ..ResolvedText::from_text(&text)
        };
        let pixmap = render_text_layer(&text, &resolved, W, H);
        let (x0, _, x1, _) = ink_bounds(&pixmap).unwrap();
        assert!(((x0 + x1) as f32 / 2.0 - (W as f32 / 2.0 + 100.0)).abs() < 6.0);

        // Rotating by 90 degrees makes the ink tall instead of wide.
        let rotated = ResolvedText {
            transform: ElementTransform {
                rotate: 90.0,
                ..ElementTransform::default()
            },
            ..ResolvedText::from_text(&text)
        };
        let pixmap = render_text_layer(&text, &rotated, W, H);
        save(&pixmap, "rotated");
        let (x0, y0, x1, y1) = ink_bounds(&pixmap).unwrap();
        assert!(y1 - y0 > 2 * (x1 - x0));
    }

    #[test]
    fn line_height_grows_multi_line_blocks() {
        let one = measure_text(&sample("A"), &ElementTransform::default(), H);
        let two = measure_text(&sample("A\nB"), &ElementTransform::default(), H);
        let tall = TextData {
            line_height: Some(2.0),
            ..sample("A\nB")
        };
        let tall = measure_text(&tall, &ElementTransform::default(), H);
        let size = 15.0 * H as f32 / 90.0;
        assert!((one.height - size * 1.2).abs() < 0.01);
        assert!((two.height - size * 2.4).abs() < 0.01);
        assert!((tall.height - size * 4.0).abs() < 0.01);
        let text = TextData {
            text_decoration: TextDecoration::Underline,
            ..sample("First line\nsecond")
        };
        save(&render(&text), "multiline-underline");
    }

    #[test]
    fn letter_spacing_widens() {
        let plain = measure_text(&sample("Spacing"), &ElementTransform::default(), H);
        let spaced = TextData {
            letter_spacing: Some(10.0),
            ..sample("Spacing")
        };
        let spaced = measure_text(&spaced, &ElementTransform::default(), H);
        assert!(
            (spaced.width - plain.width - 70.0).abs() < 0.5,
            "{plain:?} {spaced:?}"
        );
    }

    #[test]
    fn missing_font_falls_back() {
        let text = TextData {
            font_family: "Definitely Not A Font".into(),
            ..sample("Fallback")
        };
        assert!(ink_bounds(&render(&text)).is_some());
        assert!(measure_text(&text, &ElementTransform::default(), H).width > 10.0);
    }

    #[test]
    fn bold_and_italic_render() {
        let text = TextData {
            font_weight: FontWeight::Bold,
            font_style: FontStyle::Italic,
            text_decoration: TextDecoration::LineThrough,
            ..sample("Bold italic")
        };
        let pixmap = render(&text);
        save(&pixmap, "bold-italic");
        let regular = ink_bounds(&render(&sample("Bold italic"))).unwrap();
        let bold = ink_bounds(&pixmap).unwrap();
        assert!(bold.2 - bold.0 >= regular.2 - regular.0);
    }

    #[test]
    fn text_mask_is_white_where_glyphs_are() {
        let params = MaskParams {
            feather: 0.0,
            inverted: false,
            stroke_color: "#ffffff".into(),
            stroke_width: 0.0,
            stroke_align: Default::default(),
            center_x: 0.0,
            center_y: 0.0,
            rotation: 0.0,
            width: None,
            height: None,
            scale: Some(1.0),
            content: Some("Mask".into()),
            font_size: Some(30.0),
            font_family: Some("Arial".into()),
            font_weight: Some(FontWeight::Bold),
            font_style: None,
            letter_spacing: None,
            line_height: None,
            path: None,
            closed: None,
        };
        let pixmap = render_text_mask(&params, W, H);
        save(&pixmap, "mask");
        let (x0, _, x1, _) = ink_bounds(&pixmap).expect("glyphs");
        assert!(((x0 + x1) as i32 / 2 - (W / 2) as i32).abs() <= 6);
        let solid = pixmap.pixels().iter().find(|p| p.alpha() == 255).unwrap();
        assert_eq!((solid.red(), solid.green(), solid.blue()), (255, 255, 255));
        assert!(text_mask_path(&params, W, H).is_some());

        let blank = MaskParams {
            content: Some("  ".into()),
            ..params
        };
        assert!(ink_bounds(&render_text_mask(&blank, W, H)).is_none());
    }

    #[test]
    fn families_are_listed() {
        let families = font_families();
        assert!(!families.is_empty());
        let mut sorted = families.clone();
        sorted.sort_by_key(|n| n.to_lowercase());
        assert_eq!(families, sorted);
    }
}
