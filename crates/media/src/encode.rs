//! Export encoding and muxing (`services/renderer/scene-exporter.ts`).
//!
//! MP4 is H.264 (OpenH264) + AAC; WebM is AV1 (rav1e) + Opus. FFmpeg's
//! libavformat writes the container and its native AAC / Opus encoders do
//! the audio. Frames come in as BGRA; dimensions must be even (callers
//! round the canvas, see `even_dimensions`).

use std::path::{Path, PathBuf};

use ffmpeg::ChannelLayout;
use ffmpeg::format::Sample;
use ffmpeg::format::sample::Type as SampleType;
use ffmpeg::software::scaling::{Context as Scaler, Flags};

use crate::{MediaError, Result, ffmpeg, init};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Mp4,
    WebM,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::WebM => "webm",
        }
    }
}

/// `export/index.ts` EXPORT_QUALITY_VALUES.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Low,
    Medium,
    High,
    VeryHigh,
}

impl Quality {
    pub const ALL: [Quality; 4] = [Self::Low, Self::Medium, Self::High, Self::VeryHigh];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::VeryHigh => "Very high",
        }
    }

    /// Bits per pixel per frame for H.264.
    fn bits_per_pixel(self) -> f64 {
        match self {
            Self::Low => 0.04,
            Self::Medium => 0.07,
            Self::High => 0.12,
            Self::VeryHigh => 0.2,
        }
    }

    /// rav1e quantizer (0 best – 255 worst).
    fn av1_quantizer(self) -> usize {
        match self {
            Self::Low => 180,
            Self::Medium => 140,
            Self::High => 100,
            Self::VeryHigh => 60,
        }
    }

    fn audio_bitrate(self) -> usize {
        match self {
            Self::Low => 96_000,
            Self::Medium => 128_000,
            Self::High => 192_000,
            Self::VeryHigh => 256_000,
        }
    }
}

/// Rounds a size up to even numbers: H.264 (4:2:0) rejects odd sizes like
/// 720x405 (`renderer-manager.ts`, commit 50bc02b7).
pub fn even_dimensions(width: u32, height: u32) -> (u32, u32) {
    let even = |value: u32| value.max(2).div_ceil(2) * 2;
    (even(width), even(height))
}

#[derive(Debug, Clone)]
pub struct EncoderConfig {
    pub path: PathBuf,
    pub format: ExportFormat,
    pub quality: Quality,
    pub width: u32,
    pub height: u32,
    /// Frame rate as a fraction.
    pub fps: (u32, u32),
    /// Sample rate of interleaved stereo f32 audio, if exporting audio.
    pub audio_sample_rate: Option<u32>,
}

enum VideoCodec {
    H264 {
        encoder: Box<openh264::encoder::Encoder>,
    },
    Av1 {
        context: Box<rav1e::Context<u8>>,
    },
}

struct AudioEncoder {
    encoder: ffmpeg::encoder::Audio,
    stream_index: usize,
    frame_size: usize,
    sample_rate: u32,
    pending: Vec<f32>,
    pts: i64,
}

pub struct Encoder {
    config: EncoderConfig,
    output: ffmpeg::format::context::Output,
    video: VideoCodec,
    video_stream: usize,
    video_time_base: ffmpeg::Rational,
    scaler: Scaler,
    audio: Option<AudioEncoder>,
    header_written: bool,
    /// Packets produced before the header could be written (H.264 needs its
    /// first keyframe's SPS/PPS as extradata).
    queued: Vec<(Vec<u8>, i64, bool)>,
    frames_in: u64,
    finished: bool,
}

fn encode_err(error: impl std::fmt::Display) -> MediaError {
    MediaError::Encode(error.to_string())
}

impl Encoder {
    pub fn new(config: EncoderConfig) -> Result<Self> {
        init();
        if !config.width.is_multiple_of(2) || !config.height.is_multiple_of(2) {
            return Err(MediaError::Encode(format!("{}x{} is not even", config.width, config.height)));
        }
        let (num, den) = config.fps;
        let fps = num as f64 / den as f64;
        let mut output = ffmpeg::format::output_as(&config.path, config.format.extension())?;
        let global_header = output.format().flags().contains(ffmpeg::format::Flags::GLOBAL_HEADER);

        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let key_interval = (fps * 2.0).round().max(1.0) as u64;
        let video = match config.format {
            ExportFormat::Mp4 => {
                use openh264::encoder::{BitRate, Complexity, EncoderConfig as H264Config, FrameRate, IntraFramePeriod, RateControlMode, UsageType};
                let bitrate = (config.quality.bits_per_pixel() * config.width as f64 * config.height as f64 * fps) as u32;
                let h264 = H264Config::new()
                    .bitrate(BitRate::from_bps(bitrate.max(200_000)))
                    .max_frame_rate(FrameRate::from_hz(fps as f32))
                    .rate_control_mode(RateControlMode::Bitrate)
                    .usage_type(UsageType::CameraVideoRealTime)
                    .complexity(Complexity::High)
                    .skip_frames(false)
                    .intra_frame_period(IntraFramePeriod::from_num_frames(key_interval as u32))
                    .num_threads(threads.min(16) as u16);
                let encoder = openh264::encoder::Encoder::with_api_config(openh264::OpenH264API::from_source(), h264).map_err(encode_err)?;
                VideoCodec::H264 { encoder: Box::new(encoder) }
            }
            ExportFormat::WebM => {
                let encoder_config = rav1e::EncoderConfig {
                    width: config.width as usize,
                    height: config.height as usize,
                    time_base: rav1e::data::Rational::new(den as u64, num as u64),
                    bit_depth: 8,
                    chroma_sampling: rav1e::color::ChromaSampling::Cs420,
                    quantizer: config.quality.av1_quantizer(),
                    min_quantizer: 0,
                    bitrate: 0,
                    low_latency: true,
                    max_key_frame_interval: key_interval,
                    speed_settings: rav1e::config::SpeedSettings::from_preset(10),
                    ..Default::default()
                };
                let context: rav1e::Context<u8> = rav1e::Config::new()
                    .with_encoder_config(encoder_config)
                    .with_threads(threads)
                    .new_context()
                    .map_err(encode_err)?;
                VideoCodec::Av1 { context: Box::new(context) }
            }
        };

        // Video stream: parameters filled in by hand, since FFmpeg itself
        // isn't encoding it.
        let video_time_base = ffmpeg::Rational::new(den as i32, num as i32);
        let video_stream = {
            let mut stream = output.add_stream(ffmpeg::encoder::find(ffmpeg::codec::Id::None))?;
            stream.set_time_base(video_time_base);
            unsafe {
                let par = (*stream.as_mut_ptr()).codecpar;
                (*par).codec_type = ffmpeg::ffi::AVMediaType::AVMEDIA_TYPE_VIDEO;
                (*par).codec_id = match config.format {
                    ExportFormat::Mp4 => ffmpeg::ffi::AVCodecID::AV_CODEC_ID_H264,
                    ExportFormat::WebM => ffmpeg::ffi::AVCodecID::AV_CODEC_ID_AV1,
                };
                (*par).width = config.width as i32;
                (*par).height = config.height as i32;
                (*par).format = ffmpeg::ffi::AVPixelFormat::AV_PIX_FMT_YUV420P as i32;
                (*stream.as_mut_ptr()).avg_frame_rate = ffmpeg::ffi::AVRational { num: num as i32, den: den as i32 };
            }
            stream.index()
        };

        let audio = match config.audio_sample_rate {
            Some(sample_rate) => Some(Self::add_audio(&mut output, config.format, config.quality, sample_rate, global_header)?),
            None => None,
        };

        let scaler = Scaler::get(
            ffmpeg::format::Pixel::BGRA,
            config.width,
            config.height,
            ffmpeg::format::Pixel::YUV420P,
            config.width,
            config.height,
            Flags::BICUBIC,
        )?;

        let mut encoder = Self {
            config,
            output,
            video,
            video_stream,
            video_time_base,
            scaler,
            audio,
            header_written: false,
            queued: Vec::new(),
            frames_in: 0,
            finished: false,
        };
        if let VideoCodec::Av1 { context } = &encoder.video {
            let header = context.container_sequence_header();
            encoder.set_extradata(&header);
            encoder.write_header()?;
        }
        Ok(encoder)
    }

    fn add_audio(
        output: &mut ffmpeg::format::context::Output,
        format: ExportFormat,
        quality: Quality,
        sample_rate: u32,
        global_header: bool,
    ) -> Result<AudioEncoder> {
        let id = match format {
            ExportFormat::Mp4 => ffmpeg::codec::Id::AAC,
            ExportFormat::WebM => ffmpeg::codec::Id::OPUS,
        };
        let codec = ffmpeg::encoder::find(id).ok_or_else(|| MediaError::Unsupported(format!("no {id:?} encoder")))?;
        // Opus only runs at 48kHz; the mixer renders at that rate for WebM.
        let rate = if id == ffmpeg::codec::Id::OPUS { 48_000 } else { sample_rate };
        let mut context = ffmpeg::codec::context::Context::new_with_codec(codec);
        context.compliance(ffmpeg::codec::Compliance::Experimental);
        if global_header {
            context.set_flags(ffmpeg::codec::Flags::GLOBAL_HEADER);
        }
        let mut encoder = context.encoder().audio()?;
        encoder.set_rate(rate as i32);
        encoder.set_channel_layout(ChannelLayout::STEREO);
        encoder.set_format(Sample::F32(SampleType::Planar));
        encoder.set_bit_rate(quality.audio_bitrate());
        encoder.set_time_base((1, rate as i32));
        let encoder = encoder.open_as(codec)?;
        let frame_size = match encoder.frame_size() as usize {
            0 => 1024,
            size => size,
        };
        let mut stream = output.add_stream(codec)?;
        stream.set_time_base((1, rate as i32));
        stream.set_parameters(&encoder);
        let stream_index = stream.index();
        Ok(AudioEncoder { encoder, stream_index, frame_size, sample_rate: rate, pending: Vec::new(), pts: 0 })
    }

    /// Sample rate audio must be supplied at.
    pub fn audio_sample_rate(&self) -> Option<u32> {
        self.audio.as_ref().map(|audio| audio.sample_rate)
    }

    fn set_extradata(&mut self, data: &[u8]) {
        unsafe {
            let stream = self.output.stream_mut(self.video_stream).expect("video stream");
            let par = (*stream.as_ptr()).codecpar;
            let padding = ffmpeg::ffi::AV_INPUT_BUFFER_PADDING_SIZE as usize;
            let buffer = ffmpeg::ffi::av_mallocz(data.len() + padding) as *mut u8;
            std::ptr::copy_nonoverlapping(data.as_ptr(), buffer, data.len());
            (*par).extradata = buffer;
            (*par).extradata_size = data.len() as i32;
        }
    }

    fn write_header(&mut self) -> Result<()> {
        self.output.write_header()?;
        self.header_written = true;
        for (data, pts, key) in std::mem::take(&mut self.queued) {
            self.write_video_packet(&data, pts, key)?;
        }
        Ok(())
    }

    fn write_video_packet(&mut self, data: &[u8], pts: i64, key: bool) -> Result<()> {
        if !self.header_written {
            self.queued.push((data.to_vec(), pts, key));
            return Ok(());
        }
        let mut packet = ffmpeg::Packet::copy(data);
        packet.set_pts(Some(pts));
        packet.set_dts(Some(pts));
        packet.set_duration(1);
        if key {
            packet.set_flags(ffmpeg::packet::Flags::KEY);
        }
        packet.set_stream(self.video_stream);
        let stream_time_base = self.output.stream(self.video_stream).expect("video stream").time_base();
        packet.rescale_ts(self.video_time_base, stream_time_base);
        packet.write_interleaved(&mut self.output)?;
        Ok(())
    }

    /// Encodes one frame (BGRA, straight alpha, width x height).
    pub fn push_frame(&mut self, bgra: &[u8]) -> Result<()> {
        let (width, height) = (self.config.width, self.config.height);
        if bgra.len() != (width * height * 4) as usize {
            return Err(MediaError::Encode("frame size mismatch".into()));
        }
        let mut source = ffmpeg::frame::Video::new(ffmpeg::format::Pixel::BGRA, width, height);
        let stride = source.stride(0);
        let row = width as usize * 4;
        {
            let data = source.data_mut(0);
            for y in 0..height as usize {
                data[y * stride..y * stride + row].copy_from_slice(&bgra[y * row..(y + 1) * row]);
            }
        }
        let mut yuv = ffmpeg::frame::Video::empty();
        self.scaler.run(&source, &mut yuv)?;
        let index = self.frames_in as i64;
        self.frames_in += 1;
        match &mut self.video {
            VideoCodec::H264 { encoder } => {
                let slices = openh264::formats::YUVSlices::new(
                    (yuv.data(0), yuv.data(1), yuv.data(2)),
                    (width as usize, height as usize),
                    (yuv.stride(0), yuv.stride(1), yuv.stride(2)),
                );
                let bitstream = encoder.encode(&slices).map_err(encode_err)?;
                let key = matches!(bitstream.frame_type(), openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I);
                let data = bitstream.to_vec();
                if data.is_empty() {
                    return Ok(());
                }
                if !self.header_written {
                    let extradata = parameter_sets(&data);
                    if extradata.is_empty() {
                        return Err(MediaError::Encode("first H.264 frame has no SPS/PPS".into()));
                    }
                    self.set_extradata(&extradata);
                    self.write_header()?;
                }
                self.write_video_packet(&data, index, key)
            }
            VideoCodec::Av1 { context } => {
                let mut frame = context.new_frame();
                for (plane, index) in frame.planes.iter_mut().zip(0..3) {
                    plane.copy_from_raw_u8(yuv.data(index), yuv.stride(index), 1);
                }
                context.send_frame(frame).map_err(encode_err)?;
                self.drain_av1()
            }
        }
    }

    fn drain_av1(&mut self) -> Result<()> {
        loop {
            let VideoCodec::Av1 { context } = &mut self.video else { return Ok(()) };
            match context.receive_packet() {
                Ok(packet) => {
                    let key = packet.frame_type == rav1e::prelude::FrameType::KEY;
                    let (data, pts) = (packet.data, packet.input_frameno as i64);
                    self.write_video_packet(&data, pts, key)?;
                }
                Err(rav1e::EncoderStatus::Encoded) => {}
                Err(rav1e::EncoderStatus::NeedMoreData | rav1e::EncoderStatus::LimitReached) => return Ok(()),
                Err(error) => return Err(encode_err(error)),
            }
        }
    }

    /// Adds interleaved stereo f32 audio at `audio_sample_rate()`.
    pub fn push_audio(&mut self, samples: &[f32]) -> Result<()> {
        let Some(audio) = self.audio.as_mut() else { return Ok(()) };
        audio.pending.extend_from_slice(samples);
        while audio.pending.len() >= audio.frame_size * 2 {
            let chunk: Vec<f32> = audio.pending.drain(..audio.frame_size * 2).collect();
            Self::encode_audio_chunk(&mut self.output, audio, &chunk)?;
        }
        Ok(())
    }

    fn encode_audio_chunk(output: &mut ffmpeg::format::context::Output, audio: &mut AudioEncoder, interleaved: &[f32]) -> Result<()> {
        let count = interleaved.len() / 2;
        let mut frame = ffmpeg::frame::Audio::new(Sample::F32(SampleType::Planar), count, ChannelLayout::STEREO);
        frame.set_rate(audio.sample_rate);
        frame.set_pts(Some(audio.pts));
        audio.pts += count as i64;
        for channel in 0..2 {
            let plane = frame.plane_mut::<f32>(channel);
            for (i, sample) in plane.iter_mut().enumerate().take(count) {
                *sample = interleaved[i * 2 + channel];
            }
        }
        audio.encoder.send_frame(&frame)?;
        Self::drain_audio(output, audio)
    }

    fn drain_audio(output: &mut ffmpeg::format::context::Output, audio: &mut AudioEncoder) -> Result<()> {
        let mut packet = ffmpeg::Packet::empty();
        while audio.encoder.receive_packet(&mut packet).is_ok() {
            packet.set_stream(audio.stream_index);
            let stream_time_base = output.stream(audio.stream_index).expect("audio stream").time_base();
            packet.rescale_ts(audio.encoder.time_base(), stream_time_base);
            packet.write_interleaved(output)?;
        }
        Ok(())
    }

    /// Flushes encoders and writes the container trailer.
    pub fn finish(mut self) -> Result<PathBuf> {
        if let VideoCodec::Av1 { context } = &mut self.video {
            context.flush();
            self.drain_av1()?;
        }
        if !self.header_written {
            return Err(MediaError::Encode("no frames were encoded".into()));
        }
        if let Some(audio) = self.audio.as_mut() {
            if !audio.pending.is_empty() {
                let mut chunk = std::mem::take(&mut audio.pending);
                // Pad the last frame to a full frame where the codec needs it.
                chunk.resize(audio.frame_size * 2, 0.0);
                Self::encode_audio_chunk(&mut self.output, audio, &chunk)?;
            }
            audio.encoder.send_eof()?;
            Self::drain_audio(&mut self.output, audio)?;
        }
        self.output.write_trailer()?;
        self.finished = true;
        Ok(self.config.path.clone())
    }

    pub fn path(&self) -> &Path {
        &self.config.path
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // Cancelled or failed: don't leave a half-written file behind.
        if !self.finished {
            let _ = std::fs::remove_file(&self.config.path);
        }
    }
}

/// SPS and PPS NAL units (Annex B, with start codes) from an H.264 access
/// unit, for the MP4 track's extradata.
fn parameter_sets(annex_b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for nal in split_nals(annex_b) {
        if let Some(&header) = nal.first()
            && matches!(header & 0x1f, 7 | 8)
        {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
    }
    out
}

fn split_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let mut end = starts.get(n + 1).map_or(data.len(), |next| next - 3);
            while end > start && data[end - 1] == 0 {
                end -= 1;
            }
            &data[start..end]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn even_dimensions_round_up() {
        assert_eq!(even_dimensions(720, 405), (720, 406));
        assert_eq!(even_dimensions(1919, 1081), (1920, 1082));
        assert_eq!(even_dimensions(1920, 1080), (1920, 1080));
        assert_eq!(even_dimensions(1, 1), (2, 2));
    }

    #[test]
    fn rejects_odd_sizes() {
        let config = EncoderConfig {
            path: std::env::temp_dir().join("opencut-odd.mp4"),
            format: ExportFormat::Mp4,
            quality: Quality::Low,
            width: 720,
            height: 405,
            fps: (30, 1),
            audio_sample_rate: None,
        };
        assert!(Encoder::new(config).is_err());
    }

    fn encode_sample(format: ExportFormat, width: u32, height: u32, frames: u32) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/media-fixtures");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("encoded-{width}x{height}.{}", format.extension()));
        let config = EncoderConfig {
            path: path.clone(),
            format,
            quality: Quality::Medium,
            width,
            height,
            fps: (30, 1),
            audio_sample_rate: Some(48_000),
        };
        let mut encoder = Encoder::new(config).unwrap();
        let rate = encoder.audio_sample_rate().unwrap();
        for n in 0..frames {
            let mut bgra = vec![0u8; (width * height * 4) as usize];
            for (i, pixel) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = (i as u32 % width + n * 4) % 256;
                pixel.copy_from_slice(&[x as u8, 128, (255 - x) as u8, 255]);
            }
            encoder.push_frame(&bgra).unwrap();
            let samples_per_frame = rate / 30;
            let audio: Vec<f32> = (0..samples_per_frame)
                .flat_map(|s| {
                    let t = (n * samples_per_frame + s) as f32 / rate as f32;
                    let v = (t * 440.0 * std::f32::consts::TAU).sin() * 0.3;
                    [v, v]
                })
                .collect();
            encoder.push_audio(&audio).unwrap();
        }
        encoder.finish().unwrap()
    }

    fn ffprobe(path: &Path) -> Option<String> {
        let output = Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=codec_name,width,height,nb_read_frames", "-count_frames", "-of", "csv=p=0"])
            .arg(path)
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    #[test]
    fn encodes_mp4_h264_aac() {
        let path = encode_sample(ExportFormat::Mp4, 320, 180, 30);
        // Reads back with our own FFmpeg build.
        let info = crate::probe(&path).unwrap();
        assert_eq!((info.width, info.height), (Some(320), Some(180)));
        assert!(info.has_audio);
        assert!((info.duration.unwrap() - 1.0).abs() < 0.1, "{:?}", info.duration);
        let mut decoder = crate::VideoDecoder::open(&path, None).unwrap();
        assert!(decoder.frame_at(0.5).unwrap().is_some());
        if let Some(probe) = ffprobe(&path) {
            assert!(probe.contains("h264,320,180,30"), "{probe}");
            assert!(probe.contains("aac"), "{probe}");
        }
    }

    #[test]
    fn encodes_webm_av1_opus() {
        let path = encode_sample(ExportFormat::WebM, 160, 90, 15);
        let info = crate::probe(&path).unwrap();
        assert_eq!((info.width, info.height), (Some(160), Some(90)));
        assert!(info.has_audio);
        if let Some(probe) = ffprobe(&path) {
            assert!(probe.contains("av1,160,90,15"), "{probe}");
            assert!(probe.contains("opus"), "{probe}");
        }
    }

    #[test]
    fn dropping_unfinished_encoder_removes_file() {
        let path = std::env::temp_dir().join("opencut-cancelled.mp4");
        let config = EncoderConfig {
            path: path.clone(),
            format: ExportFormat::Mp4,
            quality: Quality::Low,
            width: 64,
            height: 64,
            fps: (30, 1),
            audio_sample_rate: None,
        };
        let mut encoder = Encoder::new(config).unwrap();
        encoder.push_frame(&vec![0u8; 64 * 64 * 4]).unwrap();
        drop(encoder);
        assert!(!path.exists());
    }

    #[test]
    fn finds_parameter_sets() {
        let au = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 9, 9];
        assert_eq!(parameter_sets(&au), vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]);
    }
}
