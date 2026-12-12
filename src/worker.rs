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
    /// Encode total: the sum of `steps`, or of the steps before the search and every try.
    pub time: Duration,
    /// The steps before encoding (resize, cutting out the part on screen) and, without a
    /// target search, the encoder's own steps.
    pub steps: Vec<(String, Duration)>,
    /// Every encode, in order: more than one for a target search.
    pub attempts: Vec<Attempt>,
    /// Time to decode the result, as a viewer would.
    pub decode_time: Duration,
    /// A score target already decoded the result while checking it, so that decode is part
    /// of the encode total too, and the combined total counts it once.
    pub decode_reused: bool,
    /// Time to compute the score.
    pub score_time: Duration,
    /// Preparing the result for display: the 8-bit copy, and the zoomed-out copies.
    pub to_8bit_time: Duration,
    pub mips_time: Duration,
    /// Encode total plus decode total.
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
    /// Quality chosen by a target search.
    pub found_quality: Option<f32>,
    /// The target could not be reached within the quality range.
    pub missed: bool,
    /// Set for JPEG recompression, once the JPEG was rebuilt and compared.
    #[cfg_attr(not(test), allow(dead_code))]
    pub verified: bool,
}

/// One encode of a job.
#[derive(Clone)]
pub struct Attempt {
    /// The quality tried, for a target search.
    pub quality: Option<f32>,
    pub size: usize,
    /// For a score target.
    pub score: Option<f64>,
    /// Encoding this try.
    pub time: Duration,
    /// For a score target: decoding and scoring this try to check it.
    pub check: Duration,
    /// The encoder's steps for this try.
    pub steps: Vec<(String, Duration)>,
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
    let mut steps = Vec::new();
    let started = Instant::now();
    let resized = match r.target(src.image.width, src.image.height) {
        Some((w, h)) => Some(pixels::resize(&src.image, w, h, r.filter)?),
        None => None,
    };
    if resized.is_some() {
        steps.push(("Resize".to_owned(), started.elapsed()));
    }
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
    let started = Instant::now();
    let cropped = crop.map(|[x, y, w, h]| whole.crop(x, y, w, h));
    if cropped.is_some() {
        steps.push(("Cut out part on screen".to_owned(), started.elapsed()));
    }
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
    // The pixels are already turned upright (EXIF orientation), so the copy must say so.
    let meta = src.meta.prepared(s.metadata, true);

    let attempts = std::cell::RefCell::new(Vec::new());
    let run = |q: Option<f32>, with_score: bool| -> Result<Try, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let settings = q.map_or_else(|| s.clone(), |q| s.with_quality(q));
        codec::timing::clear();
        let started = Instant::now();
        let (bytes, verified) = codec::encode(image, jpeg, &meta, &settings, cancel)?;
        let encode_time = started.elapsed();
        let encoder_steps = codec::timing::take();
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
        attempts.borrow_mut().push(Attempt {
            quality: q,
            size: bytes.len(),
            score: score.map(|s| s.0),
            time: encode_time,
            check: decode_time + score.map_or(Duration::ZERO, |s| s.1),
            steps: encoder_steps,
        });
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
    let (best, _tries, missed) = match (s.target, knob) {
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
    let searched = !matches!(s.target, Target::Off) && knob.is_some();
    // Whole milliseconds, as the tooltip shows them, so its lines add up exactly.
    let mut attempts = attempts.into_inner();
    for a in &mut attempts {
        a.time = whole_ms(a.time);
        a.check = whole_ms(a.check);
        for step in &mut a.steps {
            step.1 = whole_ms(step.1);
        }
    }
    for step in &mut steps {
        step.1 = whole_ms(step.1);
    }
    if !searched && let Some(a) = attempts.first() {
        steps.extend(a.steps.iter().cloned());
    }
    // The lines of the tooltip add up to exactly this.
    let tries: Duration = if searched {
        attempts.iter().map(|a| a.time + a.check).sum()
    } else {
        Duration::ZERO
    };
    let time = steps.iter().map(|s| s.1).sum::<Duration>() + tries;

    let decode_reused = best.decoded.is_some();
    let (decoded, decode_time) = match best.decoded {
        Some(d) => (d, best.decode_time),
        None => {
            let started = Instant::now();
            let d = codec::decode(&best.bytes, s.format, icc, s.threads, cancel)?;
            (d, started.elapsed())
        }
    };
    let (preview, to_8bit_time, mips_time) = decoded.preview_timed(limit);
    let decode_time = whole_ms(decode_time);
    let (to_8bit_time, mips_time) = (whole_ms(to_8bit_time), whole_ms(mips_time));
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
        steps,
        attempts,
        decode_time,
        decode_reused,
        score_time,
        to_8bit_time,
        mips_time,
        total: time
            + to_8bit_time
            + mips_time
            + if decode_reused {
                Duration::ZERO
            } else {
                decode_time
            },
        width,
        height,
        format: s.format,
        verified: best.verified,
        score,
        scoring,
        region,
        fraction,
        found_quality: searched.then_some(best.quality),
        missed,
    };
    Ok((encoded, pending))
}

/// Rounded to the nearest millisecond.
fn whole_ms(d: Duration) -> Duration {
    Duration::from_millis((d.as_secs_f64() * 1000.0).round() as u64)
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
        assert!(Format::of_kind(".gif") == Format::Gif);
        assert!(Format::of_kind(".bmp") == Format::Png);
    }
}

#[cfg(test)]
mod feature_tests {
    //! Metadata, lossless JPEG repacking, GIF, the Discord WebP and the expert settings.
    use super::*;
    use crate::codec::{
        meta::{self, Keep},
        quant,
    };

    const LIMIT: u32 = 8192;

    /// A photo-like JPEG with EXIF (orientation 6, GPS latitude 50/1 4/1 1234/100), opened.
    fn jpeg_with_exif(name: &str) -> Arc<Source> {
        let (w, h) = (64u32, 48u32);
        let rgb: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                let (x, y) = (i % w, i / w);
                [(x * 3) as u8, (y * 4) as u8, 120 + ((x + y) % 7) as u8]
            })
            .collect();
        let mut plain = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut plain, 92)
            .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        let exif = meta::Metadata::new(Some(meta::sample_exif()), None);
        let with_exif = meta::into_jpeg(&plain, &exif);
        let dir = std::env::temp_dir().join("schrink-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.jpg"));
        std::fs::write(&path, with_exif).unwrap();
        Arc::new(pixels::open(&path, LIMIT, &Cancel::default()).unwrap())
    }

    fn run(src: &Arc<Source>, s: &codec::Settings) -> Encoded {
        encode(src, s, &Resize::default(), None, LIMIT, &Cancel::default())
            .map(|(e, _)| e)
            .unwrap_or_else(|e| panic!("{}: {e}", s.describe(true)))
    }

    fn settings(format: Format, keep: Keep) -> codec::Settings {
        codec::Settings {
            format,
            metadata: keep,
            measure: false,
            ..Default::default()
        }
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// The latitude values 1234/100, as stored in the sample EXIF.
    fn latitude() -> Vec<u8> {
        [1234u32.to_le_bytes(), 100u32.to_le_bytes()].concat()
    }

    #[test]
    fn metadata_in_every_format() {
        let src = jpeg_with_exif("meta");
        assert!(src.meta.exif.is_some(), "EXIF read from the source");
        let mut formats = vec![Format::Webp, Format::Avif, Format::Png, Format::Jpeg];
        // JPEG XL from a JPEG would recompress it; turn that off to test pixel encoding.
        formats.push(Format::Jxl);
        for f in formats {
            let mut all = settings(f, Keep::All);
            all.jxl.recompress_jpeg = false;
            let mut no_gps = settings(f, Keep::AllButLocation);
            no_gps.jxl.recompress_jpeg = false;
            let mut none = settings(f, Keep::ColourOnly);
            none.jxl.recompress_jpeg = false;
            let a = run(&src, &all).bytes;
            let b = run(&src, &no_gps).bytes;
            let c = run(&src, &none).bytes;
            assert!(
                contains(&a, &latitude()),
                "{}: location kept with All",
                f.name()
            );
            assert!(contains(&b, b"II*\0"), "{}: EXIF kept", f.name());
            assert!(!contains(&b, &latitude()), "{}: location removed", f.name());
            assert!(!contains(&c, b"II*\0"), "{}: EXIF dropped", f.name());
        }
    }

    #[test]
    fn jpeg_xl_recompression_follows_metadata() {
        let src = jpeg_with_exif("jxl-meta");
        let e = run(&src, &settings(Format::Jxl, Keep::AllButLocation));
        assert!(e.verified);
        let rebuilt = codec::jxl::reconstruct_jpeg(&e.bytes, 0, &Cancel::default()).unwrap();
        assert!(contains(&rebuilt, b"Exif\0\0") && !contains(&rebuilt, &latitude()));
    }

    #[test]
    fn lossless_jpeg_repack() {
        let src = jpeg_with_exif("repack");
        let original = src.jpeg.clone().unwrap();
        for progressive in [false, true] {
            let mut s = settings(Format::Jpeg, Keep::AllButLocation);
            s.jpeg.lossless = true;
            s.jpeg.progressive = progressive;
            let e = run(&src, &s);
            let before = pixels::decode_simple(&original).unwrap();
            let after = pixels::decode_simple(&e.bytes).unwrap();
            assert!(
                before.data == after.data,
                "pixels unchanged (progressive {progressive})"
            );
            assert!(contains(&e.bytes, b"Exif\0\0") && !contains(&e.bytes, &latitude()));
            // The rotation tag stays: the pixels were not turned.
            assert!(contains(&e.bytes, &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0]));
        }
    }

    #[test]
    fn gif_with_pinned_colour() {
        let src = jpeg_with_exif("gif");
        let mut s = settings(Format::Gif, Keep::All);
        s.gif.palette.colors = 8;
        s.gif.palette.fixed = vec![quant::parse_hex("#123456").unwrap()];
        let e = run(&src, &s);
        assert!(e.bytes.starts_with(b"GIF89a") || e.bytes.starts_with(b"GIF87a"));
        assert!(
            contains(&e.bytes, &[0x12, 0x34, 0x56]),
            "pinned colour in the palette"
        );
        let d = pixels::decode_simple(&e.bytes).unwrap();
        assert_eq!((d.width, d.height), (src.image.width, src.image.height));
    }

    #[test]
    fn discord_webp_is_two_frames() {
        let src = jpeg_with_exif("discord");
        let mut s = settings(Format::Webp, Keep::AllButLocation);
        s.webp.discord = true;
        let e = run(&src, &s);
        assert!(contains(&e.bytes, b"ANIM"));
        assert_eq!(e.bytes.windows(4).filter(|w| w == b"ANMF").count(), 2);
        assert!(contains(&e.bytes, b"EXIF") && !contains(&e.bytes, &latitude()));
        let d = pixels::decode_simple(&e.bytes).unwrap();
        assert_eq!((d.width, d.height), (src.image.width, src.image.height));
    }

    #[test]
    fn metadata_read_from_avif_and_jxl_sources() {
        let src = jpeg_with_exif("meta-sources");
        for f in [Format::Avif, Format::Jxl] {
            let mut s = settings(f, Keep::All);
            s.jxl.recompress_jpeg = false;
            let e = run(&src, &s);
            let path = std::env::temp_dir()
                .join("schrink-tests")
                .join(format!("source.{}", f.ext()));
            std::fs::write(&path, &e.bytes).unwrap();
            let opened = pixels::open(&path, LIMIT, &Cancel::default()).unwrap();
            let exif = opened.meta.exif.as_deref().expect("EXIF read back");
            assert!(exif.starts_with(b"II*\0"), "{}: TIFF header", f.name());
            assert!(contains(exif, &latitude()), "{}: location read", f.name());
        }
    }

    #[test]
    fn discord_webp_inverted() {
        let src = jpeg_with_exif("discord-invert");
        let mut s = settings(Format::Webp, Keep::All);
        s.webp.discord = true;
        s.webp.discord_invert = true;
        let e = run(&src, &s);
        let b = &e.bytes;
        let anim = b.windows(4).position(|w| w == b"ANIM").unwrap();
        assert_eq!(b[anim + 8 + 4], 1, "played once");
        let first = b.windows(4).position(|w| w == b"ANMF").unwrap();
        // Frame width - 1, after the 8-byte chunk header and x, y.
        assert_eq!(&b[first + 14..first + 17], &[0, 0, 0], "tiny frame first");
        let d = pixels::decode_simple(b).unwrap();
        assert_eq!((d.width, d.height), (src.image.width, src.image.height));
    }

    #[test]
    fn timing_steps_add_up() {
        let src = jpeg_with_exif("timing");
        let names = |e: &Encoded| e.steps.iter().map(|s| s.0.clone()).collect::<Vec<_>>();
        let sum = |e: &Encoded| e.steps.iter().map(|s| s.1).sum::<Duration>();
        let webp = run(&src, &settings(Format::Webp, Keep::All));
        assert_eq!(
            names(&webp),
            ["Convert pixels", "Encode (libwebp)", "Add metadata"]
        );
        assert_eq!(webp.time, sum(&webp));
        let decode = webp.decode_time + webp.to_8bit_time + webp.mips_time;
        assert_eq!(webp.total, webp.time + decode);
        let mut gif = settings(Format::Gif, Keep::All);
        gif.gif.palette.colors = 16;
        let gif = run(&src, &gif);
        let n = names(&gif);
        assert_eq!(n[0], "Convert pixels");
        assert!(n[1].starts_with("Choose palette ("), "{n:?}");
        assert_eq!(n[2], "Write GIF");
        let mut jxl = settings(Format::Jxl, Keep::All);
        jxl.jxl.recompress_jpeg = true;
        let jxl = run(&src, &jxl);
        assert_eq!(
            names(&jxl),
            ["Recompress JPEG (libjxl)", "Check JPEG rebuild"]
        );
        let mut sized = settings(Format::Webp, Keep::All);
        sized.target = Target::Size(1.5);
        let sized = run(&src, &sized);
        assert!(sized.steps.is_empty(), "tries are listed instead");
        let tries: Duration = sized.attempts.iter().map(|a| a.time + a.check).sum();
        assert_eq!(sized.time, tries);
    }

    #[test]
    fn target_search_lists_every_try() {
        let src = jpeg_with_exif("tries");
        let mut s = settings(Format::Webp, Keep::All);
        s.target = Target::Size(1.5);
        let e = run(&src, &s);
        assert!(e.attempts.len() > 1, "several tries");
        assert!(e.attempts.iter().all(|a| a.quality.is_some()));
        assert!(e.attempts.iter().any(|a| a.size == e.bytes.len()));
        let plain = run(&src, &settings(Format::Webp, Keep::All));
        assert_eq!(plain.attempts.len(), 1);
    }

    #[test]
    fn expert_settings_encode() {
        let src = jpeg_with_exif("expert");
        let mut jxl = settings(Format::Jxl, Keep::All);
        jxl.jxl.recompress_jpeg = false;
        jxl.jxl.lossless = true;
        jxl.jxl.predictor = 5;
        jxl.jxl.tree_learning = 75;
        jxl.jxl.palette_colors = 0;
        jxl.jxl.center_first = 1;
        jxl.jxl.group_size = 2;
        run(&src, &jxl);
        let mut lossy = settings(Format::Jxl, Keep::All);
        lossy.jxl.recompress_jpeg = false;
        lossy.jxl.resampling = 2;
        lossy.jxl.color_transform = 0;
        lossy.jxl.buffering = 1;
        run(&src, &lossy);
        let mut moz = settings(Format::Jpeg, Keep::All);
        moz.jpeg.optimize_scans = 1;
        moz.jpeg.dc_scan_mode = 2;
        moz.jpeg.lambda1 = Some(14.0);
        moz.jpeg.lambda2 = Some(16.0);
        moz.jpeg.restart_rows = 4;
        moz.jpeg.progressive = true;
        run(&src, &moz);
        let mut png = settings(Format::Png, Keep::All);
        png.png.filters = codec::png::Filters::Brute;
        png.png.optimize_alpha = true;
        png.png.reduce_palette = true;
        png.png.palette.colors = 16;
        png.png.palette.posterize = 2;
        run(&src, &png);
        let mut webp = settings(Format::Webp, Keep::All);
        webp.webp.partition_limit = 50;
        run(&src, &webp);
        let mut avif = settings(Format::Avif, Keep::All);
        avif.avif.limited_range = true;
        run(&src, &avif);
    }
}
