//! Times preview renders, full-size renders and an export of a typical
//! project: `cargo run --release -p opencut-engine --example bench -- <video> <gif>`.
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use editor::timeline::{Placement, insert_element};
use editor::*;
use engine::{AudioSources, MediaCache, Renderer};

fn asset(path: &Path) -> MediaAsset {
    let info = media::probe(path).unwrap();
    MediaAsset {
        id: new_id(),
        name: path.file_name().unwrap().to_string_lossy().into(),
        media_type: match info.kind {
            media::MediaKind::Video => MediaType::Video,
            media::MediaKind::Audio => MediaType::Audio,
            media::MediaKind::Image => MediaType::Image,
        },
        path: path.to_string_lossy().into(),
        width: info.width,
        height: info.height,
        duration: info.duration.map(secs),
        fps: info.fps,
        has_audio: info.has_audio,
        animated: info.animated,
    }
}

fn main() {
    env_logger::init();
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let (video, gif) = (asset(&args[0]), asset(&args[1]));
    let mut project = Project::new("bench");
    let mut clip = Element::new("clip", secs(0.0), video.duration.unwrap(), ElementKind::Video(VideoData {
        media_id: video.id.clone(), volume: None, muted: None, is_source_audio_enabled: None, retime: None, visual: Visual::default(),
    }));
    clip.source_duration = video.duration;
    let main = project.tracks().main.id.clone();
    insert_element(project.tracks_mut(), clip, Placement::Track(main));
    let mut overlay = Element::new("gif", secs(0.0), secs(5.0), ElementKind::Image(ImageData { media_id: gif.id.clone(), visual: Visual::default() }));
    overlay.visual_mut().unwrap().transform.scale_x = 0.4;
    overlay.visual_mut().unwrap().transform.scale_y = 0.4;
    insert_element(project.tracks_mut(), overlay, Placement::FirstAvailable);
    let text = Element::new("t", secs(0.0), secs(5.0), ElementKind::Text(TextData { content: "Benchmark".into(), ..TextData::default() }));
    insert_element(project.tracks_mut(), text, Placement::FirstAvailable);
    project.media.push(video);
    project.media.push(gif);
    let fps = 30.0;
    let frames = 90;

    for (label, w, h, max_video) in [("preview 960x540", 960, 540, Some(1280)), ("full 1920x1080", 1920, 1080, None)] {
        let mut renderer = Renderer::new(MediaCache::new(None, max_video, None)).unwrap();
        renderer.render(&project, MediaTime::ZERO, w, h).unwrap();
        let start = Instant::now();
        for i in 0..frames {
            renderer.render(&project, secs(i as f64 / fps), w, h).unwrap();
        }
        let per = start.elapsed().as_secs_f64() / frames as f64;
        println!("{label}: {:.1} ms/frame ({:.1} fps)", per * 1000.0, 1.0 / per);
        let s = &renderer.stats;
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0 / s.frames as f64;
        println!("  build+decode {:.1} ms, upload {:.1} ms, composite {:.1} ms, readback {:.1} ms (gpu wait {:.1})", ms(s.build), ms(s.upload), ms(s.composite), ms(s.readback), ms(s.gpu_wait));
    }

    // Scrubbing back and forth around 2s, as dragging the playhead does.
    {
        let mut renderer = Renderer::new(MediaCache::new(None, Some(1280), None)).unwrap();
        renderer.render(&project, secs(2.0), 960, 540).unwrap();
        let times: Vec<f64> = (0..60).map(|i| 2.0 + ((i % 12) as f64 - 6.0) / 30.0).collect();
        let start = Instant::now();
        for t in &times {
            renderer.render(&project, secs(*t), 960, 540).unwrap();
        }
        println!("scrub 960x540: {:.1} ms/frame", start.elapsed().as_secs_f64() * 1000.0 / times.len() as f64);
    }

    let out = std::env::temp_dir().join("opencut-bench.mp4");
    let options = engine::export::ExportOptions { path: out.clone(), format: media::encode::ExportFormat::Mp4, quality: media::encode::Quality::High, include_audio: true, fps: None };
    let start = Instant::now();
    engine::export::export(&project, None, &AudioSources::new(), &options, &mut |_| {}, &Arc::new(AtomicBool::new(false))).unwrap();
    let seconds = start.elapsed().as_secs_f64();
    let frames = (project.duration().to_seconds_f64() * fps).floor();
    println!("export 1920x1080 mp4: {seconds:.2}s for {frames} frames ({:.1} fps, {:.2}x realtime)", frames / seconds, frames / fps / seconds);
}
