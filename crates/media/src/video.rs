//! Random-access video frame decoding (`services/video-cache/`).
//!
//! `frame_at` returns the frame on screen at a source time. Playback asks
//! for increasing times, which decode forward from where the decoder is;
//! jumping back or far ahead seeks to the keyframe before and decodes up.

use std::path::Path;
use std::sync::Arc;

use crate::{Frame, MediaError, Result, ffmpeg, init};
use ffmpeg::format::Pixel;
use ffmpeg::software::scaling::{Context as Scaler, Flags};

/// Decoded frames kept for scrubbing: up to 2s at 30fps, in at most this
/// much memory, but always enough to hold the ones decoded ahead.
const RECENT_FRAMES: usize = 60;
const RECENT_BYTES: usize = 192 << 20;
const RECENT_MIN: usize = 6;

/// Decoding forward is cheaper than seeking for gaps up to this long.
const MAX_FORWARD_DECODE: f64 = 2.0;

struct Decoded {
    frame: ffmpeg::frame::Video,
    time: f64,
}

/// swscale contexts aren't tied to the thread that made them; they only
/// must not be used from two at once, which `&mut` guarantees.
struct SendScaler(Scaler);
unsafe impl Send for SendScaler {}

pub struct VideoDecoder {
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::decoder::Video,
    stream_index: usize,
    time_base: f64,
    start_time: f64,
    frame_duration: f64,
    scaler: Option<(SendScaler, Pixel, u32, u32)>,
    /// Decoding on the hardware video engine.
    hardware: bool,
    #[cfg(target_os = "macos")]
    converter: Option<crate::videotoolbox::Converter>,
    out_width: u32,
    out_height: u32,
    /// Last frame handed out (or reached), and the one decoded after it.
    current: Option<Decoded>,
    current_converted: Option<(f64, Arc<Frame>)>,
    pending: Option<Decoded>,
    eof: bool,
    /// Recently shown frames, so scrubbing back and forth doesn't seek and
    /// re-decode from the last keyframe each time.
    recent: std::collections::VecDeque<(f64, Arc<Frame>)>,
    pub width: u32,
    pub height: u32,
    pub duration: Option<f64>,
}

impl VideoDecoder {
    /// Opens the best video stream. `max_size` limits the output frames to
    /// fit within that many pixels (the preview decodes smaller frames).
    ///
    /// Decodes in hardware when it can. FFmpeg only knows whether it can
    /// once it has decoded something, so this decodes the first frame.
    pub fn open(path: &Path, max_size: Option<u32>) -> Result<Self> {
        if crate::hardware_enabled()
            && let Ok(mut decoder) = Self::open_with(path, max_size, true)
            && let Ok(Some(first)) = decoder.decode_next()
            && first.frame.format() == Pixel::VIDEOTOOLBOX
        {
            decoder.pending = Some(first);
            return Ok(decoder);
        }
        Self::open_with(path, max_size, false)
    }

    fn open_with(path: &Path, max_size: Option<u32>, hardware: bool) -> Result<Self> {
        init();
        let input = ffmpeg::format::input(&path)?;
        let stream = input
            .streams()
            .best(ffmpeg::media::Type::Video)
            .ok_or_else(|| MediaError::Unsupported(format!("{} has no video", path.display())))?;
        let stream_index = stream.index();
        let time_base = f64::from(stream.time_base());
        let start_time = if stream.start_time() == ffmpeg::ffi::AV_NOPTS_VALUE {
            0.0
        } else {
            stream.start_time() as f64 * time_base
        };
        let rate = stream.avg_frame_rate();
        let fps = if rate.numerator() > 0 && rate.denominator() > 0 { f64::from(rate) } else { 30.0 };
        let decoder = open_codec(stream.parameters(), hardware)?;
        let (width, height) = (decoder.width(), decoder.height());
        let (out_width, out_height) = fit(width, height, max_size);
        let duration = (input.duration() > 0).then(|| input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE));
        Ok(Self {
            input,
            decoder,
            stream_index,
            time_base,
            start_time,
            frame_duration: 1.0 / fps,
            scaler: None,
            hardware,
            #[cfg(target_os = "macos")]
            converter: None,
            out_width,
            out_height,
            current: None,
            current_converted: None,
            pending: None,
            eof: false,
            recent: std::collections::VecDeque::new(),
            width,
            height,
            duration,
        })
    }

    pub fn output_size(&self) -> (u32, u32) {
        (self.out_width, self.out_height)
    }

    /// Reads packets until the decoder yields a frame. None at the end.
    fn decode_next(&mut self) -> Result<Option<Decoded>> {
        let mut frame = ffmpeg::frame::Video::empty();
        loop {
            match self.decoder.receive_frame(&mut frame) {
                Ok(()) => {
                    let pts = frame.timestamp().or(frame.pts()).unwrap_or(0);
                    let time = pts as f64 * self.time_base - self.start_time;
                    return Ok(Some(Decoded { frame, time }));
                }
                Err(ffmpeg::Error::Eof) => return Ok(None),
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::util::error::EAGAIN => {}
                Err(error) => return Err(error.into()),
            }
            if self.eof {
                return Ok(None);
            }
            let mut packet = ffmpeg::Packet::empty();
            match packet.read(&mut self.input) {
                Ok(()) => {
                    if packet.stream() == self.stream_index {
                        // Corrupt packets are skipped rather than failing,
                        // but only once software has had a go at them.
                        let sent = self.decoder.send_packet(&packet);
                        if self.hardware {
                            sent?;
                        }
                    }
                }
                Err(ffmpeg::Error::Eof) => {
                    self.eof = true;
                    self.decoder.send_eof()?;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn seek(&mut self, seconds: f64) -> Result<()> {
        let target = ((seconds + self.start_time).max(0.0) * f64::from(ffmpeg::ffi::AV_TIME_BASE)) as i64;
        self.input.seek(target, ..target)?;
        self.decoder.flush();
        self.current = None;
        self.pending = None;
        self.eof = false;
        Ok(())
    }

    /// The frame showing at `seconds` (source time from the start of the
    /// stream). Past the end, the last frame.
    pub fn frame_at(&mut self, seconds: f64) -> Result<Option<Arc<Frame>>> {
        match self.decode_frame_at(seconds) {
            Err(error) if self.hardware => {
                log::warn!("hardware decoding failed ({error}); continuing in software");
                self.switch_to_software(seconds)?;
                self.decode_frame_at(seconds)
            }
            result => result,
        }
    }

    fn switch_to_software(&mut self, seconds: f64) -> Result<()> {
        let parameters = self.input.stream(self.stream_index).expect("video stream").parameters();
        self.decoder = open_codec(parameters, false)?;
        self.hardware = false;
        self.current_converted = None;
        self.seek(seconds)
    }

    fn decode_frame_at(&mut self, seconds: f64) -> Result<Option<Arc<Frame>>> {
        let seconds = seconds.max(0.0);
        // Half a frame of slack so frame-aligned requests land on their frame
        // despite rounding.
        let target = seconds + self.frame_duration * 0.5;
        if let Some((_, frame)) = self.recent.iter().find(|(time, _)| *time <= target && target < time + self.frame_duration) {
            return Ok(Some(frame.clone()));
        }
        if let Some((time, frame)) = &self.current_converted {
            let next_time = self.pending.as_ref().map(|p| p.time);
            if *time <= target && next_time.is_none_or(|next| target < next) && self.current.as_ref().is_some_and(|c| c.time == *time) {
                return Ok(Some(frame.clone()));
            }
        }
        let behind = self.current.as_ref().is_some_and(|c| c.time > target);
        let far_ahead = self
            .current
            .as_ref()
            .or(self.pending.as_ref())
            .is_none_or(|c| target - c.time > MAX_FORWARD_DECODE);
        if behind || (far_ahead && (self.current.is_some() || self.pending.is_some())) {
            self.seek(seconds)?;
        }
        loop {
            let next = match self.pending.take() {
                Some(pending) => Some(pending),
                None => self.decode_next()?,
            };
            match next {
                Some(decoded) if decoded.time <= target || self.current.is_none() => {
                    let first_after_seek = self.current.is_none() && decoded.time > target;
                    self.current = Some(decoded);
                    if first_after_seek {
                        // Seeked past (stream starts later than asked); show it.
                        break;
                    }
                }
                Some(decoded) => {
                    self.pending = Some(decoded);
                    break;
                }
                None => break,
            }
        }
        let Some(current) = &self.current else { return Ok(None) };
        let time = current.time;
        if let Some((converted_time, frame)) = &self.current_converted
            && *converted_time == time
        {
            return Ok(Some(frame.clone()));
        }
        let frame = Arc::new(self.convert(time)?);
        self.current_converted = Some((time, frame.clone()));
        // Only frames whose successor is known are safe to reuse by range.
        if self.pending.is_some() {
            self.recent.push_back((time, frame.clone()));
            let frame_bytes = self.out_width as usize * self.out_height as usize * 4;
            if self.recent.len() > (RECENT_BYTES / frame_bytes).clamp(RECENT_MIN, RECENT_FRAMES) {
                self.recent.pop_front();
            }
        }
        Ok(Some(frame))
    }

    fn convert(&mut self, _time: f64) -> Result<Frame> {
        let source = &self.current.as_ref().expect("current frame").frame;
        #[cfg(target_os = "macos")]
        if source.format() == Pixel::VIDEOTOOLBOX {
            let converter = match &mut self.converter {
                Some(converter) => converter,
                None => self.converter.insert(crate::videotoolbox::Converter::new(self.out_width, self.out_height)?),
            };
            return Ok(Frame::new_opaque(self.out_width, self.out_height, converter.convert(source)?));
        }
        let (format, width, height) = (source.format(), source.width(), source.height());
        let rebuild = self.scaler.as_ref().is_none_or(|(_, f, w, h)| (*f, *w, *h) != (format, width, height));
        if rebuild {
            let scaler = Scaler::get(format, width, height, Pixel::BGRA, self.out_width, self.out_height, Flags::BILINEAR)?;
            self.scaler = Some((SendScaler(scaler), format, width, height));
        }
        let mut output = ffmpeg::frame::Video::empty();
        let (scaler, ..) = self.scaler.as_mut().expect("scaler");
        scaler.0.run(source, &mut output)?;
        let stride = output.stride(0);
        let row = self.out_width as usize * 4;
        let data = output.data(0);
        let mut bgra = Vec::with_capacity(row * self.out_height as usize);
        for y in 0..self.out_height as usize {
            bgra.extend_from_slice(&data[y * stride..y * stride + row]);
        }
        // Video has no alpha channel worth keeping; make sure it's opaque.
        for pixel in bgra.as_chunks_mut::<4>().0.iter_mut() {
            pixel[3] = 255;
        }
        Ok(Frame::new_opaque(self.out_width, self.out_height, bgra))
    }
}

fn open_codec(parameters: ffmpeg::codec::Parameters, hardware: bool) -> Result<ffmpeg::decoder::Video> {
    let mut context = ffmpeg::codec::context::Context::from_parameters(parameters)?;
    // Threads only add delay when the hardware does the work.
    #[cfg(target_os = "macos")]
    if hardware {
        crate::videotoolbox::attach(&mut context)?;
    }
    if !hardware {
        context.set_threading(ffmpeg::threading::Config { kind: ffmpeg::threading::Type::Frame, count: 0 });
    }
    Ok(context.decoder().video()?)
}

fn fit(width: u32, height: u32, max: Option<u32>) -> (u32, u32) {
    let (w, h) = match max {
        Some(max) if width > max || height > max => {
            let scale = (max as f64 / width as f64).min(max as f64 / height as f64);
            ((width as f64 * scale).round() as u32, (height as f64 * scale).round() as u32)
        }
        _ => (width, height),
    };
    (w.max(2), h.max(2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_media::{clip, sample_video};

    #[test]
    fn decodes_sequentially_and_seeks() {
        let Some(path) = sample_video() else { return };
        let mut decoder = VideoDecoder::open(&path, None).unwrap();
        assert_eq!(decoder.output_size(), (320, 240));
        let first = decoder.frame_at(0.0).unwrap().unwrap();
        assert_eq!((first.width, first.height), (320, 240));
        let a = decoder.frame_at(0.5).unwrap().unwrap();
        let b = decoder.frame_at(0.52).unwrap().unwrap();
        assert!(Arc::ptr_eq(&a, &b), "same frame within one frame duration");
        let later = decoder.frame_at(1.5).unwrap().unwrap();
        assert_ne!(*later, *a);
        // Back: seeks and lands on the same picture as before.
        let again = decoder.frame_at(0.5).unwrap().unwrap();
        assert_eq!(*again, *a);
        // Past the end: the last frame.
        assert!(decoder.frame_at(10.0).unwrap().is_some());
    }

    #[test]
    fn frame_numbers_match_time() {
        // Each frame shows its number as a distinct grey level.
        let Some(path) = clip(
            "grey-ramp.mp4",
            &["-f", "lavfi", "-i", "color=c=black:size=64x64:rate=10:duration=3", "-vf", "geq=lum='N*8':cb=128:cr=128", "-c:v", "mpeg4", "-q:v", "1"],
        ) else {
            return;
        };
        let mut decoder = VideoDecoder::open(&path, None).unwrap();
        let level = |decoder: &mut VideoDecoder, t: f64| decoder.frame_at(t).unwrap().unwrap().pixel(32, 32)[1] as i32;
        let expected = |n: i32| {
            // limited-range luma → full-range RGB
            ((n * 8 - 16) as f64 * 255.0 / 219.0).round().clamp(0.0, 255.0) as i32
        };
        for (t, n) in [(0.0, 0), (0.35, 3), (1.0, 10), (2.95, 29), (0.1, 1)] {
            let got = level(&mut decoder, t);
            assert!((got - expected(n)).abs() <= 6, "t={t}: got {got}, expected ~{}", expected(n));
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn hardware_matches_software() {
        // Tagged BT.709, which hardware would convert differently if left to.
        let Some(path) = clip(
            "h264-709.mp4",
            &["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"],
        ) else {
            return;
        };
        let mut hardware = VideoDecoder::open(&path, None).unwrap();
        if !hardware.hardware {
            return; // no video engine here (some CI machines)
        }
        let mut software = VideoDecoder::open_with(&path, None, false).unwrap();
        let mut compare = |hardware: &mut VideoDecoder, t: f64| {
            let (a, b) = (hardware.frame_at(t).unwrap().unwrap(), software.frame_at(t).unwrap().unwrap());
            assert_eq!((a.width, a.height), (b.width, b.height));
            assert!(a.bgra.iter().skip(3).step_by(4).all(|&alpha| alpha == 255));
            let total: u64 = a.bgra.iter().zip(&b.bgra).map(|(x, y)| x.abs_diff(*y) as u64).sum();
            let mean = total as f64 / a.bgra.len() as f64;
            assert!(mean < 2.0, "t={t}: mean difference {mean}");
        };
        // Forward, back, far ahead and past the end.
        for t in [0.0, 0.1, 0.5, 0.2, 1.9, 1.0, 10.0] {
            compare(&mut hardware, t);
        }
        // Falling back halfway lands on the same frames.
        hardware.switch_to_software(0.7).unwrap();
        compare(&mut hardware, 0.7);
    }

    #[test]
    fn scales_to_max_size() {
        let Some(path) = sample_video() else { return };
        let mut decoder = VideoDecoder::open(&path, Some(160)).unwrap();
        let frame = decoder.frame_at(0.0).unwrap().unwrap();
        assert_eq!((frame.width, frame.height), (160, 120));
    }
}
