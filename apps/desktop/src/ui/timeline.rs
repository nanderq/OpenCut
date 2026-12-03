//! The timeline (`timeline/components/`, `timeline/controllers/`): ruler,
//! tracks and elements, with scrubbing, selection, drag-to-move (snapping,
//! between tracks), trimming, zoom and scrolling.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use editor::timeline::{self as ops, Edge, ElementRef, MoveTarget};
use editor::{Element, ElementKind, MediaTime, Project, TrackType, secs};
use gpui::{
    AnyElement, Bounds, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder, Pixels, Point,
    ScrollWheelEvent, SharedString, Window, canvas, div, fill, img, point, prelude::*, px, size,
};

use super::assets::DraggedMedia;
use super::widgets::{icon_button, toggle_button};
use super::{MenuEntry, Workspace};
use crate::theme::ActiveTheme;

pub(crate) const LABELS_WIDTH: f32 = 112.0;
pub(crate) const RULER_HEIGHT: f32 = 22.0;
pub(crate) const TRACK_GAP: f32 = 6.0;
const TOP_PADDING: f32 = 2.0;
const EDGE_HANDLE: f32 = 6.0;

pub(crate) fn track_height(track_type: TrackType) -> f32 {
    match track_type {
        TrackType::Video => 65.0,
        TrackType::Audio => 50.0,
        TrackType::Text | TrackType::Graphic | TrackType::Effect => 25.0,
    }
}

#[derive(Clone)]
pub(crate) enum Drag {
    Scrub,
    /// Pressed on an element; becomes a move after a few pixels.
    Press { element: ElementRef, start: Point<Pixels> },
    Move { anchor: ElementRef, refs: Vec<ElementRef>, start: Point<Pixels>, origin: Box<Project>, anchor_start: MediaTime, anchor_duration: MediaTime },
    Trim { element: ElementRef, edge: Edge, origin: Box<Project> },
    BoxSelect { start: Point<Pixels>, current: Point<Pixels>, additive: bool },
}

#[derive(Default)]
pub(crate) struct TimelineState {
    pub drag: Option<Drag>,
    pub scroll_y: f32,
    content: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub snap_line: Option<MediaTime>,
}

struct Geometry {
    content: Bounds<Pixels>,
    pps: f64,
    scroll_x: f64,
    scroll_y: f32,
}

impl Geometry {
    fn time_at(&self, x: Pixels) -> MediaTime {
        let seconds = (f32::from(x - self.content.origin.x) as f64 + self.scroll_x) / self.pps;
        secs(seconds.max(0.0))
    }
    /// Ordered track index under `y` (window coordinates), or the index a
    /// new track would take above/below.
    fn track_at(&self, y: Pixels, heights: &[f32]) -> (usize, bool) {
        let mut top = RULER_HEIGHT + TOP_PADDING - self.scroll_y;
        let local = f32::from(y - self.content.origin.y);
        if local < top {
            return (0, true);
        }
        for (index, height) in heights.iter().enumerate() {
            if local < top + height {
                return (index, false);
            }
            top += height + TRACK_GAP;
        }
        (heights.len(), true)
    }
}

fn geometry(this: &Workspace, cx: &Context<Workspace>) -> Option<Geometry> {
    let content = this.timeline.content.get()?;
    let editor = this.editor.read(cx);
    Some(Geometry { content, pps: editor.pixels_per_second(), scroll_x: editor.scroll_x, scroll_y: this.timeline.scroll_y })
}

fn heights(this: &Workspace, cx: &Context<Workspace>) -> Vec<f32> {
    this.editor.read(cx).tracks().ordered().map(|t| track_height(t.track_type)).collect()
}

fn element_color(element: &Element, colors: &crate::theme::SemanticColors) -> Hsla {
    match element.kind {
        ElementKind::Video(_) => colors.chart_1,
        ElementKind::Image(_) => colors.chart_2,
        ElementKind::Audio(_) => colors.chart_3,
        ElementKind::Text(_) => colors.chart_4,
        ElementKind::Sticker(_) | ElementKind::Graphic(_) => colors.chart_5,
        ElementKind::Effect(_) => colors.destructive,
    }
}

// ---------------------------------------------------------------------------
// Interaction
// ---------------------------------------------------------------------------

fn snap_threshold(pps: f64) -> MediaTime {
    secs(ops::SNAP_THRESHOLD_PX / pps)
}

fn on_ruler_down(this: &mut Workspace, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Workspace>) {
    this.focus_editor(window);
    let Some(g) = geometry(this, cx) else { return };
    let time = g.time_at(event.position.x);
    this.timeline.drag = Some(Drag::Scrub);
    this.editor.update(cx, |editor, cx| {
        if editor.is_playing() {
            editor.pause(cx);
        }
        editor.seek(time, cx)
    });
    cx.stop_propagation();
}

fn on_background_down(this: &mut Workspace, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Workspace>) {
    this.focus_editor(window);
    let additive = event.modifiers.shift || event.modifiers.control || event.modifiers.platform;
    if !additive {
        this.editor.update(cx, |editor, cx| editor.deselect_all(cx));
    }
    this.timeline.drag = Some(Drag::BoxSelect { start: event.position, current: event.position, additive });
}

fn on_element_down(this: &mut Workspace, r: &ElementRef, event: &MouseDownEvent, cx: &mut Context<Workspace>) {
    let additive = event.modifiers.shift || event.modifiers.control || event.modifiers.platform;
    let r = r.clone();
    this.editor.update(cx, |editor, cx| editor.select(r.clone(), additive, cx));
    this.timeline.drag = Some(Drag::Press { element: r, start: event.position });
    cx.stop_propagation();
}

fn on_edge_down(this: &mut Workspace, r: &ElementRef, edge: Edge, cx: &mut Context<Workspace>) {
    let origin = Box::new(this.editor.read(cx).project.clone());
    this.editor.update(cx, |editor, cx| {
        editor.select(r.clone(), false, cx);
        editor.begin_gesture("Trim");
    });
    this.timeline.drag = Some(Drag::Trim { element: r.clone(), edge, origin });
    cx.stop_propagation();
}

pub(super) fn on_mouse_move(this: &mut Workspace, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(drag) = this.timeline.drag.clone() else { return };
    if event.pressed_button != Some(MouseButton::Left) {
        return;
    }
    let Some(g) = geometry(this, cx) else { return };
    match drag {
        Drag::Scrub => {
            let time = g.time_at(event.position.x);
            this.editor.update(cx, |editor, cx| editor.seek(time, cx));
        }
        Drag::Press { element, start } => {
            if (f32::from(event.position.x - start.x)).abs() + (f32::from(event.position.y - start.y)).abs() < 4.0 {
                return;
            }
            let editor = this.editor.read(cx);
            let Some(anchor_element) = editor.tracks().element(&element.track_id, &element.element_id) else { return };
            let (anchor_start, anchor_duration) = (anchor_element.start_time, anchor_element.duration);
            let refs = editor.selection.clone();
            let origin = Box::new(editor.project.clone());
            this.editor.update(cx, |editor, _| editor.begin_gesture("Move"));
            this.timeline.drag = Some(Drag::Move { anchor: element, refs, start, origin, anchor_start, anchor_duration });
            on_mouse_move(this, event, _window, cx);
        }
        Drag::Move { anchor, refs, start, origin, anchor_start, anchor_duration } => {
            let mut delta = secs(f32::from(event.position.x - start.x) as f64 / g.pps);
            let exclude: BTreeSet<String> = refs.iter().map(|r| r.element_id.clone()).collect();
            let points = {
                let editor = this.editor.read(cx);
                if editor.snapping { ops::snap_points(origin.scene(), editor.playhead, &exclude) } else { Vec::new() }
            };
            this.timeline.snap_line = None;
            if let Some((snapped_start, line)) = ops::snap_span(anchor_start + delta, anchor_duration, &points, snap_threshold(g.pps)) {
                delta = snapped_start - anchor_start;
                this.timeline.snap_line = Some(line);
            }
            let track_heights: Vec<f32> = origin.tracks().ordered().map(|t| track_height(t.track_type)).collect();
            let (index, between) = g.track_at(event.position.y, &track_heights);
            let anchor_type = origin.tracks().find_element(&anchor.element_id).map(|(_, e)| e.element_type());
            let compatible = origin.tracks().track_at(index).is_some_and(|t| anchor_type.is_some_and(|ty| t.accepts(ty)));
            let target = MoveTarget { delta, anchor: anchor.clone(), target_track_index: index, new_track: between || !compatible };
            this.editor.update(cx, |editor, cx| {
                editor.project = (*origin).clone();
                if editor.move_selection(&refs, &target, cx).is_none() {
                    // Not possible there (overlap): try the same time on the original tracks.
                    editor.project = (*origin).clone();
                    let source_index = origin.tracks().index_of(&anchor.track_id).unwrap_or(0);
                    let fallback = MoveTarget { delta, anchor: anchor.clone(), target_track_index: source_index, new_track: false };
                    if editor.move_selection(&refs, &fallback, cx).is_none() {
                        editor.project = (*origin).clone();
                        editor.selection = refs.clone();
                        cx.notify();
                    }
                }
            });
        }
        Drag::Trim { element, edge, origin } => {
            let mut to = g.time_at(event.position.x);
            let points = {
                let editor = this.editor.read(cx);
                let exclude = BTreeSet::from([element.element_id.clone()]);
                if editor.snapping { ops::snap_points(origin.scene(), editor.playhead, &exclude) } else { Vec::new() }
            };
            this.timeline.snap_line = None;
            if let Some(snapped) = ops::snap_time(to, &points, snap_threshold(g.pps)) {
                to = snapped;
                this.timeline.snap_line = Some(snapped);
            }
            this.editor.update(cx, |editor, cx| {
                editor.project = (*origin).clone();
                editor.trim(&element, edge, to, cx);
                cx.notify();
            });
        }
        Drag::BoxSelect { start, additive, .. } => {
            this.timeline.drag = Some(Drag::BoxSelect { start, current: event.position, additive });
            let track_heights = heights(this, cx);
            let (x0, x1) = (start.x.min(event.position.x), start.x.max(event.position.x));
            let (y0, y1) = (start.y.min(event.position.y), start.y.max(event.position.y));
            let (t0, t1) = (g.time_at(x0), g.time_at(x1));
            let (first, _) = g.track_at(y0, &track_heights);
            let (last, _) = g.track_at(y1, &track_heights);
            this.editor.update(cx, |editor, cx| {
                let mut refs: Vec<ElementRef> = Vec::new();
                for (index, track) in editor.tracks().ordered().enumerate() {
                    if index < first || index > last {
                        continue;
                    }
                    for element in &track.elements {
                        if element.start_time < t1 && t0 < element.end_time() {
                            refs.push(ElementRef::new(&track.id, &element.id));
                        }
                    }
                }
                if additive {
                    for r in std::mem::take(&mut editor.selection) {
                        if !refs.contains(&r) {
                            refs.push(r);
                        }
                    }
                }
                editor.select_only(refs, cx);
            });
        }
    }
    cx.notify();
}

pub(super) fn on_mouse_up(this: &mut Workspace, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(drag) = this.timeline.drag.take() else { return };
    this.timeline.snap_line = None;
    if matches!(drag, Drag::Move { .. } | Drag::Trim { .. }) {
        this.editor.update(cx, |editor, cx| {
            editor.end_gesture();
            cx.notify();
        });
    }
    cx.notify();
}

fn on_scroll(this: &mut Workspace, event: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Workspace>) {
    let delta = event.delta.pixel_delta(window.line_height());
    let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
    if event.modifiers.control || event.modifiers.platform {
        // Zoom around the mouse.
        let Some(g) = geometry(this, cx) else { return };
        let anchor = g.time_at(event.position.x).to_seconds_f64();
        let mouse_x = f32::from(event.position.x - g.content.origin.x) as f64;
        this.editor.update(cx, |editor, cx| {
            let factor = if dy > 0.0 { 1.15 } else { 1.0 / 1.15 };
            editor.set_zoom(editor.zoom * factor, cx);
            editor.scroll_x = (anchor * editor.pixels_per_second() - mouse_x).max(0.0);
        });
    } else if event.modifiers.shift || dx.abs() > dy.abs() {
        let amount = if dx != 0.0 { dx } else { dy };
        this.editor.update(cx, |editor, cx| {
            editor.scroll_x = (editor.scroll_x - amount as f64).max(0.0);
            cx.notify();
        });
    } else {
        let total: f32 = heights(this, cx).iter().map(|h| h + TRACK_GAP).sum();
        this.timeline.scroll_y = (this.timeline.scroll_y - dy).clamp(0.0, (total - 120.0).max(0.0));
        cx.notify();
    }
    cx.stop_propagation();
}

fn on_drop_media(this: &mut Workspace, dragged: &DraggedMedia, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(g) = geometry(this, cx) else { return };
    let position = window.mouse_position();
    let time = g.time_at(position.x);
    let (index, between) = g.track_at(position.y, &heights(this, cx));
    let media_id = dragged.media_id.clone();
    this.editor.update(cx, |editor, cx| editor.drop_media(&media_id, time, (!between).then_some(index), cx));
}

fn element_menu(this: &mut Workspace, r: &ElementRef, position: Point<Pixels>, cx: &mut Context<Workspace>) {
    if !this.editor.read(cx).is_selected(&r.element_id) {
        let r = r.clone();
        this.editor.update(cx, |editor, cx| editor.select(r, false, cx));
    }
    let entries = vec![
        MenuEntry::new("Split at playhead (S)", false, |this, _, cx| this.editor.update(cx, |e, cx| e.split(ops::RetainSide::Both, cx))),
        MenuEntry::new("Copy (Ctrl+C)", false, |this, _, cx| this.editor.update(cx, |e, cx| e.copy_selected(cx))),
        MenuEntry::new("Paste at playhead (Ctrl+V)", false, |this, _, cx| this.editor.update(cx, |e, cx| e.paste(cx))),
        MenuEntry::new("Duplicate (Ctrl+D)", false, |this, _, cx| this.editor.update(cx, |e, cx| e.duplicate_selected(cx))),
        MenuEntry::new("Mute / unmute", false, |this, _, cx| this.editor.update(cx, |e, cx| e.toggle_selected_muted(cx))),
        MenuEntry::new("Show / hide", false, |this, _, cx| this.editor.update(cx, |e, cx| e.toggle_selected_hidden(cx))),
        MenuEntry::new("Extract / recover audio", false, |this, _, cx| this.editor.update(cx, |e, cx| e.toggle_source_audio(cx))),
        MenuEntry::new("Delete", false, |this, _, cx| this.editor.update(cx, |e, cx| e.delete_selected(cx))),
    ];
    this.open_menu(position, entries, cx);
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn ruler_interval(pps: f64) -> (f64, usize) {
    const STEPS: [f64; 14] = [0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0];
    let interval = STEPS.iter().copied().find(|step| step * pps >= 70.0).unwrap_or(3600.0);
    (interval, 5)
}

fn format_ruler(seconds: f64) -> String {
    let whole = seconds.floor() as u64;
    if seconds.fract() > 1e-6 { format!("{}:{:04.1}", whole / 60, seconds % 60.0) } else { format!("{}:{:02}", whole / 60, whole % 60) }
}

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let editor = this.editor.read(cx);
    let pps = editor.pixels_per_second();
    let scroll_x = editor.scroll_x;
    let scroll_y = this.timeline.scroll_y;
    let playhead = editor.playhead;
    let fps = editor.fps();
    let snapping = editor.snapping;
    let ripple = editor.ripple;
    let zoom = editor.zoom;
    let tracks: Vec<editor::Track> = editor.tracks().ordered().cloned().collect();
    let bookmarks: Vec<MediaTime> = editor.project.scene().bookmarks.iter().map(|b| b.time).collect();
    let selection: BTreeSet<String> = editor.selection.iter().map(|r| r.element_id.clone()).collect();
    let selected_keyframe = editor.selected_keyframe.clone();
    let thumbnails = editor.thumbnails.clone();
    let waveforms = editor.waveforms.clone();
    let media = editor.project.media.clone();
    let snap_line = this.timeline.snap_line;
    let box_select = match &this.timeline.drag {
        Some(Drag::BoxSelect { start, current, .. }) => Some((*start, *current)),
        _ => None,
    };
    let content_cell = this.timeline.content.clone();

    // Toolbar (`timeline/components/index.tsx`).
    let toolbar = div()
        .flex()
        .items_center()
        .gap(px(3.))
        .h(px(32.))
        .px(px(8.))
        .border_b_1()
        .border_color(colors.border)
        .child(icon_button("tl-split", "✂", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.split(ops::RetainSide::Both, cx)))))
        .child(icon_button("tl-split-left", "⇤", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.split(ops::RetainSide::Right, cx)))))
        .child(icon_button("tl-split-right", "⇥", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.split(ops::RetainSide::Left, cx)))))
        .child(icon_button("tl-duplicate", "Dup", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.duplicate_selected(cx)))))
        .child(icon_button("tl-delete", "Del", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.delete_selected(cx)))))
        .child(icon_button("tl-bookmark", "⚑", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.toggle_bookmark(cx)))))
        .child(div().w(px(8.)))
        .child(toggle_button("tl-snapping", "Snap", snapping, window).on_click(cx.listener(|this, _, _, cx| {
            this.editor.update(cx, |e, cx| {
                e.snapping = !e.snapping;
                cx.notify();
            })
        })))
        .child(toggle_button("tl-ripple", "Ripple", ripple, window).on_click(cx.listener(|this, _, _, cx| {
            this.editor.update(cx, |e, cx| {
                e.ripple = !e.ripple;
                cx.notify();
            })
        })))
        .child(div().flex_1())
        .child(icon_button("tl-zoom-out", "−", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.set_zoom(e.zoom / 1.25, cx)))))
        .child(div().w(px(48.)).text_center().text_xs().child(format!("{:.0}%", zoom * 100.0)))
        .child(icon_button("tl-zoom-in", "+", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.set_zoom(e.zoom * 1.25, cx)))))
        .child(super::widgets::button("tl-fit", "Fit", window).on_click(cx.listener(|this, _, _, cx| {
            let width = this.timeline.content.get().map_or(800.0, |b| f32::from(b.size.width)) as f64;
            this.editor.update(cx, |e, cx| {
                let duration = e.duration().to_seconds_f64().max(1.0);
                e.set_zoom((width - 40.0) / (duration * crate::state::BASE_PIXELS_PER_SECOND), cx);
                e.scroll_x = 0.0;
            })
        })));

    // Track labels.
    let mut labels = div().w(px(LABELS_WIDTH)).flex_none().relative().overflow_hidden().border_r_1().border_color(colors.border);
    let mut top = RULER_HEIGHT + TOP_PADDING - scroll_y;
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut row_tops = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        let height = track_height(track.track_type);
        row_tops.push(top);
        let id = track.id.clone();
        let id_hide = track.id.clone();
        let label = if index == tracks.iter().position(|t| t.track_type == TrackType::Video && t.name == editor::MAIN_TRACK_NAME).unwrap_or(usize::MAX) { "Main".to_string() } else { track.name.clone() };
        labels = labels.child(
            div()
                .absolute()
                .top(px(top))
                .left_0()
                .w_full()
                .h(px(height))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(2.))
                .text_xs()
                .child(div().flex_1().overflow_hidden().child(label))
                .when(track.can_have_audio(), |d| {
                    d.child(toggle_button(SharedString::from(format!("mute-{}", track.id)), if track.is_muted() { "M" } else { "A" }, track.is_muted(), window).w(px(22.)).px(px(0.)).h(px(18.)).on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.editor.update(cx, |e, cx| e.toggle_track_muted(&id, cx));
                    })))
                })
                .when(track.can_be_hidden(), |d| {
                    d.child(toggle_button(SharedString::from(format!("hide-{}", track.id)), if track.is_hidden() { "H" } else { "V" }, track.is_hidden(), window).w(px(22.)).px(px(0.)).h(px(18.)).on_click(cx.listener(move |this, _, _, cx| {
                        let id = id_hide.clone();
                        this.editor.update(cx, |e, cx| e.toggle_track_hidden(&id, cx));
                    })))
                }),
        );
        // Track background row.
        rows.push(div().absolute().left_0().right_0().top(px(top)).h(px(height)).bg(colors.muted.opacity(0.35)).into_any_element());
        // Elements.
        for element in &track.elements {
            let x = (element.start_time.to_seconds_f64() * pps - scroll_x) as f32;
            let w = (element.duration.to_seconds_f64() * pps).max(2.0) as f32;
            if x + w < -50.0 || x > 6000.0 {
                continue;
            }
            let selected = selection.contains(&element.id);
            let r = ElementRef::new(&track.id, &element.id);
            let color = element_color(element, &colors);
            let mut block = div()
                .id(SharedString::from(format!("el-{}", element.id)))
                .absolute()
                .left(px(x))
                .top(px(top))
                .w(px(w))
                .h(px(height))
                .rounded(px(4.))
                .overflow_hidden()
                .bg(color.opacity(if element.is_hidden() { 0.2 } else { 0.45 }))
                .border_1()
                .border_color(if selected { colors.ring } else { color.opacity(0.8) })
                .when(selected, |d| d.border_2())
                .cursor_grab();
            // Thumbnail for video and images.
            if let Some(thumb) = element.media_id().and_then(|id| thumbnails.get(id)).filter(|_| track.track_type == TrackType::Video) {
                block = block.child(img(thumb.clone()).absolute().left_0().top_0().h_full().w(px((height * 16.0 / 9.0).min(w))).object_fit(ObjectFit::Cover).opacity(0.8));
            }
            // Waveform for sound.
            let peaks = element.media_id().filter(|_| element.has_audio() && track.track_type == TrackType::Audio).and_then(|id| waveforms.get(id).cloned());
            if let Some(peaks) = peaks {
                let rate = editor::retime::rate(element.retime());
                let trim = element.trim_start.to_seconds_f64();
                let duration = element.duration.to_seconds_f64();
                let wave_color = colors.foreground.opacity(0.55);
                block = block.child(
                    canvas(|_, _, _| (), move |bounds, _, window, _| paint_waveform(bounds, &peaks, trim, duration, rate, wave_color, window))
                        .absolute()
                        .size_full(),
                );
            }
            // Keyframe diamonds on selected elements.
            if selected && let Some(animations) = &element.animations {
                let mut times: Vec<(String, String, MediaTime)> = Vec::new();
                for path in animations.bindings.keys() {
                    for (key, time) in editor::animation::keyframes_of(Some(animations), path) {
                        times.push((path.clone(), key, time));
                    }
                }
                for (path, key, time) in times {
                    let kx = (time.to_seconds_f64() * pps) as f32 - 5.0;
                    let is_selected = selected_keyframe.as_ref().is_some_and(|(sr, sp, sk)| sr.element_id == element.id && *sp == path && *sk == key);
                    let (r, start) = (r.clone(), element.start_time);
                    block = block.child(
                        div()
                            .id(SharedString::from(format!("kf-{}-{path}-{key}", element.id)))
                            .absolute()
                            .left(px(kx))
                            .bottom(px(1.))
                            .w(px(10.))
                            .h(px(10.))
                            .text_size(px(10.))
                            .text_color(if is_selected { colors.ring } else { colors.foreground })
                            .child("◆")
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                let (r, path, key) = (r.clone(), path.clone(), key.clone());
                                this.editor.update(cx, |editor, cx| {
                                    editor.selected_keyframe = Some((r, path, key));
                                    editor.seek(start + time, cx);
                                });
                                cx.stop_propagation();
                            })),
                    );
                }
            }
            let badge = if element.is_muted() { " (muted)" } else if element.is_hidden() { " (hidden)" } else { "" };
            let speed = element.retime().map(|r| format!(" {:.2}x", r.rate)).unwrap_or_default();
            let (r_down, r_left, r_right, r_menu) = (r.clone(), r.clone(), r.clone(), r.clone());
            block = block
                .child(div().absolute().left(px(4.)).top(px(2.)).text_size(px(10.)).text_color(colors.foreground).whitespace_nowrap().child(format!("{}{speed}{badge}", element.name)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.focus_editor(window);
                    on_element_down(this, &r_down, event, cx)
                }))
                .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    element_menu(this, &r_menu, event.position, cx);
                    cx.stop_propagation();
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("trim-l-{}", element.id)))
                        .absolute()
                        .left_0()
                        .top_0()
                        .h_full()
                        .w(px(EDGE_HANDLE))
                        .cursor_ew_resize()
                        .hover(|s| s.bg(gpui::white().opacity(0.4)))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                            this.focus_editor(window);
                            on_edge_down(this, &r_left, Edge::Start, cx)
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("trim-r-{}", element.id)))
                        .absolute()
                        .right_0()
                        .top_0()
                        .h_full()
                        .w(px(EDGE_HANDLE))
                        .cursor_ew_resize()
                        .hover(|s| s.bg(gpui::white().opacity(0.4)))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, window, cx| {
                            this.focus_editor(window);
                            on_edge_down(this, &r_right, Edge::End, cx)
                        })),
                );
            rows.push(block.into_any_element());
        }
        // Transition markers across cuts.
        for transition in &track.transitions {
            let Some((_, start, _)) = editor::transitions::window(track, transition) else { continue };
            let x = (start.to_seconds_f64() * pps - scroll_x) as f32;
            let w = (transition.duration.to_seconds_f64() * pps) as f32;
            rows.push(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(top + height - 12.))
                    .w(px(w.max(6.)))
                    .h(px(10.))
                    .rounded(px(3.))
                    .bg(colors.ring.opacity(0.7))
                    .border_1()
                    .border_color(colors.foreground.opacity(0.6))
                    .into_any_element(),
            );
        }
        top += height + TRACK_GAP;
    }
    let _ = media;

    // Ruler, playhead, snap line, bookmarks and box selection, painted.
    let ruler_bg = colors.card;
    let tick = colors.muted_foreground;
    let playhead_color = colors.destructive;
    let snap_color = colors.ring;
    let text_color = colors.muted_foreground;
    let bookmark_color = colors.chart_4;
    let overlay = canvas(
        move |bounds, _, _| {
            content_cell.set(Some(bounds));
            bounds
        },
        move |bounds, _, window, cx| {
            let origin = bounds.origin;
            window.paint_quad(fill(Bounds::new(origin, size(bounds.size.width, px(RULER_HEIGHT))), ruler_bg));
            let (interval, minor) = ruler_interval(pps);
            let first = (scroll_x / pps / interval).floor() * interval;
            let mut t = first;
            let end = (scroll_x + f32::from(bounds.size.width) as f64) / pps;
            let font = window.text_style().font();
            while t <= end + interval {
                let x = (t * pps - scroll_x) as f32;
                window.paint_quad(fill(Bounds::new(point(origin.x + px(x), origin.y + px(8.)), size(px(1.), px(14.))), tick));
                for m in 1..minor {
                    let mx = x + (interval * pps) as f32 * m as f32 / minor as f32;
                    window.paint_quad(fill(Bounds::new(point(origin.x + px(mx), origin.y + px(16.)), size(px(1.), px(6.))), tick.opacity(0.5)));
                }
                let label: SharedString = format_ruler(t.max(0.0)).into();
                let run = gpui::TextRun { len: label.len(), font: font.clone(), color: text_color, background_color: None, underline: None, strikethrough: None };
                let line = window.text_system().shape_line(label, px(9.), &[run], None);
                let _ = line.paint(point(origin.x + px(x + 3.), origin.y), px(10.), window, cx);
                t += interval;
            }
            for bookmark in &bookmarks {
                let x = (bookmark.to_seconds_f64() * pps - scroll_x) as f32;
                window.paint_quad(fill(Bounds::new(point(origin.x + px(x - 3.), origin.y), size(px(6.), px(8.))), bookmark_color));
            }
            if let Some(time) = snap_line {
                let x = (time.to_seconds_f64() * pps - scroll_x) as f32;
                window.paint_quad(fill(Bounds::new(point(origin.x + px(x), origin.y), size(px(1.), bounds.size.height)), snap_color));
            }
            let x = (playhead.to_seconds_f64() * pps - scroll_x) as f32;
            window.paint_quad(fill(Bounds::new(point(origin.x + px(x), origin.y), size(px(2.), bounds.size.height)), playhead_color));
            let mut head = PathBuilder::fill();
            head.move_to(point(origin.x + px(x - 5.), origin.y));
            head.line_to(point(origin.x + px(x + 7.), origin.y));
            head.line_to(point(origin.x + px(x + 1.), origin.y + px(8.)));
            head.line_to(point(origin.x + px(x - 5.), origin.y));
            if let Ok(path) = head.build() {
                window.paint_path(path, playhead_color);
            }
            if let Some((a, b)) = box_select {
                let bounds = Bounds::from_corners(point(a.x.min(b.x), a.y.min(b.y)), point(a.x.max(b.x), a.y.max(b.y)));
                window.paint_quad(fill(bounds, snap_color.opacity(0.15)));
            }
        },
    )
    .absolute()
    .size_full();

    let ruler_hit = div()
        .id("ruler")
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(px(RULER_HEIGHT))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, cx.listener(on_ruler_down));

    let content = div()
        .id("timeline-content")
        .relative()
        .flex_1()
        .min_w(px(0.))
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, cx.listener(on_background_down))
        .on_scroll_wheel(cx.listener(on_scroll))
        .on_drop(cx.listener(on_drop_media))
        .children(rows)
        .child(overlay)
        .child(ruler_hit);

    let _ = (fps, row_tops);
    div()
        .id("timeline-panel")
        .h(px(300.))
        .flex_none()
        .flex()
        .flex_col()
        .bg(colors.card)
        .child(toolbar)
        .child(div().flex().flex_1().min_h(px(0.)).child(labels).child(content))
        .into_any_element()
}

fn paint_waveform(bounds: Bounds<Pixels>, peaks: &Arc<Vec<f32>>, trim: f64, duration: f64, rate: f64, color: Hsla, window: &mut Window) {
    let width = f32::from(bounds.size.width).max(1.0) as usize;
    let height = f32::from(bounds.size.height);
    let per_second = 50.0;
    let mid = bounds.origin.y + px(height / 2.0);
    for x in (0..width).step_by(2) {
        let t = trim + (x as f64 / width as f64) * duration * rate;
        let index = (t * per_second) as usize;
        let Some(peak) = peaks.get(index) else { break };
        let h = (peak.min(1.0) * height * 0.9).max(1.0);
        window.paint_quad(fill(Bounds::new(point(bounds.origin.x + px(x as f32), mid - px(h / 2.0)), size(px(1.5), px(h))), color));
    }
}
