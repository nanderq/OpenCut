//! Playback clock and audio output (`core/managers/playback-manager.ts`,
//! `audio-manager.ts`).
//!
//! The audio device drives the clock: its callback mixes the timeline from
//! the current position and advances it, and the preview shows the frame at
//! that position, so picture follows sound. Without an audio device a timer
//! thread advances the clock instead.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use editor::{MediaTime, Project};
use engine::{AudioSources, SAMPLE_RATE, mixer};

struct Shared {
    /// Debug aid: everything played is also appended here as raw f32
    /// stereo at SAMPLE_RATE (`OPENCUT_AUDIO_CAPTURE=<file>`).
    capture: Mutex<Option<std::fs::File>>,
    project: Mutex<Arc<Project>>,
    sources: AudioSources,
    playing: AtomicBool,
    /// Position in output samples at SAMPLE_RATE.
    position: AtomicU64,
    has_device: AtomicBool,
}

#[derive(Clone)]
pub(crate) struct Playback {
    shared: Arc<Shared>,
}

impl Playback {
    pub(crate) fn new(project: Arc<Project>, sources: AudioSources) -> Self {
        let capture = std::env::var_os("OPENCUT_AUDIO_CAPTURE").and_then(|path| std::fs::File::create(path).ok());
        let shared = Arc::new(Shared {
            capture: Mutex::new(capture),
            project: Mutex::new(project),
            sources,
            playing: AtomicBool::new(false),
            position: AtomicU64::new(0),
            has_device: AtomicBool::new(false),
        });
        let playback = Self { shared };
        playback.start_output();
        playback
    }

    fn start_output(&self) {
        let shared = self.shared.clone();
        // The cpal stream isn't Send everywhere, so a thread owns it for the
        // life of the app.
        std::thread::Builder::new()
            .name("audio-output".into())
            .spawn(move || {
                match open_stream(shared.clone()) {
                    Ok(stream) => {
                        shared.has_device.store(true, Ordering::Relaxed);
                        log::info!("audio output started");
                        let _keep = stream;
                        loop {
                            std::thread::park();
                        }
                    }
                    Err(error) => {
                        log::warn!("no audio output ({error}); playing silently on a timer");
                        timer_clock(shared);
                    }
                }
            })
            .expect("audio thread");
    }

    pub(crate) fn set_project(&self, project: Arc<Project>) {
        *self.shared.project.lock().expect("project") = project;
    }

    pub(crate) fn play(&self, from: MediaTime) {
        self.seek(from);
        self.shared.playing.store(true, Ordering::Relaxed);
    }

    pub(crate) fn pause(&self) {
        self.shared.playing.store(false, Ordering::Relaxed);
    }

    pub(crate) fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    pub(crate) fn seek(&self, time: MediaTime) {
        let samples = (time.to_seconds_f64().max(0.0) * SAMPLE_RATE as f64).round() as u64;
        self.shared.position.store(samples, Ordering::Relaxed);
    }

    /// Where playback is now.
    pub(crate) fn position(&self) -> MediaTime {
        let samples = self.shared.position.load(Ordering::Relaxed);
        MediaTime::from_seconds_f64(samples as f64 / SAMPLE_RATE as f64).unwrap_or(MediaTime::ZERO)
    }

    pub(crate) fn has_device(&self) -> bool {
        self.shared.has_device.load(Ordering::Relaxed)
    }
}

impl Shared {
    /// Mixes `frames` stereo frames from the current position into `out`.
    fn mix_from_position(&self, frames: usize, out: &mut Vec<f32>) {
        let position = self.position.load(Ordering::Relaxed);
        out.resize(frames * 2, 0.0);
        let start = MediaTime::from_seconds_f64(position as f64 / SAMPLE_RATE as f64).unwrap_or(MediaTime::ZERO);
        let project = self.project.lock().map(|p| p.clone());
        match project {
            Ok(project) => mixer::mix(&project, &self.sources, start, SAMPLE_RATE, out),
            Err(_) => out.fill(0.0),
        }
        if let Ok(mut capture) = self.capture.lock()
            && let Some(file) = capture.as_mut()
        {
            use std::io::Write;
            let bytes: Vec<u8> = out.iter().flat_map(|s| s.to_le_bytes()).collect();
            let _ = file.write_all(&bytes);
        }
    }
}

/// Without an audio device, a timer advances the clock in real time (and
/// still mixes, so a capture file gets what would have played).
fn timer_clock(shared: Arc<Shared>) {
    let mut last = Instant::now();
    let mut carry = 0.0f64;
    let mut buffer = Vec::new();
    loop {
        std::thread::sleep(Duration::from_millis(5));
        let now = Instant::now();
        let elapsed = now - last;
        last = now;
        if shared.playing.load(Ordering::Relaxed) {
            let exact = elapsed.as_secs_f64() * SAMPLE_RATE as f64 + carry;
            let frames = exact.floor();
            carry = exact - frames;
            shared.mix_from_position(frames as usize, &mut buffer);
            shared.position.fetch_add(frames as u64, Ordering::Relaxed);
        } else {
            carry = 0.0;
        }
    }
}

fn open_stream(shared: Arc<Shared>) -> Result<cpal::Stream, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("no output device")?;
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let channels = supported.channels() as usize;
    let config = cpal::StreamConfig {
        channels: supported.channels(),
        sample_rate: cpal::SampleRate(SAMPLE_RATE),
        buffer_size: cpal::BufferSize::Default,
    };
    let mut mix_buffer: Vec<f32> = Vec::new();
    let stream = device
        .build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                let frames = data.len() / channels;
                if !shared.playing.load(Ordering::Relaxed) {
                    data.fill(0.0);
                    return;
                }
                shared.mix_from_position(frames, &mut mix_buffer);
                for (frame, out) in data.chunks_mut(channels).enumerate() {
                    for (channel, sample) in out.iter_mut().enumerate() {
                        *sample = mix_buffer[frame * 2 + channel.min(1)];
                    }
                }
                shared.position.fetch_add(frames as u64, Ordering::Relaxed);
            },
            |error| log::error!("audio stream error: {error}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}
