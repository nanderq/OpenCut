//! The preview (`preview/`): the rendered frame, playback controls, guides
//! and on-canvas transform handles (`preview/components/transform-handles.tsx`).

use std::cell::Cell;
use std::rc::Rc;

use editor::animation::{self, AnimValue};
use editor::timeline::ElementRef;
use editor::{Element, ElementKind};
use gpui::{
    AnyElement, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder, Pixels, Point,
    Window, canvas, div, fill, img, point, prelude::*, px, size,
};

use super::{Workspace, motion};
use super::icons::{self, Icon};
use super::widgets::timecode;
use crate::state::Editor;
use crate::theme::ActiveTheme;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Handle {
    Move,
    Scale,
    Rotate,
}

#[derive(Clone, Debug)]
pub(crate) struct PreviewDrag {
    handle: Handle,
    element: ElementRef,
    start_mouse: Point<Pixels>,
    start: editor::Transform,
    center: Point<Pixels>,
}

#[derive(Default)]
pub(crate) struct PreviewState {
    pub drag: Option<PreviewDrag>,
    pub(super) area: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub grid: bool,
}

/// An element's on-canvas box in canvas pixels: centre, size, rotation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CanvasQuad {
    pub cx: f64,
    pub cy: f64,
    pub w: f64,
    pub h: f64,
    pub rotation: f64,
}

pub(crate) fn element_quad(editor: &Editor, element: &Element) -> Option<CanvasQuad> {
    let canvas = editor.project.settings.canvas_size;
    let local = editor.local_time(element);
    let visual = element.visual()?;
    let transform = animation::resolve_transform(element.animations.as_ref(), &visual.transform, local);
    let source = match &element.kind {
        ElementKind::Video(_) | ElementKind::Image(_) => {
            let asset = editor.project.media(element.media_id()?)?;
            (asset.width? as f64, asset.height? as f64)
        }
        ElementKind::Sticker(sticker) => (sticker.intrinsic_width.unwrap_or(200.0), sticker.intrinsic_height.unwrap_or(200.0)),
        ElementKind::Graphic(_) => (raster::graphics::DEFAULT_GRAPHIC_SOURCE_SIZE as f64, raster::graphics::DEFAULT_GRAPHIC_SOURCE_SIZE as f64),
        ElementKind::Text(text) => {
            let bounds = raster::text::measure_text(text, &transform, canvas.height);
            return Some(CanvasQuad {
                cx: canvas.width as f64 / 2.0 + bounds.left as f64 + bounds.width as f64 / 2.0,
                cy: canvas.height as f64 / 2.0 + bounds.top as f64 + bounds.height as f64 / 2.0,
                w: bounds.width as f64,
                h: bounds.height as f64,
                rotation: transform.rotate,
            });
        }
        _ => return None,
    };
    let quad = engine::scene::visual_quad(canvas.width, canvas.height, 1.0, &transform, source.0, source.1);
    Some(CanvasQuad { cx: quad.center_x as f64, cy: quad.center_y as f64, w: quad.width as f64, h: quad.height as f64, rotation: quad.rotation_degrees as f64 })
}

/// Where the canvas is drawn inside the preview area: origin and scale.
fn display_rect(area: Bounds<Pixels>, canvas: editor::CanvasSize) -> (Point<Pixels>, f32) {
    let scale = (f32::from(area.size.width) / canvas.width as f32).min(f32::from(area.size.height) / canvas.height as f32);
    let w = canvas.width as f32 * scale;
    let h = canvas.height as f32 * scale;
    let origin = point(area.origin.x + (area.size.width - px(w)) / 2.0, area.origin.y + (area.size.height - px(h)) / 2.0);
    (origin, scale)
}

fn quad_corners(quad: &CanvasQuad, origin: Point<Pixels>, scale: f32) -> [Point<Pixels>; 4] {
    let (sin, cos) = (quad.rotation.to_radians().sin(), quad.rotation.to_radians().cos());
    let corner = |dx: f64, dy: f64| {
        let x = quad.cx + dx * cos - dy * sin;
        let y = quad.cy + dx * sin + dy * cos;
        point(origin.x + px(x as f32 * scale), origin.y + px(y as f32 * scale))
    };
    let (hw, hh) = (quad.w / 2.0, quad.h / 2.0);
    [corner(-hw, -hh), corner(hw, -hh), corner(hw, hh), corner(-hw, hh)]
}

fn rotation_knob(quad: &CanvasQuad, origin: Point<Pixels>, scale: f32) -> Point<Pixels> {
    let (sin, cos) = (quad.rotation.to_radians().sin(), quad.rotation.to_radians().cos());
    let distance = quad.h / 2.0 + 24.0 / scale as f64;
    let x = quad.cx + distance * sin;
    let y = quad.cy - distance * cos;
    point(origin.x + px(x as f32 * scale), origin.y + px(y as f32 * scale))
}

fn inside(quad: &CanvasQuad, canvas_point: (f64, f64)) -> bool {
    let (sin, cos) = (quad.rotation.to_radians().sin(), quad.rotation.to_radians().cos());
    let (dx, dy) = (canvas_point.0 - quad.cx, canvas_point.1 - quad.cy);
    let lx = dx * cos + dy * sin;
    let ly = -dx * sin + dy * cos;
    lx.abs() <= quad.w / 2.0 && ly.abs() <= quad.h / 2.0
}

fn distance(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    let (dx, dy) = (f32::from(a.x - b.x), f32::from(a.y - b.y));
    (dx * dx + dy * dy).sqrt()
}

fn on_mouse_down(this: &mut Workspace, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Workspace>) {
    this.focus_editor(window);
    let Some(area) = this.preview.area.get() else { return };
    let editor = this.editor.read(cx);
    let canvas = editor.project.settings.canvas_size;
    let (origin, scale) = display_rect(area, canvas);
    let canvas_point = (f32::from(event.position.x - origin.x) as f64 / scale as f64, f32::from(event.position.y - origin.y) as f64 / scale as f64);
    // Handles of the selected element first.
    if let Some((track, element)) = editor.primary_selection()
        && let Some(quad) = element_quad(editor, element)
    {
        let r = ElementRef::new(&track.id, &element.id);
        let corners = quad_corners(&quad, origin, scale);
        let center = point(origin.x + px(quad.cx as f32 * scale), origin.y + px(quad.cy as f32 * scale));
        let start = animation::resolve_transform(element.animations.as_ref(), &element.visual().expect("visual").transform, editor.local_time(element));
        let handle = if distance(rotation_knob(&quad, origin, scale), event.position) < 9.0 {
            Some(Handle::Rotate)
        } else if corners.iter().any(|c| distance(*c, event.position) < 9.0) {
            Some(Handle::Scale)
        } else if inside(&quad, canvas_point) {
            Some(Handle::Move)
        } else {
            None
        };
        if let Some(handle) = handle {
            this.preview.drag = Some(PreviewDrag { handle, element: r, start_mouse: event.position, start, center });
            this.editor.update(cx, |editor, _| editor.begin_gesture("Transform"));
            cx.stop_propagation();
            return;
        }
    }
    // Otherwise pick the topmost visible element under the cursor.
    let time = editor.playhead;
    let mut hit = None;
    let tracks = editor.tracks();
    for track in tracks.overlay.iter().chain(std::iter::once(&tracks.main)) {
        if track.is_hidden() {
            continue;
        }
        for element in track.elements.iter().filter(|e| !e.is_hidden() && e.start_time <= time && time < e.end_time()) {
            if let Some(quad) = element_quad(editor, element)
                && inside(&quad, canvas_point)
            {
                hit = Some(ElementRef::new(&track.id, &element.id));
                break;
            }
        }
        if hit.is_some() {
            break;
        }
    }
    let additive = event.modifiers.shift;
    this.editor.update(cx, |editor, cx| match hit {
        Some(r) => editor.select(r, additive, cx),
        None => editor.deselect_all(cx),
    });
}

pub(super) fn on_mouse_move(this: &mut Workspace, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(drag) = this.preview.drag.clone() else { return };
    let Some(area) = this.preview.area.get() else { return };
    let canvas = this.editor.read(cx).project.settings.canvas_size;
    let (_, scale) = display_rect(area, canvas);
    let dx = f32::from(event.position.x - drag.start_mouse.x) as f64 / scale as f64;
    let dy = f32::from(event.position.y - drag.start_mouse.y) as f64 / scale as f64;
    let r = drag.element.clone();
    let start = drag.start;
    let mut values: Vec<(&str, f64)> = Vec::new();
    match drag.handle {
        Handle::Move => {
            let mut x = start.position.x + dx;
            let mut y = start.position.y + dy;
            // Snap to the canvas centre lines.
            let threshold = 6.0 / scale as f64;
            if x.abs() < threshold {
                x = 0.0;
            }
            if y.abs() < threshold {
                y = 0.0;
            }
            values.push((animation::POSITION_X, x.round()));
            values.push((animation::POSITION_Y, y.round()));
        }
        Handle::Scale => {
            let initial = distance(drag.start_mouse, drag.center).max(1.0) as f64;
            let factor = distance(event.position, drag.center) as f64 / initial;
            values.push((animation::SCALE_X, (start.scale_x * factor).max(animation::MIN_TRANSFORM_SCALE)));
            values.push((animation::SCALE_Y, (start.scale_y * factor).max(animation::MIN_TRANSFORM_SCALE)));
        }
        Handle::Rotate => {
            let angle = |p: Point<Pixels>| f32::from(p.y - drag.center.y).atan2(f32::from(p.x - drag.center.x)) as f64;
            let mut degrees = start.rotate + (angle(event.position) - angle(drag.start_mouse)).to_degrees();
            if event.modifiers.shift {
                degrees = (degrees / 15.0).round() * 15.0;
            }
            while degrees > 180.0 {
                degrees -= 360.0;
            }
            while degrees < -180.0 {
                degrees += 360.0;
            }
            values.push((animation::ROTATE, degrees.round()));
        }
    }
    this.editor.update(cx, |editor, cx| {
        for (path, value) in values {
            editor.set_property(&r, path, AnimValue::Number(value), cx);
        }
    });
}

pub(super) fn on_mouse_up(this: &mut Workspace, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Workspace>) {
    if this.preview.drag.take().is_some() {
        this.editor.update(cx, |editor, cx| {
            editor.end_gesture();
            cx.notify();
        });
    }
}

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    if let Some(area) = this.preview.area.get() {
        let (w, h) = (f32::from(area.size.width), f32::from(area.size.height));
        let scale = window.scale_factor();
        this.editor.update(cx, |editor, _| editor.set_preview_area(w * scale, h * scale));
    }
    this.editor.update(cx, |editor, _| editor.preview_drawn = editor.preview_image.is_some());
    let editor = this.editor.read(cx);
    let canvas_size = editor.project.settings.canvas_size;
    let image = editor.preview_image.clone();
    let error = editor.preview_error.clone();
    let playing = editor.is_playing();
    let time = timecode(editor.playhead, editor.fps());
    let total = timecode(editor.duration(), editor.fps());
    let selection_quad = editor.primary_selection().and_then(|(_, element)| element_quad(editor, element));
    let area_cell = this.preview.area.clone();
    let grid = this.preview.grid;
    let ring = colors.ring;
    let guide = colors.muted_foreground.opacity(0.5);
    let overlay = canvas(
        move |bounds, _, _| {
            area_cell.set(Some(bounds));
            bounds
        },
        move |bounds, _, window, _| {
            let (origin, scale) = display_rect(bounds, canvas_size);
            if grid {
                let (w, h) = (canvas_size.width as f32 * scale, canvas_size.height as f32 * scale);
                for i in 1..3 {
                    let x = origin.x + px(w * i as f32 / 3.0);
                    let y = origin.y + px(h * i as f32 / 3.0);
                    window.paint_quad(fill(Bounds::new(point(x, origin.y), size(px(1.), px(h))), guide));
                    window.paint_quad(fill(Bounds::new(point(origin.x, y), size(px(w), px(1.))), guide));
                }
            }
            if let Some(quad) = selection_quad {
                let corners = quad_corners(&quad, origin, scale);
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(corners[0]);
                for corner in &corners[1..] {
                    path.line_to(*corner);
                }
                path.line_to(corners[0]);
                let top_mid = point((corners[0].x + corners[1].x) / 2.0, (corners[0].y + corners[1].y) / 2.0);
                let knob = rotation_knob(&quad, origin, scale);
                path.move_to(top_mid);
                path.line_to(knob);
                if let Ok(path) = path.build() {
                    window.paint_path(path, ring);
                }
                for corner in corners.iter().chain(std::iter::once(&knob)) {
                    window.paint_quad(fill(Bounds::new(point(corner.x - px(4.), corner.y - px(4.)), size(px(8.), px(8.))), ring));
                }
            }
        },
    )
    .absolute()
    .size_full();

    let picture = div()
        .id("preview-area")
        .relative()
        .flex_1()
        .min_h(px(0.))
        .m(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, cx.listener(on_mouse_down))
        .child(match image {
            Some(image) => img(image).size_full().object_fit(ObjectFit::Contain).into_any_element(),
            None => div().text_color(colors.muted_foreground).child(error.unwrap_or_else(|| "Rendering…".into())).into_any_element(),
        })
        .child(overlay);

    let advanced = this.mode.advanced();
    let play = div()
        .id("play")
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(colors.primary)
        .cursor_pointer()
        .hover(|s| s.bg(colors.primary.opacity(0.88)))
        // The icon swaps with a quick fade.
        .child(motion::fade_in(icons::icon(if playing { Icon::Pause } else { Icon::Play }, 15.0, colors.primary_foreground), if playing { "play-icon-pause" } else { "play-icon-play" }, motion::FAST))
        .tooltip(motion::tooltip("Play / pause (Space)"))
        .on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.toggle_play(cx))));
    let controls = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(44.))
        .px(px(12.))
        .child(div().flex_1().flex().child(div().text_xs().font_family("monospace").child(time).child(div().text_color(colors.muted_foreground).child(format!(" / {total}"))).flex()))
        .child(icons::tool_button("goto-start", Icon::SkipStart, "Go to start (Home)", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.seek(editor::MediaTime::ZERO, cx)))))
        .when(advanced, |d| d.child(icons::tool_button("frame-back", Icon::FrameBack, "Previous frame (←)", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.step_frames(-1, cx))))))
        .child(div().mx(px(4.)).child(play))
        .when(advanced, |d| d.child(icons::tool_button("frame-forward", Icon::FrameForward, "Next frame (→)", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.step_frames(1, cx))))))
        .child(icons::tool_button("goto-end", Icon::SkipEnd, "Go to end (End)", false, window).on_click(cx.listener(|this, _, _, cx| {
            this.editor.update(cx, |e, cx| {
                let end = e.duration();
                e.seek(end, cx)
            })
        })))
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(6.))
                .when(advanced, |d| {
                    d.child(icons::tool_button("grid", Icon::Guides, "Rule-of-thirds grid", grid, window).on_click(cx.listener(|this, _, _, cx| {
                        this.preview.grid = !this.preview.grid;
                        cx.notify();
                    })))
                    .child(div().text_xs().text_color(colors.muted_foreground).child(format!("{}×{}", canvas_size.width, canvas_size.height)))
                }),
        );

    div()
        .id("preview-panel")
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(colors.card)
        .child(picture)
        .child(controls)
        .into_any_element()
}
