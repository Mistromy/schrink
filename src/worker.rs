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
    /// Time to compute the score, and to prepare the result for display.
    pub score_time: Duration,
    pub preview_time: Duration,
    /// From the start of the job until the result was ready.
    pub total: Duration,
    /// Output size, which differs from the source when resized.
    pub width: u32,
    pub height: u32,
    pub format: Format,
    /// SSIMULACRA2 against the source (resized, if resizing).
    pub score: Option<f64>,
    /// The score is being computed and arrives later as `Event::Scored`.
    pub scoring: bool,
    /// Only this part of the image was encoded, as fractions (x0, y0, x1, y1).
    pub region: Option<[f32; 4]>,
    /// Encoded pixels as a share of the whole image: 1 unless only a region was encoded.
    pub fraction: f64,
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
    /// The score of an encode, computed after it was shown, and how long that took.
    Scored(u64, Option<f64>, Duration),
}

/// A score still to compute, after the result was sent.
struct Pending {
    src: Arc<Source>,
    /// What was encoded, when that is not the source itself (resized or a region).
    reference: Option<Image>,
    decoded: Image,
}

/// Part of the source image, in its pixels: x, y, width, height.
pub type Region = [u32; 4];

enum Job {
    Open(u64, PathBuf),
    Encode(u64, Arc<Source>, codec::Settings, Resize, Option<Region>),
    /// Scores an earlier result: its file, and the settings it was made with.
    Score(u64, Arc<Source>, Vec<u8>, codec::Settings, Resize),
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
                let (event, pending) = run(job, limit, &cancel);
                // A stopped job only produces a meaningless error.
                if cancel.load(Ordering::Relaxed) {
                    continue;
                }
                let id = match &event {
                    Event::Encoded(id, _) => *id,
                    _ => 0,
                };
                if tx.send(event).is_err() {
                    return;
                }
                ctx.request_repaint();
                // The score takes a while on large images: shown when ready, on its own
                // thread so the next encode can start meanwhile. Skipped once outdated.
                if let Some(p) = pending {
                    let (tx, ctx) = (tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        if cancel.load(Ordering::Relaxed) {
                            return;
                        }
                        let started = Instant::now();
                        let reference = p.reference.as_ref().unwrap_or(&p.src.image);
                        let work = AssertUnwindSafe(|| ssimulacra2(reference, &p.decoded).ok());
                        let score = catch_unwind(work).ok().flatten();
                        if !cancel.load(Ordering::Relaxed) {
                            let _ = tx.send(Event::Scored(id, score, started.elapsed()));
                            ctx.request_repaint();
                        }
                    });
                }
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

    /// `region`: encode only this part, for a quick look at large images.
    pub fn encode(
        &self,
        id: u64,
        src: Arc<Source>,
        s: codec::Settings,
        r: Resize,
        region: Option<Region>,
    ) {
        self.replace(Some(Job::Encode(id, src, s, r, region)));
    }

    /// Computes the score of result `id` from its file.
    pub fn score(&self, id: u64, src: Arc<Source>, bytes: Vec<u8>, s: codec::Settings, r: Resize) {
        self.replace(Some(Job::Score(id, src, bytes, s, r)));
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

fn run(job: Job, limit: u32, cancel: &Cancel) -> (Event, Option<Pending>) {
    match job {
        Job::Open(id, path) => {
            let work = AssertUnwindSafe(|| pixels::open(&path, limit, cancel));
            let r = catch_unwind(work).unwrap_or_else(|_| Err(crashed()));
            (Event::Opened(id, r.map(Arc::new)), None)
        }
        Job::Score(id, src, bytes, s, r) => {
            let started = Instant::now();
            let work = AssertUnwindSafe(|| -> Result<f64, String> {
                let resized = match r.target(src.image.width, src.image.height) {
                    Some((w, h)) => Some(pixels::resize(&src.image, w, h, r.filter)?),
                    None => None,
                };
                let reference = resized.as_ref().unwrap_or(&src.image);
                let icc = src.image.icc.as_deref();
                let decoded = codec::decode(&bytes, s.format, icc, s.threads, cancel)?;
                ssimulacra2(reference, &decoded)
            });
            let score = catch_unwind(work).ok().and_then(Result::ok);
            (Event::Scored(id, score, started.elapsed()), None)
        }
        Job::Encode(id, src, s, r, region) => {
            let work = AssertUnwindSafe(|| encode(&src, &s, &r, region, limit, cancel));
            match catch_unwind(work).unwrap_or_else(|_| Err(crashed())) {
                Ok((e, pending)) => (Event::Encoded(id, Ok(e)), pending),
                Err(e) => (Event::Encoded(id, Err(e)), None),
            }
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
    score_time: Duration,
}

fn encode(
    src: &Arc<Source>,
    s: &codec::Settings,
    r: &Resize,
    region: Option<Region>,
    limit: u32,
    cancel: &Cancel,
) -> Result<(Encoded, Option<Pending>), String> {
    let start = Instant::now();
    let resized = match r.target(src.image.width, src.image.height) {
        Some((w, h)) => Some(pixels::resize(&src.image, w, h, r.filter)?),
        None => None,
    };
    let whole = resized.as_ref().unwrap_or(&src.image);
    let (width, height) = (whole.width, whole.height);
    // The region, moved onto the resized image's pixels.
    let crop = region.map(|[x, y, w, h]| {
        let fx = width as f64 / src.image.width as f64;
        let fy = height as f64 / src.image.height as f64;
        let x0 = ((x as f64 * fx).floor() as u32).min(width - 1);
        let y0 = ((y as f64 * fy).floor() as u32).min(height - 1);
        let x1 = (((x + w) as f64 * fx).ceil() as u32).clamp(x0 + 1, width);
        let y1 = (((y + h) as f64 * fy).ceil() as u32).clamp(y0 + 1, height);
        [x0, y0, x1 - x0, y1 - y0]
    });
    let cropped = crop.map(|[x, y, w, h]| whole.crop(x, y, w, h));
    let image = cropped.as_ref().or(resized.as_ref()).unwrap_or(&src.image);
    let fraction = (image.width as f64 * image.height as f64) / (width as f64 * height as f64);
    let region = crop.map(|[x, y, w, h]| {
        let (fw, fh) = (width as f32, height as f32);
        [
            x as f32 / fw,
            y as f32 / fh,
            (x + w) as f32 / fw,
            (y + h) as f32 / fh,
        ]
    });
    // Recompression needs the original JPEG data, so not after resizing or cropping.
    let jpeg = src
        .jpeg
        .as_deref()
        .filter(|_| resized.is_none() && cropped.is_none());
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
            let started = Instant::now();
            let score = ssimulacra2(image, &d)?;
            (Some(d), decode_time, Some((score, started.elapsed())))
        } else {
            (None, Duration::ZERO, None)
        };
        Ok(Try {
            quality: q.unwrap_or(0.0),
            bytes,
            verified,
            decoded,
            decode_time,
            score: score.map(|s| s.0),
            score_time: score.map_or(Duration::ZERO, |s| s.1),
        })
    };

    let knob = s.quality_knob(jpeg);
    let (best, tries, missed) = match (s.target, knob) {
        (Target::Size(kb), Some(k)) => {
            // For a region, its share of the size.
            let goal = (kb.max(0.1) * 1000.0) as f64 * fraction;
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
    let started = Instant::now();
    let preview = decoded.preview(limit);
    let preview_time = started.elapsed();
    let searched = !matches!(s.target, Target::Off) && knob.is_some();
    let (score, score_time) = (best.score, best.score_time);
    let scoring = score.is_none() && s.measure;
    let pending = scoring.then(|| Pending {
        src: src.clone(),
        reference: cropped.or(resized),
        decoded,
    });
    let encoded = Encoded {
        preview,
        bytes: best.bytes,
        time,
        decode_time,
        score_time,
        preview_time,
        total: start.elapsed(),
        width,
        height,
        format: s.format,
        verified: best.verified,
        score,
        scoring,
        region,
        fraction,
        found_quality: searched.then_some(best.quality),
        tries,
        missed,
    };
    Ok((encoded, pending))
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

#[cfg(test)]
mod tests {
    //! Every encoder on a small generated image, through the same path as the app.
    use super::*;
    use crate::codec::{avif, jpeg, score::ssimulacra2};

    const LIMIT: u32 = 8192;

    /// A 96 x 64 photo-like image, written as `ext` and opened.
    fn source(ext: &str) -> Arc<Source> {
        let (w, h) = (96u32, 64u32);
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                // Smooth gradients with light grain, like a photo.
                let n = ((x * 7 + y * 13) % 5) as u8;
                rgb.extend([(x * 2) as u8 + n, (y * 3) as u8 + n, 160 - n]);
            }
        }
        let dir = std::env::temp_dir().join("schrink-tests");
        std::fs::create_dir_all(&dir).unwrap();
        // One file per test: tests run in parallel.
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("test").replace("::", "-");
        let path = dir.join(format!("{name}.{ext}"));
        image::save_buffer(&path, &rgb, w, h, image::ExtendedColorType::Rgb8).unwrap();
        Arc::new(pixels::open(&path, LIMIT, &Cancel::default()).unwrap())
    }

    fn run(src: &Arc<Source>, s: &codec::Settings, region: Option<Region>) -> Encoded {
        let (e, _) = encode(
            src,
            s,
            &Resize::default(),
            region,
            LIMIT,
            &Cancel::default(),
        )
        .unwrap_or_else(|e| panic!("{}: {e}", s.describe(false)));
        assert!(!e.bytes.is_empty());
        e
    }

    /// Decoded result against the source.
    fn score(src: &Source, e: &Encoded) -> f64 {
        let d = codec::decode(
            &e.bytes,
            e.format,
            src.image.icc.as_deref(),
            0,
            &Cancel::default(),
        )
        .unwrap();
        assert_eq!((d.width, d.height), (src.image.width, src.image.height));
        ssimulacra2(&src.image, &d).unwrap()
    }

    fn settings(format: Format) -> codec::Settings {
        codec::Settings {
            format,
            measure: false,
            ..Default::default()
        }
    }

    #[test]
    fn every_format_lossy() {
        let src = source("png");
        for format in Format::ALL {
            let e = run(&src, &settings(format), None);
            let v = score(&src, &e);
            assert!(v > 50.0, "{}: score {v}", format.name());
        }
    }

    #[test]
    fn lossless_is_exact() {
        let src = source("png");
        let mut s = settings(Format::Webp);
        s.webp.lossless = true;
        let mut a = settings(Format::Avif);
        a.avif.lossless = true;
        let mut j = settings(Format::Jxl);
        j.jxl.lossless = true;
        for s in [s, a, j, settings(Format::Png)] {
            let e = run(&src, &s, None);
            let v = score(&src, &e);
            assert!(v > 99.0, "{}: score {v}", s.describe(false));
        }
    }

    #[test]
    fn avif_encoders() {
        let src = source("png");
        for encoder in [avif::Encoder::Svt, avif::Encoder::Aom] {
            let mut s = settings(Format::Avif);
            s.avif.encoder = encoder;
            s.avif.grain = 10;
            run(&src, &s, None);
        }
    }

    #[test]
    fn jpeg_encoders() {
        let src = source("png");
        let mut encoders = vec![jpeg::Encoder::MozJpeg, jpeg::Encoder::Turbo];
        if jpeg::HAS_JPEGLI {
            encoders.push(jpeg::Encoder::Jpegli);
        }
        for encoder in encoders {
            let mut s = settings(Format::Jpeg);
            s.jpeg.encoder = encoder;
            let e = run(&src, &s, None);
            let v = score(&src, &e);
            assert!(v > 50.0, "{}: score {v}", s.describe(false));
        }
    }

    #[test]
    fn jpeg_recompression_rebuilds_the_original() {
        let src = source("jpg");
        assert!(src.jpeg.is_some());
        let e = run(&src, &settings(Format::Jxl), None);
        assert!(e.verified);
        assert!(e.bytes.len() < src.file_size);
    }

    #[test]
    fn size_target() {
        let src = source("png");
        let mut s = settings(Format::Webp);
        s.target = Target::Size(1.5);
        let e = run(&src, &s, None);
        assert!(e.found_quality.is_some());
        assert!(e.missed || e.bytes.len() <= 1500, "{} bytes", e.bytes.len());
    }

    #[test]
    fn region_preview() {
        let src = source("png");
        let e = run(&src, &settings(Format::Webp), Some([16, 16, 32, 32]));
        assert_eq!((e.width, e.height), (96, 64));
        let r = e.region.unwrap();
        assert!((r[0] - 16.0 / 96.0).abs() < 1e-6 && (r[3] - 48.0 / 64.0).abs() < 1e-6);
        assert!((e.fraction - 32.0 * 32.0 / (96.0 * 64.0)).abs() < 1e-9);
    }

    #[test]
    fn original_format() {
        assert!(Format::of_kind(".jpeg") == Format::Jpeg);
        assert!(Format::of_kind(".gif") == Format::Png);
    }
}
