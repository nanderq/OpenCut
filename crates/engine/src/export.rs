//! Export (`services/renderer/scene-exporter.ts`,
//! `core/managers/renderer-manager.ts`): renders every frame at the project
//! fps, mixes the audio, and encodes. The canvas is rounded to even
//! dimensions first (H.264 rejects odd sizes such as 720x405).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use editor::{FrameRate, MediaTime, Project};
use media::encode::{EncoderConfig, ExportFormat, Quality, even_dimensions};
use media::{Encoder, MediaError};

use crate::mixer;
use crate::renderer::Renderer;
use crate::sources::{AudioSources, MediaCache, SAMPLE_RATE};

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub path: PathBuf,
    pub format: ExportFormat,
    pub quality: Quality,
    pub include_audio: bool,
    /// Defaults to the project fps.
    pub fps: Option<FrameRate>,
}

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error("nothing to export: the timeline is empty")]
    Empty,
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error(transparent)]
    Render(#[from] crate::renderer::RenderError),
    #[error("export cancelled")]
    Cancelled,
}

/// The size an export is rendered and encoded at.
pub fn export_size(project: &Project) -> (u32, u32) {
    let canvas = project.settings.canvas_size;
    even_dimensions(canvas.width, canvas.height)
}

/// Exports the current scene. `progress` gets 0..=1; set `cancel` to stop
/// (the partial file is removed).
pub fn export(
    project: &Project,
    project_dir: Option<PathBuf>,
    audio_sources: &AudioSources,
    options: &ExportOptions,
    progress: &mut dyn FnMut(f32),
    cancel: &Arc<AtomicBool>,
) -> Result<PathBuf, ExportError> {
    let duration = project.duration();
    if duration <= MediaTime::ZERO {
        return Err(ExportError::Empty);
    }
    let fps = options.fps.unwrap_or(project.settings.fps);
    let ticks_per_frame = fps.ticks_per_frame().unwrap_or(4000);
    let frame_count = (duration.as_ticks() / ticks_per_frame).max(1);
    let (width, height) = export_size(project);

    if options.include_audio {
        audio_sources.load_project(project, project_dir.as_deref());
    }
    let mut encoder = Encoder::new(EncoderConfig {
        path: options.path.clone(),
        format: options.format,
        quality: options.quality,
        width,
        height,
        fps: (fps.numerator, fps.denominator),
        audio_sample_rate: options.include_audio.then_some(SAMPLE_RATE),
    })?;
    let audio_rate = encoder.audio_sample_rate().unwrap_or(SAMPLE_RATE);

    // Rendering (GPU + decoding) runs on its own thread a few frames ahead
    // of encoding, so the two overlap.
    let (frames_tx, frames_rx) = std::sync::mpsc::sync_channel::<Result<media::Frame, ExportError>>(4);
    let render_project = project.clone();
    let render_cancel = cancel.clone();
    let render_dir = project_dir.clone();
    let renderer_thread = std::thread::Builder::new()
        .name("export-render".into())
        .spawn(move || {
            let mut renderer = match Renderer::new(MediaCache::new(render_dir, None, None)) {
                Ok(renderer) => renderer,
                Err(error) => {
                    let _ = frames_tx.send(Err(error.into()));
                    return;
                }
            };
            for index in 0..frame_count {
                if render_cancel.load(Ordering::Relaxed) {
                    return;
                }
                let time = MediaTime::from_ticks(index * ticks_per_frame);
                let frame = renderer.render(&render_project, time, width, height).map_err(ExportError::from);
                if frames_tx.send(frame).is_err() {
                    return;
                }
            }
        })
        .expect("export render thread");

    let mut audio_written: u64 = 0;
    let mut chunk = Vec::new();
    let (mut wait, mut encode, mut audio) = (std::time::Duration::ZERO, std::time::Duration::ZERO, std::time::Duration::ZERO);
    for index in 0..frame_count {
        if cancel.load(Ordering::Relaxed) {
            return Err(ExportError::Cancelled);
        }
        let t0 = std::time::Instant::now();
        let frame = frames_rx.recv().map_err(|_| ExportError::Cancelled)??;
        let t1 = std::time::Instant::now();
        encoder.push_frame(&frame.bgra)?;
        let t2 = std::time::Instant::now();
        wait += t1 - t0;
        encode += t2 - t1;
        if options.include_audio {
            // Audio up to the end of this frame.
            let end_seconds = ((index + 1) * ticks_per_frame) as f64 / editor::TICKS_PER_SECOND as f64;
            let target = (end_seconds * audio_rate as f64).round() as u64;
            if target > audio_written {
                chunk.resize(((target - audio_written) * 2) as usize, 0.0);
                let start = MediaTime::from_seconds_f64(audio_written as f64 / audio_rate as f64).unwrap_or(MediaTime::ZERO);
                mixer::mix(project, audio_sources, start, audio_rate, &mut chunk);
                encoder.push_audio(&chunk)?;
                audio_written = target;
            }
            audio += t2.elapsed();
        }
        progress((index + 1) as f32 / frame_count as f32);
    }
    let _ = renderer_thread.join();
    let per = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / frame_count as f64;
    log::debug!("export: waiting for frames {:.1} ms, encoding {:.1} ms, audio {:.1} ms per frame", per(wait), per(encode), per(audio));
    Ok(encoder.finish()?)
}
