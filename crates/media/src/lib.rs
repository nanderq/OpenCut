//! Media for OpenCut: probing, decoding video, audio and images, and
//! encoding exports. Video and audio go through the FFmpeg libraries built
//! by `setup/setup.ts` (the same recipe CI uses for every platform); images
//! through the `image` crate, so animated GIF/WebP/PNG keep their frames.
//!
//! The FFmpeg build is LGPL with no external libraries, so it has no H.264
//! or VP8/VP9/AV1 encoder of its own. Exports encode H.264 with OpenH264 and
//! AV1 with rav1e, and mux and encode audio (AAC, Opus) with FFmpeg.
//!
//! On macOS, decoding and H.264 encoding use the hardware video engine
//! (VideoToolbox) and fall back to the above where it can't.

use std::path::Path;
use std::sync::Once;

pub use ffmpeg_next as ffmpeg;

pub mod audio;
pub mod encode;
pub mod image;
pub mod probe;
pub mod video;
#[cfg(target_os = "macos")]
mod videotoolbox;

pub use audio::{AudioBuffer, decode_audio};
pub use encode::{Encoder, EncoderConfig, ExportFormat};
pub use image::{DecodedImage, decode_image, sniff_image_format};
pub use probe::{MediaInfo, MediaKind, probe};
pub use video::VideoDecoder;

#[derive(Debug, thiserror::Error)]
pub enum MediaError {
    #[error("could not read {0}: {1}")]
    Io(String, std::io::Error),
    #[error("FFmpeg: {0}")]
    Ffmpeg(#[from] ffmpeg::Error),
    #[error("decode failed: {0}")]
    Decode(String),
    #[error("encode failed: {0}")]
    Encode(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, MediaError>;

/// Initialises FFmpeg once and quiets its logging.
pub fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        ffmpeg::init().expect("FFmpeg failed to initialise");
        ffmpeg::util::log::set_level(if std::env::var_os("OPENCUT_FFMPEG_LOG").is_some() { ffmpeg::util::log::Level::Debug } else { ffmpeg::util::log::Level::Error });
    });
}

/// Whether to try the hardware video engine. `OPENCUT_NO_HWACCEL=1` turns
/// it off, to compare or to rule it out.
pub(crate) fn hardware_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| cfg!(target_os = "macos") && std::env::var_os("OPENCUT_NO_HWACCEL").is_none())
}

/// A decoded picture: BGRA, 8 bits per channel, straight (not
/// premultiplied) alpha, rows packed with no padding. BGRA is what both the
/// compositor's textures and GPUI's images use.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    /// Every pixel is fully opaque.
    pub opaque: bool,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.width, self.height)
    }
}

impl Frame {
    pub fn new(width: u32, height: u32, bgra: Vec<u8>) -> Self {
        debug_assert_eq!(bgra.len(), (width * height * 4) as usize);
        let opaque = bgra.iter().skip(3).step_by(4).all(|&a| a == 255);
        Self { width, height, bgra, opaque }
    }

    /// A frame known to be opaque (decoded video), skipping the check.
    pub fn new_opaque(width: u32, height: u32, bgra: Vec<u8>) -> Self {
        debug_assert_eq!(bgra.len(), (width * height * 4) as usize);
        Self { width, height, bgra, opaque: true }
    }

    pub fn from_rgba(width: u32, height: u32, mut rgba: Vec<u8>) -> Self {
        for pixel in rgba.as_chunks_mut::<4>().0.iter_mut() {
            pixel.swap(0, 2);
        }
        Self::new(width, height, rgba)
    }

    /// RGBA of one pixel (for tests and colour pickers).
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.bgra[i + 2], self.bgra[i + 1], self.bgra[i], self.bgra[i + 3]]
    }

    pub fn to_rgba(&self) -> Vec<u8> {
        let mut rgba = self.bgra.clone();
        for pixel in rgba.as_chunks_mut::<4>().0.iter_mut() {
            pixel.swap(0, 2);
        }
        rgba
    }

    /// Scales to fit within `max` x `max` (keeping aspect ratio).
    pub fn thumbnail(&self, max: u32) -> Frame {
        let scale = (max as f64 / self.width as f64).min(max as f64 / self.height as f64).min(1.0);
        let w = ((self.width as f64 * scale).round() as u32).max(1);
        let h = ((self.height as f64 * scale).round() as u32).max(1);
        let rgba = ::image::RgbaImage::from_raw(self.width, self.height, self.to_rgba()).expect("frame size");
        let resized = ::image::imageops::resize(&rgba, w, h, ::image::imageops::FilterType::Triangle);
        Frame::from_rgba(w, h, resized.into_raw())
    }
}

/// A small preview image for the media library.
pub fn thumbnail(path: &Path, max: u32) -> Result<Frame> {
    if crate::image::sniff_file(path).is_some() {
        let image = decode_image(path, Some(max.max(64) * 2))?;
        return Ok(image.first.thumbnail(max));
    }
    let mut decoder = VideoDecoder::open(path, Some(max * 2))?;
    let info = probe(path)?;
    let at = info.duration.map_or(0.0, |d| (d * 0.1).min(1.0));
    let frame = decoder.frame_at(at)?.ok_or_else(|| MediaError::Decode("no video frame".into()))?;
    Ok(frame.thumbnail(max))
}

#[cfg(test)]
pub(crate) mod test_media {
    use std::path::PathBuf;
    use std::process::Command;

    /// Generates a test clip with the system `ffmpeg` CLI when available
    /// (the FFmpeg build here has no programs). Returns None otherwise so
    /// tests can skip.
    pub fn clip(name: &str, args: &[&str]) -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/media-fixtures");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(name);
        if path.exists() {
            return Some(path);
        }
        let status = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(args)
            .arg(&path)
            .status()
            .ok()?;
        status.success().then_some(path)
    }

    /// 2s 320x240 @ 25fps test pattern with a 440Hz tone.
    pub fn sample_video() -> Option<PathBuf> {
        clip(
            "sample.mp4",
            &[
                "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25:duration=2",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
                "-c:v", "mpeg4", "-q:v", "3", "-c:a", "aac", "-shortest",
            ],
        )
    }
}
