//! Constant-rate retiming (`apps/web/src/retime/`).

use time::MediaTime;

use crate::model::Retime;

pub const DEFAULT_RATE: f64 = 1.0;
pub const MIN_RATE: f64 = 0.01;
pub const MAX_RATE: f64 = 5.0;
/// Speed presets offered in the inspector (`retime/presets.ts`).
pub const PRESETS: [f64; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 4.0];

pub fn clamp_rate(rate: f64) -> f64 {
    if !rate.is_finite() || rate <= 0.0 { DEFAULT_RATE } else { rate.clamp(MIN_RATE, MAX_RATE) }
}

pub fn rate(retime: Option<Retime>) -> f64 {
    clamp_rate(retime.map_or(DEFAULT_RATE, |r| r.rate))
}

pub fn maintain_pitch(retime: Option<Retime>) -> bool {
    retime.and_then(|r| r.maintain_pitch).unwrap_or(false)
}

/// Source time covered by `clip` of timeline time.
pub fn source_span(clip: MediaTime, rate: f64) -> MediaTime {
    MediaTime::from_ticks(((clip.as_ticks().max(0) as f64) * rate).round() as i64)
}

/// Like `source_span` but keeps the sign.
pub fn source_span_signed(clip: MediaTime, rate: f64) -> MediaTime {
    MediaTime::from_ticks(((clip.as_ticks() as f64) * rate).round() as i64)
}

/// Timeline time needed to play `source` of source time.
pub fn timeline_span(source: MediaTime, rate: f64) -> MediaTime {
    if source <= MediaTime::ZERO {
        return MediaTime::ZERO;
    }
    MediaTime::from_ticks(((source.as_ticks() as f64) / rate).round() as i64)
}

/// Source time (seconds) for a clip-local time (seconds).
pub fn source_seconds_at(clip_seconds: f64, rate: f64) -> f64 {
    clip_seconds * rate
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::secs;

    #[test]
    fn clamps_and_converts() {
        assert_eq!(clamp_rate(0.0), 1.0);
        assert_eq!(clamp_rate(10.0), MAX_RATE);
        assert_eq!(source_span(secs(2.0), 2.0), secs(4.0));
        assert_eq!(timeline_span(secs(4.0), 2.0), secs(2.0));
    }
}
