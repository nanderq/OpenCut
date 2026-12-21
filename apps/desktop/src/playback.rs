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

/// The output keeps running this long after a pause, so playing on is
/// instant. After that it stops: a running output keeps the audio hardware
/// powered and the computer from going to sleep.
const IDLE_OUTPUT: Duration = Duration::from_secs(3);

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
    /// Runs the output; unparked when playback starts.
    output: std::thread::Thread,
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
        let output = Self::start_output(shared.clone());
        Self { shared, output }
    }

    fn start_output(shared: Arc<Shared>) -> std::thread::Thread {
        // The cpal stream isn't Send everywhere, so a thread owns it for the
        // life of the app.
        std::thread::Builder::new()
            .name("audio-output".into())
            .spawn(move || {
                match open_stream(shared.clone()) {
                    Ok(stream) => {
                        shared.has_device.store(true, Ordering::Relaxed);
                        log::info!("audio output ready");
                        if let Err(error) = run_while_playing(&shared, &stream) {
                            log::warn!("audio output failed ({error}); playing silently on a timer");
                            drop(stream);
                            shared.has_device.store(false, Ordering::Relaxed);
                            timer_clock(shared);
                        }
                    }
                    Err(error) => {
                        log::warn!("no audio output ({error}); playing silently on a timer");
                        timer_clock(shared);
                    }
                }
            })
            .expect("audio thread")
            .thread()
            .clone()
    }

    pub(crate) fn set_project(&self, project: Arc<Project>) {
        *self.shared.project.lock().expect("project") = project;
    }

    pub(crate) fn play(&self, from: MediaTime) {
        self.seek(from);
        self.shared.playing.store(true, Ordering::Release);
        self.output.unpark();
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

/// Waits until something plays.
fn wait_for_play(shared: &Shared) {
    while !shared.playing.load(Ordering::Acquire) {
        std::thread::park();
    }
}

/// Starts the output for playback and stops it once paused for a while.
/// Returns only if the output can't be started.
fn run_while_playing(shared: &Shared, stream: &cpal::Stream) -> Result<(), String> {
    use cpal::traits::StreamTrait;
    // On macOS a new stream is already running.
    let _ = stream.pause();
    loop {
        wait_for_play(shared);
        stream.play().map_err(|e| e.to_string())?;
        let mut last_played = Instant::now();
        while last_played.elapsed() < IDLE_OUTPUT {
            std::thread::park_timeout(Duration::from_millis(500));
            if shared.playing.load(Ordering::Acquire) {
                last_played = Instant::now();
            }
        }
        if let Err(error) = stream.pause() {
            log::warn!("can't stop the audio output: {error}");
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
        if !shared.playing.load(Ordering::Acquire) {
            wait_for_play(&shared);
            last = Instant::now();
        }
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
    use cpal::traits::{DeviceTrait, HostTrait};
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
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs with or without an audio device; both have to keep time.
    #[test]
    fn the_clock_runs_only_while_playing() {
        let playback = Playback::new(Arc::new(Project::new("clock")), AudioSources::new());
        let moved = |wait: u64| {
            let before = playback.position();
            std::thread::sleep(Duration::from_millis(wait));
            (playback.position() - before).to_seconds_f64()
        };
        assert_eq!(moved(200), 0.0);
        playback.play(editor::secs(1.0));
        assert!(moved(2000) > 0.5, "didn't start");
        playback.pause();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(moved(200), 0.0);
        // Long enough for the output to have stopped.
        std::thread::sleep(IDLE_OUTPUT + Duration::from_secs(1));
        playback.play(editor::secs(1.0));
        assert!(moved(2000) > 0.5, "didn't start again");
    }
}
