//! Mixes every audible element into stereo (`media/audio.ts`,
//! `timeline/audio-state.ts`, `retime/audio-stretch.ts`,
//! `media/audio-mastering.ts`). Stateless and random-access, so playback can
//! mix any span and export the whole timeline the same way.

use std::sync::Arc;

use editor::animation::{self, element_local_time};
use editor::{Element, ElementKind, MediaTime, Project, retime};
use media::AudioBuffer;

use crate::sources::AudioSources;

pub const VOLUME_DB_MIN: f64 = -60.0;
pub const VOLUME_DB_MAX: f64 = 20.0;
const MASTER_HEADROOM: f32 = 0.98;
/// Time-stretch grain hop for pitch-preserving retime, in samples.
const STRETCH_HOP: usize = 1024;

pub fn db_to_linear(db: f64) -> f64 {
    let db = if db.is_finite() { db.clamp(VOLUME_DB_MIN, VOLUME_DB_MAX) } else { 0.0 };
    10f64.powf(db / 20.0)
}

struct Voice<'a> {
    track: &'a editor::Track,
    element: &'a Element,
    buffer: Arc<AudioBuffer>,
    rate: f64,
    maintain_pitch: bool,
}

/// Elements that make sound in the current scene, with their buffers.
fn voices<'a>(project: &'a Project, sources: &AudioSources) -> Vec<Voice<'a>> {
    let mut voices = Vec::new();
    let tracks = project.tracks();
    for track in tracks.ordered() {
        if !tracks.is_audible(track) {
            continue;
        }
        for element in &track.elements {
            if element.is_muted() || !element.has_audio() {
                continue;
            }
            let Some(media_id) = element.media_id() else { continue };
            // Video audio only plays if the media has some.
            if let ElementKind::Video(_) = element.kind
                && !project.media(media_id).is_some_and(|asset| asset.has_audio)
            {
                continue;
            }
            let Some(buffer) = sources.get(media_id) else { continue };
            let retime = element.retime();
            voices.push(Voice {
                track,
                element,
                buffer,
                rate: retime::rate(retime),
                maintain_pitch: retime::maintain_pitch(retime) && (retime::rate(retime) - 1.0).abs() > 1e-6,
            });
        }
    }
    voices
}

/// Periodic Hann window over `2 * hop` samples; overlapping at `hop`
/// halves sums to one.
fn hann(position: usize, hop: usize) -> f32 {
    let x = position as f32 / (2 * hop) as f32;
    0.5 - 0.5 * (std::f32::consts::TAU * x).cos()
}

impl Voice<'_> {
    /// Stereo sample `clip_sample` output samples after the element start
    /// (negative while a transition brings it in early).
    fn sample(&self, clip_sample: i64, sample_rate: u32) -> [f32; 2] {
        let source_rate = self.buffer.sample_rate as f64;
        let trim = self.element.trim_start.to_seconds_f64() * source_rate;
        let ratio = source_rate / sample_rate as f64;
        if clip_sample < 0 {
            // Material before the trim point, if any.
            let position = trim + clip_sample as f64 * self.rate * ratio;
            return if position >= 0.0 { self.buffer.sample_at(position) } else { [0.0, 0.0] };
        }
        let clip_sample = clip_sample as usize;
        if !self.maintain_pitch {
            let position = trim + clip_sample as f64 * self.rate * ratio;
            return self.buffer.sample_at(position);
        }
        // Overlap-add time stretch: each grain reads the source at normal
        // speed from where the retimed clip is at the grain's start, so the
        // pitch stays and the tempo follows the rate.
        let hop = STRETCH_HOP;
        let k1 = clip_sample / hop;
        let mut out = [0.0f32; 2];
        for k in [k1.checked_sub(1), Some(k1)].into_iter().flatten() {
            let grain_start = k * hop;
            let offset = clip_sample - grain_start;
            if offset >= 2 * hop {
                continue;
            }
            let weight = hann(offset, hop);
            let position = trim + (grain_start as f64 * self.rate + offset as f64) * ratio;
            let sample = self.buffer.sample_at(position);
            out[0] += sample[0] * weight;
            out[1] += sample[1] * weight;
        }
        out
    }
}

/// Mixes `frames` stereo frames starting at timeline time `start` into
/// `out` (interleaved, overwritten).
pub fn mix(project: &Project, sources: &AudioSources, start: MediaTime, sample_rate: u32, out: &mut [f32]) {
    out.fill(0.0);
    let frames = out.len() / 2;
    let start_seconds = start.to_seconds_f64();
    for voice in voices(project, sources) {
        let element = voice.element;
        let element_start = element.start_time.to_seconds_f64();
        // Transitions start the incoming clip early and run the outgoing one
        // late, crossfading the two.
        let fade_in = voice.track.transitions.iter().find(|t| t.to_id == element.id).and_then(|t| editor::transitions::window(voice.track, t));
        let fade_out = voice.track.transitions.iter().find(|t| t.from_id == element.id).and_then(|t| editor::transitions::window(voice.track, t));
        let element_end = fade_out.map_or(element.end_time(), |(_, _, end)| end).to_seconds_f64();
        let audible_start = fade_in.map_or(element.start_time, |(_, start, _)| start).to_seconds_f64();
        let first = ((audible_start - start_seconds) * sample_rate as f64).ceil().max(0.0) as usize;
        let last = (((element_end - start_seconds) * sample_rate as f64).ceil().max(0.0) as usize).min(frames);
        if first >= last {
            continue;
        }
        let animated_volume = !animation::keyframes_of(element.animations.as_ref(), animation::VOLUME).is_empty();
        let base_db = element.volume().unwrap_or(0.0);
        let mut gain = db_to_linear(base_db) as f32;
        // Clip-local sample index of `first`.
        let clip_offset = ((start_seconds - element_start) * sample_rate as f64).round() as i64;
        let fade = |window: Option<(MediaTime, MediaTime, MediaTime)>, t: f64| {
            window.map(|(_, start, end)| ((t - start.to_seconds_f64()) / (end - start).to_seconds_f64().max(1e-9)).clamp(0.0, 1.0) as f32)
        };
        for frame in first..last {
            let clip_sample = clip_offset + frame as i64;
            let t = start_seconds + frame as f64 / sample_rate as f64;
            let mut transition_gain = 1.0f32;
            if let Some(p) = fade(fade_in, t).filter(|_| fade_in.is_some_and(|(_, s, e)| t >= s.to_seconds_f64() && t < e.to_seconds_f64())) {
                transition_gain *= p;
            }
            if let Some(p) = fade(fade_out, t).filter(|_| fade_out.is_some_and(|(_, s, e)| t >= s.to_seconds_f64() && t < e.to_seconds_f64())) {
                transition_gain *= 1.0 - p;
            }
            if animated_volume && frame % 64 == first % 64 {
                let t = MediaTime::from_seconds_f64(start_seconds + frame as f64 / sample_rate as f64).unwrap_or(MediaTime::ZERO);
                let local = element_local_time(t, element);
                gain = db_to_linear(animation::resolve_number(element.animations.as_ref(), animation::VOLUME, local, base_db)) as f32;
            }
            let [l, r] = voice.sample(clip_sample, sample_rate);
            out[frame * 2] += l * gain * transition_gain;
            out[frame * 2 + 1] += r * gain * transition_gain;
        }
    }
    master(out);
}

/// The web masters through a -1dB limiter and 0.98 headroom. A smooth soft
/// clip above the threshold does the same job without state, so any span
/// mixes identically.
fn master(samples: &mut [f32]) {
    const THRESHOLD: f32 = 0.891; // -1 dBFS
    for sample in samples {
        let magnitude = sample.abs();
        if magnitude > THRESHOLD {
            let over = magnitude - THRESHOLD;
            let limited = THRESHOLD + (1.0 - THRESHOLD) * (over / (1.0 - THRESHOLD)).tanh();
            *sample = sample.signum() * limited;
        }
        *sample *= MASTER_HEADROOM;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use editor::{AudioData, AudioSourceType, MediaAsset, MediaType, Retime, secs};

    fn project_with_tone(rate: f64, maintain_pitch: bool, volume: f64) -> (Project, AudioSources) {
        let mut project = Project::new("mix");
        project.media.push(MediaAsset {
            id: "tone".into(),
            name: "tone".into(),
            media_type: MediaType::Audio,
            path: "tone.wav".into(),
            width: None,
            height: None,
            duration: Some(secs(2.0)),
            fps: None,
            has_audio: true,
            animated: false,
        });
        let sr = 48_000;
        let samples: Vec<f32> = (0..sr * 2)
            .flat_map(|i| {
                let v = (i as f32 / sr as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.5;
                [v, v]
            })
            .collect();
        let sources = AudioSources::new();
        sources.insert("tone", Arc::new(AudioBuffer { sample_rate: sr, samples }));
        let mut element = Element::new(
            "tone",
            secs(1.0),
            secs(2.0 / rate),
            ElementKind::Audio(AudioData {
                source_type: AudioSourceType::Upload,
                media_id: Some("tone".into()),
                source_url: None,
                volume,
                muted: None,
                retime: Some(Retime { rate, maintain_pitch: Some(maintain_pitch) }),
            }),
        );
        element.source_duration = Some(secs(2.0));
        editor::timeline::insert_element(project.tracks_mut(), element, editor::timeline::Placement::FirstAvailable);
        (project, sources)
    }

    fn crossings(samples: &[f32]) -> usize {
        let left: Vec<f32> = samples.iter().step_by(2).copied().collect();
        left.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
    }

    #[test]
    fn silent_before_element_and_audible_inside() {
        let (project, sources) = project_with_tone(1.0, false, 0.0);
        let mut out = vec![0.0; 48_000 * 2];
        mix(&project, &sources, MediaTime::ZERO, 48_000, &mut out);
        assert!(out.iter().all(|s| *s == 0.0));
        mix(&project, &sources, secs(1.5), 48_000, &mut out);
        let peak = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!((peak - 0.49).abs() < 0.01, "peak {peak}");
        assert!((crossings(&out) as i32 - 880).abs() <= 4);
    }

    #[test]
    fn volume_in_db() {
        let (project, sources) = project_with_tone(1.0, false, -6.0);
        let mut out = vec![0.0; 4800 * 2];
        mix(&project, &sources, secs(1.5), 48_000, &mut out);
        let peak = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!((peak - 0.5 * 0.501 * 0.98).abs() < 0.01, "peak {peak}");
    }

    #[test]
    fn speed_raises_pitch_unless_maintained() {
        let (project, sources) = project_with_tone(2.0, false, 0.0);
        let mut out = vec![0.0; 24_000 * 2];
        mix(&project, &sources, secs(1.25), 48_000, &mut out);
        // 0.5s of 880Hz.
        assert!((crossings(&out) as i32 - 880).abs() <= 6, "{}", crossings(&out));
        let (project, sources) = project_with_tone(2.0, true, 0.0);
        mix(&project, &sources, secs(1.25), 48_000, &mut out);
        // 0.5s of 440Hz.
        assert!((crossings(&out) as i32 - 440).abs() <= 20, "{}", crossings(&out));
    }

    #[test]
    fn muted_track_is_silent() {
        let (mut project, sources) = project_with_tone(1.0, false, 0.0);
        project.tracks_mut().audio[0].muted = Some(true);
        let mut out = vec![0.0; 4800 * 2];
        mix(&project, &sources, secs(1.5), 48_000, &mut out);
        assert!(out.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn transitions_crossfade_audio() {
        let (mut project, sources) = project_with_tone(1.0, false, 0.0);
        // Clips with handles: A plays source 0..1.5s (0.5s tail left), B
        // source 0.5..2s (0.5s before it), meeting at 2.5s.
        let track = project.tracks().audio[0].id.clone();
        project.tracks_mut().audio[0].elements[0].duration = secs(1.5);
        project.tracks_mut().audio[0].elements[0].trim_end = secs(0.5);
        let first = project.tracks().audio[0].elements[0].clone();
        let mut second = first.clone();
        second.id = editor::new_id();
        second.start_time = secs(2.5);
        second.trim_start = secs(0.5);
        second.trim_end = MediaTime::ZERO;
        project.tracks_mut().audio[0].elements.push(second);
        editor::transitions::add_transition(project.tracks_mut(), &track, &first.id, editor::TransitionKind::Fade, secs(1.0)).unwrap();
        let mut out = vec![0.0; 4800 * 2];
        // At the cut both play at half gain, in phase: peak ~0.5.
        mix(&project, &sources, secs(2.45), 48_000, &mut out);
        let peak = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!(peak > 0.42 && peak < 0.55, "peak {peak}");
    }
}
