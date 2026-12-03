//! Still and animated images (`services/renderer/nodes/image-node.ts`).
//!
//! GIF, WebP and PNG can be animated. All frames are decoded up front with
//! their delays; delays of 10ms or less count as 100ms, as browsers do. The
//! frame for a clip time is picked modulo the loop length, so the animation
//! loops for as long as the clip lasts. The format is sniffed from the
//! file's magic bytes, never its extension.

use std::io::{BufReader, Cursor};
use std::path::Path;
use std::sync::Arc;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, DynamicImage, ImageReader};

use crate::{Frame, MediaError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Gif,
    WebP,
    Png,
    Jpeg,
    Bmp,
}

/// Identifies an image format from its first bytes.
pub fn sniff_image_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.len() >= 4 && &bytes[0..4] == b"GIF8" {
        return Some(ImageFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(ImageFormat::WebP);
    }
    if bytes.len() >= 4 && bytes[0] == 0x89 && &bytes[1..4] == b"PNG" {
        return Some(ImageFormat::Png);
    }
    if bytes.len() >= 3 && bytes[0..3] == [0xFF, 0xD8, 0xFF] {
        return Some(ImageFormat::Jpeg);
    }
    if bytes.len() >= 2 && &bytes[0..2] == b"BM" {
        return Some(ImageFormat::Bmp);
    }
    None
}

pub fn sniff_file(path: &Path) -> Option<ImageFormat> {
    use std::io::Read;
    let mut header = [0u8; 16];
    let mut file = std::fs::File::open(path).ok()?;
    let read = file.read(&mut header).ok()?;
    sniff_image_format(&header[..read])
}

/// Browsers play very short frame delays as 100ms.
pub fn normalize_delay_seconds(seconds: f64) -> f64 {
    if seconds > 0.01 { seconds } else { 0.1 }
}

#[derive(Debug, Clone)]
pub struct AnimationFrame {
    pub frame: Arc<Frame>,
    /// Frame start within one loop, in seconds.
    pub start: f64,
}

#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    /// The still image, or the first frame of an animation.
    pub first: Arc<Frame>,
    /// Set for animations with more than one frame.
    pub frames: Vec<AnimationFrame>,
    pub loop_duration: f64,
}

impl DecodedImage {
    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1 && self.loop_duration > 0.0
    }

    /// The frame to draw `seconds` into the clip (`getImageFrameAt`).
    pub fn frame_at(&self, seconds: f64) -> &Arc<Frame> {
        if !self.is_animated() {
            return &self.first;
        }
        let t = seconds.rem_euclid(self.loop_duration);
        // Last frame whose start is <= t.
        let index = self.frames.partition_point(|frame| frame.start <= t).saturating_sub(1);
        &self.frames[index].frame
    }
}

fn to_frame(image: DynamicImage, max_size: Option<u32>) -> Frame {
    let image = match max_size {
        Some(max) if image.width() > max || image.height() > max => {
            let scale = (max as f64 / image.width() as f64).min(max as f64 / image.height() as f64);
            let w = ((image.width() as f64 * scale).round() as u32).max(1);
            let h = ((image.height() as f64 * scale).round() as u32).max(1);
            image.resize_exact(w, h, image::imageops::FilterType::Triangle)
        }
        _ => image,
    };
    let rgba = image.into_rgba8();
    Frame::from_rgba(rgba.width(), rgba.height(), rgba.into_raw())
}

fn collect_animation<'a>(frames: image::Frames<'a>, max_size: Option<u32>) -> Result<Vec<(Frame, f64)>> {
    let mut out = Vec::new();
    for frame in frames {
        let frame = frame.map_err(|e| MediaError::Decode(e.to_string()))?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let seconds = if denominator == 0 { 0.0 } else { numerator as f64 / denominator as f64 / 1000.0 };
        let buffer = DynamicImage::ImageRgba8(frame.into_buffer());
        out.push((to_frame(buffer, max_size), normalize_delay_seconds(seconds)));
    }
    Ok(out)
}

fn decode_animation(bytes: &[u8], format: ImageFormat, max_size: Option<u32>) -> Result<Option<Vec<(Frame, f64)>>> {
    let err = |e: image::ImageError| MediaError::Decode(e.to_string());
    let frames = match format {
        ImageFormat::Gif => {
            let decoder = GifDecoder::new(BufReader::new(Cursor::new(bytes))).map_err(err)?;
            collect_animation(decoder.into_frames(), max_size)?
        }
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes)).map_err(err)?;
            if !decoder.has_animation() {
                return Ok(None);
            }
            collect_animation(decoder.into_frames(), max_size)?
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes)).map_err(err)?;
            if !decoder.is_apng().map_err(err)? {
                return Ok(None);
            }
            collect_animation(decoder.apng().map_err(err)?.into_frames(), max_size)?
        }
        _ => return Ok(None),
    };
    Ok((frames.len() > 1).then_some(frames))
}

/// Decodes an image file, with every frame if it's animated. `max_size`
/// scales it to fit within that many pixels (the preview uses 2048).
pub fn decode_image_bytes(bytes: &[u8], max_size: Option<u32>) -> Result<DecodedImage> {
    let format = sniff_image_format(bytes).ok_or_else(|| MediaError::Unsupported("unknown image format".into()))?;
    if let Some(frames) = decode_animation(bytes, format, max_size)? {
        let mut start = 0.0;
        let mut animation = Vec::with_capacity(frames.len());
        for (frame, delay) in frames {
            animation.push(AnimationFrame { frame: Arc::new(frame), start });
            start += delay;
        }
        let first = animation[0].frame.clone();
        return Ok(DecodedImage { width: first.width, height: first.height, first, frames: animation, loop_duration: start });
    }
    let image = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| MediaError::Decode(e.to_string()))?
        .decode()
        .map_err(|e| MediaError::Decode(e.to_string()))?;
    let first = Arc::new(to_frame(image, max_size));
    Ok(DecodedImage { width: first.width, height: first.height, first, frames: Vec::new(), loop_duration: 0.0 })
}

pub fn decode_image(path: &Path, max_size: Option<u32>) -> Result<DecodedImage> {
    let bytes = std::fs::read(path).map_err(|e| MediaError::Io(path.display().to_string(), e))?;
    decode_image_bytes(&bytes, max_size)
}

#[cfg(test)]
pub(crate) mod tests_support {
    use image::codecs::gif::GifEncoder;
    use image::{Delay, Rgba, RgbaImage};

    /// A 3-frame GIF: red 50ms, green 0ms (→100ms), blue 200ms.
    pub(crate) fn sample_gif() -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(image::codecs::gif::Repeat::Infinite).unwrap();
            for (color, ms) in [([255, 0, 0, 255], 50), ([0, 255, 0, 255], 0), ([0, 0, 255, 255], 200)] {
                let buffer = RgbaImage::from_pixel(8, 6, Rgba(color));
                let frame = image::Frame::from_parts(buffer, 0, 0, Delay::from_numer_denom_ms(ms, 1));
                encoder.encode_frame(frame).unwrap();
            }
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::tests_support::sample_gif;
    use image::{Rgba, RgbaImage};

    #[test]
    fn sniffs_magic_bytes() {
        assert_eq!(sniff_image_format(b"GIF89a......"), Some(ImageFormat::Gif));
        assert_eq!(sniff_image_format(b"RIFF\0\0\0\0WEBPVP8 "), Some(ImageFormat::WebP));
        assert_eq!(sniff_image_format(&[0x89, b'P', b'N', b'G', 13, 10]), Some(ImageFormat::Png));
        assert_eq!(sniff_image_format(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImageFormat::Jpeg));
        assert_eq!(sniff_image_format(b"nope"), None);
    }

    #[test]
    fn animated_gif_loops_with_normalized_delays() {
        let image = decode_image_bytes(&sample_gif(), None).unwrap();
        assert!(image.is_animated());
        assert_eq!(image.frames.len(), 3);
        // GIF delays are in 10ms units: 50ms, 0 → 100ms, 200ms.
        assert!((image.loop_duration - 0.35).abs() < 1e-9, "{}", image.loop_duration);
        let color = |t: f64| image.frame_at(t).pixel(0, 0);
        assert_eq!(color(0.0), [255, 0, 0, 255]);
        assert_eq!(color(0.06), [0, 255, 0, 255]);
        assert_eq!(color(0.2), [0, 0, 255, 255]);
        // Loops: 0.35 + 0.06 is green again; negative times wrap too.
        assert_eq!(color(0.41), [0, 255, 0, 255]);
        assert_eq!(color(-0.1), [0, 0, 255, 255]);
    }

    #[test]
    fn still_png_is_not_animated() {
        let mut bytes = Vec::new();
        RgbaImage::from_pixel(4, 4, Rgba([1, 2, 3, 255]))
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let image = decode_image_bytes(&bytes, None).unwrap();
        assert!(!image.is_animated());
        assert_eq!(image.frame_at(5.0).pixel(0, 0), [1, 2, 3, 255]);
    }

    #[test]
    fn max_size_scales_down() {
        let mut bytes = Vec::new();
        RgbaImage::from_pixel(400, 100, Rgba([1, 2, 3, 255]))
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let image = decode_image_bytes(&bytes, Some(200)).unwrap();
        assert_eq!((image.width, image.height), (200, 50));
    }
}
