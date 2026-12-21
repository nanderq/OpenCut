//! Timeline edit operations, ported from `apps/web/src/commands/timeline/`,
//! `timeline/placement/`, `ripple/` and `timeline/snapping/`. Each function
//! takes the scene's tracks and edits them in place; undo is handled by
//! `history` snapshots.

use std::collections::{BTreeMap, BTreeSet};

use time::{FrameRate, MediaTime};

use crate::animation;
use crate::model::*;
use crate::retime;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementRef {
    pub track_id: String,
    pub element_id: String,
}

impl ElementRef {
    pub fn new(track_id: impl Into<String>, element_id: impl Into<String>) -> Self {
        Self { track_id: track_id.into(), element_id: element_id.into() }
    }
}

// ---------------------------------------------------------------------------
// Placement
// ---------------------------------------------------------------------------

fn overlaps(a_start: MediaTime, a_end: MediaTime, b_start: MediaTime, b_end: MediaTime) -> bool {
    a_start < b_end && b_start < a_end
}

/// Whether `[start, start + duration)` is free on `track`, ignoring
/// elements in `exclude`.
pub fn is_span_free(track: &Track, start: MediaTime, duration: MediaTime, exclude: &BTreeSet<String>) -> bool {
    let end = start + duration;
    track
        .elements
        .iter()
        .filter(|element| !exclude.contains(&element.id))
        .all(|element| !overlaps(start, end, element.start_time, element.end_time()))
}

#[derive(Debug, Clone)]
pub enum Placement {
    /// First compatible track with room, else a new track at the top of its
    /// section.
    FirstAvailable,
    /// This track, if compatible and free.
    Track(String),
    /// A new track inserted at this ordered index.
    NewTrackAt(usize),
}

/// The kind of track an element type goes on: audio, or a (generic,
/// Premiere-style) video track for everything visual.
pub fn track_type_for(element_type: ElementType) -> TrackType {
    if element_type == ElementType::Audio { TrackType::Audio } else { TrackType::Video }
}

/// Inserts a new empty track at ordered index `index` (clamped into the
/// section that type lives in: video above the main track, audio below).
/// Returns its id.
pub fn insert_track(tracks: &mut SceneTracks, track_type: TrackType, index: usize) -> String {
    let track_type = if track_type == TrackType::Audio { TrackType::Audio } else { TrackType::Video };
    let track = Track::new(track_type, track_type.label());
    let id = track.id.clone();
    if track_type == TrackType::Audio {
        let audio_index = index.saturating_sub(tracks.overlay.len() + 1).min(tracks.audio.len());
        tracks.audio.insert(audio_index, track);
    } else {
        tracks.overlay.insert(index.min(tracks.overlay.len()), track);
    }
    id
}

/// Ordered index where a fresh track of this type goes by default: above
/// the top video track, or below the last audio track.
pub fn default_new_track_index(tracks: &SceneTracks, track_type: TrackType) -> usize {
    if track_type == TrackType::Audio { tracks.len() } else { 0 }
}

/// Ordered track indices to try, in order, for an element of this type:
/// A1 down for sound, V1 up for video and images, and V2 up (then V1) for
/// titles, graphics and adjustment layers, so they land over the footage.
fn search_order(tracks: &SceneTracks, element_type: ElementType) -> Vec<usize> {
    let main = tracks.main_index();
    match element_type {
        ElementType::Audio => (main + 1..tracks.len()).collect(),
        ElementType::Video | ElementType::Image => (0..=main).rev().collect(),
        _ => (0..main).rev().chain(std::iter::once(main)).collect(),
    }
}

/// Places `element` on the timeline. Returns the track it landed on, or
/// `None` if the requested track can't take it (wrong kind, locked, or
/// occupied).
pub fn insert_element(tracks: &mut SceneTracks, mut element: Element, placement: Placement) -> Option<String> {
    let element_type = element.element_type();
    let track_type = track_type_for(element_type);
    let none = BTreeSet::new();
    let track_id = match placement {
        Placement::Track(id) => {
            let track = tracks.track(&id)?;
            if track.is_locked() || !track.accepts(element_type) || !is_span_free(track, element.start_time, element.duration, &none) {
                return None;
            }
            id
        }
        Placement::FirstAvailable => {
            let found = search_order(tracks, element_type)
                .into_iter()
                .filter_map(|index| tracks.track_at(index))
                .find(|track| !track.is_locked() && track.accepts(element_type) && is_span_free(track, element.start_time, element.duration, &none))
                .map(|track| track.id.clone());
            match found {
                Some(id) => id,
                None => insert_track(tracks, track_type, default_new_track_index(tracks, track_type)),
            }
        }
        Placement::NewTrackAt(index) => insert_track(tracks, track_type, index),
    };
    element.start_time = element.start_time.max(MediaTime::ZERO);
    let track = tracks.track_mut(&track_id)?;
    track.elements.push(element);
    track.elements.sort_by_key(|e| e.start_time);
    Some(track_id)
}

/// Places a video and its sound as a linked pair (Premiere's default when
/// a clip with audio goes on the timeline). The picture goes on
/// `video_placement`, the sound on `audio_track` when given and free, else
/// the first free audio track from A1 down.
pub fn insert_linked_pair(
    tracks: &mut SceneTracks,
    mut video: Element,
    mut audio: Element,
    video_placement: Placement,
    audio_track: Option<String>,
) -> Option<(ElementRef, ElementRef)> {
    let link = new_id();
    video.link_id = Some(link.clone());
    audio.link_id = Some(link);
    if let ElementKind::Video(data) = &mut video.kind {
        data.is_source_audio_enabled = Some(false);
    }
    let (video_id, audio_id) = (video.id.clone(), audio.id.clone());
    let video_track = insert_element(tracks, video, video_placement)?;
    let audio_track = audio_track
        .and_then(|id| insert_element(tracks, audio.clone(), Placement::Track(id)))
        .or_else(|| insert_element(tracks, audio, Placement::FirstAvailable));
    match audio_track {
        Some(audio_track) => Some((ElementRef::new(video_track, video_id), ElementRef::new(audio_track, audio_id))),
        None => {
            // Undo the half-placed pair.
            if let Some(track) = tracks.track_mut(&video_track) {
                track.elements.retain(|e| e.id != video_id);
            }
            None
        }
    }
}

/// The audio half for a video element: same source span, as an audio clip.
pub fn audio_for_video(element: &Element) -> Option<Element> {
    let ElementKind::Video(video) = &element.kind else { return None };
    let mut audio = Element::new(
        element.name.clone(),
        element.start_time,
        element.duration,
        ElementKind::Audio(AudioData {
            source_type: AudioSourceType::Upload,
            media_id: Some(video.media_id.clone()),
            source_url: None,
            volume: video.volume.unwrap_or(0.0),
            muted: video.muted,
            retime: video.retime,
        }),
    );
    audio.trim_start = element.trim_start;
    audio.trim_end = element.trim_end;
    audio.source_duration = element.source_duration;
    Some(audio)
}

// ---------------------------------------------------------------------------
// Tracks and links
// ---------------------------------------------------------------------------

/// Adds an empty track of the given kind at an ordered index. Returns its id.
pub fn add_track(tracks: &mut SceneTracks, audio: bool, index: usize) -> String {
    insert_track(tracks, if audio { TrackType::Audio } else { TrackType::Video }, index)
}

/// Deletes a track and everything on it. The main track (V1) stays, and
/// each section keeps at least one track.
pub fn delete_track(tracks: &mut SceneTracks, track_id: &str) -> bool {
    if tracks.is_main(track_id) {
        return false;
    }
    let before = tracks.overlay.len() + tracks.audio.len();
    if tracks.audio.iter().any(|t| t.id == track_id) {
        if tracks.audio.len() <= 1 {
            return false;
        }
        tracks.audio.retain(|t| t.id != track_id);
    } else {
        tracks.overlay.retain(|t| t.id != track_id);
    }
    before != tracks.overlay.len() + tracks.audio.len()
}

/// `refs` plus every element linked to one of them, skipping locked tracks.
pub fn with_linked(tracks: &SceneTracks, refs: &[ElementRef]) -> Vec<ElementRef> {
    let mut out: Vec<ElementRef> = Vec::new();
    for r in refs {
        if !out.contains(r) {
            out.push(r.clone());
        }
        let Some(link) = tracks.element(&r.track_id, &r.element_id).and_then(|e| e.link_id.clone()) else { continue };
        for (track_id, element_id) in tracks.linked(&link) {
            let partner = ElementRef::new(track_id, element_id);
            let locked = tracks.track(&partner.track_id).is_some_and(Track::is_locked);
            if !locked && !out.contains(&partner) {
                out.push(partner);
            }
        }
    }
    out
}

/// Links elements so they edit together. Needs two or more.
pub fn link_elements(tracks: &mut SceneTracks, refs: &[ElementRef]) -> bool {
    if refs.len() < 2 {
        return false;
    }
    let link = new_id();
    for r in refs {
        if let Some(element) = tracks.element_mut(&r.track_id, &r.element_id) {
            element.link_id = Some(link.clone());
        }
    }
    true
}

/// Unlinks elements (and whatever they were linked to).
pub fn unlink_elements(tracks: &mut SceneTracks, refs: &[ElementRef]) -> bool {
    let mut changed = false;
    for r in with_linked(tracks, refs) {
        if let Some(element) = tracks.element_mut(&r.track_id, &r.element_id)
            && element.link_id.take().is_some()
        {
            changed = true;
        }
    }
    changed
}

/// Gives copied elements fresh link ids, keeping copies of linked
/// elements linked to each other but not to the originals.
fn relink_copies(tracks: &mut SceneTracks, created: &[ElementRef]) {
    let mut fresh: BTreeMap<String, String> = BTreeMap::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for r in created {
        if let Some(link) = tracks.element(&r.track_id, &r.element_id).and_then(|e| e.link_id.clone()) {
            *counts.entry(link).or_default() += 1;
        }
    }
    for r in created {
        if let Some(element) = tracks.element_mut(&r.track_id, &r.element_id)
            && let Some(link) = element.link_id.clone()
        {
            // A copy without its partners isn't linked to anything.
            element.link_id = (counts[&link] > 1).then(|| fresh.entry(link).or_insert_with(new_id).clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Delete / ripple
// ---------------------------------------------------------------------------

/// Shifts elements on `track_id` starting at or after `after` left by
/// `amount` (`ripple/shift.ts`).
pub fn ripple_shift(tracks: &mut SceneTracks, track_id: &str, after: MediaTime, amount: MediaTime) {
    if let Some(track) = tracks.track_mut(track_id) {
        for element in &mut track.elements {
            if element.start_time >= after {
                element.start_time = (element.start_time - amount).max(MediaTime::ZERO);
            }
        }
    }
}

/// Deletes elements. With `ripple`, later elements on the same track move
/// left to close each gap.
pub fn delete_elements(tracks: &mut SceneTracks, refs: &[ElementRef], ripple: bool) {
    let mut removed: Vec<(String, MediaTime, MediaTime)> = Vec::new();
    for r in refs {
        if let Some(track) = tracks.track_mut(&r.track_id)
            && let Some(index) = track.elements.iter().position(|element| element.id == r.element_id)
        {
            let element = track.elements.remove(index);
            removed.push((r.track_id.clone(), element.start_time, element.duration));
        }
    }
    if ripple {
        // Right to left, so earlier shifts don't move later gaps.
        removed.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        for (track_id, start, duration) in removed {
            let free_after = gap_closable(tracks, &track_id, start, duration);
            ripple_shift(tracks, &track_id, start, free_after);
        }
    }
    tracks.ensure_default_tracks();
}

/// How far elements after a removed span can move left without overlapping
/// what's before it.
fn gap_closable(tracks: &SceneTracks, track_id: &str, start: MediaTime, duration: MediaTime) -> MediaTime {
    let Some(track) = tracks.track(track_id) else { return duration };
    let previous_end = track
        .elements
        .iter()
        .filter(|element| element.start_time < start)
        .map(Element::end_time)
        .max()
        .unwrap_or(MediaTime::ZERO);
    let next_start = track
        .elements
        .iter()
        .filter(|element| element.start_time >= start)
        .map(|element| element.start_time)
        .min()
        .unwrap_or(start + duration);
    (next_start - previous_end.max(MediaTime::ZERO)).max(MediaTime::ZERO).min(next_start)
}

// ---------------------------------------------------------------------------
// Split
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetainSide {
    Both,
    Left,
    Right,
}

/// Elements under `time` on visible tracks.
pub fn elements_at_time(tracks: &SceneTracks, time: MediaTime) -> Vec<ElementRef> {
    tracks
        .all_elements()
        .filter(|(track, element)| !track.is_locked() && element.start_time < time && time < element.end_time())
        .map(|(track, element)| ElementRef::new(&track.id, &element.id))
        .collect()
}

/// Splits each element at `time` (`split-elements.ts`). Returns refs to the
/// right-hand parts that were created.
pub fn split_elements(tracks: &mut SceneTracks, refs: &[ElementRef], time: MediaTime, retain: RetainSide) -> Vec<ElementRef> {
    let mut right_refs = Vec::new();
    // Right halves of linked elements are linked to each other.
    let mut right_links: BTreeMap<String, String> = BTreeMap::new();
    for r in refs {
        let Some(track) = tracks.track_mut(&r.track_id) else { continue };
        let Some(index) = track.elements.iter().position(|element| element.id == r.element_id) else { continue };
        let element = track.elements[index].clone();
        if time <= element.start_time || time >= element.end_time() {
            continue;
        }
        let relative = time - element.start_time;
        let rate = retime::rate(element.retime());
        let left_source = retime::source_span(relative, rate);
        let total_source = retime::source_span(element.duration, rate);
        let right_source = total_source - left_source;
        let (left_animations, right_animations) = animation::split_animations(element.animations.as_ref(), relative);

        let mut left = element.clone();
        left.duration = relative;
        left.trim_end = element.trim_end + right_source;
        left.animations = left_animations;
        left.name = format!("{} (left)", strip_side(&element.name));

        let mut right = element.clone();
        right.id = new_id();
        right.link_id = element.link_id.as_ref().map(|link| right_links.entry(link.clone()).or_insert_with(new_id).clone());
        right.start_time = time;
        right.duration = element.duration - relative;
        right.trim_start = element.trim_start + left_source;
        right.animations = right_animations;
        right.name = format!("{} (right)", strip_side(&element.name));

        let replacement = match retain {
            RetainSide::Both => vec![left, right.clone()],
            RetainSide::Left => vec![left],
            RetainSide::Right => vec![right.clone()],
        };
        if retain != RetainSide::Left {
            right_refs.push(ElementRef::new(&r.track_id, &right.id));
        }
        track.elements.splice(index..=index, replacement);
    }
    right_refs
}

fn strip_side(name: &str) -> &str {
    name.trim_end_matches(" (left)").trim_end_matches(" (right)")
}

// ---------------------------------------------------------------------------
// Trim
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

/// Minimum element duration: one frame.
pub fn min_duration(fps: FrameRate) -> MediaTime {
    MediaTime::from_ticks(fps.ticks_per_frame().unwrap_or(4000))
}

/// Trims an element edge to the timeline time `to` (`resize-controller.ts`,
/// `group-resize/compute-resize.ts`). Media-backed elements can't extend
/// past their source; others (text, images, graphics) can grow freely.
/// With `ripple`, a changed end shifts later elements on the track.
pub fn trim_element(tracks: &mut SceneTracks, r: &ElementRef, edge: Edge, to: MediaTime, fps: FrameRate, ripple: bool) -> bool {
    let min = min_duration(fps);
    let Some(track) = tracks.track(&r.track_id) else { return false };
    let Some(element) = track.elements.iter().find(|e| e.id == r.element_id) else { return false };
    let rate = retime::rate(element.retime());
    let finite = element.has_finite_source() && element.source_duration.is_some();
    // Neighbours bound the edit so elements never overlap.
    let previous_end = track
        .elements
        .iter()
        .filter(|e| e.id != element.id && e.end_time() <= element.start_time)
        .map(Element::end_time)
        .max()
        .unwrap_or(MediaTime::ZERO);
    let next_start = track
        .elements
        .iter()
        .filter(|e| e.id != element.id && e.start_time >= element.end_time())
        .map(|e| e.start_time)
        .min();
    let mut updated = element.clone();
    let old_end = element.end_time();
    match edge {
        Edge::Start => {
            let mut new_start = to.min(element.end_time() - min).max(previous_end);
            if finite {
                // Can't reveal more source than trimStart holds.
                let max_reveal = retime::timeline_span(element.trim_start, rate);
                new_start = new_start.max(element.start_time - max_reveal);
            }
            let delta = new_start - element.start_time;
            if delta == MediaTime::ZERO {
                return false;
            }
            updated.start_time = new_start;
            updated.duration = element.duration - delta;
            let source_delta = retime::source_span_signed(delta, rate);
            updated.trim_start = (element.trim_start + source_delta).max(MediaTime::ZERO);
            updated.animations = animation::shift_keys(element.animations.as_ref(), delta);
        }
        Edge::End => {
            let mut new_end = to.max(element.start_time + min);
            if let Some(next) = next_start.filter(|_| !ripple) {
                new_end = new_end.min(next);
            }
            if finite {
                let max_extend = retime::timeline_span(element.trim_end, rate);
                new_end = new_end.min(old_end + max_extend);
            }
            let delta = new_end - old_end;
            if delta == MediaTime::ZERO {
                return false;
            }
            updated.duration = element.duration + delta;
            let source_delta = retime::source_span_signed(delta, rate);
            updated.trim_end = (element.trim_end - source_delta).max(MediaTime::ZERO);
            updated.animations = animation::clamp_to_duration(element.animations.as_ref(), updated.duration);
        }
    }
    let new_end = updated.end_time();
    let track_id = r.track_id.clone();
    if let Some(slot) = tracks.element_mut(&r.track_id, &r.element_id) {
        *slot = updated;
    }
    if ripple && edge == Edge::End && new_end != old_end {
        let shift = old_end - new_end;
        if let Some(track) = tracks.track_mut(&track_id) {
            for e in &mut track.elements {
                if e.id != r.element_id && e.start_time >= old_end {
                    e.start_time = (e.start_time - shift).max(MediaTime::ZERO);
                }
            }
        }
    }
    true
}

/// Trims an element and moves the same edge of everything linked to it by
/// the same amount, so a clip's picture and sound stay in sync.
pub fn trim_linked(tracks: &mut SceneTracks, r: &ElementRef, edge: Edge, to: MediaTime, fps: FrameRate, ripple: bool) -> bool {
    let edge_of = |tracks: &SceneTracks, r: &ElementRef| {
        tracks.element(&r.track_id, &r.element_id).map(|e| if edge == Edge::Start { e.start_time } else { e.end_time() })
    };
    let Some(before) = edge_of(tracks, r) else { return false };
    if !trim_element(tracks, r, edge, to, fps, ripple) {
        return false;
    }
    let delta = edge_of(tracks, r).unwrap_or(before) - before;
    for partner in with_linked(tracks, std::slice::from_ref(r)) {
        if &partner == r {
            continue;
        }
        if let Some(edge_time) = edge_of(tracks, &partner) {
            trim_element(tracks, &partner, edge, edge_time + delta, fps, ripple);
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Move
// ---------------------------------------------------------------------------

/// Where a dragged group goes: shift in time, and which ordered track index
/// the anchor element lands on. `new_track` creates a track at that index
/// instead of using an existing one.
#[derive(Debug, Clone)]
pub struct MoveTarget {
    pub delta: MediaTime,
    pub anchor: ElementRef,
    pub target_track_index: usize,
    pub new_track: bool,
}

/// Moves a group of elements (`move-elements.ts`, `group-move/`). Every
/// member shifts by the same time delta and by the same number of tracks as
/// the anchor, when the destination track accepts it and has room. Returns
/// the refs of the moved elements, or `None` if the move isn't possible.
pub fn move_elements(tracks: &mut SceneTracks, refs: &[ElementRef], target: &MoveTarget, ripple: bool) -> Option<Vec<ElementRef>> {
    let anchor_index = tracks.index_of(&target.anchor.track_id)?;
    let anchor_type = tracks.find_element(&target.anchor.element_id)?.1.element_type();
    let anchor_is_audio = anchor_type == ElementType::Audio;
    let moving: BTreeSet<String> = refs.iter().map(|r| r.element_id.clone()).collect();
    // Clamp the delta so nothing starts before zero.
    let earliest = refs
        .iter()
        .filter_map(|r| tracks.element(&r.track_id, &r.element_id))
        .map(|e| e.start_time)
        .min()?;
    let delta = target.delta.max(MediaTime::ZERO - earliest);

    let mut new_track_id = None;
    if target.new_track {
        new_track_id = Some(insert_track(tracks, track_type_for(anchor_type), target.target_track_index));
    }
    let anchor_index_now = tracks.index_of(&target.anchor.track_id)?;
    let shift_rows = target.target_track_index as isize - anchor_index as isize;

    // Work out a destination for each member before touching anything.
    let mut plan: Vec<(ElementRef, String, Element)> = Vec::new();
    for r in refs {
        let Some(element) = tracks.element(&r.track_id, &r.element_id).cloned() else { continue };
        let destination = if let (Some(id), true) = (&new_track_id, r.track_id == target.anchor.track_id) {
            id.clone()
        } else if target.new_track || (element.element_type() == ElementType::Audio) != anchor_is_audio {
            // Linked partners in the other section (a clip's sound while
            // its picture changes video track) keep their track.
            r.track_id.clone()
        } else {
            let from = tracks.index_of(&r.track_id)? as isize;
            let base = if r.track_id == target.anchor.track_id { anchor_index_now as isize } else { from };
            let to = (base + shift_rows).clamp(0, tracks.len() as isize - 1) as usize;
            match tracks.track_at(to) {
                Some(track) if track.accepts(element.element_type()) && !track.is_locked() => track.id.clone(),
                _ => r.track_id.clone(),
            }
        };
        let mut moved = element.clone();
        moved.start_time = element.start_time + delta;
        plan.push((r.clone(), destination, moved));
    }
    // Every destination must be free of non-moving elements.
    for (_, destination, moved) in &plan {
        let track = tracks.track(destination)?;
        if !is_span_free(track, moved.start_time, moved.duration, &moving) {
            if let Some(id) = new_track_id {
                tracks.overlay.retain(|t| t.id != id);
                tracks.audio.retain(|t| t.id != id);
            }
            return None;
        }
    }
    // Moving elements must not overlap each other on the same destination.
    let mut by_track: BTreeMap<&str, Vec<(MediaTime, MediaTime)>> = BTreeMap::new();
    for (_, destination, moved) in &plan {
        by_track.entry(destination).or_default().push((moved.start_time, moved.end_time()));
    }
    for spans in by_track.values_mut() {
        spans.sort();
        if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return None;
        }
    }
    let originals: Vec<(String, MediaTime, MediaTime)> = plan
        .iter()
        .filter_map(|(r, _, _)| tracks.element(&r.track_id, &r.element_id).map(|e| (r.track_id.clone(), e.start_time, e.duration)))
        .collect();
    for (r, _, _) in &plan {
        if let Some(track) = tracks.track_mut(&r.track_id) {
            track.elements.retain(|e| e.id != r.element_id);
        }
    }
    let mut result = Vec::new();
    for (_, destination, moved) in plan {
        result.push(ElementRef::new(&destination, &moved.id));
        if let Some(track) = tracks.track_mut(&destination) {
            track.elements.push(moved);
            track.elements.sort_by_key(|e| e.start_time);
        }
    }
    if ripple {
        // Close gaps left on tracks that elements moved off.
        let mut left_tracks: Vec<_> = originals
            .into_iter()
            .filter(|(track_id, _, _)| !result.iter().any(|r| &r.track_id == track_id))
            .collect();
        left_tracks.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        for (track_id, start, duration) in left_tracks {
            let amount = gap_closable(tracks, &track_id, start, duration);
            ripple_shift(tracks, &track_id, start, amount);
        }
    }
    tracks.ensure_default_tracks();
    Some(result)
}

// ---------------------------------------------------------------------------
// Snapping (`timeline/snapping/`)
// ---------------------------------------------------------------------------

/// Snap threshold in pixels (`snapping/threshold.ts`).
pub const SNAP_THRESHOLD_PX: f64 = 10.0;

/// Candidate snap times: element edges (except `exclude`), the playhead,
/// bookmarks and zero.
pub fn snap_points(scene: &Scene, playhead: MediaTime, exclude: &BTreeSet<String>) -> Vec<MediaTime> {
    let mut points = vec![MediaTime::ZERO, playhead];
    for (_, element) in scene.tracks.all_elements() {
        if exclude.contains(&element.id) {
            continue;
        }
        points.push(element.start_time);
        points.push(element.end_time());
    }
    points.extend(scene.bookmarks.iter().map(|b| b.time));
    points.sort();
    points.dedup();
    points
}

/// Snaps `time` to the nearest point within `threshold`.
pub fn snap_time(time: MediaTime, points: &[MediaTime], threshold: MediaTime) -> Option<MediaTime> {
    points
        .iter()
        .map(|p| (*p, (p.as_ticks() - time.as_ticks()).abs()))
        .filter(|(_, distance)| *distance <= threshold.as_ticks())
        .min_by_key(|(_, distance)| *distance)
        .map(|(p, _)| p)
}

/// Snaps a span by whichever of its edges is closest to a snap point;
/// returns the adjusted start.
pub fn snap_span(start: MediaTime, duration: MediaTime, points: &[MediaTime], threshold: MediaTime) -> Option<(MediaTime, MediaTime)> {
    let by_start = snap_time(start, points, threshold).map(|p| (p, (p - start).as_ticks().abs(), p));
    let end = start + duration;
    let by_end = snap_time(end, points, threshold).map(|p| (p - duration, (p - end).as_ticks().abs(), p));
    match (by_start, by_end) {
        (Some(a), Some(b)) => Some(if a.1 <= b.1 { (a.0, a.2) } else { (b.0, b.2) }),
        (Some(a), None) => Some((a.0, a.2)),
        (None, Some(b)) => Some((b.0, b.2)),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Duplicate, clipboard
// ---------------------------------------------------------------------------

/// A fresh copy of `element` with new ids throughout.
pub fn clone_fresh(element: &Element) -> Element {
    let mut copy = element.clone();
    copy.id = new_id();
    copy.animations = animation::regenerate_ids(element.animations.as_ref());
    if let Some(visual) = copy.visual_mut() {
        for effect in &mut visual.effects {
            effect.id = new_id();
        }
        for mask in &mut visual.masks {
            mask.id = new_id();
        }
    }
    copy
}

/// Duplicates elements right after themselves (`duplicate-elements.ts`):
/// on the same track when there's room, otherwise on a new track above.
pub fn duplicate_elements(tracks: &mut SceneTracks, refs: &[ElementRef]) -> Vec<ElementRef> {
    let mut created = Vec::new();
    for r in refs {
        let Some(element) = tracks.element(&r.track_id, &r.element_id).cloned() else { continue };
        let mut copy = clone_fresh(&element);
        copy.start_time = element.end_time();
        let track_id = insert_element(tracks, copy.clone(), Placement::Track(r.track_id.clone())).or_else(|| {
            let index = tracks.index_of(&r.track_id).unwrap_or(0);
            insert_element(tracks, copy.clone(), Placement::NewTrackAt(index))
        });
        if let Some(track_id) = track_id {
            created.push(ElementRef::new(track_id, copy.id));
        }
    }
    relink_copies(tracks, &created);
    created
}

#[derive(Debug, Clone)]
pub struct ClipboardItem {
    pub track_type: TrackType,
    pub track_index: usize,
    pub element: Element,
}

pub fn copy_elements(tracks: &SceneTracks, refs: &[ElementRef]) -> Vec<ClipboardItem> {
    let mut items: Vec<ClipboardItem> = refs
        .iter()
        .filter_map(|r| {
            let track = tracks.track(&r.track_id)?;
            let element = track.elements.iter().find(|e| e.id == r.element_id)?;
            Some(ClipboardItem { track_type: track.track_type, track_index: tracks.index_of(&r.track_id)?, element: element.clone() })
        })
        .collect();
    items.sort_by_key(|item| item.element.start_time);
    items
}

/// Pastes clipboard items with the earliest at `at`, keeping relative
/// offsets (`commands/timeline/clipboard/`). Items go back to their source
/// track when it still exists and has room, else to the first free track.
pub fn paste_elements(tracks: &mut SceneTracks, items: &[ClipboardItem], at: MediaTime) -> Vec<ElementRef> {
    let Some(earliest) = items.iter().map(|item| item.element.start_time).min() else { return Vec::new() };
    let mut created = Vec::new();
    for item in items {
        let mut element = clone_fresh(&item.element);
        element.start_time = at + (item.element.start_time - earliest);
        let preferred = tracks.track_at(item.track_index).filter(|t| t.accepts(item.element.element_type())).map(|t| t.id.clone());
        let placed = preferred
            .and_then(|id| insert_element(tracks, element.clone(), Placement::Track(id)))
            .or_else(|| insert_element(tracks, element.clone(), Placement::FirstAvailable));
        if let Some(track_id) = placed {
            created.push(ElementRef::new(track_id, element.id));
        }
    }
    relink_copies(tracks, &created);
    created
}

// ---------------------------------------------------------------------------
// Element flags & source audio
// ---------------------------------------------------------------------------

/// Toggles hidden on visual elements; if any is visible, all get hidden.
pub fn toggle_hidden(tracks: &mut SceneTracks, refs: &[ElementRef]) {
    let any_visible = refs.iter().filter_map(|r| tracks.element(&r.track_id, &r.element_id)).any(|e| !e.is_hidden());
    for r in refs {
        if let Some(element) = tracks.element_mut(&r.track_id, &r.element_id)
            && element.visual().is_some()
        {
            element.hidden = Some(any_visible);
        }
    }
}

/// Toggles mute on elements with audio; if any is audible, all get muted.
pub fn toggle_muted(tracks: &mut SceneTracks, refs: &[ElementRef]) {
    let any_audible = refs.iter().filter_map(|r| tracks.element(&r.track_id, &r.element_id)).any(|e| e.volume().is_some() && !e.is_muted());
    for r in refs {
        if let Some(element) = tracks.element_mut(&r.track_id, &r.element_id) {
            element.set_muted(any_audible);
        }
    }
}

/// Extracts a video's sound to a linked clip on an audio track, or puts it
/// back on the video, removing that clip (`toggle-source-audio-separation.ts`).
pub fn toggle_source_audio(tracks: &mut SceneTracks, r: &ElementRef, media_has_audio: bool) -> bool {
    let Some(element) = tracks.element(&r.track_id, &r.element_id).cloned() else { return false };
    let ElementKind::Video(video) = &element.kind else { return false };
    if video.is_source_audio_enabled == Some(false) {
        let media_id = video.media_id.clone();
        if let Some(link) = &element.link_id {
            for (track_id, element_id) in tracks.linked(link) {
                if let Some(track) = tracks.track_mut(&track_id) {
                    track.elements.retain(|e| !(e.id == element_id && matches!(&e.kind, ElementKind::Audio(a) if a.media_id.as_deref() == Some(media_id.as_str()))));
                }
            }
        }
        if let Some(element) = tracks.element_mut(&r.track_id, &r.element_id) {
            if let ElementKind::Video(video) = &mut element.kind {
                video.is_source_audio_enabled = Some(true);
            }
            let link = element.link_id.clone();
            if link.is_some_and(|link| tracks.linked(&link).len() < 2)
                && let Some(element) = tracks.element_mut(&r.track_id, &r.element_id)
            {
                element.link_id = None;
            }
        }
        return true;
    }
    if !media_has_audio || element.duration <= MediaTime::ZERO {
        return false;
    }
    let Some(mut audio) = audio_for_video(&element) else { return false };
    let link = element.link_id.clone().unwrap_or_else(new_id);
    audio.link_id = Some(link.clone());
    if insert_element(tracks, audio, Placement::FirstAvailable).is_none() {
        return false;
    }
    if let Some(element) = tracks.element_mut(&r.track_id, &r.element_id) {
        element.link_id = Some(link);
        if let ElementKind::Video(video) = &mut element.kind {
            video.is_source_audio_enabled = Some(false);
        }
    }
    true
}

/// Applies a playback rate to a retimable element, keeping its source span
/// and so changing its timeline duration (`speed-tab.tsx`).
pub fn set_rate(tracks: &mut SceneTracks, r: &ElementRef, rate: f64, maintain_pitch: bool) -> bool {
    let Some(element) = tracks.element(&r.track_id, &r.element_id).cloned() else { return false };
    if !element.is_retimable() {
        return false;
    }
    let old_rate = retime::rate(element.retime());
    let new_rate = retime::clamp_rate(rate);
    let source_span = retime::source_span(element.duration, old_rate);
    let mut new_duration = retime::timeline_span(source_span, new_rate);
    if new_duration <= MediaTime::ZERO {
        new_duration = MediaTime::ONE_TICK;
    }
    // Growing must not run into the next element.
    let track = tracks.track(&r.track_id).expect("track exists");
    let next_start = track
        .elements
        .iter()
        .filter(|e| e.id != element.id && e.start_time >= element.end_time())
        .map(|e| e.start_time)
        .min();
    let mut updated = element.clone();
    updated.duration = match next_start {
        Some(next) => new_duration.min(next - element.start_time),
        None => new_duration,
    };
    if updated.duration < new_duration {
        // Clipped by a neighbour: trim the source end to match.
        let cut = retime::source_span(new_duration - updated.duration, new_rate);
        updated.trim_end = updated.trim_end + cut;
    }
    let retime_value = if (new_rate - 1.0).abs() < 1e-9 && !maintain_pitch {
        None
    } else {
        Some(Retime { rate: new_rate, maintain_pitch: Some(maintain_pitch) })
    };
    updated.set_retime(retime_value);
    updated.animations = animation::clamp_to_duration(element.animations.as_ref(), updated.duration);
    if let Some(slot) = tracks.element_mut(&r.track_id, &r.element_id) {
        *slot = updated;
    }
    true
}

pub fn remove_media_elements(tracks: &mut SceneTracks, media_id: &str) {
    for track in tracks.ordered_mut() {
        track.elements.retain(|e| e.media_id() != Some(media_id));
    }
    tracks.ensure_default_tracks();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(start: f64, duration: f64) -> Element {
        Element::new("T", secs(start), secs(duration), ElementKind::Text(TextData::default()))
    }

    fn video(start: f64, duration: f64, source: f64) -> Element {
        let mut element = Element::new(
            "V",
            secs(start),
            secs(duration),
            ElementKind::Video(VideoData {
                media_id: "m".into(),
                volume: None,
                muted: None,
                is_source_audio_enabled: None,
                retime: None,
                visual: Visual::default(),
            }),
        );
        element.source_duration = Some(secs(source));
        element.trim_end = secs(source - duration);
        element
    }

    #[test]
    fn first_available_creates_track_on_overlap() {
        let mut tracks = SceneTracks::default();
        let a = insert_element(&mut tracks, text(0.0, 5.0), Placement::FirstAvailable).unwrap();
        let b = insert_element(&mut tracks, text(2.0, 5.0), Placement::FirstAvailable).unwrap();
        let c = insert_element(&mut tracks, text(6.0, 1.0), Placement::FirstAvailable).unwrap();
        assert_ne!(a, b);
        assert_eq!(tracks.overlay.len(), 2);
        assert!(c == a || c == b);
    }

    #[test]
    fn clips_start_anywhere_on_v1() {
        let mut tracks = SceneTracks::default();
        let id = tracks.main.id.clone();
        insert_element(&mut tracks, video(3.0, 2.0, 10.0), Placement::Track(id)).unwrap();
        assert_eq!(tracks.main.elements[0].start_time, secs(3.0));
    }

    #[test]
    fn default_tracks_and_labels() {
        let tracks = SceneTracks::default();
        let labels: Vec<String> = tracks.ordered().map(|t| tracks.label(&t.id).unwrap()).collect();
        assert_eq!(labels, ["V3", "V2", "V1", "A1", "A2", "A3"]);
    }

    #[test]
    fn placement_order_follows_premiere() {
        let mut tracks = SceneTracks::default();
        // Footage goes on V1, titles over it on V2, sound on A1.
        let v = insert_element(&mut tracks, video(0.0, 2.0, 2.0), Placement::FirstAvailable).unwrap();
        let t = insert_element(&mut tracks, text(0.0, 2.0), Placement::FirstAvailable).unwrap();
        assert_eq!(tracks.label(&v).unwrap(), "V1");
        assert_eq!(tracks.label(&t).unwrap(), "V2");
        // A second clip at the same time goes up to V2... which holds the
        // title, so V3; a fourth needs a new track on top.
        let v2 = insert_element(&mut tracks, video(0.0, 2.0, 2.0), Placement::FirstAvailable).unwrap();
        assert_eq!(tracks.label(&v2).unwrap(), "V3");
        let v3 = insert_element(&mut tracks, video(0.0, 2.0, 2.0), Placement::FirstAvailable).unwrap();
        assert_eq!(tracks.label(&v3).unwrap(), "V4");
        assert_eq!(tracks.index_of(&v3), Some(0));
        // A text can sit on a video track.
        assert!(tracks.track(&v).unwrap().accepts(ElementType::Text));
        assert!(!tracks.track(&v).unwrap().accepts(ElementType::Audio));
    }

    #[test]
    fn locked_tracks_are_skipped() {
        let mut tracks = SceneTracks::default();
        tracks.main.locked = Some(true);
        let main = tracks.main.id.clone();
        assert!(insert_element(&mut tracks, video(0.0, 1.0, 1.0), Placement::Track(main)).is_none());
        let v = insert_element(&mut tracks, video(0.0, 1.0, 1.0), Placement::FirstAvailable).unwrap();
        assert_eq!(tracks.label(&v).unwrap(), "V2");
        tracks.main.elements.push(video(0.0, 1.0, 1.0));
        assert_eq!(elements_at_time(&tracks, secs(0.5)).len(), 1, "locked V1 isn't split");
    }

    fn link(tracks: &SceneTracks, r: &ElementRef) -> String {
        tracks.element(&r.track_id, &r.element_id).unwrap().link_id.clone().unwrap()
    }

    fn linked_pair(tracks: &mut SceneTracks, start: f64) -> (ElementRef, ElementRef) {
        let v = video(start, 4.0, 10.0);
        let a = audio_for_video(&v).unwrap();
        insert_linked_pair(tracks, v, a, Placement::FirstAvailable, None).unwrap()
    }

    #[test]
    fn linked_pair_edits_together() {
        let mut tracks = SceneTracks::default();
        let (v, a) = linked_pair(&mut tracks, 0.0);
        assert_eq!(tracks.label(&v.track_id).unwrap(), "V1");
        assert_eq!(tracks.label(&a.track_id).unwrap(), "A1");
        assert!(!tracks.element(&v.track_id, &v.element_id).unwrap().has_audio(), "sound lives on the audio clip");
        let group = with_linked(&tracks, std::slice::from_ref(&v));
        assert_eq!(group.len(), 2);

        // Trim the picture's end: the sound follows.
        let fps = FrameRate::FPS_30;
        assert!(trim_linked(&mut tracks, &v, Edge::End, secs(3.0), fps, false));
        assert_eq!(tracks.element(&a.track_id, &a.element_id).unwrap().end_time(), secs(3.0));

        // Move the picture up to V2: the sound moves in time but stays on A1.
        let v2_index = tracks.main_index() - 1;
        let target = MoveTarget { delta: secs(1.0), anchor: v.clone(), target_track_index: v2_index, new_track: false };
        let moved = move_elements(&mut tracks, &group, &target, false).unwrap();
        let moved_v = moved.iter().find(|r| r.element_id == v.element_id).unwrap();
        let moved_a = moved.iter().find(|r| r.element_id == a.element_id).unwrap();
        assert_eq!(tracks.label(&moved_v.track_id).unwrap(), "V2");
        assert_eq!(tracks.label(&moved_a.track_id).unwrap(), "A1");
        assert_eq!(tracks.element(&moved_a.track_id, &moved_a.element_id).unwrap().start_time, secs(1.0));

        // Split both: right halves are linked to each other, not to the left.
        let right = split_elements(&mut tracks, &moved, secs(2.0), RetainSide::Both);
        assert_eq!(right.len(), 2);

        assert_eq!(link(&tracks, &right[0]), link(&tracks, &right[1]));
        assert_ne!(link(&tracks, &right[0]), link(&tracks, moved_v));
        assert_eq!(with_linked(&tracks, &right[..1]).len(), 2);

        // Duplicates are linked to each other only.
        let copies = duplicate_elements(&mut tracks, &right);
        assert_eq!(copies.len(), 2);
        assert_eq!(link(&tracks, &copies[0]), link(&tracks, &copies[1]));
        assert_ne!(link(&tracks, &copies[0]), link(&tracks, &right[0]));

        // Unlink: each edits alone.
        assert!(unlink_elements(&mut tracks, &right[..1]));
        assert_eq!(with_linked(&tracks, &right[..1]).len(), 1);
    }

    #[test]
    fn solo_and_track_management() {
        let mut tracks = SceneTracks::default();
        let a1 = tracks.audio[0].id.clone();
        tracks.audio[1].solo = Some(true);
        assert!(!tracks.is_audible(tracks.track(&a1).unwrap()));
        assert!(tracks.is_audible(&tracks.audio[1]));
        tracks.audio[1].solo = None;
        assert!(tracks.is_audible(tracks.track(&a1).unwrap()));

        let main = tracks.main.id.clone();
        assert!(!delete_track(&mut tracks, &main));
        let end = tracks.len();
        let added = add_track(&mut tracks, true, end);
        assert_eq!(tracks.label(&added).unwrap(), "A4");
        assert!(delete_track(&mut tracks, &added));
        let v2 = tracks.overlay[1].id.clone();
        assert!(delete_track(&mut tracks, &v2));
        assert_eq!(tracks.overlay.len(), 1);
    }

    #[test]
    fn split_divides_source_span() {
        let mut tracks = SceneTracks::default();
        let id = tracks.main.id.clone();
        let element = video(0.0, 4.0, 10.0);
        let element_id = element.id.clone();
        insert_element(&mut tracks, element, Placement::Track(id.clone())).unwrap();
        let right = split_elements(&mut tracks, &[ElementRef::new(&id, &element_id)], secs(1.0), RetainSide::Both);
        assert_eq!(right.len(), 1);
        let left = &tracks.main.elements[0];
        let right = &tracks.main.elements[1];
        assert_eq!(left.duration, secs(1.0));
        assert_eq!(left.trim_end, secs(9.0));
        assert_eq!(right.start_time, secs(1.0));
        assert_eq!(right.trim_start, secs(1.0));
        assert_eq!(right.duration, secs(3.0));
        assert_eq!(right.trim_end, secs(6.0));
    }

    #[test]
    fn split_with_retime_uses_source_time() {
        let mut tracks = SceneTracks::default();
        let id = tracks.main.id.clone();
        let mut element = video(0.0, 2.0, 10.0);
        element.set_retime(Some(Retime { rate: 2.0, maintain_pitch: None }));
        element.trim_end = secs(6.0);
        let element_id = element.id.clone();
        insert_element(&mut tracks, element, Placement::Track(id.clone())).unwrap();
        split_elements(&mut tracks, &[ElementRef::new(&id, &element_id)], secs(1.0), RetainSide::Right);
        assert_eq!(tracks.main.elements.len(), 1);
        assert_eq!(tracks.main.elements[0].trim_start, secs(2.0));
    }

    #[test]
    fn ripple_delete_closes_gap() {
        let mut tracks = SceneTracks::default();
        let t = insert_element(&mut tracks, text(0.0, 2.0), Placement::FirstAvailable).unwrap();
        let second = text(2.0, 2.0);
        let second_id = second.id.clone();
        insert_element(&mut tracks, second, Placement::Track(t.clone())).unwrap();
        let third = text(4.0, 2.0);
        insert_element(&mut tracks, third, Placement::Track(t.clone())).unwrap();
        delete_elements(&mut tracks, &[ElementRef::new(&t, &second_id)], true);
        let track = tracks.track(&t).unwrap();
        assert_eq!(track.elements.len(), 2);
        assert_eq!(track.elements[1].start_time, secs(2.0));
    }

    #[test]
    fn trim_respects_source_and_neighbours() {
        let mut tracks = SceneTracks::default();
        let id = tracks.main.id.clone();
        let a = video(0.0, 4.0, 5.0);
        let a_id = a.id.clone();
        insert_element(&mut tracks, a, Placement::Track(id.clone())).unwrap();
        let fps = FrameRate::FPS_30;
        // Can extend by at most the 1s of trimmed source.
        trim_element(&mut tracks, &ElementRef::new(&id, &a_id), Edge::End, secs(9.0), fps, false);
        assert_eq!(tracks.main.elements[0].duration, secs(5.0));
        assert_eq!(tracks.main.elements[0].trim_end, MediaTime::ZERO);
        trim_element(&mut tracks, &ElementRef::new(&id, &a_id), Edge::Start, secs(1.0), fps, false);
        let e = &tracks.main.elements[0];
        assert_eq!((e.start_time, e.duration, e.trim_start), (secs(1.0), secs(4.0), secs(1.0)));
    }

    #[test]
    fn move_between_tracks_and_reject_overlap() {
        let mut tracks = SceneTracks::default();
        let t1 = insert_element(&mut tracks, text(0.0, 2.0), Placement::FirstAvailable).unwrap();
        let moving = text(5.0, 1.0);
        let moving_id = moving.id.clone();
        let t2 = insert_element(&mut tracks, moving, Placement::NewTrackAt(0)).unwrap();
        let r = ElementRef::new(&t2, &moving_id);
        let t1_index = tracks.index_of(&t1).unwrap();
        // Onto t1 at 1s: overlaps the element there.
        let target = MoveTarget { delta: secs(-4.0), anchor: r.clone(), target_track_index: t1_index, new_track: false };
        assert!(move_elements(&mut tracks, std::slice::from_ref(&r), &target, false).is_none());
        let target = MoveTarget { delta: secs(-3.0), anchor: r.clone(), target_track_index: t1_index, new_track: false };
        let moved = move_elements(&mut tracks, &[r], &target, false).unwrap();
        assert_eq!(moved[0].track_id, t1);
        assert_eq!(tracks.overlay.len(), 3, "emptied track stays");
        assert_eq!(tracks.track(&t1).unwrap().elements[1].start_time, secs(2.0));
    }

    #[test]
    fn copy_paste_keeps_offsets() {
        let mut tracks = SceneTracks::default();
        let t = insert_element(&mut tracks, text(1.0, 1.0), Placement::FirstAvailable).unwrap();
        let b = text(3.0, 1.0);
        let b_id = b.id.clone();
        insert_element(&mut tracks, b, Placement::Track(t.clone())).unwrap();
        let a_id = tracks.track(&t).unwrap().elements[0].id.clone();
        let items = copy_elements(&tracks, &[ElementRef::new(&t, &a_id), ElementRef::new(&t, &b_id)]);
        let pasted = paste_elements(&mut tracks, &items, secs(10.0));
        assert_eq!(pasted.len(), 2);
        let starts: Vec<_> = pasted.iter().map(|r| tracks.element(&r.track_id, &r.element_id).unwrap().start_time).collect();
        assert_eq!(starts, vec![secs(10.0), secs(12.0)]);
    }

    #[test]
    fn snapping_prefers_nearest_edge() {
        let points = vec![MediaTime::ZERO, secs(5.0), secs(10.0)];
        let threshold = secs(0.2);
        assert_eq!(snap_time(secs(4.9), &points, threshold), Some(secs(5.0)));
        assert_eq!(snap_time(secs(4.5), &points, threshold), None);
        let (start, _) = snap_span(secs(7.9), secs(2.0), &points, threshold).unwrap();
        assert_eq!(start, secs(8.0));
    }

    #[test]
    fn rate_change_rescales_duration() {
        let mut tracks = SceneTracks::default();
        let id = tracks.main.id.clone();
        let a = video(0.0, 4.0, 4.0);
        let a_id = a.id.clone();
        insert_element(&mut tracks, a, Placement::Track(id.clone())).unwrap();
        set_rate(&mut tracks, &ElementRef::new(&id, &a_id), 2.0, false);
        assert_eq!(tracks.main.elements[0].duration, secs(2.0));
        set_rate(&mut tracks, &ElementRef::new(&id, &a_id), 0.5, false);
        assert_eq!(tracks.main.elements[0].duration, secs(8.0));
    }

    #[test]
    fn source_audio_toggle() {
        let mut tracks = SceneTracks::default();
        let id = tracks.main.id.clone();
        let a = video(0.0, 4.0, 4.0);
        let a_id = a.id.clone();
        insert_element(&mut tracks, a, Placement::Track(id.clone())).unwrap();
        let r = ElementRef::new(&id, &a_id);
        assert!(toggle_source_audio(&mut tracks, &r, true));
        assert_eq!(tracks.audio[0].elements.len(), 1);
        assert!(!tracks.main.elements[0].has_audio());
        assert_eq!(with_linked(&tracks, std::slice::from_ref(&r)).len(), 2, "extracted audio is linked");
        assert!(toggle_source_audio(&mut tracks, &r, true));
        assert!(tracks.main.elements[0].has_audio());
        assert!(tracks.audio[0].elements.is_empty(), "recovering removes the extracted clip");
        assert!(tracks.main.elements[0].link_id.is_none());
    }
}
