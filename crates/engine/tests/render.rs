//! End-to-end rendering and export through the real GPU compositor and
//! FFmpeg. Fixtures come from the system `ffmpeg` CLI; tests skip without it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use editor::timeline::{Placement, insert_element};
use editor::*;
use engine::export::{ExportOptions, export};
use engine::{AudioSources, MediaCache, Renderer};
use media::encode::{ExportFormat, Quality};

fn fixtures() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/engine-fixtures");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ffmpeg(name: &str, args: &[&str]) -> Option<PathBuf> {
    let path = fixtures().join(name);
    if path.exists() {
        return Some(path);
    }
    let ok = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).arg(&path).status().ok()?.success();
    ok.then_some(path)
}

/// Red, green, blue frames of 100ms each.
fn gif() -> PathBuf {
    let path = fixtures().join("rgb.gif");
    if !path.exists() {
        use image::codecs::gif::GifEncoder;
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(image::codecs::gif::Repeat::Infinite).unwrap();
            for color in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
                let frame = image::Frame::from_parts(
                    image::RgbaImage::from_pixel(40, 30, image::Rgba(color)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                );
                encoder.encode_frame(frame).unwrap();
            }
        }
        std::fs::write(&path, bytes).unwrap();
    }
    path
}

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

fn image_element(asset: &MediaAsset, start: f64, duration: f64) -> Element {
    Element::new(
        &asset.name,
        secs(start),
        secs(duration),
        ElementKind::Image(ImageData { media_id: asset.id.clone(), visual: Visual::default() }),
    )
}

fn video_element(asset: &MediaAsset, start: f64) -> Element {
    let duration = asset.duration.unwrap();
    let mut element = Element::new(
        &asset.name,
        secs(start),
        duration,
        ElementKind::Video(VideoData {
            media_id: asset.id.clone(),
            volume: None,
            muted: None,
            is_source_audio_enabled: None,
            retime: None,
            visual: Visual::default(),
        }),
    );
    element.source_duration = Some(duration);
    element
}

fn renderer() -> Renderer {
    Renderer::new(MediaCache::new(None, Some(1280), Some(2048))).expect("a GPU adapter (lavapipe works)")
}

fn project(width: u32, height: u32) -> Project {
    let mut project = Project::new("test");
    project.settings.canvas_size = CanvasSize { width, height };
    project
}

#[test]
fn renders_background_colour() {
    let mut project = project(64, 36);
    project.settings.background = Background::Color { color: "#ff8000".into() };
    let text = Element::new("t", secs(0.0), secs(1.0), ElementKind::Text(TextData::default()));
    insert_element(project.tracks_mut(), text, Placement::FirstAvailable);
    let frame = renderer().render(&project, secs(0.5), 64, 36).unwrap();
    assert_eq!(frame.pixel(1, 1), [255, 128, 0, 255]);
}

#[test]
fn animated_gif_loops_across_the_clip() {
    let path = gif();
    let mut project = project(80, 60);
    let asset = asset(&path);
    assert!(asset.animated);
    // 0.3s loop on a 2s clip starting at 1s.
    let element = image_element(&asset, 0.0, 2.0);
    project.media.push(asset);
    insert_element(project.tracks_mut(), element, Placement::FirstAvailable);
    let mut renderer = renderer();
    let mut colour_at = |t: f64| renderer.render(&project, secs(t), 80, 60).unwrap().pixel(40, 30);
    assert_eq!(colour_at(0.05), [255, 0, 0, 255]);
    assert_eq!(colour_at(0.15), [0, 255, 0, 255]);
    assert_eq!(colour_at(0.25), [0, 0, 255, 255]);
    // Second and later loops.
    assert_eq!(colour_at(0.35), [255, 0, 0, 255]);
    // 1.65s is 0.15s into the sixth loop.
    assert_eq!(colour_at(1.65), [0, 255, 0, 255]);
}

#[test]
fn trim_start_offsets_gif_animation() {
    let path = gif();
    let mut project = project(80, 60);
    let asset = asset(&path);
    let mut element = image_element(&asset, 0.0, 1.0);
    element.trim_start = secs(0.1);
    project.media.push(asset);
    insert_element(project.tracks_mut(), element, Placement::FirstAvailable);
    let frame = renderer().render(&project, secs(0.05), 80, 60).unwrap();
    assert_eq!(frame.pixel(40, 30), [0, 255, 0, 255]);
}

#[test]
fn renders_video_frames_and_masks() {
    let Some(path) = ffmpeg("colour.mp4", &["-f", "lavfi", "-i", "color=c=0x00ff00:size=160x90:rate=25:duration=1", "-c:v", "mpeg4", "-q:v", "1"]) else {
        return;
    };
    let mut project = project(160, 90);
    let asset = asset(&path);
    let mut element = video_element(&asset, 0.0);
    // Ellipse mask: centre kept, corner gone (shows the black background).
    element.visual_mut().unwrap().masks.push(raster::masks::default_mask(MaskType::Ellipse, 160.0, 90.0));
    project.media.push(asset);
    let main = project.tracks().main.id.clone();
    insert_element(project.tracks_mut(), element, Placement::Track(main));
    let frame = renderer().render(&project, secs(0.5), 160, 90).unwrap();
    let centre = frame.pixel(80, 45);
    assert!(centre[1] > 200 && centre[0] < 40, "{centre:?}");
    assert_eq!(frame.pixel(1, 1), [0, 0, 0, 255]);
}

#[test]
fn opacity_and_blend_modes() {
    let mut project = project(32, 32);
    project.settings.background = Background::Color { color: "#ffffff".into() };
    let mut graphic = Element::new(
        "g",
        secs(0.0),
        secs(1.0),
        ElementKind::Graphic(GraphicData {
            definition_id: "rectangle".into(),
            params: raster::graphics::default_params("rectangle"),
            visual: Visual::default(),
        }),
    );
    graphic.visual_mut().unwrap().transform.scale_x = 4.0;
    graphic.visual_mut().unwrap().transform.scale_y = 4.0;
    insert_element(project.tracks_mut(), graphic.clone(), Placement::FirstAvailable);
    let mut renderer = renderer();
    let opaque = renderer.render(&project, secs(0.5), 32, 32).unwrap().pixel(16, 16);
    let track = project.tracks().overlay[0].id.clone();
    let element = project.tracks_mut().element_mut(&track, &graphic.id).unwrap();
    element.visual_mut().unwrap().opacity = 0.5;
    let half = renderer.render(&project, secs(0.5), 32, 32).unwrap().pixel(16, 16);
    for channel in 0..3 {
        let expected = (opaque[channel] as f32 + 255.0) / 2.0;
        assert!((half[channel] as f32 - expected).abs() < 3.0, "{opaque:?} {half:?}");
    }
    let element = project.tracks_mut().element_mut(&track, &graphic.id).unwrap();
    element.visual_mut().unwrap().opacity = 1.0;
    element.visual_mut().unwrap().blend_mode = Some(BlendMode::Multiply);
    let multiplied = renderer.render(&project, secs(0.5), 32, 32).unwrap().pixel(16, 16);
    // Multiplying with white leaves the colour.
    for channel in 0..3 {
        assert!((multiplied[channel] as i32 - opaque[channel] as i32).abs() <= 2);
    }
}

#[test]
fn keyframed_position_moves_the_layer() {
    let path = gif();
    let mut project = project(100, 100);
    let asset = asset(&path);
    let mut element = image_element(&asset, 0.0, 2.0);
    element.visual_mut().unwrap().transform.scale_x = 0.2;
    element.visual_mut().unwrap().transform.scale_y = 0.2;
    let a = animation::upsert_keyframe(None, animation::POSITION_X, secs(0.0), &animation::AnimValue::Number(-40.0), None);
    element.animations = animation::upsert_keyframe(a.as_ref(), animation::POSITION_X, secs(2.0), &animation::AnimValue::Number(40.0), None);
    project.media.push(asset);
    insert_element(project.tracks_mut(), element, Placement::FirstAvailable);
    let mut renderer = renderer();
    let start = renderer.render(&project, secs(0.0), 100, 100).unwrap();
    assert_ne!(start.pixel(10, 50), [0, 0, 0, 255]);
    assert_eq!(start.pixel(90, 50), [0, 0, 0, 255]);
    let end = renderer.render(&project, secs(1.99), 100, 100).unwrap();
    assert_eq!(end.pixel(10, 50), [0, 0, 0, 255]);
    assert_ne!(end.pixel(90, 50), [0, 0, 0, 255]);
}

fn ffprobe(path: &Path) -> Option<String> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "stream=codec_type,codec_name,width,height,r_frame_rate", "-of", "compact=p=0:nk=1"])
        .arg(path)
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[test]
fn exports_odd_canvas_to_even_mp4_with_audio_and_gif() {
    let Some(video) = ffmpeg(
        "tone.mp4",
        &["-f", "lavfi", "-i", "testsrc=size=320x180:rate=30:duration=1", "-f", "lavfi", "-i", "sine=frequency=330:duration=1", "-c:v", "mpeg4", "-c:a", "aac", "-shortest"],
    ) else {
        return;
    };
    let mut project = project(720, 405);
    let video_asset = asset(&video);
    let gif_asset = asset(&gif());
    let main = project.tracks().main.id.clone();
    insert_element(project.tracks_mut(), video_element(&video_asset, 0.0), Placement::Track(main));
    let mut sticker = image_element(&gif_asset, 0.0, 1.0);
    sticker.visual_mut().unwrap().transform.scale_x = 0.25;
    sticker.visual_mut().unwrap().transform.scale_y = 0.25;
    insert_element(project.tracks_mut(), sticker, Placement::FirstAvailable);
    project.media.push(video_asset);
    project.media.push(gif_asset);
    assert_eq!(engine::export::export_size(&project), (720, 406));

    let path = fixtures().join("export-720x405.mp4");
    let options = ExportOptions { path: path.clone(), format: ExportFormat::Mp4, quality: Quality::Medium, include_audio: true, fps: None };
    let mut last = 0.0;
    let result = export(&project, None, &AudioSources::new(), &options, &mut |p| last = p, &Arc::new(AtomicBool::new(false))).unwrap();
    assert_eq!(result, path);
    assert_eq!(last, 1.0);
    let info = media::probe(&path).unwrap();
    assert_eq!((info.width, info.height), (Some(720), Some(406)));
    assert!(info.has_audio);
    if let Some(probe) = ffprobe(&path) {
        assert!(probe.contains("h264|video|720|406|30/1"), "{probe}");
        assert!(probe.contains("aac|audio"), "{probe}");
    }
}

#[test]
fn cancelled_export_leaves_no_file() {
    let mut project = project(64, 64);
    let text = Element::new("t", secs(0.0), secs(5.0), ElementKind::Text(TextData::default()));
    insert_element(project.tracks_mut(), text, Placement::FirstAvailable);
    let path = fixtures().join("cancelled.webm");
    let cancel = Arc::new(AtomicBool::new(false));
    let options = ExportOptions { path: path.clone(), format: ExportFormat::WebM, quality: Quality::Low, include_audio: false, fps: None };
    let flag = cancel.clone();
    let result = export(&project, None, &AudioSources::new(), &options, &mut |p| {
        if p > 0.1 {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }, &cancel);
    assert!(matches!(result, Err(engine::export::ExportError::Cancelled)));
    assert!(!path.exists());
}

fn solid_png(name: &str, color: [u8; 4]) -> PathBuf {
    let path = fixtures().join(name);
    image::RgbaImage::from_pixel(64, 36, image::Rgba(color)).save(&path).unwrap();
    path
}

#[test]
fn transitions_mix_adjacent_clips() {
    let red = asset(&solid_png("red.png", [255, 0, 0, 255]));
    let green = asset(&solid_png("green.png", [0, 255, 0, 255]));
    let mut renderer = renderer();
    for kind in TransitionKind::ALL {
        let mut project = project(64, 36);
        let a = image_element(&red, 0.0, 2.0);
        let b = image_element(&green, 2.0, 2.0);
        let a_id = a.id.clone();
        let main = project.tracks().main.id.clone();
        insert_element(project.tracks_mut(), a, Placement::Track(main.clone()));
        insert_element(project.tracks_mut(), b, Placement::Track(main.clone()));
        project.media.push(red.clone());
        project.media.push(green.clone());
        editor::transitions::add_transition(project.tracks_mut(), &main, &a_id, kind, secs(1.0)).unwrap();
        // Before the window: only red. After: only green. At the cut: halfway.
        assert_eq!(renderer.render(&project, secs(1.0), 64, 36).unwrap().pixel(32, 18), [255, 0, 0, 255], "{kind:?}");
        assert_eq!(renderer.render(&project, secs(3.0), 64, 36).unwrap().pixel(32, 18), [0, 255, 0, 255], "{kind:?}");
        let mid = renderer.render(&project, secs(2.0), 64, 36).unwrap();
        let (left, right) = (mid.pixel(8, 18), mid.pixel(56, 18));
        match kind {
            TransitionKind::Fade => {
                assert!((left[0] as i32 - 128).abs() < 6 && (left[1] as i32 - 128).abs() < 6, "{left:?}");
            }
            TransitionKind::DipToBlack => assert!(left[0] < 8 && left[1] < 8, "{left:?}"),
            TransitionKind::WipeLeft | TransitionKind::SlideLeft => {
                assert_eq!((left[0], left[1]), (255, 0), "{kind:?} left {left:?}");
                assert_eq!((right[0], right[1]), (0, 255), "{kind:?} right {right:?}");
            }
            TransitionKind::WipeRight | TransitionKind::SlideRight => {
                assert_eq!((left[0], left[1]), (0, 255), "{kind:?} left {left:?}");
                assert_eq!((right[0], right[1]), (255, 0), "{kind:?} right {right:?}");
            }
        }
    }
}
