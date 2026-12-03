//! Transitions between adjacent clips on a track (a desktop addition: the
//! web editor's transitions tab is still "coming soon").
//!
//! A transition is centred on the cut: for `duration` around it the outgoing
//! clip keeps playing past its end (into its trimmed tail, or holding its
//! last frame) and the incoming clip starts early, and the two are mixed.

use time::MediaTime;

use crate::model::{SceneTracks, Track, Transition, TransitionKind, new_id};

pub const DEFAULT_DURATION_SECONDS: f64 = 1.0;

/// The longest a transition between these clips may be: neither clip may be
/// more than half covered.
fn max_duration(track: &Track, from_id: &str, to_id: &str) -> Option<MediaTime> {
    let from = track.elements.iter().find(|e| e.id == from_id)?;
    let to = track.elements.iter().find(|e| e.id == to_id)?;
    Some(from.duration.min(to.duration))
}

/// The clip that starts exactly where `from_id` ends, on the same track.
pub fn next_clip(track: &Track, from_id: &str) -> Option<String> {
    let from = track.elements.iter().find(|e| e.id == from_id)?;
    track.elements.iter().find(|e| e.id != from.id && e.start_time == from.end_time()).map(|e| e.id.clone())
}

/// Adds (or replaces) the transition from `from_id` into the next clip.
pub fn add_transition(tracks: &mut SceneTracks, track_id: &str, from_id: &str, kind: TransitionKind, duration: MediaTime) -> Result<String, String> {
    let track = tracks.track_mut(track_id).ok_or("no such track")?;
    let to_id = next_clip(track, from_id).ok_or("there's no clip right after this one on its track")?;
    let max = max_duration(track, from_id, &to_id).ok_or("no such clip")?;
    let duration = duration.clamp(MediaTime::from_ticks(1), max);
    track.transitions.retain(|t| t.from_id != from_id && t.to_id != to_id);
    let id = new_id();
    track.transitions.push(Transition { id: id.clone(), from_id: from_id.into(), to_id, kind, duration });
    Ok(id)
}

pub fn remove_transition(tracks: &mut SceneTracks, transition_id: &str) -> bool {
    tracks.ordered_mut().any(|track| {
        let before = track.transitions.len();
        track.transitions.retain(|t| t.id != transition_id);
        track.transitions.len() != before
    })
}

/// Drops transitions whose clips are gone or no longer meet, and shortens
/// ones that no longer fit. Run after every edit.
pub fn prune_transitions(tracks: &mut SceneTracks) {
    for track in tracks.ordered_mut() {
        if track.transitions.is_empty() {
            continue;
        }
        let elements = track.elements.clone();
        track.transitions.retain_mut(|t| {
            let (Some(from), Some(to)) = (elements.iter().find(|e| e.id == t.from_id), elements.iter().find(|e| e.id == t.to_id)) else {
                return false;
            };
            if from.end_time() != to.start_time {
                return false;
            }
            t.duration = t.duration.min(from.duration.min(to.duration));
            true
        });
    }
}

/// Where a transition sits: the cut and the window `[start, end)`.
pub fn window(track: &Track, transition: &Transition) -> Option<(MediaTime, MediaTime, MediaTime)> {
    let from = track.elements.iter().find(|e| e.id == transition.from_id)?;
    let cut = from.end_time();
    let half = MediaTime::from_ticks(transition.duration.as_ticks() / 2);
    Some((cut, cut - half, cut - half + transition.duration))
}

/// The transition affecting `element_id` at `time`, with the progress 0..1
/// through it and whether the element is the outgoing clip.
pub fn active<'a>(track: &'a Track, element_id: &str, time: MediaTime) -> Option<(&'a Transition, f64, bool)> {
    track.transitions.iter().find_map(|transition| {
        let outgoing = transition.from_id == element_id;
        if !outgoing && transition.to_id != element_id {
            return None;
        }
        let (_, start, end) = window(track, transition)?;
        if time < start || time >= end {
            return None;
        }
        let progress = (time - start).as_ticks() as f64 / transition.duration.as_ticks().max(1) as f64;
        Some((transition, progress.clamp(0.0, 1.0), outgoing))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;
    use crate::timeline::{Placement, insert_element};

    fn two_clips() -> (SceneTracks, String, String, String) {
        let mut tracks = SceneTracks::default();
        let a = Element::new("A", secs(0.0), secs(4.0), ElementKind::Text(TextData::default()));
        let b = Element::new("B", secs(4.0), secs(2.0), ElementKind::Text(TextData::default()));
        let (a_id, b_id) = (a.id.clone(), b.id.clone());
        let track = insert_element(&mut tracks, a, Placement::FirstAvailable).unwrap();
        insert_element(&mut tracks, b, Placement::Track(track.clone())).unwrap();
        (tracks, track, a_id, b_id)
    }

    #[test]
    fn adds_centred_transition_and_clamps_duration() {
        let (mut tracks, track, a, b) = two_clips();
        add_transition(&mut tracks, &track, &a, TransitionKind::Fade, secs(10.0)).unwrap();
        let t = tracks.track(&track).unwrap();
        assert_eq!(t.transitions[0].duration, secs(2.0), "limited by the shorter clip");
        assert_eq!(window(t, &t.transitions[0]).unwrap(), (secs(4.0), secs(3.0), secs(5.0)));
        let (_, p, outgoing) = active(t, &a, secs(3.5)).unwrap();
        assert!(outgoing && (p - 0.25).abs() < 1e-9);
        let (_, p, outgoing) = active(t, &b, secs(4.5)).unwrap();
        assert!(!outgoing && (p - 0.75).abs() < 1e-9);
        assert!(active(t, &b, secs(5.5)).is_none());
        assert!(add_transition(&mut tracks, &track, &b, TransitionKind::Fade, secs(1.0)).is_err(), "nothing after B");
    }

    #[test]
    fn prune_drops_transitions_when_clips_separate() {
        let (mut tracks, track, a, b) = two_clips();
        add_transition(&mut tracks, &track, &a, TransitionKind::WipeLeft, secs(1.0)).unwrap();
        tracks.element_mut(&track, &b).unwrap().start_time = secs(5.0);
        prune_transitions(&mut tracks);
        assert!(tracks.track(&track).unwrap().transitions.is_empty());
    }

    #[test]
    fn serialises_on_the_track() {
        let (mut tracks, track, a, _) = two_clips();
        add_transition(&mut tracks, &track, &a, TransitionKind::DipToBlack, secs(1.0)).unwrap();
        let json = serde_json::to_string(&tracks).unwrap();
        assert!(json.contains(r#""kind":"dip_to_black""#));
        let back: SceneTracks = serde_json::from_str(&json).unwrap();
        assert_eq!(back, tracks);
    }
}
