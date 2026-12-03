//! Renders preview frames on a background thread with the engine's GPU
//! renderer. Requests carry a project snapshot; only the newest pending one
//! is rendered, so scrubbing never queues up stale work.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;

use editor::{MediaTime, Project};
use engine::{MediaCache, Renderer};
use media::Frame;

pub(crate) struct PreviewRequest {
    pub project: Arc<Project>,
    pub project_dir: Option<PathBuf>,
    pub time: MediaTime,
    pub width: u32,
    pub height: u32,
    pub generation: u64,
}

pub(crate) struct PreviewFrame {
    pub frame: Frame,
    pub generation: u64,
    pub time: MediaTime,
}

pub(crate) struct PreviewWorker {
    requests: mpsc::Sender<PreviewRequest>,
}

/// Largest edge of decoded preview video frames.
const PREVIEW_VIDEO_SIZE: u32 = 1280;

impl PreviewWorker {
    pub(crate) fn spawn(results: async_channel::Sender<Result<PreviewFrame, String>>) -> Self {
        let (requests, receiver) = mpsc::channel::<PreviewRequest>();
        std::thread::Builder::new()
            .name("preview-render".into())
            .spawn(move || {
                let mut renderer = match Renderer::new(MediaCache::new(None, Some(PREVIEW_VIDEO_SIZE), Some(engine::scene::PREVIEW_MAX_IMAGE_SIZE))) {
                    Ok(renderer) => renderer,
                    Err(error) => {
                        let _ = results.send_blocking(Err(format!("preview unavailable: {error}")));
                        return;
                    }
                };
                log::info!("preview renderer on {}", renderer.adapter_name());
                while let Ok(mut request) = receiver.recv() {
                    // Skip to the newest request.
                    while let Ok(newer) = receiver.try_recv() {
                        request = newer;
                    }
                    if renderer.cache.project_dir != request.project_dir {
                        renderer.cache = MediaCache::new(request.project_dir.clone(), Some(PREVIEW_VIDEO_SIZE), Some(engine::scene::PREVIEW_MAX_IMAGE_SIZE));
                    }
                    let result = renderer
                        .render(&request.project, request.time, request.width.max(2), request.height.max(2))
                        .map(|frame| PreviewFrame { frame, generation: request.generation, time: request.time })
                        .map_err(|e| e.to_string());
                    if results.send_blocking(result).is_err() {
                        break;
                    }
                    renderer.cache.retain_elements(&request.project);
                }
            })
            .expect("preview thread");
        Self { requests }
    }

    pub(crate) fn request(&self, request: PreviewRequest) {
        let _ = self.requests.send(request);
    }
}
