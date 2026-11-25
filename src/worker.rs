//! One background thread. A newer job replaces a waiting one and stops a running one.
use crate::{
    codec::jxl::{self, Cancel},
    pixels::{self, Preview, Source},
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
    /// What produced this result.
    pub settings: jxl::Settings,
    /// Set for JPEG recompression, once the JPEG was rebuilt and compared.
    pub verified: bool,
}

pub enum Event {
    Opened(u64, Result<Arc<Source>, String>),
    Encoded(u64, Result<Encoded, String>),
}

enum Job {
    Open(u64, PathBuf),
    Encode(u64, Arc<Source>, jxl::Settings),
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

    pub fn encode(&self, id: u64, src: Arc<Source>, s: jxl::Settings) {
        self.replace(Some(Job::Encode(id, src, s)));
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
        Job::Encode(id, src, s) => {
            let work = AssertUnwindSafe(|| encode(&src, &s, limit, cancel));
            let r = catch_unwind(work).unwrap_or_else(|_| Err(crashed()));
            Event::Encoded(id, r)
        }
    }
}

fn encode(src: &Source, s: &jxl::Settings, limit: u32, cancel: &Cancel) -> Result<Encoded, String> {
    let start = Instant::now();
    let jpeg = src.jpeg.as_ref().filter(|_| s.recompress_jpeg);
    let bytes = match jpeg {
        Some(j) => jxl::recompress_jpeg(j, s, cancel)?,
        None => jxl::encode(&src.image, s, cancel)?,
    };
    let time = start.elapsed();
    if let Some(j) = jpeg
        && jxl::reconstruct_jpeg(&bytes, s.threads, cancel)? != *j
    {
        return Err("check failed: the rebuilt JPEG differs from the original".into());
    }
    let decoded = jxl::decode(&bytes, src.image.icc.as_deref(), s.threads, cancel)?;
    Ok(Encoded {
        preview: decoded.preview(limit),
        bytes,
        time,
        settings: s.clone(),
        verified: jpeg.is_some(),
    })
}
