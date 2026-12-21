//! Whole-file audio decoding (`media/audio.ts`): like the web editor's
//! `decodeAudioData`, a source is decoded once into a buffer the mixer reads
//! from.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use crate::{MediaError, Result, ffmpeg, init};
use ffmpeg::ChannelLayout;
use ffmpeg::format::Sample;
use ffmpeg::format::sample::Type as SampleType;

/// Sound longer than this many samples (about 20s) goes to a temporary file
/// instead of memory: an hour takes 1.4 GB.
const MAX_IN_MEMORY: usize = 2 << 20;

/// Samples in memory, or in a memory-mapped temporary file. The system keeps
/// the parts of the file in use in memory and drops the rest when it needs
/// the room. The file has no name and goes away with its last user.
#[derive(Clone)]
pub enum Samples {
    Memory(Vec<f32>),
    Mapped(Arc<memmap2::Mmap>),
}

impl std::ops::Deref for Samples {
    type Target = [f32];

    fn deref(&self) -> &[f32] {
        match self {
            Self::Memory(samples) => samples,
            // Safety: pages are aligned for f32, every bit pattern is a valid
            // f32, and the length is rounded down to whole samples.
            Self::Mapped(map) => unsafe { std::slice::from_raw_parts(map.as_ptr().cast::<f32>(), map.len() / size_of::<f32>()) },
        }
    }
}

fn as_bytes(samples: &[f32]) -> &[u8] {
    // Safety: f32 has no padding, and u8 no alignment.
    unsafe { std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), size_of_val(samples)) }
}

/// Collects samples, moving on to a temporary file once there are many.
struct SampleWriter {
    pending: Vec<f32>,
    file: Option<File>,
    spill: bool,
}

impl SampleWriter {
    fn extend(&mut self, samples: &[f32]) -> std::io::Result<()> {
        self.pending.extend_from_slice(samples);
        if self.spill && self.pending.len() >= MAX_IN_MEMORY { self.write_pending() } else { Ok(()) }
    }

    fn write_pending(&mut self) -> std::io::Result<()> {
        let file = match &mut self.file {
            Some(file) => file,
            None => self.file.insert(tempfile::tempfile()?),
        };
        file.write_all(as_bytes(&self.pending))?;
        self.pending.clear();
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<Samples> {
        if self.file.is_none() {
            return Ok(Samples::Memory(self.pending));
        }
        self.write_pending()?;
        let file = self.file.expect("checked");
        // Safety: nothing else can open the nameless file and change it.
        Ok(Samples::Mapped(Arc::new(unsafe { memmap2::Mmap::map(&file)? })))
    }
}

/// Interleaved stereo f32 samples.
#[derive(Clone)]
pub struct AudioBuffer {
    pub sample_rate: u32,
    pub samples: Samples,
}

impl std::fmt::Debug for AudioBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AudioBuffer({} frames @ {}Hz)", self.frames(), self.sample_rate)
    }
}

impl AudioBuffer {
    pub const CHANNELS: usize = 2;

    pub fn new(sample_rate: u32, samples: Vec<f32>) -> Self {
        Self { sample_rate, samples: Samples::Memory(samples) }
    }

    pub fn frames(&self) -> usize {
        self.samples.len() / Self::CHANNELS
    }

    pub fn duration(&self) -> f64 {
        self.frames() as f64 / self.sample_rate as f64
    }

    /// Linearly interpolated stereo sample at fractional frame `position`.
    pub fn sample_at(&self, position: f64) -> [f32; 2] {
        let samples: &[f32] = &self.samples;
        let frames = samples.len() / Self::CHANNELS;
        if frames == 0 || position < 0.0 || position >= frames as f64 {
            return [0.0, 0.0];
        }
        let lower = position.floor() as usize;
        let upper = (lower + 1).min(frames - 1);
        let fraction = (position - lower as f64) as f32;
        let at = |frame: usize, channel: usize| samples[frame * 2 + channel];
        [
            at(lower, 0) * (1.0 - fraction) + at(upper, 0) * fraction,
            at(lower, 1) * (1.0 - fraction) + at(upper, 1) * fraction,
        ]
    }

    /// Peak amplitude per bucket, for waveforms.
    pub fn peaks(&self, buckets: usize) -> Vec<f32> {
        let frames = self.frames();
        if frames == 0 || buckets == 0 {
            return vec![0.0; buckets];
        }
        (0..buckets)
            .map(|bucket| {
                let start = bucket * frames / buckets;
                let end = ((bucket + 1) * frames / buckets).max(start + 1).min(frames);
                self.samples[start * 2..end * 2].iter().fold(0.0f32, |peak, s| peak.max(s.abs()))
            })
            .collect()
    }
}

/// Decodes the best audio stream, resampled to `sample_rate` stereo.
pub fn decode_audio(path: &Path, sample_rate: u32) -> Result<AudioBuffer> {
    match decode(path, sample_rate, true) {
        // No room for a temporary file, for one.
        Err(MediaError::Io(_, error)) => {
            log::warn!("keeping the sound of {} in memory: {error}", path.display());
            decode(path, sample_rate, false)
        }
        result => result,
    }
}

fn decode(path: &Path, sample_rate: u32, spill: bool) -> Result<AudioBuffer> {
    let io = |error| MediaError::Io("temporary audio".into(), error);
    init();
    let mut input = ffmpeg::format::input(&path)?;
    let stream = input
        .streams()
        .best(ffmpeg::media::Type::Audio)
        .ok_or_else(|| MediaError::Unsupported(format!("{} has no audio", path.display())))?;
    let stream_index = stream.index();
    let context = ffmpeg::codec::context::Context::from_parameters(stream.parameters())?;
    let mut decoder = context.decoder().audio()?;
    let mut resampler: Option<ffmpeg::software::resampling::Context> = None;
    let mut samples = SampleWriter { pending: Vec::new(), file: None, spill };
    let mut frame = ffmpeg::frame::Audio::empty();

    let mut drain = |decoder: &mut ffmpeg::decoder::Audio,
                     resampler: &mut Option<ffmpeg::software::resampling::Context>,
                     samples: &mut SampleWriter|
     -> Result<()> {
        while decoder.receive_frame(&mut frame).is_ok() {
            let layout = if frame.channel_layout().channels() > 0 && frame.channel_layout().bits() != 0 {
                frame.channel_layout()
            } else {
                ChannelLayout::default(frame.channels() as i32)
            };
            // Unspecified layouts (e.g. mono WAV) get the default for their
            // channel count, matching what the resampler was built with.
            frame.set_channel_layout(layout);
            if resampler.is_none() {
                *resampler = Some(ffmpeg::software::resampling::Context::get(
                    frame.format(),
                    layout,
                    frame.rate(),
                    Sample::F32(SampleType::Packed),
                    ChannelLayout::STEREO,
                    sample_rate,
                )?);
            }
            // Room for every sample: rate conversion can output more than it
            // takes in, and an undersized frame would leave the rest behind.
            let capacity = frame.samples() * sample_rate as usize / frame.rate().max(1) as usize + 256;
            let mut out = ffmpeg::frame::Audio::new(Sample::F32(SampleType::Packed), capacity, ChannelLayout::STEREO);
            resampler.as_mut().expect("resampler").run(&frame, &mut out)?;
            append_packed(&out, samples).map_err(io)?;
        }
        Ok(())
    };

    let mut packet = ffmpeg::Packet::empty();
    loop {
        match packet.read(&mut input) {
            Ok(()) => {
                if packet.stream() == stream_index {
                    let _ = decoder.send_packet(&packet);
                    drain(&mut decoder, &mut resampler, &mut samples)?;
                }
            }
            Err(ffmpeg::Error::Eof) => break,
            Err(error) => return Err(error.into()),
        }
    }
    decoder.send_eof()?;
    drain(&mut decoder, &mut resampler, &mut samples)?;
    if let Some(resampler) = resampler.as_mut() {
        loop {
            let mut out = ffmpeg::frame::Audio::new(Sample::F32(SampleType::Packed), 4096, ChannelLayout::STEREO);
            match resampler.flush(&mut out) {
                Ok(_) if out.samples() > 0 => append_packed(&out, &mut samples).map_err(io)?,
                _ => break,
            }
        }
    }
    Ok(AudioBuffer { sample_rate, samples: samples.finish().map_err(io)? })
}

fn append_packed(frame: &ffmpeg::frame::Audio, samples: &mut SampleWriter) -> std::io::Result<()> {
    let count = frame.samples() * 2;
    if count == 0 {
        return Ok(());
    }
    let data = frame.data(0);
    let floats: &[f32] = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<f32>(), count) };
    samples.extend(floats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_media::sample_video;

    #[test]
    fn decodes_tone_at_requested_rate() {
        let Some(path) = sample_video() else { return };
        let buffer = decode_audio(&path, 48_000).unwrap();
        assert_eq!(buffer.sample_rate, 48_000);
        assert!((buffer.duration() - 2.0).abs() < 0.1, "{}", buffer.duration());
        let peak = buffer.peaks(1)[0];
        assert!(peak > 0.05 && peak <= 1.0, "peak {peak}");
        // A 440Hz sine crosses zero about 880 times a second.
        let left: Vec<f32> = buffer.samples.iter().step_by(2).copied().collect();
        let second = &left[24_000..72_000];
        let crossings = second.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        assert!((860..=900).contains(&crossings), "{crossings} crossings");
    }

    #[test]
    fn long_sound_is_the_same_from_a_file() {
        let Some(path) = crate::test_media::clip("long.wav", &["-f", "lavfi", "-i", "anoisesrc=duration=50:sample_rate=44100:seed=1"]) else { return };
        let (mapped, memory) = (decode(&path, 48_000, true).unwrap(), decode(&path, 48_000, false).unwrap());
        assert!(matches!(mapped.samples, Samples::Mapped(_)));
        assert!(matches!(memory.samples, Samples::Memory(_)));
        assert!((mapped.duration() - 50.0).abs() < 0.1, "{}", mapped.duration());
        assert!(mapped.samples[..] == memory.samples[..]);
    }

    #[test]
    fn interpolates_samples() {
        let buffer = AudioBuffer::new(10, vec![0.0, 0.0, 1.0, -1.0]);
        assert_eq!(buffer.sample_at(0.5), [0.5, -0.5]);
        assert_eq!(buffer.sample_at(5.0), [0.0, 0.0]);
    }
}

#[cfg(test)]
mod wav_tests {
    use super::*;
    use crate::test_media::clip;

    #[test]
    fn decodes_mono_wav() {
        let Some(path) = clip("mono.wav", &["-f", "lavfi", "-i", "sine=frequency=220:duration=1"]) else { return };
        let buffer = decode_audio(&path, 48_000).unwrap();
        assert!((buffer.duration() - 1.0).abs() < 0.05, "{}", buffer.duration());
        // Mono is copied to both channels.
        assert_eq!(buffer.samples[2000], buffer.samples[2001]);
    }
}
