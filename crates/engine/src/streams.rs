//! Video decoding for rendering, a little ahead of time.
//!
//! Each clip has a decoder and a thread. When frames are asked for in order,
//! as playback and export do, the thread decodes the next few while the
//! current one is composited, so the renderer rarely waits. It also opens
//! clips shortly before they're due, so a cut doesn't stall while the
//! decoder seeks to its place.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use media::{Frame, VideoDecoder};

/// Frames decoded ahead of the one asked for.
const AHEAD: u32 = 4;
/// Steps longer than this (seconds) are jumps, not playback.
const MAX_STEP: f64 = 0.25;

enum Slot {
    Unopened,
    Open(Box<VideoDecoder>),
    Failed,
}

struct Shared {
    path: PathBuf,
    max_size: Option<u32>,
    slot: Mutex<Slot>,
    /// Renderers waiting for the decoder; the thread lets them go first.
    waiting: AtomicUsize,
}

impl Shared {
    fn frame(&self, slot: &mut Slot, seconds: f64) -> Option<Arc<Frame>> {
        if matches!(slot, Slot::Unopened) {
            *slot = match VideoDecoder::open(&self.path, self.max_size) {
                Ok(decoder) => Slot::Open(Box::new(decoder)),
                Err(error) => {
                    log::warn!("can't open {}: {error}", self.path.display());
                    Slot::Failed
                }
            };
        }
        let Slot::Open(decoder) = slot else { return None };
        decoder.frame_at(seconds).unwrap_or_else(|error| {
            log::warn!("decode error in {}: {error}", self.path.display());
            None
        })
    }
}

/// Decode `count` frames from `from`, `step` seconds apart.
struct Ahead {
    from: f64,
    step: f64,
    count: u32,
}

pub(crate) struct VideoStream {
    shared: Arc<Shared>,
    /// Dropping this ends the thread.
    ahead: mpsc::Sender<Ahead>,
    last: Option<f64>,
}

impl VideoStream {
    pub(crate) fn new(path: PathBuf, max_size: Option<u32>) -> Self {
        let shared = Arc::new(Shared { path, max_size, slot: Mutex::new(Slot::Unopened), waiting: AtomicUsize::new(0) });
        let (ahead, requests) = mpsc::channel::<Ahead>();
        let worker = shared.clone();
        // Without the thread everything still works, only not ahead.
        let _ = std::thread::Builder::new().name("video-decode".into()).spawn(move || {
            while let Ok(mut request) = requests.recv() {
                let mut done = 0;
                loop {
                    // Only the newest request matters.
                    while let Ok(newer) = requests.try_recv() {
                        (request, done) = (newer, 0);
                    }
                    if done == request.count || worker.waiting.load(Ordering::Acquire) > 0 {
                        break;
                    }
                    let Ok(mut slot) = worker.slot.lock() else { return };
                    worker.frame(&mut slot, request.from + request.step * done as f64);
                    done += 1;
                }
            }
        });
        Self { shared, ahead, last: None }
    }

    /// The frame showing at `seconds` of the source.
    pub(crate) fn frame(&mut self, seconds: f64) -> Option<Arc<Frame>> {
        self.shared.waiting.fetch_add(1, Ordering::AcqRel);
        let frame = {
            let mut slot = self.shared.slot.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.frame(&mut slot, seconds)
        };
        self.shared.waiting.fetch_sub(1, Ordering::AcqRel);
        let step = self.last.map_or(0.0, |last| seconds - last);
        self.last = Some(seconds);
        if frame.is_some() && step > 0.0 && step <= MAX_STEP {
            let _ = self.ahead.send(Ahead { from: seconds + step, step, count: AHEAD });
        }
        frame
    }

    /// Opens the video and decodes the first frames from `seconds`, `step`
    /// apart, in the background.
    pub(crate) fn prepare(&mut self, seconds: f64, step: f64) {
        let _ = self.ahead.send(Ahead { from: seconds, step, count: AHEAD });
    }
}
