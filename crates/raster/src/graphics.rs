//! Built-in vector graphics (`apps/web/src/graphics/`): rectangle, ellipse,
//! polygon and star, rendered like the web's `GraphicNode` source canvas.

use editor::params::{ParamDef, default_values};
use editor::{ParamValues, param_f64, param_str};
use tiny_skia::{
    BlendMode, Color, FillRule, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke,
    Transform,
};

/// Side of the square source canvas a graphic is rendered into
/// (`graphics/types.ts`).
pub const DEFAULT_GRAPHIC_SOURCE_SIZE: u32 = 512;

#[derive(Debug, Clone, PartialEq)]
pub struct GraphicDefinition {
    pub id: &'static str,
    pub name: &'static str,
    pub keywords: &'static [&'static str],
    pub params: Vec<ParamDef>,
}

fn stroke_align_param() -> ParamDef {
    ParamDef::select(
        "strokeAlign",
        "Stroke align",
        "center",
        &[
            ("inside", "Inside"),
            ("center", "Center"),
            ("outside", "Outside"),
        ],
    )
    .in_group("stroke")
}

/// fill, stroke colour, stroke width and stroke align: every graphic starts
/// with these.
fn base_params() -> Vec<ParamDef> {
    vec![
        ParamDef::color("fill", "Fill", "#ffffff"),
        ParamDef::color("stroke", "Color", "#000000").in_group("stroke"),
        ParamDef::number("strokeWidth", "Width", 0.0, 0.0, Some(64.0), 1.0).in_group("stroke"),
        stroke_align_param(),
    ]
}

fn with(mut params: Vec<ParamDef>, extra: Vec<ParamDef>) -> Vec<ParamDef> {
    params.extend(extra);
    params
}

/// The registered graphics, in the web's registration order.
pub fn definitions() -> Vec<GraphicDefinition> {
    vec![
        GraphicDefinition {
            id: "rectangle",
            name: "Rectangle",
            keywords: &["rectangle", "square", "box"],
            params: with(
                base_params(),
                vec![ParamDef::number(
                    "cornerRadius",
                    "Corner radius",
                    0.0,
                    0.0,
                    Some(50.0),
                    1.0,
                )],
            ),
        },
        GraphicDefinition {
            id: "ellipse",
            name: "Ellipse",
            keywords: &["ellipse", "circle", "oval"],
            params: base_params(),
        },
        GraphicDefinition {
            id: "polygon",
            name: "Polygon",
            keywords: &["polygon", "triangle", "pentagon", "hexagon", "diamond"],
            params: with(
                base_params(),
                vec![
                    ParamDef::number("sides", "Sides", 5.0, 3.0, Some(12.0), 1.0),
                    ParamDef::number("cornerRadius", "Corner radius", 0.0, 0.0, Some(50.0), 1.0),
                ],
            ),
        },
        GraphicDefinition {
            id: "star",
            name: "Star",
            keywords: &["star", "sparkle", "burst"],
            params: with(
                base_params(),
                vec![
                    ParamDef::number("points", "Points", 5.0, 3.0, Some(12.0), 1.0),
                    ParamDef::number("depth", "Depth", 45.0, 1.0, Some(99.0), 1.0),
                ],
            ),
        },
    ]
}

pub fn definition(id: &str) -> Option<GraphicDefinition> {
    definitions().into_iter().find(|def| def.id == id)
}

/// Default params of a graphic (empty for an unknown id).
pub fn default_params(id: &str) -> ParamValues {
    definition(id)
        .map(|def| default_values(&def.params))
        .unwrap_or_default()
}

/// Renders the graphic into a `size` x `size` pixmap exactly like the web's
/// `GraphicNode` source canvas. Missing params fall back to the defaults.
pub fn render_graphic(definition_id: &str, params: &ParamValues, size: u32) -> Option<Pixmap> {
    let definition = definition(definition_id)?;
    let mut resolved = default_values(&definition.params);
    resolved.extend(
        params
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    let params = &resolved;

    let size = size.max(1);
    let mut pixmap = Pixmap::new(size, size)?;
    let (width, height) = (size as f64, size as f64);

    let fill = param_str(params, "fill", "#ffffff");
    let stroke = param_str(params, "stroke", "#000000");
    let stroke_width = param_f64(params, "strokeWidth", 0.0).max(0.0);
    let stroke_align = StrokeAlignment::parse(param_str(params, "strokeAlign", "center"));
    let inset = if stroke_align == StrokeAlignment::Center {
        stroke_width / 2.0
    } else {
        0.0
    };

    let path = match definition_id {
        "rectangle" => {
            let draw_width = (width - inset * 2.0).max(1.0);
            let draw_height = (height - inset * 2.0).max(1.0);
            let radius_percent = param_f64(params, "cornerRadius", 0.0).max(0.0);
            let radius = (draw_width.min(draw_height) / 2.0) * radius_percent.min(50.0) / 50.0;
            round_rect_path(inset, inset, draw_width, draw_height, radius)
        }
        "ellipse" => {
            let radius_x = (width / 2.0 - inset).max(1.0);
            let radius_y = (height / 2.0 - inset).max(1.0);
            ellipse_path(width / 2.0, height / 2.0, radius_x, radius_y, 0.0)
        }
        "polygon" => {
            let sides = param_f64(params, "sides", 5.0).round().clamp(3.0, 12.0) as usize;
            let radius = ((width.min(height)) / 2.0 - inset).max(1.0);
            let max_corner_radius = radius * (std::f64::consts::PI / sides as f64).sin();
            let corner_percent = param_f64(params, "cornerRadius", 0.0).max(0.0);
            let corner_radius = max_corner_radius * corner_percent.min(50.0) / 50.0;
            let vertices: Vec<(f64, f64)> = (0..sides)
                .map(|index| {
                    let angle = -std::f64::consts::FRAC_PI_2
                        + (index as f64 * std::f64::consts::TAU) / sides as f64;
                    (
                        width / 2.0 + angle.cos() * radius,
                        height / 2.0 + angle.sin() * radius,
                    )
                })
                .collect();
            rounded_polygon_path(&vertices, corner_radius)
        }
        "star" => {
            let points = param_f64(params, "points", 5.0).round().clamp(3.0, 12.0) as usize;
            let depth = param_f64(params, "depth", 45.0).clamp(1.0, 99.0) / 100.0;
            let outer_radius = (width.min(height) / 2.0 - inset).max(1.0);
            let inner_radius = outer_radius * depth;
            let vertices: Vec<(f64, f64)> = (0..points * 2)
                .map(|index| {
                    let radius = if index % 2 == 0 {
                        outer_radius
                    } else {
                        inner_radius
                    };
                    let angle = -std::f64::consts::FRAC_PI_2
                        + (index as f64 * std::f64::consts::PI) / points as f64;
                    (
                        width / 2.0 + angle.cos() * radius,
                        height / 2.0 + angle.sin() * radius,
                    )
                })
                .collect();
            polygon_path(&vertices, true)
        }
        _ => return None,
    }?;

    let fill_paint = solid_paint(fill, [255, 255, 255, 255]);
    pixmap.fill_path(
        &path,
        &fill_paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );

    if stroke_width > 0.0 {
        apply_aligned_stroke(&mut pixmap, &path, stroke_width, stroke_align, stroke);
    }
    Some(pixmap)
}

// ---------------------------------------------------------------------------
// Stroke alignment (`graphics/stroke.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StrokeAlignment {
    Inside,
    Center,
    Outside,
}

impl StrokeAlignment {
    pub(crate) fn parse(value: &str) -> Self {
        match value {
            "inside" => Self::Inside,
            "outside" => Self::Outside,
            _ => Self::Center,
        }
    }
}

fn apply_aligned_stroke(
    pixmap: &mut Pixmap,
    path: &Path,
    width: f64,
    align: StrokeAlignment,
    color: &str,
) {
    let paint = solid_paint(color, [0, 0, 0, 255]);
    match align {
        StrokeAlignment::Inside => {
            // Clip to the shape and stroke twice as wide: only the inner half stays.
            let Some(mut clip) = Mask::new(pixmap.width(), pixmap.height()) else {
                return;
            };
            clip.fill_path(path, FillRule::Winding, true, Transform::identity());
            pixmap.stroke_path(
                path,
                &paint,
                &canvas_stroke(width * 2.0),
                Transform::identity(),
                Some(&clip),
            );
        }
        StrokeAlignment::Outside => {
            // Stroke twice as wide on a separate layer, then cut the shape out
            // so alpha fills don't leave the inner half visible.
            let Some(mut layer) = Pixmap::new(pixmap.width(), pixmap.height()) else {
                return;
            };
            layer.stroke_path(
                path,
                &paint,
                &canvas_stroke(width * 2.0),
                Transform::identity(),
                None,
            );
            let mut cut = solid_paint("#ffffff", [255, 255, 255, 255]);
            cut.blend_mode = BlendMode::DestinationOut;
            layer.fill_path(path, &cut, FillRule::Winding, Transform::identity(), None);
            pixmap.draw_pixmap(
                0,
                0,
                layer.as_ref(),
                &PixmapPaint::default(),
                Transform::identity(),
                None,
            );
        }
        StrokeAlignment::Center => {
            pixmap.stroke_path(
                path,
                &paint,
                &canvas_stroke(width),
                Transform::identity(),
                None,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Canvas 2D helpers shared with masks.rs
// ---------------------------------------------------------------------------

/// A solid anti-aliased paint from a CSS colour.
pub(crate) fn solid_paint(color: &str, fallback: [u8; 4]) -> Paint<'static> {
    let [r, g, b, a] = editor::color::parse_rgba8(color, fallback);
    let mut paint = Paint::default();
    paint.set_color(Color::from_rgba8(r, g, b, a));
    paint.anti_alias = true;
    paint
}

/// Canvas 2D's default stroke: butt caps, miter joins, miter limit 10.
pub(crate) fn canvas_stroke(width: f64) -> Stroke {
    Stroke {
        width: width as f32,
        miter_limit: 10.0,
        ..Stroke::default()
    }
}

pub(crate) fn polygon_path(points: &[(f64, f64)], close: bool) -> Option<Path> {
    let (first, rest) = points.split_first()?;
    let mut builder = PathBuilder::new();
    builder.move_to(first.0 as f32, first.1 as f32);
    for point in rest {
        builder.line_to(point.0 as f32, point.1 as f32);
    }
    if close {
        builder.close();
    }
    builder.finish()
}

/// Appends a circular arc around `center` from angle `start` to `end`
/// (radians, clockwise in y-down space when `end > start`) as cubics. The
/// current point must already be at the arc's start.
pub(crate) fn arc_cubics(
    builder: &mut PathBuilder,
    center: (f64, f64),
    radius: f64,
    start: f64,
    end: f64,
) {
    let sweep = end - start;
    let segments = (sweep.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let step = sweep / segments as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan() * radius;
    let mut angle = start;
    for _ in 0..segments {
        let next = angle + step;
        let (sin0, cos0) = angle.sin_cos();
        let (sin1, cos1) = next.sin_cos();
        builder.cubic_to(
            (center.0 + radius * cos0 - k * sin0) as f32,
            (center.1 + radius * sin0 + k * cos0) as f32,
            (center.0 + radius * cos1 + k * sin1) as f32,
            (center.1 + radius * sin1 - k * cos1) as f32,
            (center.0 + radius * cos1) as f32,
            (center.1 + radius * sin1) as f32,
        );
        angle = next;
    }
}

/// Canvas `arcTo(x1, y1, x2, y2, radius)` from the builder's current point.
pub(crate) fn arc_to(builder: &mut PathBuilder, p1: (f64, f64), p2: (f64, f64), radius: f64) {
    let Some(p0) = builder.last_point() else {
        builder.move_to(p1.0 as f32, p1.1 as f32);
        return;
    };
    let p0 = (p0.x as f64, p0.y as f64);
    let v1 = (p0.0 - p1.0, p0.1 - p1.1);
    let v2 = (p2.0 - p1.0, p2.1 - p1.1);
    let len1 = v1.0.hypot(v1.1);
    let len2 = v2.0.hypot(v2.1);
    let cross = v1.0 * v2.1 - v1.1 * v2.0;
    if radius <= 0.0 || len1 < 1e-9 || len2 < 1e-9 || cross.abs() < 1e-9 * len1 * len2 {
        builder.line_to(p1.0 as f32, p1.1 as f32);
        return;
    }
    let u1 = (v1.0 / len1, v1.1 / len1);
    let u2 = (v2.0 / len2, v2.1 / len2);
    let angle = (u1.0 * u2.0 + u1.1 * u2.1).clamp(-1.0, 1.0).acos();
    let tangent = radius / (angle / 2.0).tan();
    let t1 = (p1.0 + u1.0 * tangent, p1.1 + u1.1 * tangent);
    let t2 = (p1.0 + u2.0 * tangent, p1.1 + u2.1 * tangent);
    // Centre lies along the bisector, at radius / sin(angle / 2).
    let bisector = (u1.0 + u2.0, u1.1 + u2.1);
    let bisector_len = bisector.0.hypot(bisector.1);
    let distance = radius / (angle / 2.0).sin();
    let center = (
        p1.0 + bisector.0 / bisector_len * distance,
        p1.1 + bisector.1 / bisector_len * distance,
    );
    builder.line_to(t1.0 as f32, t1.1 as f32);
    let start = (t1.1 - center.1).atan2(t1.0 - center.0);
    let end = (t2.1 - center.1).atan2(t2.0 - center.0);
    let mut sweep = end - start;
    // Take the short way round (the corner arc is always < 180 degrees).
    if sweep > std::f64::consts::PI {
        sweep -= std::f64::consts::TAU;
    } else if sweep < -std::f64::consts::PI {
        sweep += std::f64::consts::TAU;
    }
    arc_cubics(builder, center, radius, start, start + sweep);
}

/// `traceRoundedPolygonPath` from `graphics/definitions/polygon.ts`.
fn rounded_polygon_path(vertices: &[(f64, f64)], radius: f64) -> Option<Path> {
    if vertices.len() < 3 {
        return None;
    }
    if radius <= 0.0 {
        return polygon_path(vertices, true);
    }
    let count = vertices.len();
    let normalize = |(x, y): (f64, f64)| {
        let length = x.hypot(y);
        let length = if length == 0.0 { 1.0 } else { length };
        (x / length, y / length)
    };
    let distance = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let mut builder = PathBuilder::new();
    for index in 0..count {
        let previous = vertices[(index + count - 1) % count];
        let current = vertices[index];
        let next = vertices[(index + 1) % count];
        let to_previous = normalize((previous.0 - current.0, previous.1 - current.1));
        let to_next = normalize((next.0 - current.0, next.1 - current.1));
        let angle = (to_previous.0 * to_next.0 + to_previous.1 * to_next.1)
            .clamp(-1.0, 1.0)
            .acos();
        let max_offset = distance(previous, current).min(distance(current, next)) / 2.0;
        let tangent_offset = (radius / (angle / 2.0).tan()).min(max_offset);
        let start = (
            current.0 + to_previous.0 * tangent_offset,
            current.1 + to_previous.1 * tangent_offset,
        );
        let end = (
            current.0 + to_next.0 * tangent_offset,
            current.1 + to_next.1 * tangent_offset,
        );
        if index == 0 {
            builder.move_to(start.0 as f32, start.1 as f32);
        } else {
            builder.line_to(start.0 as f32, start.1 as f32);
        }
        arc_to(&mut builder, current, end, radius.min(max_offset));
    }
    builder.close();
    builder.finish()
}

/// Canvas `roundRect(x, y, w, h, radius)` with a uniform radius.
pub(crate) fn round_rect_path(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) -> Option<Path> {
    let radius = radius
        .max(0.0)
        .min(width.abs() / 2.0)
        .min(height.abs() / 2.0);
    if radius <= 0.0 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(
            x as f32,
            y as f32,
            width as f32,
            height as f32,
        )?));
    }
    use std::f64::consts::{FRAC_PI_2, PI};
    let mut builder = PathBuilder::new();
    builder.move_to((x + radius) as f32, y as f32);
    builder.line_to((x + width - radius) as f32, y as f32);
    arc_cubics(
        &mut builder,
        (x + width - radius, y + radius),
        radius,
        -FRAC_PI_2,
        0.0,
    );
    builder.line_to((x + width) as f32, (y + height - radius) as f32);
    arc_cubics(
        &mut builder,
        (x + width - radius, y + height - radius),
        radius,
        0.0,
        FRAC_PI_2,
    );
    builder.line_to((x + radius) as f32, (y + height) as f32);
    arc_cubics(
        &mut builder,
        (x + radius, y + height - radius),
        radius,
        FRAC_PI_2,
        PI,
    );
    builder.line_to(x as f32, (y + radius) as f32);
    arc_cubics(
        &mut builder,
        (x + radius, y + radius),
        radius,
        PI,
        PI + FRAC_PI_2,
    );
    builder.close();
    builder.finish()
}

/// Canvas `ellipse(cx, cy, rx, ry, rotation, 0, 2π)`.
pub(crate) fn ellipse_path(cx: f64, cy: f64, rx: f64, ry: f64, rotation: f64) -> Option<Path> {
    let oval = Rect::from_xywh(
        (cx - rx) as f32,
        (cy - ry) as f32,
        (rx * 2.0) as f32,
        (ry * 2.0) as f32,
    )?;
    let path = PathBuilder::from_oval(oval)?;
    if rotation == 0.0 {
        return Some(path);
    }
    path.transform(Transform::from_rotate_at(
        rotation.to_degrees() as f32,
        cx as f32,
        cy as f32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor::ParamValue;

    fn alpha(pixmap: &Pixmap, x: u32, y: u32) -> u8 {
        pixmap.pixel(x, y).unwrap().alpha()
    }

    fn rgba(pixmap: &Pixmap, x: u32, y: u32) -> [u8; 4] {
        let pixel = pixmap.pixel(x, y).unwrap().demultiply();
        [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
    }

    fn params(pairs: &[(&str, ParamValue)]) -> ParamValues {
        pairs
            .iter()
            .map(|(key, value)| (key.to_string(), value.clone()))
            .collect()
    }

    #[test]
    fn registry_matches_web() {
        assert_eq!(DEFAULT_GRAPHIC_SOURCE_SIZE, 512);
        let ids: Vec<_> = definitions().iter().map(|def| def.id).collect();
        assert_eq!(ids, ["rectangle", "ellipse", "polygon", "star"]);
        let defaults = default_params("star");
        assert_eq!(defaults.get("points"), Some(&ParamValue::Number(5.0)));
        assert_eq!(defaults.get("depth"), Some(&ParamValue::Number(45.0)));
        assert_eq!(
            defaults.get("strokeAlign"),
            Some(&ParamValue::Text("center".into()))
        );
        assert!(render_graphic("nope", &ParamValues::new(), 64).is_none());
    }

    #[test]
    fn rectangle_fills_and_rounds_corners() {
        let plain = render_graphic("rectangle", &ParamValues::new(), 100).unwrap();
        assert_eq!(rgba(&plain, 50, 50), [255, 255, 255, 255]);
        assert_eq!(alpha(&plain, 0, 0), 255);

        let rounded = render_graphic(
            "rectangle",
            &params(&[("cornerRadius", ParamValue::Number(50.0))]),
            100,
        )
        .unwrap();
        // Full radius makes a circle: corners are cut out, centre and edge midpoints stay.
        assert_eq!(alpha(&rounded, 2, 2), 0);
        assert_eq!(alpha(&rounded, 50, 50), 255);
        assert_eq!(alpha(&rounded, 50, 1), 255);
    }

    #[test]
    fn ellipse_and_polygon_shapes() {
        let ellipse = render_graphic(
            "ellipse",
            &params(&[("fill", ParamValue::Text("#ff0000".into()))]),
            100,
        )
        .unwrap();
        assert_eq!(rgba(&ellipse, 50, 50), [255, 0, 0, 255]);
        assert_eq!(alpha(&ellipse, 3, 3), 0);

        let triangle = render_graphic(
            "polygon",
            &params(&[("sides", ParamValue::Number(3.0))]),
            100,
        )
        .unwrap();
        // Apex at the top centre, flat bottom at y = 75.
        assert_eq!(alpha(&triangle, 50, 3), 255);
        assert_eq!(alpha(&triangle, 50, 60), 255);
        assert_eq!(alpha(&triangle, 50, 85), 0);
        assert_eq!(alpha(&triangle, 10, 10), 0);

        let sharp = render_graphic(
            "polygon",
            &params(&[("sides", ParamValue::Number(4.0))]),
            100,
        )
        .unwrap();
        let round = render_graphic(
            "polygon",
            &params(&[
                ("sides", ParamValue::Number(4.0)),
                ("cornerRadius", ParamValue::Number(50.0)),
            ]),
            100,
        )
        .unwrap();
        assert_eq!(alpha(&sharp, 50, 2), 255);
        assert_eq!(alpha(&round, 50, 2), 0);
        assert_eq!(alpha(&round, 50, 50), 255);
    }

    #[test]
    fn star_has_points_and_notches() {
        let star = render_graphic("star", &ParamValues::new(), 200).unwrap();
        assert_eq!(alpha(&star, 100, 100), 255);
        assert_eq!(alpha(&star, 100, 3), 255); // top point
        // Between the top two points (angle -54deg, beyond the inner radius) is empty.
        let angle = -54f64.to_radians();
        let (x, y) = (100.0 + angle.cos() * 70.0, 100.0 + angle.sin() * 70.0);
        assert_eq!(alpha(&star, x as u32, y as u32), 0);
    }

    #[test]
    fn stroke_alignment() {
        let stroked = |align: &str| {
            render_graphic(
                "rectangle",
                &params(&[
                    ("fill", ParamValue::Text("#ffffff".into())),
                    ("stroke", ParamValue::Text("#0000ff".into())),
                    ("strokeWidth", ParamValue::Number(10.0)),
                    ("strokeAlign", ParamValue::Text(align.into())),
                ]),
                100,
            )
            .unwrap()
        };
        // Centre: inset by 5, stroke covers 0..10.
        let center = stroked("center");
        assert_eq!(rgba(&center, 50, 2), [0, 0, 255, 255]);
        assert_eq!(rgba(&center, 50, 8), [0, 0, 255, 255]);
        assert_eq!(rgba(&center, 50, 12), [255, 255, 255, 255]);
        // Inside: full-size rect, stroke covers 0..10 inside.
        let inside = stroked("inside");
        assert_eq!(rgba(&inside, 50, 2), [0, 0, 255, 255]);
        assert_eq!(rgba(&inside, 50, 12), [255, 255, 255, 255]);
        // Outside: the stroke lies outside the canvas, only fill is visible.
        let outside = stroked("outside");
        assert_eq!(rgba(&outside, 50, 2), [255, 255, 255, 255]);
    }

    #[test]
    fn outside_stroke_visible_around_smaller_shape() {
        let star = render_graphic(
            "star",
            &params(&[
                ("stroke", ParamValue::Text("#00ff00".into())),
                ("strokeWidth", ParamValue::Number(8.0)),
                ("strokeAlign", ParamValue::Text("outside".into())),
            ]),
            200,
        )
        .unwrap();
        // Just outside the inner notch at angle -90+36 = -54deg (inner radius 45).
        let angle = -54f64.to_radians();
        let (x, y) = (100.0 + angle.cos() * 48.0, 100.0 + angle.sin() * 48.0);
        assert_eq!(rgba(&star, x as u32, y as u32), [0, 255, 0, 255]);
        assert_eq!(rgba(&star, 100, 100), [255, 255, 255, 255]);
    }
}
