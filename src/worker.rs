//! One background thread. A newer job replaces a waiting one and stops a running one.
use crate::{
    codec::{self, Format, jxl::Cancel},
    pixels::{self, Preview, Resize, Source},
};
use eframe::egui;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

pub struct Encoded {
    pub bytes: Vec<u8>,
    pub preview: Preview,
    pub time: Duration,
    /// Output size, which differs from the source when resized.
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// Set for JPEG recompression, once the JPEG was rebuilt and compared.
    pub verified: bool,
}

pub enum Event {
    Opened(u64, Result<Arc<Source>, String>),
    Encoded(u64, Result<Encoded, String>),
}

enum Job {
    Open(u64, PathBuf),
    Encode(u64, Arc<Source>, codec::Settings, Resize),
}

#[derive(Default)]
struct State {
    waiting: Option<Job>,
    /// Stops the job that is running now.
    running: Cancel,
}

type Shared = Arc<(Mutex<State>, Condvar)>;

pub struct Worker {
    shared: Shared,
    events: mpsc::Receiver<Event>,
}

impl Worker {
    pub fn new(ctx: egui::Context, limit: u32) -> Self {
        let shared = Shared::default();
        let (tx, events) = mpsc::channel();
        let thread_shared = shared.clone();
        std::thread::spawn(move || {
            loop {
                let (job, cancel) = next_job(&thread_shared);
                let event = run(job, limit, &cancel);
                // A stopped job only produces a meaningless error.
                if cancel.load(Ordering::Relaxed) {
                    continue;
                }
                if tx.send(event).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self { shared, events }
    }

    fn replace(&self, job: Option<Job>) {
        let mut state = self.shared.0.lock().unwrap();
        state.running.store(true, Ordering::Relaxed);
        state.waiting = job;
        self.shared.1.notify_one();
    }

    pub fn open(&self, id: u64, path: PathBuf) {
        self.replace(Some(Job::Open(id, path)));
    }

    pub fn encode(&self, id: u64, src: Arc<Source>, s: codec::Settings, r: Resize) {
        self.replace(Some(Job::Encode(id, src, s, r)));
    }

    pub fn cancel(&self) {
        self.replace(None);
    }

    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

fn next_job(shared: &Shared) -> (Job, Cancel) {
    let mut state = shared.0.lock().unwrap();
    loop {
        if let Some(job) = state.waiting.take() {
            // A fresh flag, set under the same lock, so no stop request gets lost.
            state.running = Cancel::default();
            return (job, state.running.clone());
        }
        state = shared.1.wait(state).unwrap();
    }
}

fn crashed() -> String {
    "internal error while processing this image".into()
}

fn run(job: Job, limit: u32, cancel: &Cancel) -> Event {
    match job {
        Job::Open(id, path) => {
            let work = AssertUnwindSafe(|| pixels::open(&path, limit, cancel));
            let r = catch_unwind(work).unwrap_or_else(|_| Err(crashed()));
            Event::Opened(id, r.map(Arc::new))
        }
        Job::Encode(id, src, s, r) => {
            let work = AssertUnwindSafe(|| encode(&src, &s, &r, limit, cancel));
            let r = catch_unwind(work).unwrap_or_else(|_| Err(crashed()));
            Event::Encoded(id, r)
        }
    }
}

fn encode(
    src: &Source,
    s: &codec::Settings,
    r: &Resize,
    limit: u32,
    cancel: &Cancel,
) -> Result<Encoded, String> {
    let start = Instant::now();
    let resized = match r.target(src.image.width, src.image.height) {
        Some((w, h)) => Some(pixels::resize(&src.image, w, h, r.filter)?),
        None => None,
    };
    let image = resized.as_ref().unwrap_or(&src.image);
    let (width, height) = (image.width, image.height);
    // Recompression needs the original JPEG data, so not after resizing.
    let jpeg = src.jpeg.as_deref().filter(|_| resized.is_none());
    let (bytes, verified) = codec::encode(image, jpeg, s, cancel)?;
    let time = start.elapsed();
    drop(resized);
    let icc = src.image.icc.as_deref();
    let decoded = codec::decode(&bytes, s.format, icc, s.threads, cancel)?;
    Ok(Encoded {
        preview: decoded.preview(limit),
        bytes,
        time,
        width,
        height,
        format: s.format,
        verified,
    })
}
