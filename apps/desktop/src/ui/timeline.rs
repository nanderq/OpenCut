//! The timeline (`timeline/components/`, `timeline/controllers/`), laid out
//! like Premiere Pro's: video tracks V1 (the main track) and up above a
//! divider, audio tracks A1 and down below it, each with a header (lock,
//! visibility or mute/solo). Clips can be scrubbed, selected (with their
//! linked picture or sound), moved, trimmed, cut with the razor, zoomed and
//! scrolled.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use editor::timeline::{self as ops, Edge, ElementRef, MoveTarget};
use editor::{Element, ElementKind, MediaTime, Project, SceneTracks, Track, secs};
use gpui::{
    AnyElement, Bounds, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder, Pixels, Point,
    ScrollWheelEvent, SharedString, Window, canvas, div, fill, img, point, prelude::*, px, size,
};

use super::assets::DraggedMedia;
use super::icons::{self, Icon};
use super::widgets::toggle_button;
use super::panels::PanelKind;
use super::{MenuEntry, Workspace};
use crate::state::EditorEvent;
use crate::theme::ActiveTheme;

pub(crate) const LABELS_WIDTH: f32 = 150.0;
pub(crate) const RULER_HEIGHT: f32 = 22.0;
pub(crate) const TRACK_GAP: f32 = 2.0;
/// Space between V1 and A1.
const DIVIDER: f32 = 10.0;
const TOP_PADDING: f32 = 2.0;
const EDGE_HANDLE: f32 = 6.0;
/// Clips narrower than this are drawn as plain blocks: there's no room to
/// read a name, and trim handles would cover the clip. It matters zoomed out
/// on a long edit, where GPUI's cost grows with everything drawn.
const MIN_DETAILED_CLIP: f32 = 2.0 * EDGE_HANDLE;

/// Editing tool (Premiere's Tools panel).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Tool {
    /// V: select, move and trim.
    #[default]
    Selection,
    /// C: click a clip to cut it there.
    Razor,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum TrackSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl TrackSize {
    const ALL: [TrackSize; 3] = [TrackSize::Small, TrackSize::Medium, TrackSize::Large];

    fn scale(self) -> f32 {
        match self {
            TrackSize::Small => 0.6,
            TrackSize::Medium => 1.0,
            TrackSize::Large => 1.7,
        }
    }

    fn label(self) -> &'static str {
        match self {
            TrackSize::Small => "S",
            TrackSize::Medium => "M",
            TrackSize::Large => "L",
        }
    }
}

pub(crate) fn track_height(track: &Track, size: TrackSize) -> f32 {
    (if track.is_audio() { 44.0 } else { 52.0 }) * size.scale()
}

/// Each track row's top (from the first track, unscrolled) and height,
/// with the V/A divider after the main track.
fn layout(tracks: &SceneTracks, size: TrackSize) -> Vec<(f32, f32)> {
    let main = tracks.main_index();
    let mut top = 0.0;
    let mut rows = Vec::with_capacity(tracks.len());
    for (index, track) in tracks.ordered().enumerate() {
        let height = track_height(track, size);
        rows.push((top, height));
        top += height + if index == main { DIVIDER } else { TRACK_GAP };
    }
    rows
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
    pub tool: Tool,
    pub size: TrackSize,
    pub scroll_y: f32,
    pub(super) content: Rc<Cell<Option<Bounds<Pixels>>>>,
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
    /// new track would take when `y` is above, between or below the rows.
    fn track_at(&self, y: Pixels, rows: &[(f32, f32)]) -> (usize, bool) {
        let local = f32::from(y - self.content.origin.y) - (RULER_HEIGHT + TOP_PADDING) + self.scroll_y;
        for (index, (top, height)) in rows.iter().enumerate() {
            if local < *top {
                return (index, true);
            }
            if local < top + height {
                return (index, false);
            }
        }
        (rows.len(), true)
    }
}

fn geometry(this: &Workspace, cx: &Context<Workspace>) -> Option<Geometry> {
    let content = this.timeline.content.get()?;
    let editor = this.editor.read(cx);
    Some(Geometry { content, pps: editor.pixels_per_second(), scroll_x: editor.scroll_x, scroll_y: this.timeline.scroll_y })
}

fn rows(this: &Workspace, cx: &Context<Workspace>) -> Vec<(f32, f32)> {
    layout(this.editor.read(cx).tracks(), this.timeline.size)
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
    if this.timeline.tool == Tool::Razor {
        razor(this, r, event.position, cx);
        cx.stop_propagation();
        return;
    }
    let additive = event.modifiers.shift || event.modifiers.control || event.modifiers.platform;
    let r = r.clone();
    let single = event.modifiers.alt;
    this.editor.update(cx, |editor, cx| editor.select_clip(r.clone(), additive, single, cx));
    this.timeline.drag = Some(Drag::Press { element: r, start: event.position });
    cx.stop_propagation();
}

/// Razor tool: cut the clip (and its linked partners) under the mouse,
/// snapping to the playhead and edges.
fn razor(this: &mut Workspace, r: &ElementRef, position: Point<Pixels>, cx: &mut Context<Workspace>) {
    let Some(g) = geometry(this, cx) else { return };
    let mut time = g.time_at(position.x);
    let editor = this.editor.read(cx);
    if editor.snapping {
        let exclude = BTreeSet::from([r.element_id.clone()]);
        let points = ops::snap_points(editor.project.scene(), editor.playhead, &exclude);
        if let Some(snapped) = ops::snap_time(time, &points, snap_threshold(g.pps)) {
            time = snapped;
        }
    }
    let r = r.clone();
    this.editor.update(cx, |editor, cx| editor.razor(&r, time, cx));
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
            let track_rows = layout(origin.tracks(), this.timeline.size);
            let (index, between) = g.track_at(event.position.y, &track_rows);
            let anchor_type = origin.tracks().find_element(&anchor.element_id).map(|(_, e)| e.element_type());
            let compatible = origin.tracks().track_at(index).is_some_and(|t| !t.is_locked() && anchor_type.is_some_and(|ty| t.accepts(ty)));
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
            let track_rows = rows(this, cx);
            let (x0, x1) = (start.x.min(event.position.x), start.x.max(event.position.x));
            let (y0, y1) = (start.y.min(event.position.y), start.y.max(event.position.y));
            let (t0, t1) = (g.time_at(x0), g.time_at(x1));
            let (first, _) = g.track_at(y0, &track_rows);
            let (last, _) = g.track_at(y1, &track_rows);
            this.editor.update(cx, |editor, cx| {
                let mut refs: Vec<ElementRef> = Vec::new();
                for (index, track) in editor.tracks().ordered().enumerate() {
                    if index < first || index > last || track.is_locked() {
                        continue;
                    }
                    for element in &track.elements {
                        if element.start_time < t1 && t0 < element.end_time() {
                            refs.push(ElementRef::new(&track.id, &element.id));
                        }
                    }
                }
                let mut refs = editor.with_linked(&refs);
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
            cx.emit(EditorEvent::TimelineView);
        });
    } else {
        let total: f32 = rows(this, cx).last().map_or(0.0, |(top, height)| top + height + 40.0);
        this.timeline.scroll_y = (this.timeline.scroll_y - dy).clamp(0.0, (total - 120.0).max(0.0));
        this.panels.redraw(&[PanelKind::Timeline], cx);
    }
    cx.stop_propagation();
}

fn on_drop_media(this: &mut Workspace, dragged: &DraggedMedia, window: &mut Window, cx: &mut Context<Workspace>) {
    let Some(g) = geometry(this, cx) else { return };
    let position = window.mouse_position();
    let time = g.time_at(position.x);
    let (index, between) = g.track_at(position.y, &rows(this, cx));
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
        MenuEntry::new("Link / unlink (Ctrl+L)", false, |this, _, cx| this.editor.update(cx, |e, cx| e.toggle_link(cx))),
        MenuEntry::new("Extract / recover audio", false, |this, _, cx| this.editor.update(cx, |e, cx| e.toggle_source_audio(cx))),
        MenuEntry::new("Delete", false, |this, _, cx| this.editor.update(cx, |e, cx| e.delete_selected(cx))),
    ];
    this.open_menu(position, entries, cx);
}

/// Right-click on a track header (Premiere's Add/Delete Tracks).
fn track_menu(this: &mut Workspace, track_id: &str, position: Point<Pixels>, cx: &mut Context<Workspace>) {
    let tracks = this.editor.read(cx).tracks();
    let Some(index) = tracks.index_of(track_id) else { return };
    let Some(track) = tracks.track(track_id) else { return };
    let label = tracks.label(track_id).unwrap_or_default();
    let (audio, locked) = (track.is_audio(), track.is_locked());
    let audio_end = tracks.len();
    let id = track_id.to_string();
    let (lock_id, delete_id) = (id.clone(), id.clone());
    let mut entries = vec![
        MenuEntry::new(if audio { "Add audio track above" } else { "Add video track above" }, false, move |this, _, cx| this.editor.update(cx, |e, cx| e.add_track(audio, index, cx))),
        MenuEntry::new(if audio { "Add audio track below" } else { "Add video track below" }, false, move |this, _, cx| this.editor.update(cx, |e, cx| e.add_track(audio, index + 1, cx))),
    ];
    if audio {
        entries.push(MenuEntry::new("Add video track", false, |this, _, cx| this.editor.update(cx, |e, cx| e.add_track(false, 0, cx))));
    } else {
        entries.push(MenuEntry::new("Add audio track", false, move |this, _, cx| this.editor.update(cx, |e, cx| e.add_track(true, audio_end, cx))));
    }
    entries.push(MenuEntry::new(if locked { format!("Unlock {label}") } else { format!("Lock {label}") }, false, move |this, _, cx| this.editor.update(cx, |e, cx| e.toggle_track_locked(&lock_id, cx))));
    entries.push(MenuEntry::new(format!("Delete {label} and its clips"), false, move |this, _, cx| this.editor.update(cx, |e, cx| e.delete_track(&delete_id, cx))));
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

/// The playhead over the timeline's tracks. It takes no mouse input.
pub(super) fn render_playhead(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let color = window.theme().colors.destructive;
    let editor = this.editor.read(cx);
    let x = (editor.playhead.to_seconds_f64() * editor.pixels_per_second() - editor.scroll_x) as f32;
    let content = this.timeline.content.clone();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let Some(bounds) = content.get() else { return };
            window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                let origin = bounds.origin;
                window.paint_quad(fill(Bounds::new(point(origin.x + px(x), origin.y), size(px(2.), bounds.size.height)), color));
                let mut head = PathBuilder::fill();
                head.move_to(point(origin.x + px(x - 5.), origin.y));
                head.line_to(point(origin.x + px(x + 7.), origin.y));
                head.line_to(point(origin.x + px(x + 1.), origin.y + px(8.)));
                head.line_to(point(origin.x + px(x - 5.), origin.y));
                if let Ok(path) = head.build() {
                    window.paint_path(path, color);
                }
            });
        },
    )
    .size_full()
    .into_any_element()
}

pub(super) fn render(this: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = window.theme().colors;
    let editor = this.editor.read(cx);
    let pps = editor.pixels_per_second();
    let scroll_x = editor.scroll_x;
    let scroll_y = this.timeline.scroll_y;
    let fps = editor.fps();
    let snapping = editor.snapping;
    let ripple = editor.ripple;
    let zoom = editor.zoom;
    let linked_selection = editor.linked_selection;
    let tool = this.timeline.tool;
    let track_size = this.timeline.size;
    let track_rows = layout(editor.tracks(), track_size);
    let main_index = editor.tracks().main_index();
    let labels_text: Vec<String> = editor.tracks().ordered().map(|t| editor.tracks().label(&t.id).unwrap_or_default()).collect();
    let any_solo = editor.tracks().ordered().any(Track::is_solo);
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
    // Until the first draw has measured the panel, assume it's wide.
    let visible_width = this.timeline.content.get().map_or(6000.0, |b| f32::from(b.size.width));
    let content_cell = this.timeline.content.clone();

    // Toolbar. Simple keeps the everyday edits; Advanced adds Premiere's
    // tools, split variants, ripple, linking, tracks and track sizes.
    let advanced = this.mode.advanced();
    let sep = || div().w(px(1.)).h(px(16.)).mx(px(5.)).bg(colors.border);
    let mut toolbar = div().flex().items_center().gap(px(2.)).h(px(38.)).px(px(8.));
    if advanced {
        toolbar = toolbar
            .child(icons::tool_button("tl-tool-select", Icon::Select, "Selection tool (V)", tool == Tool::Selection, window).on_click(cx.listener(|this, _, _, cx| {
                this.timeline.tool = Tool::Selection;
                cx.notify();
            })))
            .child(icons::tool_button("tl-tool-razor", Icon::Razor, "Razor tool (C)", tool == Tool::Razor, window).on_click(cx.listener(|this, _, _, cx| {
                this.timeline.tool = Tool::Razor;
                cx.notify();
            })))
            .child(sep());
    }
    toolbar = toolbar.child(
        icons::icon_label_button("tl-split", Icon::Razor, "Split", false, window)
            .px(px(8.))
            .tooltip(super::motion::tooltip("Split at the playhead (S)"))
            .on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.split(ops::RetainSide::Both, cx)))),
    );
    if advanced {
        toolbar = toolbar
            .child(icons::tool_button("tl-split-left", Icon::SplitLeft, "Split, keep the right side (Q)", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.split(ops::RetainSide::Right, cx)))))
            .child(icons::tool_button("tl-split-right", Icon::SplitRight, "Split, keep the left side (W)", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.split(ops::RetainSide::Left, cx)))))
            .child(icons::tool_button("tl-duplicate", Icon::Duplicate, format!("Duplicate ({})", super::header::shortcut("D")), false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.duplicate_selected(cx)))));
    }
    toolbar = toolbar.child(icons::tool_button("tl-delete", Icon::Delete, "Delete (⌫)", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.delete_selected(cx)))));
    if advanced {
        toolbar = toolbar.child(icons::tool_button("tl-bookmark", Icon::Bookmark, "Bookmark at the playhead (B)", false, window).on_click(cx.listener(|this, _, _, cx| this.editor.update(cx, |e, cx| e.toggle_bookmark(cx)))));
    }
    toolbar = toolbar.child(sep()).child(icons::tool_button("tl-snapping", Icon::Magnet, if snapping { "Snapping on (N)" } else { "Snapping off (N)" }, snapping, window).on_click(cx.listener(|this, _, _, cx| {
        this.editor.update(cx, |e, cx| {
            e.snapping = !e.snapping;
            cx.notify();
        })
    })));
    if advanced {
        toolbar = toolbar
            .child(icons::tool_button("tl-ripple", Icon::Ripple, if ripple { "Ripple editing on" } else { "Ripple editing off" }, ripple, window).on_click(cx.listener(|this, _, _, cx| {
                this.editor.update(cx, |e, cx| {
                    e.ripple = !e.ripple;
                    cx.notify();
                })
            })))
            .child(icons::tool_button("tl-linked", if linked_selection { Icon::Link } else { Icon::Unlink }, if linked_selection { "Linked selection on" } else { "Linked selection off" }, linked_selection, window).on_click(cx.listener(|this, _, _, cx| {
                this.editor.update(cx, |e, cx| {
                    e.linked_selection = !e.linked_selection;
                    cx.notify();
                })
            })))
            .child(sep())
            .child(icons::icon_label_button("tl-add-track", Icon::Plus, "Track", false, window).px(px(8.)).child(icons::icon(Icon::ChevronDown, 12.0, colors.muted_foreground)).on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                let entries = vec![
                    MenuEntry::new("Video track", false, |this, _, cx| this.editor.update(cx, |e, cx| e.add_track(false, 0, cx))),
                    MenuEntry::new("Audio track", false, |this, _, cx| {
                        this.editor.update(cx, |e, cx| {
                            let end = e.tracks().len();
                            e.add_track(true, end, cx)
                        })
                    }),
                ];
                this.open_menu(event.position(), entries, cx);
            })));
    }
    toolbar = toolbar.child(div().flex_1());
    if advanced {
        toolbar = toolbar
            .children(TrackSize::ALL.iter().map(|&size| {
                icons::base_text_button(SharedString::from(format!("tl-size-{size:?}")), size.label(), size == track_size, window)
                    .tooltip(super::motion::tooltip(format!("Track height: {}", match size {
                        TrackSize::Small => "small",
                        TrackSize::Medium => "medium",
                        TrackSize::Large => "large",
                    })))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.timeline.size = size;
                        cx.notify();
                    }))
                    .into_any_element()
            }))
            .child(sep());
    }
    let toolbar = toolbar
        .child(icons::tool_button("tl-zoom-out", Icon::ZoomOut, "Zoom out", false, window).on_click(cx.listener(|this, _, _, cx| zoom_by(this, 1.0 / 1.25, cx))))
        .child(div().w(px(44.)).text_center().text_xs().text_color(colors.muted_foreground).child(format!("{:.0}%", zoom * 100.0)))
        .child(icons::tool_button("tl-zoom-in", Icon::ZoomIn, "Zoom in", false, window).on_click(cx.listener(|this, _, _, cx| zoom_by(this, 1.25, cx))))
        .child(icons::base_text_button("tl-fit", "Fit", false, window).tooltip(super::motion::tooltip("Fit the whole edit")).on_click(cx.listener(|this, _, _, cx| {
            let width = this.timeline.content.get().map_or(800.0, |b| f32::from(b.size.width)) as f64;
            let duration = this.editor.read(cx).duration().to_seconds_f64().max(1.0);
            this.animate_zoom((width - 40.0) / (duration * crate::state::BASE_PIXELS_PER_SECOND), None, Some(0.0), cx);
        })));

    // Track headers and rows.
    let origin_top = RULER_HEIGHT + TOP_PADDING - scroll_y;
    let mut labels = div()
        .id("track-headers")
        .w(px(LABELS_WIDTH))
        .flex_none()
        .relative()
        .overflow_hidden()
        .border_r_1()
        .border_color(colors.border)
        .on_scroll_wheel(cx.listener(on_scroll));
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut row_tops = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        let (row_top, height) = track_rows[index];
        let top = origin_top + row_top;
        row_tops.push(top);
        let locked = track.is_locked();
        let audio = track.is_audio();
        let small = track_size == TrackSize::Small;
        let header_button = |id: String, glyph: &'static str, active: bool, window: &mut Window| {
            toggle_button(SharedString::from(id), glyph, active, window).w(px(20.)).px(px(0.)).h(px(18.)).text_size(px(10.))
        };
        let header_icon_button = |id: String, glyph: Icon, active: bool, window: &mut Window| icons::icon_button(SharedString::from(id), glyph, active, window).w(px(20.)).h(px(18.));
        let (lock_id, hide_id, mute_id, solo_id, menu_id) = (track.id.clone(), track.id.clone(), track.id.clone(), track.id.clone(), track.id.clone());
        let name = if index == main_index {
            "Main".to_string()
        } else if track.name == "Video" || track.name == "Audio" || track.name == editor::MAIN_TRACK_NAME {
            String::new()
        } else {
            track.name.clone()
        };
        let mut header = div()
            .id(SharedString::from(format!("track-header-{}", track.id)))
            .absolute()
            .top(px(top))
            .left_0()
            .w_full()
            .h(px(height))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(3.))
            .bg(if audio { colors.chart_3.opacity(0.08) } else { colors.chart_1.opacity(0.08) })
            .when(locked, |d| d.bg(colors.muted.opacity(0.6)))
            .child(
                div()
                    .w(px(26.))
                    .h(px(18.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .text_xs()
                    .font_weight(gpui::FontWeight::BOLD)
                    .bg(if audio { colors.chart_3.opacity(0.35) } else { colors.chart_1.opacity(0.35) })
                    .child(labels_text[index].clone()),
            )
            .child(div().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_size(px(10.)).text_color(colors.muted_foreground).when(!small, |d| d.child(name)))
            // Simple hides lock, unless the track is locked.
            .when(advanced || locked, |d| {
                d.child(header_icon_button(format!("lock-{}", track.id), if locked { Icon::Lock } else { Icon::Unlock }, locked, window).on_click(cx.listener(move |this, _, _, cx| {
                    let id = lock_id.clone();
                    this.editor.update(cx, |e, cx| e.toggle_track_locked(&id, cx));
                })))
            })
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                track_menu(this, &menu_id, event.position, cx);
                cx.stop_propagation();
            }));
        if audio {
            let silenced_by_solo = any_solo && !track.is_solo();
            header = header
                .child(header_button(format!("mute-{}", track.id), "M", track.is_muted(), window).on_click(cx.listener(move |this, _, _, cx| {
                    let id = mute_id.clone();
                    this.editor.update(cx, |e, cx| e.toggle_track_muted(&id, cx));
                })))
                .when(advanced || track.is_solo(), |d| {
                    d.child(header_button(format!("solo-{}", track.id), "S", track.is_solo(), window).when(silenced_by_solo, |b| b.opacity(0.5)).on_click(cx.listener(move |this, _, _, cx| {
                        let id = solo_id.clone();
                        this.editor.update(cx, |e, cx| e.toggle_track_solo(&id, cx));
                    })))
                });
        } else {
            header = header.child(header_icon_button(format!("hide-{}", track.id), if track.is_hidden() { Icon::ViewOff } else { Icon::View }, track.is_hidden(), window).on_click(cx.listener(move |this, _, _, cx| {
                let id = hide_id.clone();
                this.editor.update(cx, |e, cx| e.toggle_track_hidden(&id, cx));
            })));
        }
        labels = labels.child(header);
        if index == main_index {
            // The V/A divider.
            let divider_top = top + height + DIVIDER / 2.0 - 1.0;
            labels = labels.child(div().absolute().left_0().right_0().top(px(divider_top)).h(px(2.)).bg(colors.border));
            rows.push(div().absolute().left_0().right_0().top(px(divider_top)).h(px(2.)).bg(colors.border).into_any_element());
        }
        // Track background row.
        rows.push(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(top))
                .h(px(height))
                .bg(if locked { colors.muted.opacity(0.7) } else { colors.muted.opacity(0.3) })
                .into_any_element(),
        );
        // Elements.
        for element in &track.elements {
            let x = (element.start_time.to_seconds_f64() * pps - scroll_x) as f32;
            let w = (element.duration.to_seconds_f64() * pps).max(2.0) as f32;
            if x + w < -50.0 || x > visible_width {
                continue;
            }
            let selected = selection.contains(&element.id);
            let detailed = w >= MIN_DETAILED_CLIP;
            let r = ElementRef::new(&track.id, &element.id);
            let color = element_color(element, &colors);
            let mut block = div()
                .id(SharedString::from(format!("el-{}", element.id)))
                .absolute()
                .left(px(x))
                .top(px(top))
                .w(px(w))
                .h(px(height))
                .rounded(px(if detailed { 4. } else { 1. }))
                .overflow_hidden()
                .bg(color.opacity(if element.is_hidden() { 0.2 } else { 0.45 }))
                .when(detailed, |d| d.border_1())
                .border_color(if selected { colors.ring } else { color.opacity(0.8) })
                .when(selected, |d| d.border_2())
                .when(locked, |d| d.opacity(0.5))
                .when(!locked && tool == Tool::Selection, |d| d.cursor_grab())
                .when(!locked && tool == Tool::Razor, |d| d.cursor_crosshair());
            // Thumbnail for video and images.
            if let Some(thumb) = element.media_id().and_then(|id| thumbnails.get(id)).filter(|_| detailed && !audio && element.visual().is_some()) {
                block = block.child(img(thumb.clone()).absolute().left_0().top_0().h_full().w(px((height * 16.0 / 9.0).min(w))).object_fit(ObjectFit::Cover).opacity(0.8));
            }
            // Waveform for sound.
            let peaks = element.media_id().filter(|_| detailed && element.has_audio() && audio).and_then(|id| waveforms.get(id).cloned());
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
                            .child(icons::icon(Icon::KeyframeFilled, 10.0, if is_selected { colors.ring } else { colors.foreground }))
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                                let (r, path, key) = (r.clone(), path.clone(), key.clone());
                                this.editor.update(cx, |editor, cx| {
                                    editor.selected_keyframe = Some((r, path, key));
                                    editor.seek(start + time, cx);
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            })),
                    );
                }
            }
            let badge = if element.is_muted() { " (muted)" } else if element.is_hidden() { " (hidden)" } else { "" };
            let speed = element.retime().map(|r| format!(" {:.2}x", r.rate)).unwrap_or_default();
            // Linked clips have underlined names, as in Premiere.
            let linked = element.link_id.is_some();
            if detailed {
                block = block.child(
                    div()
                        .absolute()
                        .left(px(4.))
                        .top(px(2.))
                        .text_size(px(10.))
                        .text_color(colors.foreground)
                        .whitespace_nowrap()
                        .when(linked, |d| d.underline())
                        .child(format!("{}{speed}{badge}", element.name)),
                );
            }
            if !locked {
                let (r_down, r_left, r_right, r_menu) = (r.clone(), r.clone(), r.clone(), r.clone());
                block = block
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        this.focus_editor(window);
                        on_element_down(this, &r_down, event, cx)
                    }))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        element_menu(this, &r_menu, event.position, cx);
                        cx.stop_propagation();
                    }));
                if detailed && tool == Tool::Selection {
                    block = block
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
                }
            }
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
    }
    let _ = media;

    // Ruler, snap line, bookmarks and box selection, painted.
    let ruler_bg = colors.card;
    let tick = colors.muted_foreground;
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
        .size_full()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .overflow_hidden()
        .bg(colors.card)
        .child(toolbar)
        .child(div().h(px(1.)).bg(colors.border))
        .child(div().flex().flex_1().min_h(px(0.)).child(labels).child(content))
        .into_any_element()
}

/// Zooms by `factor` around the middle of the visible timeline, animated.
pub(super) fn zoom_by(this: &mut Workspace, factor: f64, cx: &mut Context<Workspace>) {
    let editor = this.editor.read(cx);
    // Chain presses: zoom from where the running animation is heading.
    let from = this.zoom_target().unwrap_or(editor.zoom);
    let width = this.timeline.content.get().map_or(800.0, |b| f32::from(b.size.width)) as f64;
    let middle = width / 2.0;
    let anchor = (editor.scroll_x + middle) / editor.pixels_per_second();
    this.animate_zoom(from * factor, Some((anchor, middle)), None, cx);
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
