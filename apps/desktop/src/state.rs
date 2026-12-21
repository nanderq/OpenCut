//! The editor: the open project and everything done to it. Mirrors the web
//! editor's managers (`core/managers/*`): timeline edits go through
//! `editor::timeline`, every change is recorded for undo, and the preview
//! and audio are told about it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use editor::animation::{self, AnimValue, Interpolation};
use editor::history::History;
use editor::timeline::{self, ClipboardItem, Edge, ElementRef, MoveTarget, Placement, RetainSide};
use editor::*;
use engine::AudioSources;
use gpui::{App, AppContext, Context, EventEmitter, RenderImage, Task};
use media::encode::{ExportFormat, Quality};

use crate::playback::Playback;
use crate::preview_worker::{PreviewFrame, PreviewRequest, PreviewWorker};
use crate::storage;

pub(crate) const BASE_PIXELS_PER_SECOND: f64 = 50.0;
/// How long a status message takes to fade out.
pub(crate) const STATUS_FADE: std::time::Duration = std::time::Duration::from_millis(220);
pub(crate) const ZOOM_MIN: f64 = 0.1;
pub(crate) const ZOOM_MAX: f64 = 100.0;
pub(crate) const DEFAULT_ELEMENT_SECONDS: f64 = 5.0;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ExportStatus {
    Idle,
    Running { progress: f32 },
    Done { path: PathBuf },
    Failed { message: String },
    Cancelled,
}

#[derive(Debug, Clone)]
pub(crate) struct ExportSettings {
    pub format: ExportFormat,
    pub quality: Quality,
    pub include_audio: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self { format: ExportFormat::Mp4, quality: Quality::High, include_audio: true }
    }
}

pub(crate) struct Editor {
    pub project: Project,
    pub project_path: PathBuf,
    pub history: History,
    pub dirty: bool,
    pub selection: Vec<ElementRef>,
    /// Selected keyframe: element, property path, key id.
    pub selected_keyframe: Option<(ElementRef, String, String)>,
    pub playhead: MediaTime,
    pub zoom: f64,
    pub scroll_x: f64,
    pub snapping: bool,
    pub ripple: bool,
    /// Premiere's Linked Selection: clicking a clip selects what's linked
    /// to it (its sound or picture), and edits apply to the whole group.
    pub linked_selection: bool,
    pub clipboard: Vec<ClipboardItem>,
    pub thumbnails: HashMap<String, Arc<RenderImage>>,
    pub waveforms: HashMap<String, Arc<Vec<f32>>>,
    /// Files still being probed, and the size of the running import.
    pub importing: usize,
    pub import_total: usize,
    /// Media file sizes in bytes, for sorting and display.
    pub file_sizes: HashMap<String, u64>,
    pub status: Option<(String, bool)>,
    /// Counts status messages so each one animates in on its own.
    pub status_seq: u64,
    /// The current status message is fading out.
    pub status_leaving: bool,
    pub audio: AudioSources,
    pub playback: Playback,
    pub export_settings: ExportSettings,
    pub export_status: ExportStatus,
    export_cancel: Arc<AtomicBool>,
    pub preview_image: Option<Arc<RenderImage>>,
    /// Whether `preview_image` was drawn, and so is held by the GPU too.
    pub preview_drawn: bool,
    pub stale_images: Vec<Arc<RenderImage>>,
    pub preview_error: Option<String>,
    pub preview_size: (u32, u32),
    preview_worker: Option<PreviewWorker>,
    preview_generation: u64,
    gesture: Option<(String, Project)>,
    pub snapshot: Arc<Project>,
    _tasks: Vec<Task<()>>,
    autosave_task: Option<Task<()>>,
    play_task: Option<Task<()>>,
}

fn plural(count: usize, noun: &str) -> String {
    if count == 1 { format!("1 {noun}") } else { format!("{count} {noun}s") }
}

/// Starts probing every path on the background executor at once.
pub(crate) fn spawn_probes(executor: &gpui::BackgroundExecutor, paths: &[PathBuf]) -> Vec<Task<Result<media::MediaInfo, String>>> {
    paths
        .iter()
        .map(|path| {
            let path = path.clone();
            executor.spawn(async move { media::probe(&path).map_err(|error| error.to_string()) })
        })
        .collect()
}

fn asset_from_probe(path: PathBuf, info: media::MediaInfo) -> MediaAsset {
    MediaAsset {
        id: new_id(),
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Media".into()),
        media_type: match info.kind {
            media::MediaKind::Video => MediaType::Video,
            media::MediaKind::Audio => MediaType::Audio,
            media::MediaKind::Image => MediaType::Image,
        },
        path: path.canonicalize().unwrap_or(path).to_string_lossy().into_owned(),
        width: info.width,
        height: info.height,
        duration: info.duration.map(secs),
        fps: info.fps,
        has_audio: info.has_audio,
        animated: info.animated,
    }
}

/// Changes that happen many times a second and affect only part of the
/// window. Anything else is a plain `notify`, which redraws all of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum EditorEvent {
    /// Playback or scrubbing moved the playhead.
    PlayheadMoved,
    /// A new preview picture is ready.
    PreviewFrame,
    /// The timeline was scrolled or zoomed.
    TimelineView,
}

impl EventEmitter<EditorEvent> for Editor {}

fn frame_to_image(frame: media::Frame) -> Arc<RenderImage> {
    let buffer = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra).expect("frame size");
    // GPUI images are BGRA, which the frame already is.
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

impl Editor {
    pub(crate) fn new(mut project: Project, project_path: PathBuf, cx: &mut Context<Self>) -> Self {
        // Projects from the web editor or older builds get V1–V3 / A1–A3.
        for scene in &mut project.scenes {
            scene.tracks.ensure_default_tracks();
        }
        let snapshot = Arc::new(project.clone());
        let audio = AudioSources::new();
        let playback = Playback::new(snapshot.clone(), audio.clone());
        let playhead = project.timeline_view_state.as_ref().map_or(MediaTime::ZERO, |v| v.playhead_time);
        let zoom = project.timeline_view_state.as_ref().map_or(1.0, |v| v.zoom_level).clamp(ZOOM_MIN, ZOOM_MAX);
        let mut editor = Self {
            project,
            project_path,
            history: History::new(),
            dirty: false,
            selection: Vec::new(),
            selected_keyframe: None,
            playhead,
            zoom,
            scroll_x: 0.0,
            snapping: true,
            ripple: false,
            linked_selection: true,
            clipboard: Vec::new(),
            thumbnails: HashMap::new(),
            waveforms: HashMap::new(),
            importing: 0,
            import_total: 0,
            file_sizes: HashMap::new(),
            status: None,
            status_seq: 0,
            status_leaving: false,
            audio,
            playback,
            export_settings: ExportSettings::default(),
            export_status: ExportStatus::Idle,
            export_cancel: Arc::new(AtomicBool::new(false)),
            preview_image: None,
            preview_drawn: false,
            stale_images: Vec::new(),
            preview_error: None,
            preview_size: (960, 540),
            preview_worker: None,
            preview_generation: 0,
            gesture: None,
            snapshot,
            _tasks: Vec::new(),
            autosave_task: None,
            play_task: None,
        };
        editor.start_preview(cx);
        editor.load_media_derivatives(cx);
        editor.request_preview();
        editor
    }

    fn start_preview(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("OPENCUT_NO_PREVIEW").is_some() {
            return;
        }
        let (sender, receiver) = async_channel::unbounded::<Result<PreviewFrame, String>>();
        self.preview_worker = Some(PreviewWorker::spawn(sender));
        let task = cx.spawn(async move |this, cx| {
            while let Ok(result) = receiver.recv().await {
                let Ok(()) = this.update(cx, |editor, cx| {
                    match result {
                        Ok(frame) => {
                            if frame.generation + 64 < editor.preview_generation {
                                return;
                            }
                            let _ = frame.time;
                            let image = frame_to_image(frame.frame);
                            // Pictures never drawn (the window is hidden) have
                            // nothing to release and would only pile up.
                            if let Some(old) = editor.preview_image.replace(image)
                                && std::mem::take(&mut editor.preview_drawn)
                            {
                                editor.stale_images.push(old);
                            }
                            editor.preview_error = None;
                        }
                        Err(error) => editor.preview_error = Some(error),
                    }
                    cx.emit(EditorEvent::PreviewFrame);
                }) else {
                    break;
                };
            }
        });
        self._tasks.push(task);
    }

    pub(crate) fn project_dir(&self) -> Option<PathBuf> {
        self.project_path.parent().map(Path::to_path_buf)
    }

    pub(crate) fn request_preview(&mut self) {
        let Some(worker) = &self.preview_worker else { return };
        self.preview_generation += 1;
        let (width, height) = self.preview_size;
        worker.request(PreviewRequest {
            project: self.snapshot.clone(),
            project_dir: self.project_dir(),
            time: self.playhead,
            width,
            height,
            generation: self.preview_generation,
        });
    }

    /// Sets the size the preview renders at (fitted to the panel, keeping
    /// the canvas aspect ratio).
    pub(crate) fn set_preview_area(&mut self, width: f32, height: f32) {
        let canvas = self.project.settings.canvas_size;
        let scale = (width as f64 / canvas.width as f64).min(height as f64 / canvas.height as f64).min(1.0);
        let size = (((canvas.width as f64 * scale).round() as u32).max(2), ((canvas.height as f64 * scale).round() as u32).max(2));
        if size != self.preview_size {
            self.preview_size = size;
            self.request_preview();
        }
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.snapshot = Arc::new(self.project.clone());
        self.playback.set_project(self.snapshot.clone());
        self.selection.retain(|r| self.project.tracks().element(&r.track_id, &r.element_id).is_some());
        self.dirty = true;
        self.request_preview();
        self.schedule_autosave(cx);
        cx.notify();
    }

    /// Applies an undoable edit. `f` returns whether anything changed.
    pub(crate) fn edit(&mut self, label: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut Project) -> bool) -> bool {
        let before = self.project.clone();
        if f(&mut self.project) {
            for scene in &mut self.project.scenes {
                editor::transitions::prune_transitions(&mut scene.tracks);
            }
            match &self.gesture {
                Some(_) => {}
                None => self.history.record(label, before),
            }
            self.changed(cx);
            true
        } else {
            false
        }
    }

    /// Starts a continuous edit (a drag): changes until `end_gesture` record
    /// one undo step.
    pub(crate) fn begin_gesture(&mut self, label: &str) {
        if self.gesture.is_none() {
            self.gesture = Some((label.to_string(), self.project.clone()));
        }
    }

    pub(crate) fn end_gesture(&mut self) {
        if let Some((label, before)) = self.gesture.take()
            && before != self.project
        {
            self.history.record(label, before);
        }
    }

    pub(crate) fn tracks(&self) -> &SceneTracks {
        self.project.tracks()
    }

    pub(crate) fn fps(&self) -> FrameRate {
        self.project.settings.fps
    }

    pub(crate) fn duration(&self) -> MediaTime {
        self.project.duration()
    }

    pub(crate) fn pixels_per_second(&self) -> f64 {
        BASE_PIXELS_PER_SECOND * self.zoom
    }

    pub(crate) fn set_status(&mut self, message: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        let message = message.into();
        if error {
            log::warn!("{message}");
        } else {
            log::info!("{message}");
        }
        // Errors stay up longer than confirmations.
        let shown = std::time::Duration::from_millis(if error { 6000 } else { 2800 });
        self.status = Some((message, error));
        self.status_seq += 1;
        self.status_leaving = false;
        let seq = self.status_seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(shown).await;
            let still_shown = this.update(cx, |this, cx| {
                let current = this.status_seq == seq;
                if current {
                    this.status_leaving = true;
                    cx.notify();
                }
                current
            });
            if !matches!(still_shown, Ok(true)) {
                return;
            }
            cx.background_executor().timer(STATUS_FADE).await;
            let _ = this.update(cx, |this, cx| {
                if this.status_seq == seq {
                    this.status = None;
                    this.status_leaving = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---------------------------------------------------------------------
    // Saving
    // ---------------------------------------------------------------------

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.autosave_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |editor, cx| editor.save(cx));
        }));
    }

    pub(crate) fn save(&mut self, cx: &mut Context<Self>) {
        self.project.timeline_view_state = Some(TimelineViewState { zoom_level: self.zoom, scroll_left: self.scroll_x, playhead_time: self.playhead });
        match storage::save(&self.project, &self.project_path) {
            Ok(()) => {
                self.dirty = false;
                cx.notify();
            }
            Err(error) => self.set_status(format!("Couldn't save: {error}"), true, cx),
        }
    }

    pub(crate) fn save_as(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let path = if path.extension().is_none() { path.with_extension(storage::EXTENSION) } else { path };
        self.project_path = path;
        self.save(cx);
        self.set_status(format!("Saved to {}", self.project_path.display()), false, cx);
    }

    // ---------------------------------------------------------------------
    // Playback
    // ---------------------------------------------------------------------

    pub(crate) fn is_playing(&self) -> bool {
        self.playback.is_playing()
    }

    pub(crate) fn seek(&mut self, time: MediaTime, cx: &mut Context<Self>) {
        let duration = self.duration();
        let time = time.round_to_frame(self.fps()).unwrap_or(time).clamp(MediaTime::ZERO, duration.max(MediaTime::ZERO));
        self.playhead = time;
        self.playback.seek(time);
        self.request_preview();
        cx.emit(EditorEvent::PlayheadMoved);
    }

    pub(crate) fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.is_playing() {
            self.pause(cx);
        } else {
            self.play(cx);
        }
    }

    pub(crate) fn play(&mut self, cx: &mut Context<Self>) {
        let duration = self.duration();
        if duration <= MediaTime::ZERO {
            return;
        }
        if self.playhead >= duration {
            self.playhead = MediaTime::ZERO;
        }
        self.load_audio(cx);
        self.playback.play(self.playhead);
        let fps = self.fps().as_f64().unwrap_or(30.0);
        let interval = Duration::from_secs_f64(1.0 / fps.clamp(1.0, 120.0));
        self.play_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(interval).await;
                let keep_going = this
                    .update(cx, |editor, cx| {
                        if !editor.playback.is_playing() {
                            return false;
                        }
                        let position = editor.playback.position();
                        let end = editor.duration();
                        if position >= end {
                            editor.playback.pause();
                            editor.playhead = end;
                            editor.request_preview();
                            cx.notify();
                            return false;
                        }
                        // Show the frame at the project fps.
                        editor.playhead = position.floor_to_frame(editor.fps()).unwrap_or(position);
                        editor.request_preview();
                        cx.emit(EditorEvent::PlayheadMoved);
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
        cx.notify();
    }

    pub(crate) fn pause(&mut self, cx: &mut Context<Self>) {
        self.playback.pause();
        self.play_task = None;
        self.playhead = self.playhead.round_to_frame(self.fps()).unwrap_or(self.playhead);
        self.request_preview();
        cx.notify();
    }

    pub(crate) fn step_frames(&mut self, frames: i64, cx: &mut Context<Self>) {
        let ticks = self.fps().ticks_per_frame().unwrap_or(4000);
        let time = MediaTime::from_ticks(self.playhead.as_ticks() + frames * ticks);
        self.pause_if_playing(cx);
        self.seek(time, cx);
    }

    pub(crate) fn step_seconds(&mut self, seconds: f64, cx: &mut Context<Self>) {
        let time = self.playhead + secs(seconds);
        self.pause_if_playing(cx);
        self.seek(time, cx);
    }

    fn pause_if_playing(&mut self, cx: &mut Context<Self>) {
        if self.is_playing() {
            self.pause(cx);
        }
    }

    // ---------------------------------------------------------------------
    // Selection
    // ---------------------------------------------------------------------

    pub(crate) fn is_selected(&self, element_id: &str) -> bool {
        self.selection.iter().any(|r| r.element_id == element_id)
    }

    /// `refs` plus their linked partners while Linked Selection is on.
    pub(crate) fn with_linked(&self, refs: &[ElementRef]) -> Vec<ElementRef> {
        if self.linked_selection { timeline::with_linked(self.tracks(), refs) } else { refs.to_vec() }
    }

    /// Clicks a clip. Its linked partners come along unless `single` (Alt
    /// in Premiere) or Linked Selection is off.
    pub(crate) fn select_clip(&mut self, r: ElementRef, additive: bool, single: bool, cx: &mut Context<Self>) {
        let group = if single { vec![r.clone()] } else { self.with_linked(std::slice::from_ref(&r)) };
        if additive {
            if self.is_selected(&r.element_id) {
                self.selection.retain(|s| !group.contains(s));
            } else {
                self.selection.extend(group.into_iter().filter(|g| !self.selection.contains(g)).collect::<Vec<_>>());
            }
        } else if !self.is_selected(&r.element_id) {
            self.selection = group;
        }
        self.selected_keyframe = None;
        cx.notify();
    }

    pub(crate) fn select(&mut self, r: ElementRef, additive: bool, cx: &mut Context<Self>) {
        self.select_clip(r, additive, false, cx);
    }

    pub(crate) fn select_only(&mut self, refs: Vec<ElementRef>, cx: &mut Context<Self>) {
        self.selection = refs;
        cx.notify();
    }

    pub(crate) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = self.tracks().all_elements().filter(|(t, _)| !t.is_locked()).map(|(t, e)| ElementRef::new(&t.id, &e.id)).collect();
        cx.notify();
    }

    pub(crate) fn deselect_all(&mut self, cx: &mut Context<Self>) {
        self.selection.clear();
        self.selected_keyframe = None;
        cx.notify();
    }

    /// The single selected element, for the inspector.
    pub(crate) fn primary_selection(&self) -> Option<(&Track, &Element)> {
        let r = self.selection.last()?;
        let track = self.tracks().track(&r.track_id)?;
        let element = track.elements.iter().find(|e| e.id == r.element_id)?;
        Some((track, element))
    }

    // ---------------------------------------------------------------------
    // Timeline actions (`actions/use-editor-actions.ts`)
    // ---------------------------------------------------------------------

    fn split_targets(&self) -> Vec<ElementRef> {
        if self.selection.is_empty() { timeline::elements_at_time(self.tracks(), self.playhead) } else { self.selection.clone() }
    }

    pub(crate) fn split(&mut self, retain: RetainSide, cx: &mut Context<Self>) {
        let targets = self.split_targets();
        if targets.is_empty() {
            return;
        }
        let time = self.playhead;
        let ripple = self.ripple;
        let mut right = Vec::new();
        let label = match retain {
            RetainSide::Both => "Split",
            RetainSide::Left => "Split and remove right",
            RetainSide::Right => "Split and remove left",
        };
        self.edit(label, cx, |project| {
            let before = project.tracks().clone();
            right = timeline::split_elements(project.tracks_mut(), &targets, time, retain);
            if retain == RetainSide::Right && ripple {
                // Close the gap the removed left halves left behind.
                for r in &right {
                    let removed_start = before.element(&r.track_id, &targets.iter().find(|t| t.track_id == r.track_id).map(|t| t.element_id.clone()).unwrap_or_default()).map(|e| e.start_time);
                    if let Some(start) = removed_start {
                        timeline::ripple_shift(project.tracks_mut(), &r.track_id, start, time - start);
                    }
                }
            }
            *project.tracks() != before
        });
        if retain == RetainSide::Right
            && ripple
            && let Some(first) = right.first()
            && let Some(element) = self.tracks().element(&first.track_id, &first.element_id)
        {
            let start = element.start_time;
            self.seek(start, cx);
        }
        if retain != RetainSide::Left {
            self.selection.retain(|r| self.project.tracks().element(&r.track_id, &r.element_id).is_some());
        }
    }

    pub(crate) fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if let Some((r, path, key)) = self.selected_keyframe.clone() {
            self.edit("Remove keyframe", cx, |project| {
                let Some(element) = project.tracks_mut().element_mut(&r.track_id, &r.element_id) else { return false };
                element.animations = animation::remove_keyframe(element.animations.as_ref(), &path, &key);
                true
            });
            self.selected_keyframe = None;
            return;
        }
        let refs = self.selection.clone();
        if refs.is_empty() {
            return;
        }
        let ripple = self.ripple;
        self.edit("Delete", cx, |project| {
            timeline::delete_elements(project.tracks_mut(), &refs, ripple);
            true
        });
        self.selection.clear();
    }

    pub(crate) fn copy_selected(&mut self, cx: &mut Context<Self>) {
        self.clipboard = timeline::copy_elements(self.tracks(), &self.selection);
        if !self.clipboard.is_empty() {
            self.set_status(format!("Copied {} element(s)", self.clipboard.len()), false, cx);
        }
    }

    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.clipboard.is_empty() {
            return;
        }
        let items = self.clipboard.clone();
        let at = self.playhead;
        let mut created = Vec::new();
        self.edit("Paste", cx, |project| {
            created = timeline::paste_elements(project.tracks_mut(), &items, at);
            !created.is_empty()
        });
        self.selection = created;
    }

    pub(crate) fn duplicate_selected(&mut self, cx: &mut Context<Self>) {
        let refs = self.selection.clone();
        let mut created = Vec::new();
        self.edit("Duplicate", cx, |project| {
            created = timeline::duplicate_elements(project.tracks_mut(), &refs);
            !created.is_empty()
        });
        if !created.is_empty() {
            self.selection = created;
        }
    }

    pub(crate) fn toggle_selected_hidden(&mut self, cx: &mut Context<Self>) {
        let refs = self.selection.clone();
        self.edit("Toggle visibility", cx, |project| {
            timeline::toggle_hidden(project.tracks_mut(), &refs);
            true
        });
    }

    pub(crate) fn toggle_selected_muted(&mut self, cx: &mut Context<Self>) {
        let refs = self.selection.clone();
        self.edit("Toggle mute", cx, |project| {
            timeline::toggle_muted(project.tracks_mut(), &refs);
            true
        });
    }

    pub(crate) fn toggle_source_audio(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.selection.last().cloned() else { return };
        let has_audio = self
            .tracks()
            .element(&r.track_id, &r.element_id)
            .and_then(|e| e.media_id())
            .and_then(|id| self.project.media(id))
            .is_some_and(|asset| asset.has_audio);
        self.edit("Toggle source audio", cx, |project| timeline::toggle_source_audio(project.tracks_mut(), &r, has_audio));
    }

    pub(crate) fn toggle_bookmark(&mut self, cx: &mut Context<Self>) {
        let time = self.playhead;
        self.edit("Toggle bookmark", cx, |project| {
            let bookmarks = &mut project.scene_mut().bookmarks;
            if let Some(index) = bookmarks.iter().position(|b| b.time == time) {
                bookmarks.remove(index);
            } else {
                bookmarks.push(Bookmark { time, note: None, color: None, duration: None });
                bookmarks.sort_by_key(|b| b.time);
            }
            true
        });
    }

    pub(crate) fn toggle_track_muted(&mut self, track_id: &str, cx: &mut Context<Self>) {
        let id = track_id.to_string();
        self.edit("Toggle track mute", cx, |project| {
            let Some(track) = project.tracks_mut().track_mut(&id) else { return false };
            if !track.can_have_audio() {
                return false;
            }
            track.muted = Some(!track.is_muted());
            true
        });
    }

    pub(crate) fn toggle_track_hidden(&mut self, track_id: &str, cx: &mut Context<Self>) {
        let id = track_id.to_string();
        self.edit("Toggle track visibility", cx, |project| {
            let Some(track) = project.tracks_mut().track_mut(&id) else { return false };
            if !track.can_be_hidden() {
                return false;
            }
            track.hidden = Some(!track.is_hidden());
            true
        });
    }

    pub(crate) fn toggle_track_locked(&mut self, track_id: &str, cx: &mut Context<Self>) {
        let id = track_id.to_string();
        let mut locked = false;
        self.edit("Toggle track lock", cx, |project| {
            let Some(track) = project.tracks_mut().track_mut(&id) else { return false };
            locked = !track.is_locked();
            track.locked = locked.then_some(true);
            true
        });
        if locked {
            self.selection.retain(|r| r.track_id != id);
        }
    }

    pub(crate) fn toggle_track_solo(&mut self, track_id: &str, cx: &mut Context<Self>) {
        let id = track_id.to_string();
        self.edit("Toggle track solo", cx, |project| {
            let Some(track) = project.tracks_mut().track_mut(&id) else { return false };
            track.solo = (!track.is_solo()).then_some(true);
            true
        });
    }

    /// Adds an empty track at an ordered index.
    pub(crate) fn add_track(&mut self, audio: bool, index: usize, cx: &mut Context<Self>) {
        self.edit(if audio { "Add audio track" } else { "Add video track" }, cx, |project| {
            timeline::add_track(project.tracks_mut(), audio, index);
            true
        });
    }

    /// Deletes a track and its clips.
    pub(crate) fn delete_track(&mut self, track_id: &str, cx: &mut Context<Self>) {
        let id = track_id.to_string();
        let label = self.tracks().label(&id).unwrap_or_default();
        if !self.edit("Delete track", cx, |project| timeline::delete_track(project.tracks_mut(), &id)) {
            self.set_status(format!("{label} can't be deleted: V1 stays, and there must be at least one audio track"), true, cx);
            return;
        }
        self.selection.retain(|r| r.track_id != id);
    }

    /// Razor: cuts a clip (and what's linked to it) at `time`.
    pub(crate) fn razor(&mut self, r: &ElementRef, time: MediaTime, cx: &mut Context<Self>) {
        let time = time.round_to_frame(self.fps()).unwrap_or(time);
        let targets = self.with_linked(std::slice::from_ref(r));
        let mut right = Vec::new();
        self.edit("Razor", cx, |project| {
            right = timeline::split_elements(project.tracks_mut(), &targets, time, RetainSide::Both);
            !right.is_empty()
        });
    }

    /// Links the selected clips, or unlinks them if any are linked (Ctrl+L).
    pub(crate) fn toggle_link(&mut self, cx: &mut Context<Self>) {
        let refs = self.selection.clone();
        let any_linked = refs.iter().any(|r| self.tracks().element(&r.track_id, &r.element_id).is_some_and(|e| e.link_id.is_some()));
        if any_linked {
            if self.edit("Unlink", cx, |project| timeline::unlink_elements(project.tracks_mut(), &refs)) {
                self.set_status("Unlinked", false, cx);
            }
        } else if refs.len() < 2 {
            self.set_status("Select two or more clips to link", true, cx);
        } else if self.edit("Link", cx, |project| timeline::link_elements(project.tracks_mut(), &refs)) {
            self.set_status(format!("Linked {} clips", refs.len()), false, cx);
        }
    }

    pub(crate) fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(label) = self.history.undo(&mut self.project) {
            self.changed(cx);
            self.set_status(format!("Undid {label}"), false, cx);
        }
    }

    pub(crate) fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(label) = self.history.redo(&mut self.project) {
            self.changed(cx);
            self.set_status(format!("Redid {label}"), false, cx);
        }
    }

    /// Moves elements (drag on the timeline). Part of a gesture.
    pub(crate) fn move_selection(&mut self, refs: &[ElementRef], target: &MoveTarget, cx: &mut Context<Self>) -> Option<Vec<ElementRef>> {
        let ripple = self.ripple;
        let mut moved = None;
        self.edit("Move", cx, |project| {
            moved = timeline::move_elements(project.tracks_mut(), refs, target, ripple);
            moved.is_some()
        });
        if let Some(moved) = &moved {
            self.selection = moved.clone();
        }
        moved
    }

    pub(crate) fn trim(&mut self, r: &ElementRef, edge: Edge, to: MediaTime, cx: &mut Context<Self>) {
        let fps = self.fps();
        let ripple = self.ripple;
        let linked = self.linked_selection;
        self.edit("Trim", cx, |project| {
            if linked { timeline::trim_linked(project.tracks_mut(), r, edge, to, fps, ripple) } else { timeline::trim_element(project.tracks_mut(), r, edge, to, fps, ripple) }
        });
    }

    pub(crate) fn set_zoom(&mut self, zoom: f64, cx: &mut Context<Self>) {
        self.zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        cx.emit(EditorEvent::TimelineView);
    }

    // ---------------------------------------------------------------------
    // Adding content
    // ---------------------------------------------------------------------

    pub(crate) fn add_element(&mut self, label: &str, element: Element, placement: Placement, cx: &mut Context<Self>) -> Option<ElementRef> {
        let id = element.id.clone();
        let mut track_id = None;
        self.edit(label, cx, |project| {
            track_id = timeline::insert_element(project.tracks_mut(), element, placement);
            track_id.is_some()
        });
        let r = ElementRef::new(track_id?, id);
        self.selection = vec![r.clone()];
        cx.notify();
        Some(r)
    }

    pub(crate) fn element_for_media(&self, asset: &MediaAsset, start: MediaTime) -> Element {
        let duration = match asset.media_type {
            MediaType::Image => secs(DEFAULT_ELEMENT_SECONDS),
            _ => asset.duration.unwrap_or(secs(DEFAULT_ELEMENT_SECONDS)),
        };
        let kind = match asset.media_type {
            MediaType::Video => ElementKind::Video(VideoData {
                media_id: asset.id.clone(),
                volume: None,
                muted: None,
                is_source_audio_enabled: None,
                retime: None,
                visual: Visual::default(),
            }),
            MediaType::Image => ElementKind::Image(ImageData { media_id: asset.id.clone(), visual: Visual::default() }),
            MediaType::Audio => ElementKind::Audio(AudioData {
                source_type: AudioSourceType::Upload,
                media_id: Some(asset.id.clone()),
                source_url: None,
                volume: 0.0,
                muted: None,
                retime: None,
            }),
        };
        let mut element = Element::new(asset.name.clone(), start, duration, kind);
        if asset.media_type != MediaType::Image {
            element.source_duration = Some(duration);
        }
        element
    }

    /// Adds media at the playhead: footage on the lowest free video track
    /// from V1, sound on the first free audio track from A1.
    pub(crate) fn add_media_to_timeline(&mut self, media_id: &str, cx: &mut Context<Self>) {
        let start = self.playhead;
        if let Err(error) = self.place_media(media_id, start, None, cx) {
            self.set_status(error, true, cx);
        }
    }

    /// Drops media at a timeline position (drag from the library).
    pub(crate) fn drop_media(&mut self, media_id: &str, start: MediaTime, track_index: Option<usize>, cx: &mut Context<Self>) {
        if let Err(error) = self.place_media(media_id, start, track_index, cx) {
            self.set_status(error, true, cx);
        }
    }

    /// Puts media on the timeline at `start`, on the track at ordered
    /// `track_index` when given. A video with sound becomes a linked pair:
    /// the picture on a video track and the sound on an audio track (the
    /// dropped-on one if it's an audio track). If the chosen track is
    /// occupied, a new track is made there. Returns the new clips.
    pub(crate) fn place_media(&mut self, media_id: &str, start: MediaTime, track_index: Option<usize>, cx: &mut Context<Self>) -> Result<Vec<ElementRef>, String> {
        let asset = self.project.media(media_id).cloned().ok_or("no media with that id")?;
        let element = self.element_for_media(&asset, start.max(MediaTime::ZERO));
        let element_type = element.element_type();
        let none = BTreeSet::new();
        let target = track_index.and_then(|i| self.tracks().track_at(i).map(|t| (i, t.clone())));
        let placement_for = |element: &Element| match &target {
            Some((_, track)) if !track.is_locked() && track.accepts(element.element_type()) && timeline::is_span_free(track, element.start_time, element.duration, &none) => {
                Placement::Track(track.id.clone())
            }
            Some((index, track)) if track.accepts(element.element_type()) => Placement::NewTrackAt(*index),
            _ => Placement::FirstAvailable,
        };
        let linked_audio = (asset.media_type == MediaType::Video && asset.has_audio).then(|| timeline::audio_for_video(&element)).flatten();
        let mut created = Vec::new();
        match linked_audio {
            Some(audio) => {
                let video_placement = placement_for(&element);
                let audio_track = match (&target, placement_for(&audio)) {
                    (Some((_, track)), Placement::Track(id)) if track.is_audio() => Some(id),
                    _ => None,
                };
                self.edit("Add media", cx, |project| {
                    match timeline::insert_linked_pair(project.tracks_mut(), element, audio, video_placement, audio_track) {
                        Some((v, a)) => {
                            created = vec![v, a];
                            true
                        }
                        None => false,
                    }
                });
            }
            None => {
                let placement = placement_for(&element);
                let id = element.id.clone();
                self.edit("Add media", cx, |project| match timeline::insert_element(project.tracks_mut(), element, placement) {
                    Some(track) => {
                        created = vec![ElementRef::new(track, id)];
                        true
                    }
                    None => false,
                });
            }
        }
        if created.is_empty() {
            return Err(format!("couldn't place {} there ({} track locked or occupied)", asset.name, if element_type == ElementType::Audio { "audio" } else { "video" }));
        }
        self.selection = created.clone();
        cx.notify();
        Ok(created)
    }

    pub(crate) fn add_text(&mut self, cx: &mut Context<Self>) {
        let element = Element::new("Text", self.playhead, secs(DEFAULT_ELEMENT_SECONDS), ElementKind::Text(TextData::default()));
        self.add_element("Add text", element, Placement::FirstAvailable, cx);
    }

    pub(crate) fn add_sticker(&mut self, sticker_id: &str, cx: &mut Context<Self>) {
        let (w, h) = raster::stickers::render_sticker(sticker_id, 32).map(|(_, w, h)| (w, h)).unwrap_or((200.0, 200.0));
        let mut visual = Visual::default();
        // Stickers start small, like the web's sticker insert.
        visual.transform.scale_x = 0.4;
        visual.transform.scale_y = 0.4;
        let name = raster::stickers::catalog().into_iter().find(|s| s.id == sticker_id).map_or(sticker_id.to_string(), |s| s.name);
        let element = Element::new(
            name,
            self.playhead,
            secs(DEFAULT_ELEMENT_SECONDS),
            ElementKind::Sticker(StickerData { sticker_id: sticker_id.into(), intrinsic_width: Some(w), intrinsic_height: Some(h), visual }),
        );
        self.add_element("Add sticker", element, Placement::FirstAvailable, cx);
    }

    pub(crate) fn add_graphic(&mut self, definition_id: &str, cx: &mut Context<Self>) {
        let Some(definition) = raster::graphics::definition(definition_id) else { return };
        let mut visual = Visual::default();
        visual.transform.scale_x = 0.5;
        visual.transform.scale_y = 0.5;
        let element = Element::new(
            definition.name,
            self.playhead,
            secs(DEFAULT_ELEMENT_SECONDS),
            ElementKind::Graphic(GraphicData { definition_id: definition_id.into(), params: raster::graphics::default_params(definition_id), visual }),
        );
        self.add_element("Add graphic", element, Placement::FirstAvailable, cx);
    }

    pub(crate) fn add_adjustment_layer(&mut self, effect_type: &str, cx: &mut Context<Self>) {
        let Some(definition) = params::effect_definition(effect_type) else { return };
        let element = Element::new(
            definition.name,
            self.playhead,
            secs(DEFAULT_ELEMENT_SECONDS),
            ElementKind::Effect(EffectData { effect_type: effect_type.into(), params: params::default_values(&definition.params) }),
        );
        self.add_element("Add adjustment layer", element, Placement::FirstAvailable, cx);
    }

    pub(crate) fn import_subtitles(&mut self, path: &Path, cx: &mut Context<Self>) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let input = match std::fs::read_to_string(path) {
            Ok(input) => input,
            Err(error) => return self.set_status(format!("Couldn't read {name}: {error}"), true, cx),
        };
        let parsed = match subtitles::parse_subtitle_file(&name, &input) {
            Ok(parsed) => parsed,
            Err(error) => return self.set_status(format!("{name}: {error}"), true, cx),
        };
        let canvas = self.project.settings.canvas_size;
        let count = parsed.captions.len();
        let added = self.edit("Import captions", cx, |project| subtitles::insert_captions(project.tracks_mut(), &parsed.captions, canvas).is_some());
        if added {
            let skipped = if parsed.skipped > 0 { format!(", skipped {}", parsed.skipped) } else { String::new() };
            self.set_status(format!("Imported {count} captions from {name}{skipped}"), false, cx);
        } else {
            self.set_status(format!("No captions found in {name}"), true, cx);
        }
    }

    // ---------------------------------------------------------------------
    // Media library
    // ---------------------------------------------------------------------

    /// Imports files and folders: folders are walked for media, subtitle
    /// files become captions, and media already in the library is skipped.
    /// Files are probed in parallel and added as one undo step.
    pub(crate) fn import_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let plan = crate::media_library::plan_import(paths, &self.project.media, storage::EXTENSION);
        for path in &plan.subtitles {
            self.import_subtitles(path, cx);
        }
        let skipped = plan.already_imported.len();
        if plan.media.is_empty() {
            if skipped > 0 {
                self.set_status(format!("Already in the library: {}", plural(skipped, "file")), false, cx);
            } else if plan.subtitles.is_empty() {
                self.set_status("No media found to import", true, cx);
            }
            return;
        }
        self.importing += plan.media.len();
        self.import_total += plan.media.len();
        cx.notify();
        let probes = spawn_probes(cx.background_executor(), &plan.media);
        let task = cx.spawn(async move |this, cx| {
            let mut imported = Vec::new();
            let mut failed = Vec::new();
            for (path, probe) in plan.media.into_iter().zip(probes) {
                match probe.await {
                    Ok(info) => imported.push((path, info)),
                    Err(error) => failed.push(format!("{}: {error}", path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()))),
                }
                let _ = this.update(cx, |editor, cx| {
                    editor.importing -= 1;
                    cx.notify();
                });
            }
            let _ = this.update(cx, |editor, cx| {
                if editor.importing == 0 {
                    editor.import_total = 0;
                }
                let count = imported.len();
                let only_name = (count == 1).then(|| imported[0].0.file_name().map(|n| n.to_string_lossy().into_owned())).flatten();
                editor.add_assets(imported, cx);
                let mut message = match only_name {
                    Some(name) => format!("Imported {name}"),
                    None => format!("Imported {}", plural(count, "file")),
                };
                if skipped > 0 {
                    message.push_str(&format!(", skipped {skipped} already in the library"));
                }
                if !failed.is_empty() {
                    message = format!("{message}; couldn't import {}", failed.join(", "));
                }
                editor.set_status(message, !failed.is_empty(), cx);
            });
        });
        self._tasks.push(task);
    }

    /// Adds probed media as one undo step and returns the new ids in order.
    pub(crate) fn add_assets(&mut self, probed: Vec<(PathBuf, media::MediaInfo)>, cx: &mut Context<Self>) -> Vec<String> {
        if probed.is_empty() {
            return Vec::new();
        }
        let assets: Vec<MediaAsset> = probed.into_iter().map(|(path, info)| asset_from_probe(path, info)).collect();
        let ids = assets.iter().map(|asset| asset.id.clone()).collect();
        let label = if assets.len() == 1 { "Import media".to_string() } else { format!("Import {} files", assets.len()) };
        self.edit(&label, cx, |project| {
            project.media.extend(assets);
            true
        });
        self.load_media_derivatives(cx);
        ids
    }

    pub(crate) fn remove_media(&mut self, media_id: &str, cx: &mut Context<Self>) {
        let id = media_id.to_string();
        self.edit("Remove media", cx, |project| {
            project.media.retain(|asset| asset.id != id);
            for scene in &mut project.scenes {
                timeline::remove_media_elements(&mut scene.tracks, &id);
            }
            true
        });
        self.thumbnails.remove(media_id);
    }

    /// Thumbnails, waveforms and decoded audio for media that lacks them.
    pub(crate) fn load_media_derivatives(&mut self, cx: &mut Context<Self>) {
        let dir = self.project_dir();
        let without_size: Vec<(String, PathBuf)> = self
            .project
            .media
            .iter()
            .filter(|asset| !self.file_sizes.contains_key(&asset.id))
            .map(|asset| (asset.id.clone(), engine::sources::resolve_media_path(asset, dir.as_deref())))
            .collect();
        if !without_size.is_empty() {
            let task = cx.spawn(async move |this, cx| {
                let sizes = cx
                    .background_executor()
                    .spawn(async move { without_size.into_iter().filter_map(|(id, path)| std::fs::metadata(path).ok().map(|m| (id, m.len()))).collect::<Vec<_>>() })
                    .await;
                let _ = this.update(cx, |editor, cx| {
                    editor.file_sizes.extend(sizes);
                    cx.notify();
                });
            });
            self._tasks.push(task);
        }
        let missing: Vec<MediaAsset> = self.project.media.iter().filter(|asset| !self.thumbnails.contains_key(&asset.id)).cloned().collect();
        for asset in missing {
            let dir = dir.clone();
            let task = cx.spawn(async move |this, cx| {
                let thumb_asset = asset.clone();
                let thumb = cx
                    .background_executor()
                    .spawn(async move {
                        let path = engine::sources::resolve_media_path(&thumb_asset, dir.as_deref());
                        if thumb_asset.media_type == MediaType::Audio {
                            return None;
                        }
                        media::thumbnail(&path, 160).ok()
                    })
                    .await;
                let _ = this.update(cx, |editor, cx| {
                    if let Some(frame) = thumb {
                        editor.thumbnails.insert(asset.id.clone(), frame_to_image(frame));
                        cx.notify();
                    }
                });
            });
            self._tasks.push(task);
        }
        self.load_audio(cx);
    }

    fn load_audio(&mut self, cx: &mut Context<Self>) {
        let sources = self.audio.clone();
        let project = self.snapshot.clone();
        let dir = self.project_dir();
        // Playing calls this too, usually with everything there already.
        let drawn: HashSet<String> = self.waveforms.keys().cloned().collect();
        if self.project.media.iter().all(|asset| !asset.has_audio || drawn.contains(&asset.id)) {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            let peaks = cx
                .background_executor()
                .spawn(async move {
                    sources.load_project(&project, dir.as_deref());
                    project
                        .media
                        .iter()
                        .filter(|asset| !drawn.contains(&asset.id))
                        .filter_map(|asset| sources.get(&asset.id).map(|buffer| (asset.id.clone(), Arc::new(buffer.peaks((buffer.duration() * 50.0).ceil() as usize)))))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |editor, cx| {
                for (id, peaks) in peaks {
                    editor.waveforms.entry(id).or_insert(peaks);
                }
                cx.notify();
            });
        });
        self._tasks.push(task);
    }

    // ---------------------------------------------------------------------
    // Inspector edits
    // ---------------------------------------------------------------------

    /// Local time of the playhead in the element, if it's under it.
    pub(crate) fn local_time(&self, element: &Element) -> MediaTime {
        animation::element_local_time(self.playhead, element)
    }

    /// Sets an animatable property. Animated properties get a keyframe at
    /// the playhead (`use-keyframed-number-property.ts`); others change
    /// their base value.
    pub(crate) fn set_property(&mut self, r: &ElementRef, path: &str, value: AnimValue, cx: &mut Context<Self>) {
        let playhead = self.playhead;
        let path = path.to_string();
        self.edit("Change property", cx, |project| {
            let Some(element) = project.tracks_mut().element_mut(&r.track_id, &r.element_id) else { return false };
            let animated = !animation::keyframes_of(element.animations.as_ref(), &path).is_empty();
            if animated {
                let local = animation::element_local_time(playhead, element);
                element.animations = animation::upsert_keyframe(element.animations.as_ref(), &path, local, &value, None);
            } else {
                animation::set_base_value(element, &path, &value);
            }
            true
        });
    }

    /// Adds a keyframe at the playhead, or removes the one there.
    pub(crate) fn toggle_keyframe(&mut self, r: &ElementRef, path: &str, cx: &mut Context<Self>) {
        let playhead = self.playhead;
        let path = path.to_string();
        self.edit("Toggle keyframe", cx, |project| {
            let Some(element) = project.tracks_mut().element_mut(&r.track_id, &r.element_id) else { return false };
            let local = animation::element_local_time(playhead, element);
            if let Some(key) = animation::has_keyframe_at(element.animations.as_ref(), &path, local) {
                element.animations = animation::remove_keyframe(element.animations.as_ref(), &path, &key);
            } else {
                let Some(value) = animation::element_value_at(element, &path, local) else { return false };
                element.animations = animation::upsert_keyframe(element.animations.as_ref(), &path, local, &value, None);
            }
            true
        });
    }

    pub(crate) fn set_keyframe_interpolation(&mut self, r: &ElementRef, path: &str, key: &str, interpolation: Interpolation, cx: &mut Context<Self>) {
        let (path, key) = (path.to_string(), key.to_string());
        self.edit("Change easing", cx, |project| {
            let Some(element) = project.tracks_mut().element_mut(&r.track_id, &r.element_id) else { return false };
            element.animations = animation::set_keyframe_interpolation(element.animations.as_ref(), &path, &key, interpolation);
            true
        });
    }

    pub(crate) fn clear_animation(&mut self, r: &ElementRef, path: &str, cx: &mut Context<Self>) {
        let path = path.to_string();
        self.edit("Remove animation", cx, |project| {
            let Some(element) = project.tracks_mut().element_mut(&r.track_id, &r.element_id) else { return false };
            element.animations = animation::clear_property(element.animations.as_ref(), &path);
            true
        });
    }

    /// Edits the element directly (non-animated fields).
    pub(crate) fn update_element(&mut self, r: &ElementRef, label: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut Element)) {
        self.edit(label, cx, |project| {
            let Some(element) = project.tracks_mut().element_mut(&r.track_id, &r.element_id) else { return false };
            let before = element.clone();
            f(element);
            *element != before
        });
    }

    /// Adds a transition from `r` into the clip right after it.
    pub(crate) fn add_transition(&mut self, r: &ElementRef, kind: TransitionKind, seconds: f64, cx: &mut Context<Self>) -> Result<(), String> {
        let mut result = Ok(());
        self.edit("Add transition", cx, |project| match editor::transitions::add_transition(project.tracks_mut(), &r.track_id, &r.element_id, kind, secs(seconds)) {
            Ok(_) => true,
            Err(error) => {
                result = Err(error);
                false
            }
        });
        if let Err(error) = &result {
            self.set_status(error.clone(), true, cx);
        }
        result
    }

    pub(crate) fn remove_transition(&mut self, transition_id: &str, cx: &mut Context<Self>) {
        let id = transition_id.to_string();
        self.edit("Remove transition", cx, |project| editor::transitions::remove_transition(project.tracks_mut(), &id));
    }

    pub(crate) fn set_speed(&mut self, r: &ElementRef, rate: f64, maintain_pitch: bool, cx: &mut Context<Self>) {
        self.edit("Change speed", cx, |project| timeline::set_rate(project.tracks_mut(), r, rate, maintain_pitch));
    }

    pub(crate) fn update_settings(&mut self, label: &str, cx: &mut Context<Self>, f: impl FnOnce(&mut ProjectSettings)) {
        self.edit(label, cx, |project| {
            let before = project.settings.clone();
            f(&mut project.settings);
            project.settings != before
        });
    }

    // Scenes (`core/managers/scenes-manager.ts`, `commands/scene/`).

    pub(crate) fn switch_scene(&mut self, scene_id: &str, cx: &mut Context<Self>) {
        if self.project.scenes.iter().any(|scene| scene.id == scene_id) && self.project.current_scene_id != scene_id {
            let id = scene_id.to_string();
            self.edit("Switch scene", cx, |project| {
                project.current_scene_id = id;
                true
            });
            self.selection.clear();
            self.seek(MediaTime::ZERO, cx);
        }
    }

    pub(crate) fn new_scene(&mut self, cx: &mut Context<Self>) {
        let scene = Scene::new(format!("Scene {}", self.project.scenes.len() + 1), false);
        let id = scene.id.clone();
        self.edit("New scene", cx, |project| {
            project.scenes.push(scene);
            project.current_scene_id = id;
            true
        });
        self.selection.clear();
        self.seek(MediaTime::ZERO, cx);
    }

    pub(crate) fn rename_scene(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.edit("Rename scene", cx, |project| {
            let scene = project.scene_mut();
            if scene.name == name {
                return false;
            }
            scene.name = name;
            true
        });
    }

    /// Deletes the current scene (never the main one).
    pub(crate) fn delete_scene(&mut self, cx: &mut Context<Self>) {
        if self.project.scene().is_main {
            self.set_status("The main scene can't be deleted", true, cx);
            return;
        }
        self.edit("Delete scene", cx, |project| {
            let id = project.current_scene_id.clone();
            project.scenes.retain(|scene| scene.id != id);
            project.current_scene_id = project.scenes.iter().find(|s| s.is_main).unwrap_or(&project.scenes[0]).id.clone();
            true
        });
        self.selection.clear();
    }

    pub(crate) fn rename_project(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        self.edit("Rename project", cx, |project| {
            if project.metadata.name == name {
                return false;
            }
            project.metadata.name = name;
            true
        });
    }

    // ---------------------------------------------------------------------
    // Export
    // ---------------------------------------------------------------------

    pub(crate) fn default_export_path(&self) -> PathBuf {
        let dir = dirs::video_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir);
        let name: String = self.project.metadata.name.chars().map(|c| if c.is_alphanumeric() || c == ' ' { c } else { '-' }).collect();
        dir.join(format!("{}.{}", name.trim(), self.export_settings.format.extension()))
    }

    pub(crate) fn start_export(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if matches!(self.export_status, ExportStatus::Running { .. }) {
            return;
        }
        self.pause_if_playing(cx);
        let project = self.snapshot.clone();
        let dir = self.project_dir();
        let audio = self.audio.clone();
        let settings = self.export_settings.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.export_cancel = cancel.clone();
        self.export_status = ExportStatus::Running { progress: 0.0 };
        let (progress_tx, progress_rx) = async_channel::unbounded::<f32>();
        let options = engine::export::ExportOptions {
            path: path.clone(),
            format: settings.format,
            quality: settings.quality,
            include_audio: settings.include_audio,
            fps: None,
        };
        log::info!("exporting to {}", path.display());
        let job = cx.background_executor().spawn(async move {
            let mut last = 0.0f32;
            let result = engine::export::export(
                &project,
                dir,
                &audio,
                &options,
                &mut |progress| {
                    if progress - last >= 0.005 || progress >= 1.0 {
                        last = progress;
                        let _ = progress_tx.send_blocking(progress);
                    }
                },
                &cancel,
            );
            drop(progress_tx);
            result
        });
        let progress_task = cx.spawn(async move |this, cx| {
            while let Ok(progress) = progress_rx.recv().await {
                let _ = this.update(cx, |editor, cx| {
                    if let ExportStatus::Running { progress: p } = &mut editor.export_status {
                        *p = progress;
                    }
                    cx.notify();
                });
            }
            let result = job.await;
            let _ = this.update(cx, |editor, cx| {
                editor.export_status = match result {
                    Ok(path) => {
                        log::info!("export finished: {}", path.display());
                        ExportStatus::Done { path }
                    }
                    Err(engine::export::ExportError::Cancelled) => ExportStatus::Cancelled,
                    Err(error) => {
                        log::error!("export failed: {error}");
                        ExportStatus::Failed { message: error.to_string() }
                    }
                };
                cx.notify();
            });
        });
        self._tasks.push(progress_task);
        cx.notify();
    }

    pub(crate) fn cancel_export(&mut self) {
        self.export_cancel.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn new_project_entity(project: Project, path: Option<PathBuf>, cx: &mut App) -> gpui::Entity<Editor> {
    let path = path.unwrap_or_else(|| storage::default_project_path(&project));
    cx.new(|cx| Editor::new(project, path, cx))
}
