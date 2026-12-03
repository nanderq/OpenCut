//! Decoded media, cached per source (`services/video-cache/`,
//! `media/audio.ts`, the image source cache in `image-node.ts`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use editor::{MediaAsset, Project};
use media::image::DecodedImage;
use media::{AudioBuffer, Frame, VideoDecoder};

/// Sample rate everything is mixed at.
pub const SAMPLE_RATE: u32 = 48_000;

/// Resolves a media asset's path: absolute, or relative to the project file.
pub fn resolve_media_path(asset: &MediaAsset, project_dir: Option<&Path>) -> PathBuf {
    let path = PathBuf::from(&asset.path);
    if path.is_absolute() {
        return path;
    }
    match project_dir {
        Some(dir) => dir.join(path),
        None => path,
    }
}

/// Video decoders and decoded images for rendering. One decoder per
/// element, so two clips of the same file don't fight over its position.
pub struct MediaCache {
    pub project_dir: Option<PathBuf>,
    /// Preview decodes frames no bigger than this; export uses full size.
    pub max_video_size: Option<u32>,
    pub max_image_size: Option<u32>,
    videos: HashMap<String, VideoDecoder>,
    failed: HashMap<String, String>,
    images: HashMap<String, Arc<DecodedImage>>,
    /// Where each cropped text texture sits on the canvas, by content hash.
    pub text_bounds: HashMap<String, (u64, [u32; 4])>,
}

impl MediaCache {
    pub fn new(project_dir: Option<PathBuf>, max_video_size: Option<u32>, max_image_size: Option<u32>) -> Self {
        Self {
            project_dir,
            max_video_size,
            max_image_size,
            videos: HashMap::new(),
            failed: HashMap::new(),
            images: HashMap::new(),
            text_bounds: HashMap::new(),
        }
    }

    /// The video frame showing at `seconds` of `asset`, decoded for `key`
    /// (usually the element id).
    pub fn video_frame(&mut self, key: &str, asset: &MediaAsset, seconds: f64) -> Option<Arc<Frame>> {
        let cache_key = format!("{key}|{}", asset.id);
        if self.failed.contains_key(&cache_key) {
            return None;
        }
        if !self.videos.contains_key(&cache_key) {
            let path = resolve_media_path(asset, self.project_dir.as_deref());
            match VideoDecoder::open(&path, self.max_video_size) {
                Ok(decoder) => {
                    self.videos.insert(cache_key.clone(), decoder);
                }
                Err(error) => {
                    log::warn!("can't open {}: {error}", path.display());
                    self.failed.insert(cache_key, error.to_string());
                    return None;
                }
            }
        }
        let decoder = self.videos.get_mut(&cache_key)?;
        match decoder.frame_at(seconds) {
            Ok(frame) => frame,
            Err(error) => {
                log::warn!("decode error in {}: {error}", asset.name);
                None
            }
        }
    }

    pub fn image(&mut self, asset: &MediaAsset) -> Option<Arc<DecodedImage>> {
        if let Some(image) = self.images.get(&asset.id) {
            return Some(image.clone());
        }
        if self.failed.contains_key(&asset.id) {
            return None;
        }
        let path = resolve_media_path(asset, self.project_dir.as_deref());
        match media::decode_image(&path, self.max_image_size) {
            Ok(image) => {
                let image = Arc::new(image);
                self.images.insert(asset.id.clone(), image.clone());
                Some(image)
            }
            Err(error) => {
                log::warn!("can't decode {}: {error}", path.display());
                self.failed.insert(asset.id.clone(), error.to_string());
                None
            }
        }
    }

    /// Drops decoders for elements no longer in the project.
    pub fn retain_elements(&mut self, project: &Project) {
        let live: std::collections::HashSet<String> = project
            .scenes
            .iter()
            .flat_map(|scene| scene.tracks.all_elements().map(|(_, e)| e.id.clone()).collect::<Vec<_>>())
            .collect();
        self.videos.retain(|key, _| key.split('|').next().is_some_and(|id| live.contains(id)));
    }
}

/// Whole-file audio buffers, shared between the playback thread and export.
#[derive(Clone, Default)]
pub struct AudioSources {
    inner: Arc<Mutex<AudioSourcesInner>>,
}

#[derive(Default)]
struct AudioSourcesInner {
    buffers: HashMap<String, Arc<AudioBuffer>>,
    missing: std::collections::HashSet<String>,
}

impl AudioSources {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, media_id: &str) -> Option<Arc<AudioBuffer>> {
        self.inner.lock().expect("audio sources").buffers.get(media_id).cloned()
    }

    /// Decodes the audio of every asset that has some and isn't loaded yet.
    /// Blocking; call off the UI thread.
    pub fn load_project(&self, project: &Project, project_dir: Option<&Path>) {
        for asset in &project.media {
            if !asset.has_audio {
                continue;
            }
            {
                let inner = self.inner.lock().expect("audio sources");
                if inner.buffers.contains_key(&asset.id) || inner.missing.contains(&asset.id) {
                    continue;
                }
            }
            let path = resolve_media_path(asset, project_dir);
            let result = media::decode_audio(&path, SAMPLE_RATE);
            let mut inner = self.inner.lock().expect("audio sources");
            match result {
                Ok(buffer) => {
                    inner.buffers.insert(asset.id.clone(), Arc::new(buffer));
                }
                Err(error) => {
                    log::warn!("no audio from {}: {error}", path.display());
                    inner.missing.insert(asset.id.clone());
                }
            }
        }
    }

    pub fn insert(&self, media_id: &str, buffer: Arc<AudioBuffer>) {
        self.inner.lock().expect("audio sources").buffers.insert(media_id.to_string(), buffer);
    }
}
