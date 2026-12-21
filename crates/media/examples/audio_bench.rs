//! Times loading a file's sound and drawing its waveform. Run it under
//! `/usr/bin/time -l` for the memory it takes.
fn main() {
    let path = std::path::PathBuf::from(std::env::args_os().nth(1).expect("usage: audio_bench <file>"));
    let start = std::time::Instant::now();
    let buffer = media::decode_audio(&path, 48_000).unwrap();
    println!("decode {:.0} s of sound: {:.2} s", buffer.duration(), start.elapsed().as_secs_f64());
    let start = std::time::Instant::now();
    let peaks = buffer.peaks((buffer.duration() * 50.0) as usize);
    println!("waveform ({} peaks): {:.0} ms", peaks.len(), start.elapsed().as_secs_f64() * 1000.0);
}
