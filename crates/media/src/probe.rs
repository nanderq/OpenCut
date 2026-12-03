//! What a media file holds (`media/processing.ts`, `media/mediabunny.ts`).

use std::path::Path;

use crate::image::{decode_image, sniff_file};
use crate::{MediaError, Result, ffmpeg, init};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub kind: MediaKind,
    /// Seconds; None for still images.
    pub duration: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub has_audio: bool,
    /// Animated GIF / WebP / PNG.
    pub animated: bool,
}

pub fn probe(path: &Path) -> Result<MediaInfo> {
    if sniff_file(path).is_some() {
        let image = decode_image(path, Some(64))?;
        // Report the true size, not the decoded thumbnail's.
        let (width, height) = ::image::ImageReader::open(path)
            .and_then(|reader| reader.with_guessed_format())
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
            .unwrap_or((image.width, image.height));
        return Ok(MediaInfo {
            kind: MediaKind::Image,
            duration: image.is_animated().then_some(image.loop_duration),
            width: Some(width),
            height: Some(height),
            fps: None,
            has_audio: false,
            animated: image.is_animated(),
        });
    }
    init();
    let input = ffmpeg::format::input(&path)?;
    let duration = (input.duration() > 0).then(|| input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE));
    let audio = input.streams().best(ffmpeg::media::Type::Audio);
    let video = input.streams().best(ffmpeg::media::Type::Video).filter(|stream| {
        // Cover art in audio files is a one-picture "video" stream.
        stream.disposition() & ffmpeg::format::stream::Disposition::ATTACHED_PIC
            != ffmpeg::format::stream::Disposition::ATTACHED_PIC
    });
    match video {
        Some(stream) => {
            let decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters())?.decoder().video()?;
            let rate = stream.avg_frame_rate();
            let fps = (rate.denominator() != 0 && rate.numerator() > 0).then(|| f64::from(rate));
            let stream_duration = (stream.duration() > 0).then(|| stream.duration() as f64 * f64::from(stream.time_base()));
            Ok(MediaInfo {
                kind: MediaKind::Video,
                duration: duration.or(stream_duration),
                width: Some(decoder.width()),
                height: Some(decoder.height()),
                fps,
                has_audio: audio.is_some(),
                animated: false,
            })
        }
        None if audio.is_some() => Ok(MediaInfo {
            kind: MediaKind::Audio,
            duration,
            width: None,
            height: None,
            fps: None,
            has_audio: true,
            animated: false,
        }),
        None => Err(MediaError::Unsupported(format!("{} has no audio or video", path.display()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_media::sample_video;

    #[test]
    fn probes_video_with_audio() {
        let Some(path) = sample_video() else { return };
        let info = probe(&path).unwrap();
        assert_eq!(info.kind, MediaKind::Video);
        assert_eq!((info.width, info.height), (Some(320), Some(240)));
        assert!((info.fps.unwrap() - 25.0).abs() < 0.01);
        assert!(info.has_audio);
        assert!((info.duration.unwrap() - 2.0).abs() < 0.1);
    }

    #[test]
    fn probes_animated_gif() {
        let dir = std::env::temp_dir().join("opencut-probe-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("anim.bin"); // extension deliberately wrong: format is sniffed
        std::fs::write(&path, crate::image::tests_support::sample_gif()).unwrap();
        let info = probe(&path).unwrap();
        assert_eq!(info.kind, MediaKind::Image);
        assert!(info.animated);
        assert!((info.duration.unwrap() - 0.35).abs() < 1e-6);
        assert_eq!((info.width, info.height), (Some(8), Some(6)));
    }
}
