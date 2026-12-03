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

    let mut renderer = Renderer::new(MediaCache::new(project_dir.clone(), None, None))?;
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
    let mut audio_written: u64 = 0;
    for index in 0..frame_count {
        if cancel.load(Ordering::Relaxed) {
            return Err(ExportError::Cancelled);
        }
        let time = MediaTime::from_ticks(index * ticks_per_frame);
        let frame = renderer.render(project, time, width, height)?;
        encoder.push_frame(&frame.bgra)?;
        if options.include_audio {
            // Audio up to the end of this frame.
            let end_seconds = ((index + 1) * ticks_per_frame) as f64 / editor::TICKS_PER_SECOND as f64;
            let target = (end_seconds * audio_rate as f64).round() as u64;
            if target > audio_written {
                let mut chunk = vec![0.0f32; ((target - audio_written) * 2) as usize];
                let start = MediaTime::from_seconds_f64(audio_written as f64 / audio_rate as f64).unwrap_or(MediaTime::ZERO);
                mixer::mix(project, audio_sources, start, audio_rate, &mut chunk);
                encoder.push_audio(&chunk)?;
                audio_written = target;
            }
        }
        progress((index + 1) as f32 / frame_count as f32);
    }
    Ok(encoder.finish()?)
}
