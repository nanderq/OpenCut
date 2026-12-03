//! Mask shapes (`apps/web/src/masks/`): default params, inspector params and
//! the element-space rasterising the web's `buildMaskArtifacts` does before
//! the mask is placed on the canvas and feathered on the GPU.
//!
//! Coordinates follow the web: every mask lives in element space (the
//! element's on-canvas width x height). `centerX`/`centerY` are offsets from
//! the element centre as a fraction of its width/height, `width`/`height`
//! of box-like masks are fractions of the element size, `rotation` is in
//! degrees (clockwise, y down). The box-like shapes ignore `scale` when
//! rendering, like the web. `inverted` is applied by the caller (the GPU mask
//! pass), not here.

use editor::params::{ParamDef, ParamKind};
use editor::{CustomMaskPathPoint, FontStyle, FontWeight, Mask, MaskParams, MaskType, StrokeAlign};
use tiny_skia::{
    BlendMode, Color, FillRule, GradientStop, LinearGradient, Mask as ClipMask, Paint, Path,
    PathBuilder, Pixmap, Point, SpreadMode, Stroke, Transform,
};

use crate::graphics::{canvas_stroke, ellipse_path, polygon_path, solid_paint};

/// `masks/feather.ts`
pub const MAX_FEATHER: f64 = 1000.0;
/// `masks/dimensions.ts`
pub const DEFAULT_SHAPE_MASK_SHORT_SIDE_RATIO: f64 = 0.6;
pub const MIN_MASK_DIMENSION: f64 = 0.01;

const STAR_INNER_RADIUS_RATIO: f64 = 0.45;
const STAR_VERTEX_COUNT: usize = 10;
const DEFAULT_TEXT_MASK_FONT_SIZE: f64 = 15.0;
const MIN_FONT_SIZE: f64 = 5.0;
const MAX_FONT_SIZE: f64 = 300.0;

// ---------------------------------------------------------------------------
// Defaults and inspector params
// ---------------------------------------------------------------------------

fn base_mask_params() -> MaskParams {
    MaskParams {
        feather: 0.0,
        inverted: false,
        stroke_color: "#ffffff".into(),
        stroke_width: 0.0,
        stroke_align: StrokeAlign::Center,
        center_x: 0.0,
        center_y: 0.0,
        rotation: 0.0,
        width: None,
        height: None,
        scale: None,
        content: None,
        font_size: None,
        font_family: None,
        font_weight: None,
        font_style: None,
        letter_spacing: None,
        line_height: None,
        path: None,
        closed: None,
    }
}

/// `getDefaultSquareMaskParams`: a square whose side is 60% of the element's
/// short side, expressed as fractions of the element's width and height.
fn default_square_params(element_width: f64, element_height: f64) -> MaskParams {
    let abs_width = element_width.abs();
    let abs_height = element_height.abs();
    let short_side = abs_width.min(abs_height);
    let square_side = if short_side > 0.0 {
        short_side * DEFAULT_SHAPE_MASK_SHORT_SIDE_RATIO
    } else {
        0.0
    };
    let width = if abs_width > 0.0 {
        square_side / abs_width
    } else {
        DEFAULT_SHAPE_MASK_SHORT_SIDE_RATIO
    };
    let height = if abs_height > 0.0 {
        square_side / abs_height
    } else {
        DEFAULT_SHAPE_MASK_SHORT_SIDE_RATIO
    };
    MaskParams {
        width: Some(width),
        height: Some(height),
        scale: Some(1.0),
        ..base_mask_params()
    }
}

/// Default params for a new mask of this type on an element whose on-canvas
/// size is `element_width` x `element_height` (`buildDefault`).
pub fn default_mask(mask_type: MaskType, element_width: f64, element_height: f64) -> Mask {
    let params = match mask_type {
        MaskType::Split => base_mask_params(),
        MaskType::CinematicBars => {
            let abs_width = element_width.abs();
            let abs_height = element_height.abs();
            let diagonal = if abs_width > 0.0 && abs_height > 0.0 {
                abs_width.hypot(abs_height)
            } else {
                0.0
            };
            let full_span_width = if abs_width > 0.0 {
                diagonal / abs_width
            } else {
                std::f64::consts::SQRT_2
            };
            MaskParams {
                width: Some(full_span_width.max(1.0)),
                height: Some(0.6),
                scale: Some(1.0),
                ..base_mask_params()
            }
        }
        MaskType::Rectangle
        | MaskType::Ellipse
        | MaskType::Heart
        | MaskType::Diamond
        | MaskType::Star => default_square_params(element_width, element_height),
        MaskType::Text => MaskParams {
            content: Some("Mask".into()),
            font_size: Some(DEFAULT_TEXT_MASK_FONT_SIZE),
            font_family: Some("Arial".into()),
            font_weight: Some(FontWeight::Normal),
            font_style: Some(FontStyle::Normal),
            letter_spacing: Some(0.0),
            line_height: Some(1.2),
            scale: Some(1.0),
            ..base_mask_params()
        },
        MaskType::Custom => MaskParams {
            path: Some(Vec::new()),
            closed: Some(false),
            scale: Some(1.0),
            ..base_mask_params()
        },
    };
    Mask {
        id: editor::new_id(),
        mask_type,
        params,
    }
}

/// A number shown as a percentage. Like the web, `min`/`max`/`step` are in
/// display space (stored * 100).
fn percent(key: &str, label: &str, default: f64, min: f64, max: Option<f64>) -> ParamDef {
    ParamDef {
        key: key.into(),
        label: label.into(),
        group: None,
        kind: ParamKind::Number {
            default,
            min,
            max,
            step: 1.0,
            display_multiplier: Some(100.0),
        },
    }
}

fn rotation_param() -> ParamDef {
    ParamDef::number("rotation", "Rotation", 0.0, 0.0, Some(360.0), 1.0)
}

fn scale_param() -> ParamDef {
    percent("scale", "Scale", 1.0, 1.0, Some(500.0))
}

/// Inspector fields of a mask type: the definition's params followed by the
/// base feather/stroke params the registry appends.
pub fn param_defs(mask_type: MaskType) -> Vec<ParamDef> {
    let center = || {
        vec![
            percent("centerX", "X", 0.0, -100.0, Some(100.0)),
            percent("centerY", "Y", 0.0, -100.0, Some(100.0)),
        ]
    };
    let mut defs = match mask_type {
        MaskType::Split => {
            let mut defs = center();
            defs.push(rotation_param());
            defs
        }
        MaskType::CinematicBars
        | MaskType::Rectangle
        | MaskType::Ellipse
        | MaskType::Heart
        | MaskType::Diamond
        | MaskType::Star => {
            let mut defs = center();
            defs.extend([
                percent("width", "Width", 0.6, 1.0, None),
                percent("height", "Height", 0.6, 1.0, None),
                rotation_param(),
                scale_param(),
                ParamDef::select(
                    "strokeAlign",
                    "Stroke Align",
                    "center",
                    &[
                        ("inside", "Inside"),
                        ("center", "Center"),
                        ("outside", "Outside"),
                    ],
                ),
            ]);
            defs
        }
        MaskType::Text => {
            let mut defs = center();
            defs.extend([
                ParamDef::number(
                    "fontSize",
                    "Size",
                    DEFAULT_TEXT_MASK_FONT_SIZE,
                    MIN_FONT_SIZE,
                    Some(MAX_FONT_SIZE),
                    1.0,
                ),
                rotation_param(),
                scale_param(),
            ]);
            defs
        }
        MaskType::Custom => {
            let mut defs = center();
            defs.extend([rotation_param(), scale_param()]);
            defs
        }
    };
    defs.extend([
        ParamDef::number("feather", "Feather", 0.0, 0.0, Some(MAX_FEATHER), 1.0),
        ParamDef::number("strokeWidth", "Stroke width", 0.0, 0.0, Some(100.0), 1.0),
        ParamDef::color("strokeColor", "Stroke color", "#ffffff"),
    ]);
    defs
}

/// `definition.isActive`: an inactive mask is not applied at all (the element
/// renders fully visible, without a stroke).
pub fn is_active(mask: &Mask) -> bool {
    match mask.mask_type {
        MaskType::Custom => mask.params.closed.unwrap_or(false),
        MaskType::Text => mask
            .params
            .content
            .as_deref()
            .is_some_and(|content| !content.trim().is_empty()),
        _ => true,
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

/// The element-space mask (white = keep) at `width` x `height`, like the
/// inner part of the web's `drawMask`. Returns the feather the GPU still has
/// to apply: 0 when the definition already feathered the mask itself (split
/// with a feather draws an analytic gradient), `params.feather` otherwise.
///
/// Callers should check [`is_active`] first; an inactive mask renders fully
/// white here.
pub fn render_mask(mask: &Mask, width: u32, height: u32) -> (Pixmap, f32) {
    let (width, height) = (width.max(1), height.max(1));
    let mut pixmap = Pixmap::new(width, height).expect("non-zero size");
    let params = &mask.params;
    let feather = params.feather.max(0.0);

    if !is_active(mask) {
        pixmap.fill(Color::WHITE);
        return (pixmap, 0.0);
    }

    match mask.mask_type {
        // renderMaskHandlesFeather: only used when there is a feather, the
        // unfeathered split uses buildPath.
        MaskType::Split if feather > 0.0 => {
            render_split_gradient(&mut pixmap, params, feather);
            (pixmap, 0.0)
        }
        // Text has no buildPath, so it always renders directly; it doesn't
        // handle feather itself.
        MaskType::Text => (
            crate::text::render_text_mask(params, width, height),
            feather as f32,
        ),
        _ => {
            if let Some(path) = build_path(mask, width as f64, height as f64) {
                pixmap.fill_path(
                    &path,
                    &white_paint(),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
            (pixmap, feather as f32)
        }
    }
}

/// The mask's outline stroke in element space (`renderStroke`, or
/// `buildStrokePath ?? buildPath` stroked with `strokeColor`/`strokeWidth`).
/// `None` when `strokeWidth <= 0` or the mask isn't active / has no outline.
pub fn render_mask_stroke(mask: &Mask, width: u32, height: u32) -> Option<Pixmap> {
    let params = &mask.params;
    if params.stroke_width <= 0.0 || !is_active(mask) {
        return None;
    }
    let (width, height) = (width.max(1), height.max(1));
    let (w, h) = (width as f64, height as f64);
    let mut pixmap = Pixmap::new(width, height)?;
    let paint = solid_paint(&params.stroke_color, [255, 255, 255, 255]);

    match mask.mask_type {
        MaskType::Custom => {
            let path = custom_path(params, w, h)?;
            let stroke = Stroke {
                width: params.stroke_width as f32,
                line_cap: tiny_skia::LineCap::Round,
                line_join: tiny_skia::LineJoin::Round,
                ..Stroke::default()
            };
            match params.stroke_align {
                StrokeAlign::Inside => {
                    let clip = path_clip(&path, width, height)?;
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), Some(&clip));
                }
                StrokeAlign::Outside => {
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    let mut cut = white_paint();
                    cut.blend_mode = BlendMode::DestinationOut;
                    pixmap.fill_path(&path, &cut, FillRule::Winding, Transform::identity(), None);
                }
                StrokeAlign::Center => {
                    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            }
        }
        MaskType::Text => {
            let glyphs = crate::text::render_text_mask(params, width, height);
            stroke_from_coverage(
                &mut pixmap,
                &glyphs,
                params.stroke_width,
                params.stroke_align,
                &params.stroke_color,
            );
        }
        _ => {
            let path = build_stroke_path(mask, w, h)?;
            pixmap.stroke_path(
                &path,
                &paint,
                &canvas_stroke(params.stroke_width),
                Transform::identity(),
                None,
            );
        }
    }
    Some(pixmap)
}

fn white_paint() -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(Color::WHITE);
    paint.anti_alias = true;
    paint
}

fn path_clip(path: &Path, width: u32, height: u32) -> Option<ClipMask> {
    let mut clip = ClipMask::new(width, height)?;
    clip.fill_path(path, FillRule::Winding, true, Transform::identity());
    Some(clip)
}

/// `renderer.buildPath` (the fill outline), `None` when it would be empty.
fn build_path(mask: &Mask, width: f64, height: f64) -> Option<Path> {
    let params = &mask.params;
    match mask.mask_type {
        MaskType::Split => split_path(params, width, height),
        MaskType::CinematicBars => {
            let (cx, cy, rotation) = center_and_rotation(params, width, height);
            let mask_width = (box_width(params) * width).max(width);
            let mask_height = box_height(params).max(0.01) * height;
            rectangle_path(cx, cy, mask_width / 2.0, mask_height / 2.0, rotation)
        }
        MaskType::Rectangle
        | MaskType::Ellipse
        | MaskType::Heart
        | MaskType::Diamond
        | MaskType::Star => {
            let geometry = BoxGeometry::new(params, width, height);
            shape_path(
                mask.mask_type,
                &geometry,
                geometry.width / 2.0,
                geometry.height / 2.0,
            )
        }
        MaskType::Custom => custom_path(params, width, height),
        MaskType::Text => None,
    }
}

/// `renderer.buildStrokePath ?? renderer.buildPath` for the path-stroked masks.
fn build_stroke_path(mask: &Mask, width: f64, height: f64) -> Option<Path> {
    let params = &mask.params;
    let offset = stroke_offset(params);
    match mask.mask_type {
        MaskType::Split => {
            let (start, end) = split_stroke_segment(params, width, height)?;
            polygon_path(&[start, end], false)
        }
        MaskType::CinematicBars => {
            let (cx, cy, rotation) = center_and_rotation(params, width, height);
            let half_width = ((box_width(params) * width).max(width) / 2.0 + offset).max(1.0);
            let half_height = (box_height(params).max(0.01) * height / 2.0 + offset).max(1.0);
            rectangle_path(cx, cy, half_width, half_height, rotation)
        }
        MaskType::Rectangle
        | MaskType::Ellipse
        | MaskType::Heart
        | MaskType::Diamond
        | MaskType::Star => {
            let geometry = BoxGeometry::new(params, width, height);
            let half_width = (geometry.width / 2.0 + offset).max(1.0);
            let half_height = (geometry.height / 2.0 + offset).max(1.0);
            shape_path(mask.mask_type, &geometry, half_width, half_height)
        }
        MaskType::Custom | MaskType::Text => build_path(mask, width, height),
    }
}

/// `getStrokeOffset`: how far the stroke path moves out from the shape so
/// a centred stroke ends up inside/outside it.
fn stroke_offset(params: &MaskParams) -> f64 {
    match params.stroke_align {
        StrokeAlign::Inside => -(params.stroke_width / 2.0),
        StrokeAlign::Outside => params.stroke_width / 2.0,
        StrokeAlign::Center => 0.0,
    }
}

fn box_width(params: &MaskParams) -> f64 {
    params.width.unwrap_or(DEFAULT_SHAPE_MASK_SHORT_SIDE_RATIO)
}

fn box_height(params: &MaskParams) -> f64 {
    params.height.unwrap_or(DEFAULT_SHAPE_MASK_SHORT_SIDE_RATIO)
}

fn center_and_rotation(params: &MaskParams, width: f64, height: f64) -> (f64, f64, f64) {
    (
        width / 2.0 + params.center_x * width,
        height / 2.0 + params.center_y * height,
        params.rotation.to_radians(),
    )
}

/// `getBoxLikeGeometry`
struct BoxGeometry {
    cx: f64,
    cy: f64,
    width: f64,
    height: f64,
    rotation: f64,
}

impl BoxGeometry {
    fn new(params: &MaskParams, width: f64, height: f64) -> Self {
        let (cx, cy, rotation) = center_and_rotation(params, width, height);
        Self {
            cx,
            cy,
            width: box_width(params).max(MIN_MASK_DIMENSION) * width,
            height: box_height(params).max(MIN_MASK_DIMENSION) * height,
            rotation,
        }
    }
}

fn rotate_point((x, y): (f64, f64), (cx, cy): (f64, f64), rotation: f64) -> (f64, f64) {
    let (dx, dy) = (x - cx, y - cy);
    let (sin, cos) = rotation.sin_cos();
    (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos)
}

fn shape_path(
    mask_type: MaskType,
    geometry: &BoxGeometry,
    half_width: f64,
    half_height: f64,
) -> Option<Path> {
    let (cx, cy, rotation) = (geometry.cx, geometry.cy, geometry.rotation);
    match mask_type {
        MaskType::Ellipse => ellipse_path(cx, cy, half_width, half_height, rotation),
        MaskType::Diamond => {
            let points = [
                (cx, cy - half_height),
                (cx + half_width, cy),
                (cx, cy + half_height),
                (cx - half_width, cy),
            ]
            .map(|point| rotate_point(point, (cx, cy), rotation));
            polygon_path(&points, true)
        }
        MaskType::Heart => heart_path(cx, cy, half_width, half_height, rotation),
        MaskType::Star => {
            let points: Vec<_> = (0..STAR_VERTEX_COUNT)
                .map(|index| {
                    let ratio = if index % 2 == 0 {
                        1.0
                    } else {
                        STAR_INNER_RADIUS_RATIO
                    };
                    let angle =
                        (index as f64 * std::f64::consts::PI) / 5.0 - std::f64::consts::FRAC_PI_2;
                    rotate_point(
                        (
                            cx + half_width * ratio * angle.cos(),
                            cy + half_height * ratio * angle.sin(),
                        ),
                        (cx, cy),
                        rotation,
                    )
                })
                .collect();
            polygon_path(&points, true)
        }
        _ => rectangle_path(cx, cy, half_width, half_height, rotation),
    }
}

fn rectangle_path(
    cx: f64,
    cy: f64,
    half_width: f64,
    half_height: f64,
    rotation: f64,
) -> Option<Path> {
    let corners = [
        (cx - half_width, cy - half_height),
        (cx + half_width, cy - half_height),
        (cx + half_width, cy + half_height),
        (cx - half_width, cy + half_height),
    ]
    .map(|point| rotate_point(point, (cx, cy), rotation));
    polygon_path(&corners, true)
}

fn heart_path(cx: f64, cy: f64, half_width: f64, half_height: f64, rotation: f64) -> Option<Path> {
    let point = |local_x: f64, local_y: f64| {
        let (x, y) = rotate_point((cx + local_x, cy + local_y), (cx, cy), rotation);
        (x as f32, y as f32)
    };
    let start = point(0.0, -half_height * 0.475);
    let right1 = point(half_width, -half_height * 1.225);
    let right2 = point(half_width, -half_height * 0.125);
    let bottom = point(0.0, half_height * 0.725);
    let left1 = point(-half_width, -half_height * 0.125);
    let left2 = point(-half_width, -half_height * 1.225);
    let mut builder = PathBuilder::new();
    builder.move_to(start.0, start.1);
    builder.cubic_to(right1.0, right1.1, right2.0, right2.1, bottom.0, bottom.1);
    builder.cubic_to(left1.0, left1.1, left2.0, left2.1, start.0, start.1);
    builder.close();
    builder.finish()
}

// --- split (`masks/definitions/split.ts`, `masks/utils.ts`) -----------------

const NORMAL_SNAP_EPSILON: f64 = 1e-10;
const MIN_POLYGON_AREA_PX: f64 = 0.5;
const INTERSECTION_EPSILON: f64 = 1e-6;
const LINE_PARALLEL_EPSILON: f64 = 1e-10;

struct SplitLine {
    normal_x: f64,
    normal_y: f64,
    line_x: f64,
    line_y: f64,
}

impl SplitLine {
    fn new(params: &MaskParams, width: f64, height: f64) -> Self {
        let angle = params.rotation.to_radians();
        let snap = |value: f64| {
            if value.abs() < NORMAL_SNAP_EPSILON {
                0.0
            } else {
                value
            }
        };
        Self {
            normal_x: snap(angle.cos()),
            normal_y: snap(angle.sin()),
            line_x: width / 2.0 + params.center_x * width,
            line_y: height / 2.0 + params.center_y * height,
        }
    }

    /// `halfPlaneSign`: >= 0 on the kept side.
    fn sign(&self, x: f64, y: f64) -> f64 {
        (x - self.line_x) * self.normal_x + (y - self.line_y) * self.normal_y
    }

    /// `lineEdgeIntersection`
    fn intersect(&self, (x1, y1): (f64, f64), (x2, y2): (f64, f64)) -> Option<(f64, f64)> {
        let distance1 = self.sign(x1, y1);
        let distance2 = self.sign(x2, y2);
        let denom = distance1 - distance2;
        if denom.abs() < LINE_PARALLEL_EPSILON {
            return None;
        }
        let t = distance1 / denom;
        if !(0.0..=1.0).contains(&t) {
            return None;
        }
        Some((x1 + (x2 - x1) * t, y1 + (y2 - y1) * t))
    }
}

fn element_edges(width: f64, height: f64) -> [((f64, f64), (f64, f64)); 4] {
    [
        ((0.0, 0.0), (width, 0.0)),
        ((width, 0.0), (width, height)),
        ((width, height), (0.0, height)),
        ((0.0, height), (0.0, 0.0)),
    ]
}

/// The kept half of the element: the element rect clipped to the half plane.
fn split_path(params: &MaskParams, width: f64, height: f64) -> Option<Path> {
    let line = SplitLine::new(params, width, height);
    let inside = |(x, y): (f64, f64)| line.sign(x, y) >= 0.0;
    let mut vertices = Vec::new();
    for (a, b) in element_edges(width, height) {
        match (inside(a), inside(b)) {
            (true, true) => vertices.push(b),
            (true, false) => vertices.extend(line.intersect(a, b)),
            (false, true) => {
                if let Some(hit) = line.intersect(a, b) {
                    vertices.push(hit);
                    vertices.push(b);
                }
            }
            (false, false) => {}
        }
    }
    if vertices.len() < 3 || polygon_area(&vertices) < MIN_POLYGON_AREA_PX {
        return None;
    }
    polygon_path(&vertices, true)
}

fn polygon_area(vertices: &[(f64, f64)]) -> f64 {
    let mut area = 0.0;
    for (index, &(x1, y1)) in vertices.iter().enumerate() {
        let (x2, y2) = vertices[(index + 1) % vertices.len()];
        area += x1 * y2 - x2 * y1;
    }
    area.abs() * 0.5
}

/// `getSplitMaskStrokeSegment`: where the split line crosses the element.
fn split_stroke_segment(
    params: &MaskParams,
    width: f64,
    height: f64,
) -> Option<((f64, f64), (f64, f64))> {
    let line = SplitLine::new(params, width, height);
    let mut hits: Vec<(f64, f64)> = Vec::new();
    for (a, b) in element_edges(width, height) {
        let Some(hit) = line.intersect(a, b) else {
            continue;
        };
        let duplicate = hits.iter().any(|point| {
            (point.0 - hit.0).abs() <= INTERSECTION_EPSILON
                && (point.1 - hit.1).abs() <= INTERSECTION_EPSILON
        });
        if !duplicate {
            hits.push(hit);
        }
    }
    (hits.len() == 2).then(|| (hits[0], hits[1]))
}

/// The split's `renderMask`: an analytic gradient `feather` px wide across
/// the line, transparent on the cut side.
fn render_split_gradient(pixmap: &mut Pixmap, params: &MaskParams, feather: f64) {
    let (width, height) = (pixmap.width() as f64, pixmap.height() as f64);
    let line = SplitLine::new(params, width, height);
    let half = feather / 2.0;
    let start = Point::from_xy(
        (line.line_x - line.normal_x * half) as f32,
        (line.line_y - line.normal_y * half) as f32,
    );
    let end = Point::from_xy(
        (line.line_x + line.normal_x * half) as f32,
        (line.line_y + line.normal_y * half) as f32,
    );
    let shader = LinearGradient::new(
        start,
        end,
        vec![
            GradientStop::new(0.0, Color::from_rgba8(255, 255, 255, 0)),
            GradientStop::new(1.0, Color::WHITE),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    );
    match shader {
        Some(shader) => {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            };
            if let Some(rect) = tiny_skia::Rect::from_xywh(0.0, 0.0, width as f32, height as f32) {
                pixmap.fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
        None => {
            if let Some(path) = split_path(params, width, height) {
                pixmap.fill_path(
                    &path,
                    &white_paint(),
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
}

// --- custom (`masks/custom-path.ts`) ---------------------------------------

/// `buildCustomMaskPath2D` with the element as bounds; only closed paths
/// render.
fn custom_path(params: &MaskParams, width: f64, height: f64) -> Option<Path> {
    if !params.closed.unwrap_or(false) {
        return None;
    }
    let points = params.path.as_deref().unwrap_or_default();
    let scale = params.scale.unwrap_or(1.0);
    let anchors: Vec<_> = points
        .iter()
        .map(|point| custom_point_anchors(point, params, scale, width, height))
        .collect();
    let (first, rest) = anchors.split_first()?;
    let mut builder = PathBuilder::new();
    builder.move_to(first.anchor.0 as f32, first.anchor.1 as f32);
    let mut previous = first;
    for current in rest
        .iter()
        .chain(if anchors.len() > 1 { Some(first) } else { None })
    {
        builder.cubic_to(
            previous.out_handle.0 as f32,
            previous.out_handle.1 as f32,
            current.in_handle.0 as f32,
            current.in_handle.1 as f32,
            current.anchor.0 as f32,
            current.anchor.1 as f32,
        );
        previous = current;
    }
    if anchors.len() > 1 {
        builder.close();
    }
    builder.finish()
}

struct CustomAnchor {
    anchor: (f64, f64),
    in_handle: (f64, f64),
    out_handle: (f64, f64),
}

fn custom_point_anchors(
    point: &CustomMaskPathPoint,
    params: &MaskParams,
    scale: f64,
    width: f64,
    height: f64,
) -> CustomAnchor {
    let to_element = |x: f64, y: f64| custom_local_to_element((x, y), params, scale, width, height);
    CustomAnchor {
        anchor: to_element(point.x, point.y),
        in_handle: to_element(point.x + point.in_x, point.y + point.in_y),
        out_handle: to_element(point.x + point.out_x, point.y + point.out_y),
    }
}

/// `customMaskLocalPointToCanvas` with bounds = the element (centre at
/// width/2, height/2): local points are fractions of the element size,
/// scaled and rotated around the mask centre.
pub fn custom_local_to_element(
    (x, y): (f64, f64),
    params: &MaskParams,
    scale: f64,
    width: f64,
    height: f64,
) -> (f64, f64) {
    let center = (
        width / 2.0 + params.center_x * width,
        height / 2.0 + params.center_y * height,
    );
    let scaled = (x * width * scale, y * height * scale);
    let (sin, cos) = params.rotation.to_radians().sin_cos();
    (
        center.0 + scaled.0 * cos - scaled.1 * sin,
        center.1 + scaled.0 * sin + scaled.1 * cos,
    )
}

// --- text stroke -----------------------------------------------------------

/// Strokes the outline of a coverage mask (the text glyphs) with round joins,
/// like `strokeMeasuredTextLayout` + the inside/outside composite. Works on
/// pixels with a Euclidean distance transform since the text renderer only
/// gives us the filled glyphs.
fn stroke_from_coverage(
    pixmap: &mut Pixmap,
    coverage: &Pixmap,
    stroke_width: f64,
    align: StrokeAlign,
    color: &str,
) {
    let (width, height) = (coverage.width() as usize, coverage.height() as usize);
    if width != pixmap.width() as usize || height != pixmap.height() as usize {
        return;
    }
    let inside: Vec<bool> = coverage
        .pixels()
        .iter()
        .map(|pixel| pixel.alpha() >= 128)
        .collect();
    if !inside.iter().any(|&value| value) {
        return;
    }
    // Squared distance from each pixel to the nearest inside / outside pixel.
    let to_inside = distance_transform(&inside, width, height);
    let outside: Vec<bool> = inside.iter().map(|&value| !value).collect();
    let to_outside = distance_transform(&outside, width, height);

    let half = stroke_width / 2.0;
    let [r, g, b, a] = editor::color::parse_rgba8(color, [255, 255, 255, 255]);
    let pixels = pixmap.pixels_mut();
    for index in 0..width * height {
        let is_inside = inside[index];
        let keep = match align {
            StrokeAlign::Center => true,
            StrokeAlign::Inside => is_inside,
            StrokeAlign::Outside => !is_inside,
        };
        if !keep {
            continue;
        }
        // Distance from the pixel centre to the outline is about half a pixel
        // less than the distance to the nearest pixel on the other side.
        let distance = if is_inside {
            to_outside[index]
        } else {
            to_inside[index]
        }
        .sqrt()
            - 0.5;
        let cover = (half - distance + 0.5).clamp(0.0, 1.0);
        if cover <= 0.0 {
            continue;
        }
        let alpha = (a as f64 * cover).round() as u8;
        pixels[index] = tiny_skia::ColorU8::from_rgba(r, g, b, alpha).premultiply();
    }
}

/// Exact squared Euclidean distance to the nearest `true` cell
/// (Felzenszwalb & Huttenlocher), infinite when there is none.
fn distance_transform(features: &[bool], width: usize, height: usize) -> Vec<f64> {
    const INF: f64 = 1e20;
    let mut grid: Vec<f64> = features
        .iter()
        .map(|&feature| if feature { 0.0 } else { INF })
        .collect();
    let mut buffer = vec![0.0; width.max(height)];
    let mut output = vec![0.0; width.max(height)];
    for x in 0..width {
        for y in 0..height {
            buffer[y] = grid[y * width + x];
        }
        distance_transform_1d(&buffer[..height], &mut output[..height]);
        for y in 0..height {
            grid[y * width + x] = output[y];
        }
    }
    for y in 0..height {
        let row = &mut grid[y * width..(y + 1) * width];
        buffer[..width].copy_from_slice(row);
        distance_transform_1d(&buffer[..width], &mut output[..width]);
        row.copy_from_slice(&output[..width]);
    }
    grid
}

fn distance_transform_1d(f: &[f64], d: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        let mut s;
        loop {
            let p = v[k];
            s = ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64))
                / (2.0 * q as f64 - 2.0 * p as f64);
            // z[0] is -inf, so this never underflows.
            if s <= z[k] {
                k -= 1;
            } else {
                break;
            }
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    k = 0;
    for (q, out) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let p = v[k];
        let delta = q as f64 - p as f64;
        *out = delta * delta + f[p];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(pixmap: &Pixmap, x: u32, y: u32) -> u8 {
        pixmap.pixel(x, y).unwrap().alpha()
    }

    fn mask_of(mask_type: MaskType) -> Mask {
        default_mask(mask_type, 200.0, 100.0)
    }

    #[test]
    fn defaults_follow_build_default() {
        let rect = mask_of(MaskType::Rectangle);
        // 60% of the 100px short side = 60px square.
        assert!((rect.params.width.unwrap() - 0.3).abs() < 1e-9);
        assert!((rect.params.height.unwrap() - 0.6).abs() < 1e-9);
        assert_eq!(rect.params.scale, Some(1.0));
        let bars = mask_of(MaskType::CinematicBars);
        assert!((bars.params.width.unwrap() - (200f64.hypot(100.0) / 200.0)).abs() < 1e-9);
        assert_eq!(bars.params.height, Some(0.6));
        let text = mask_of(MaskType::Text);
        assert_eq!(text.params.content.as_deref(), Some("Mask"));
        assert!(is_active(&text));
        let custom = mask_of(MaskType::Custom);
        assert!(!is_active(&custom));
        let unknown_size = default_mask(MaskType::Star, 0.0, 0.0);
        assert_eq!(unknown_size.params.width, Some(0.6));
        for mask_type in MaskType::ALL {
            let defs = param_defs(mask_type);
            assert!(defs.iter().any(|def| def.key == "feather"));
            assert!(defs.iter().any(|def| def.key == "strokeColor"));
        }
        assert!(
            param_defs(MaskType::Rectangle)
                .iter()
                .any(|def| def.key == "strokeAlign")
        );
        assert!(
            !param_defs(MaskType::Split)
                .iter()
                .any(|def| def.key == "width")
        );
    }

    #[test]
    fn split_keeps_the_normal_side() {
        let mut split = mask_of(MaskType::Split);
        let (pixmap, feather) = render_mask(&split, 200, 100);
        assert_eq!(feather, 0.0);
        // rotation 0: normal points +x, the right half is kept.
        assert_eq!(alpha(&pixmap, 150, 50), 255);
        assert_eq!(alpha(&pixmap, 50, 50), 0);

        split.params.rotation = 90.0;
        split.params.center_y = 0.25;
        let (pixmap, _) = render_mask(&split, 200, 100);
        // Line at y = 75, normal +y: only the bottom quarter is kept.
        assert_eq!(alpha(&pixmap, 100, 90), 255);
        assert_eq!(alpha(&pixmap, 100, 60), 0);

        split.params.feather = 40.0;
        let (pixmap, feather) = render_mask(&split, 200, 100);
        assert_eq!(feather, 0.0, "split handles its own feather");
        let mid = alpha(&pixmap, 100, 75);
        assert!(
            (100..=155).contains(&mid),
            "half way through the gradient: {mid}"
        );
        assert_eq!(alpha(&pixmap, 100, 50), 0);
        assert_eq!(alpha(&pixmap, 100, 98), 255);

        split.params.stroke_width = 4.0;
        let stroke = render_mask_stroke(&split, 200, 100).unwrap();
        assert_eq!(alpha(&stroke, 100, 75), 255);
        assert_eq!(alpha(&stroke, 100, 70), 0);
    }

    #[test]
    fn box_shapes_render_centered() {
        for mask_type in [
            MaskType::Rectangle,
            MaskType::Ellipse,
            MaskType::Heart,
            MaskType::Diamond,
            MaskType::Star,
        ] {
            let mut mask = mask_of(mask_type);
            mask.params.feather = 12.0;
            let (pixmap, feather) = render_mask(&mask, 200, 100);
            assert_eq!(feather, 12.0, "{mask_type:?} leaves feather to the GPU");
            assert_eq!(alpha(&pixmap, 100, 50), 255, "{mask_type:?} centre");
            assert_eq!(alpha(&pixmap, 5, 5), 0, "{mask_type:?} corner");
            assert_eq!(
                alpha(&pixmap, 190, 50),
                0,
                "{mask_type:?} right of the 60px square"
            );
        }
    }

    #[test]
    fn box_shape_position_and_rotation() {
        let mut rect = mask_of(MaskType::Rectangle);
        rect.params.width = Some(0.5);
        rect.params.height = Some(0.2);
        rect.params.center_x = 0.25; // centre at x = 150
        let (pixmap, _) = render_mask(&rect, 200, 100);
        assert_eq!(alpha(&pixmap, 150, 50), 255);
        assert_eq!(alpha(&pixmap, 60, 50), 0);
        assert_eq!(alpha(&pixmap, 150, 30), 0);

        // 100 x 20 rect rotated 90 degrees becomes 20 wide, 100 tall.
        rect.params.center_x = 0.0;
        rect.params.rotation = 90.0;
        let (pixmap, _) = render_mask(&rect, 200, 100);
        assert_eq!(alpha(&pixmap, 100, 10), 255);
        assert_eq!(alpha(&pixmap, 130, 50), 0);
    }

    #[test]
    fn cinematic_bars_span_the_width() {
        let bars = mask_of(MaskType::CinematicBars);
        let (pixmap, _) = render_mask(&bars, 200, 100);
        assert_eq!(alpha(&pixmap, 2, 50), 255);
        assert_eq!(alpha(&pixmap, 197, 50), 255);
        assert_eq!(alpha(&pixmap, 100, 5), 0);
        assert_eq!(alpha(&pixmap, 100, 95), 0);
    }

    #[test]
    fn stroke_alignment_offsets_the_outline() {
        let mut rect = mask_of(MaskType::Rectangle);
        rect.params.width = Some(0.5); // x 50..150
        rect.params.height = Some(0.5); // y 25..75
        assert!(render_mask_stroke(&rect, 200, 100).is_none());
        rect.params.stroke_width = 6.0;
        rect.params.stroke_color = "#ff0000".into();
        let center = render_mask_stroke(&rect, 200, 100).unwrap();
        assert_eq!(alpha(&center, 50, 50), 255);
        assert_eq!(alpha(&center, 47, 50), 255);
        assert_eq!(alpha(&center, 52, 50), 255);
        let pixel = center.pixel(50, 50).unwrap();
        assert_eq!((pixel.red(), pixel.green(), pixel.blue()), (255, 0, 0));

        rect.params.stroke_align = StrokeAlign::Outside;
        let outside = render_mask_stroke(&rect, 200, 100).unwrap();
        assert_eq!(alpha(&outside, 48, 50), 255);
        assert_eq!(alpha(&outside, 52, 50), 0);

        rect.params.stroke_align = StrokeAlign::Inside;
        let inside = render_mask_stroke(&rect, 200, 100).unwrap();
        assert_eq!(alpha(&inside, 52, 50), 255);
        assert_eq!(alpha(&inside, 48, 50), 0);
    }

    fn triangle_custom() -> Mask {
        let mut mask = mask_of(MaskType::Custom);
        let point = |id: &str, x: f64, y: f64| CustomMaskPathPoint {
            id: id.into(),
            x,
            y,
            in_x: 0.0,
            in_y: 0.0,
            out_x: 0.0,
            out_y: 0.0,
        };
        mask.params.path = Some(vec![
            point("a", 0.0, -0.4),
            point("b", 0.4, 0.4),
            point("c", -0.4, 0.4),
        ]);
        mask.params.closed = Some(true);
        mask
    }

    #[test]
    fn custom_path_relative_to_the_element_centre() {
        let mut mask = triangle_custom();
        assert!(is_active(&mask));
        let (pixmap, _) = render_mask(&mask, 200, 100);
        // Triangle apex (100, 10), base y = 90 from x 20 to 180.
        assert_eq!(alpha(&pixmap, 100, 60), 255);
        assert_eq!(alpha(&pixmap, 30, 20), 0);
        assert_eq!(alpha(&pixmap, 100, 95), 0);

        mask.params.center_x = 0.25;
        let (moved, _) = render_mask(&mask, 200, 100);
        assert_eq!(alpha(&moved, 150, 60), 255);

        mask.params.stroke_width = 6.0;
        mask.params.stroke_align = StrokeAlign::Inside;
        let stroke = render_mask_stroke(&mask, 200, 100).unwrap();
        assert_eq!(alpha(&stroke, 150, 88), 255);
        assert_eq!(alpha(&stroke, 150, 92), 0);

        mask.params.closed = Some(false);
        assert!(!is_active(&mask));
        assert!(render_mask_stroke(&mask, 200, 100).is_none());
    }

    #[test]
    fn text_mask_delegates_to_text_renderer() {
        let mut text = mask_of(MaskType::Text);
        text.params.feather = 5.0;
        text.params.stroke_width = 2.0;
        let (pixmap, feather) = render_mask(&text, 120, 80);
        assert_eq!((pixmap.width(), pixmap.height()), (120, 80));
        assert_eq!(feather, 5.0);
        assert!(render_mask_stroke(&text, 120, 80).is_some());
        text.params.content = Some("   ".into());
        assert!(!is_active(&text));
    }

    #[test]
    fn coverage_stroke_outlines_a_square() {
        let mut coverage = Pixmap::new(60, 60).unwrap();
        coverage.fill_rect(
            tiny_skia::Rect::from_xywh(20.0, 20.0, 20.0, 20.0).unwrap(),
            &white_paint(),
            Transform::identity(),
            None,
        );
        let mut center = Pixmap::new(60, 60).unwrap();
        stroke_from_coverage(&mut center, &coverage, 6.0, StrokeAlign::Center, "#ffffff");
        assert_eq!(alpha(&center, 30, 30), 0);
        assert_eq!(alpha(&center, 30, 21), 255);
        assert_eq!(alpha(&center, 30, 18), 255);
        assert_eq!(alpha(&center, 30, 14), 0);
        let mut outside = Pixmap::new(60, 60).unwrap();
        stroke_from_coverage(
            &mut outside,
            &coverage,
            6.0,
            StrokeAlign::Outside,
            "#ffffff",
        );
        assert_eq!(alpha(&outside, 30, 21), 0);
        assert_eq!(alpha(&outside, 30, 18), 255);
    }

    #[test]
    fn distance_transform_is_euclidean() {
        let mut features = vec![false; 25];
        features[12] = true; // centre of 5x5
        let distances = distance_transform(&features, 5, 5);
        assert_eq!(distances[12], 0.0);
        assert_eq!(distances[0], 8.0);
        assert_eq!(distances[2], 4.0);
    }
}
