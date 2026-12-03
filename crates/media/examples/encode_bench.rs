//! Times the stages of encoding 1080p frames.
use std::time::Instant;

fn main() {
    media::init();
    let (w, h) = (1920u32, 1080u32);
    let frames: Vec<Vec<u8>> = (0..4u8).map(|n| (0..w * h * 4).map(|i| (i as u8).wrapping_mul(7).wrapping_add(n * 40)).collect()).collect();
    for quality in [media::encode::Quality::High] {
        let path = std::env::temp_dir().join("encode-bench.mp4");
        let mut encoder = media::Encoder::new(media::EncoderConfig { path, format: media::ExportFormat::Mp4, quality, width: w, height: h, fps: (30, 1), audio_sample_rate: None }).unwrap();
        let start = Instant::now();
        for i in 0..60 {
            encoder.push_frame(&frames[i % 4]).unwrap();
        }
        println!("{quality:?}: {:.1} ms/frame total", start.elapsed().as_secs_f64() * 1000.0 / 60.0);
        println!("{}", encoder.timings());
        encoder.finish().unwrap();
    }
}
