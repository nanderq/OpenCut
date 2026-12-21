//! Decoded media, cached per source (`services/video-cache/`,
//! `media/audio.ts`, the image source cache in `image-node.ts`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use editor::{Element, ElementKind, MediaAsset, MediaTime, Project};
use media::image::DecodedImage;
use media::{AudioBuffer, Frame};

use crate::streams::VideoStream;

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

/// Clips starting within this many seconds are opened ahead of time.
const PREPARE_AHEAD: f64 = 1.5;

/// Decoders kept for clips not on screen, for scrubbing back over a cut.
const IDLE_VIDEOS: usize = 3;

struct CachedVideo {
    stream: VideoStream,
    /// The render that last used (or prepared) it.
    used: u64,
}

/// Where in its source a video element is at timeline time `time`.
pub(crate) fn source_time(element: &Element, time: MediaTime) -> MediaTime {
    element.trim_start + editor::retime::source_span(time - element.start_time, editor::retime::rate(element.retime()))
}

/// Video decoders and decoded images for rendering. One decoder per
/// element, so two clips of the same file don't fight over its position.
pub struct MediaCache {
    pub project_dir: Option<PathBuf>,
    /// Preview decodes frames no bigger than this; export uses full size.
    pub max_video_size: Option<u32>,
    pub max_image_size: Option<u32>,
    videos: HashMap<String, CachedVideo>,
    renders: u64,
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
            renders: 0,
            failed: HashMap::new(),
            images: HashMap::new(),
            text_bounds: HashMap::new(),
        }
    }

    /// The video frame showing at `seconds` of `asset`, decoded for `key`
    /// (usually the element id).
    pub fn video_frame(&mut self, key: &str, asset: &MediaAsset, seconds: f64) -> Option<Arc<Frame>> {
        self.video(key, asset).frame(seconds)
    }

    fn video(&mut self, key: &str, asset: &MediaAsset) -> &mut VideoStream {
        let renders = self.renders;
        let video = self.videos.entry(format!("{key}|{}", asset.id)).or_insert_with(|| {
            let path = resolve_media_path(asset, self.project_dir.as_deref());
            CachedVideo { stream: VideoStream::new(path, self.max_video_size), used: renders }
        });
        video.used = renders;
        &mut video.stream
    }

    /// Call after rendering `time`: opens clips that are about to start, and
    /// closes the decoders of clips that have been off screen longest.
    pub(crate) fn finish_render(&mut self, project: &Project, time: MediaTime) {
        let soon = time + editor::secs(PREPARE_AHEAD);
        for (_, element) in project.tracks().all_elements() {
            if !matches!(element.kind, ElementKind::Video(_)) || element.is_hidden() || element.start_time <= time || element.start_time > soon {
                continue;
            }
            let Some(asset) = element.media_id().and_then(|id| project.media(id)) else { continue };
            let step = 1.0 / asset.fps.filter(|fps| *fps > 0.0).unwrap_or(30.0);
            let new = !self.videos.contains_key(&format!("{}|{}", element.id, asset.id));
            let stream = self.video(&element.id, asset);
            if new {
                stream.prepare(source_time(element, element.start_time).to_seconds_f64(), step);
            }
        }
        let mut idle: Vec<(u64, String)> = self.videos.iter().filter(|(_, v)| v.used < self.renders).map(|(key, v)| (v.used, key.clone())).collect();
        if idle.len() > IDLE_VIDEOS {
            idle.sort();
            for (_, key) in &idle[..idle.len() - IDLE_VIDEOS] {
                self.videos.remove(key);
            }
        }
        self.renders += 1;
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
    /// Held while loading, so two loads at once don't decode a file twice.
    loading: Arc<Mutex<()>>,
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
        let _loading = self.loading.lock().unwrap_or_else(|e| e.into_inner());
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

#[cfg(test)]
mod tests {
    use super::*;
    use editor::timeline::{Placement, insert_element};
    use editor::{VideoData, Visual, secs};

    /// A 3s clip whose frames all differ, made with the `ffmpeg` CLI.
    fn sample() -> Option<PathBuf> {
        // Tests run at once; only one may write the file.
        static WRITING: Mutex<()> = Mutex::new(());
        let _guard = WRITING.lock().unwrap_or_else(|e| e.into_inner());
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/media-fixtures");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("streams.mp4");
        if !path.exists() {
            let args = ["-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30:duration=3", "-pix_fmt", "yuv420p"];
            std::process::Command::new("ffmpeg").args(args).arg(&path).status().ok()?;
        }
        path.exists().then_some(path)
    }

    /// `count` one-second pieces of the clip, one after another.
    fn cut_project(path: &Path, count: usize) -> Project {
        let mut project = Project::new("cuts");
        let asset = MediaAsset {
            id: "clip".into(),
            name: "clip".into(),
            media_type: editor::MediaType::Video,
            path: path.to_string_lossy().into(),
            width: Some(320),
            height: Some(240),
            duration: Some(secs(3.0)),
            fps: Some(30.0),
            has_audio: false,
            animated: false,
        };
        let track = project.tracks().main.id.clone();
        for index in 0..count {
            let kind = ElementKind::Video(VideoData { media_id: asset.id.clone(), volume: None, muted: None, is_source_audio_enabled: None, retime: None, visual: Visual::default() });
            let mut piece = Element::new("piece", secs(index as f64), secs(1.0), kind);
            piece.trim_start = secs((index % 3) as f64);
            insert_element(project.tracks_mut(), piece, Placement::Track(track.clone()));
        }
        project.media.push(asset);
        project
    }

    #[test]
    fn decoding_ahead_shows_the_same_frames() {
        let Some(path) = sample() else { return };
        let mut plain = media::VideoDecoder::open(&path, None).unwrap();
        let mut stream = VideoStream::new(path, None);
        // Playing, skipping frames, jumping back and forward, then playing on.
        let times = (0..20).map(|n| n as f64).chain((20..40).step_by(3).map(|n| n as f64)).chain([5.0, 80.0, 6.0, 7.0, 8.0, 9.0]);
        for n in times {
            let (got, expected) = (stream.frame(n / 30.0).unwrap(), plain.frame_at(n / 30.0).unwrap().unwrap());
            assert!(*got == *expected, "frame {n} differs");
        }
    }

    #[test]
    fn opens_the_next_clip_early_and_closes_old_ones() {
        let Some(path) = sample() else { return };
        let project = cut_project(&path, 12);
        let ids: Vec<String> = project.tracks().main.elements.iter().map(|e| format!("{}|clip", e.id)).collect();
        let mut cache = MediaCache::new(None, None, None);
        for (index, element) in project.tracks().main.elements.iter().enumerate() {
            let time = element.start_time + secs(0.5);
            cache.video_frame(&element.id, &project.media[0], source_time(element, time).to_seconds_f64()).unwrap();
            cache.finish_render(&project, time);
            assert!(cache.videos.contains_key(&ids[index]));
            if let Some(next) = ids.get(index + 1) {
                assert!(cache.videos.contains_key(next), "clip after {index} isn't open yet");
            }
            assert!(cache.videos.len() <= IDLE_VIDEOS + 3, "{} decoders open", cache.videos.len());
        }
        assert!(!cache.videos.contains_key(&ids[0]));
    }
}
