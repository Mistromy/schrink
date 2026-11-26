//! One background thread. A newer job replaces a waiting one and stops a running one.
use crate::{
    codec::{self, Format, Target, jxl::Cancel, score::ssimulacra2},
    pixels::{self, Image, Preview, Resize, Source},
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
    /// Time to decode the result, as a viewer would.
    pub decode_time: Duration,
    /// Output size, which differs from the source when resized.
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// SSIMULACRA2 against the source (resized, if resizing).
    pub score: Option<f64>,
    /// Quality chosen by a target search, and how many encodes it took.
    pub found_quality: Option<f32>,
    pub tries: u32,
    /// The target could not be reached within the quality range.
    pub missed: bool,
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

/// One finished encode.
struct Try {
    quality: f32,
    bytes: Vec<u8>,
    verified: bool,
    decoded: Option<Image>,
    decode_time: Duration,
    score: Option<f64>,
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
    // Recompression needs the original JPEG data, so not after resizing.
    let jpeg = src.jpeg.as_deref().filter(|_| resized.is_none());
    let icc = src.image.icc.as_deref();

    let run = |q: Option<f32>, with_score: bool| -> Result<Try, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let settings = q.map_or_else(|| s.clone(), |q| s.with_quality(q));
        let (bytes, verified) = codec::encode(image, jpeg, &settings, cancel)?;
        let (decoded, decode_time, score) = if with_score {
            let started = Instant::now();
            let d = codec::decode(&bytes, s.format, icc, s.threads, cancel)?;
            let decode_time = started.elapsed();
            let score = ssimulacra2(image, &d)?;
            (Some(d), decode_time, Some(score))
        } else {
            (None, Duration::ZERO, None)
        };
        Ok(Try {
            quality: q.unwrap_or(0.0),
            bytes,
            verified,
            decoded,
            decode_time,
            score,
        })
    };

    let knob = s.quality_knob(jpeg);
    let (best, tries, missed) = match (s.target, knob) {
        (Target::Size(kb), Some(k)) => {
            let goal = (kb.max(0.1) * 1000.0) as f64;
            search(k, true, goal, |q| {
                let t = run(Some(q), false)?;
                Ok((t.bytes.len() as f64, t))
            })?
        }
        (Target::Score(goal), Some(k)) => search(k, false, goal as f64, |q| {
            let t = run(Some(q), true)?;
            Ok((t.score.unwrap_or(0.0), t))
        })?,
        _ => (run(None, false)?, 1, false),
    };
    let time = start.elapsed();

    let (decoded, decode_time) = match best.decoded {
        Some(d) => (d, best.decode_time),
        None => {
            let started = Instant::now();
            let d = codec::decode(&best.bytes, s.format, icc, s.threads, cancel)?;
            (d, started.elapsed())
        }
    };
    let score = match best.score {
        Some(v) => Some(v),
        None if s.measure => ssimulacra2(image, &decoded).ok(),
        None => None,
    };
    let searched = !matches!(s.target, Target::Off) && knob.is_some();
    Ok(Encoded {
        preview: decoded.preview(limit),
        bytes: best.bytes,
        time,
        decode_time,
        width: image.width,
        height: image.height,
        format: s.format,
        verified: best.verified,
        score,
        found_quality: searched.then_some(best.quality),
        tries,
        missed,
    })
}

/// Finds the quality that meets a goal, with as few encodes as possible.
/// The measured value (size or score) grows with quality.
/// `at_most`: the value must stay at or below `goal` (size), keeping the highest quality.
/// Otherwise it must reach `goal` (score), keeping the lowest quality.
/// Each step interpolates between the closest qualities on both sides of the goal, so it
/// usually settles in 3 to 6 encodes instead of a plain bisection's 7.
fn search(
    (start, lo, hi): (f32, f32, f32),
    at_most: bool,
    goal: f64,
    mut measure: impl FnMut(f32) -> Result<(f64, Try), String>,
) -> Result<(Try, u32, bool), String> {
    // Closest qualities measured below and above the goal.
    let mut under: Option<(f32, f64, Try)> = None;
    let mut over: Option<(f32, f64, Try)> = None;
    let mut q = start.clamp(lo, hi).round();
    let mut tries = 0;
    for _ in 0..9 {
        let (value, t) = measure(q)?;
        tries += 1;
        if value <= goal {
            if under.as_ref().is_none_or(|u| q > u.0) {
                under = Some((q, value, t));
            }
        } else if over.as_ref().is_none_or(|o| q < o.0) {
            over = Some((q, value, t));
        }
        // Close enough: within 3% under a size budget, or within half a point over a score.
        let near = if at_most {
            under.as_ref().is_some_and(|u| u.1 >= goal * 0.97)
        } else {
            over.as_ref().is_some_and(|o| o.1 <= goal + 0.5)
        };
        let next = match (&under, &over) {
            (Some(u), Some(o)) => {
                if o.0 - u.0 <= 1.0 {
                    break;
                }
                // Sizes change exponentially with quality, scores roughly linearly.
                let f = |v: f64| if at_most { v.max(1.0).ln() } else { v };
                let t = (f(goal) - f(u.1)) / (f(o.1) - f(u.1)).max(1e-9);
                (u.0 + t.clamp(0.0, 1.0) as f32 * (o.0 - u.0))
                    .round()
                    .clamp(u.0 + 1.0, o.0 - 1.0)
            }
            (Some(u), None) => {
                if u.0 >= hi {
                    break;
                }
                (u.0 + ((hi - u.0) / 2.0).max(1.0)).min(hi).round()
            }
            (None, Some(o)) => {
                if o.0 <= lo {
                    break;
                }
                (o.0 - ((o.0 - lo) / 2.0).max(1.0)).max(lo).round()
            }
            (None, None) => unreachable!(),
        };
        if near {
            break;
        }
        q = next;
    }
    let pick = if at_most {
        under
            .map(|u| (u.2, false))
            .or_else(|| over.map(|o| (o.2, true)))
    } else {
        over.map(|o| (o.2, false))
            .or_else(|| under.map(|u| (u.2, true)))
    };
    let (best, missed) = pick.expect("at least one encode ran");
    Ok((best, tries, missed))
}
