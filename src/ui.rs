//! Window contents: the settings for each side, size readouts, undo.
//! Lines never appear or vanish on their own: only your own clicks change the layout.
use crate::gpu_test::{self, Measured};
use crate::{
    codec::{self, Target, avif, jxl, meta},
    config::{self, Startup, Stored},
    controls::{self, Last, format_ui, gated, resize_ui},
    help,
    pixels::{Resize, Source},
    viewer::{Shown, Viewer},
    worker::{Encoded, Event, Region, Worker},
};
use eframe::egui::{
    self, Align, Button, Color32, Key, KeyboardShortcut, Label, Layout, Modifiers, RichText,
    Slider, Spinner, vec2,
};
use std::{
    cmp::Ordering,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

const PANEL_WIDTH: f32 = 310.0;
const DEBOUNCE: Duration = Duration::from_millis(150);
const HISTORY: usize = 200;
const GREEN: Color32 = Color32::from_rgb(90, 200, 110);
const RED: Color32 = Color32::from_rgb(235, 95, 85);
const ORANGE: Color32 = Color32::from_rgb(230, 160, 60);
/// Above this, only the part on screen is encoded until you save or ask for all of it.
const LARGE_MP: f64 = 16.0;
/// At most this much of a large image is encoded for a preview.
const PREVIEW_MP: f64 = 3.0;

fn megapixels(src: &Source) -> f64 {
    src.image.width as f64 * src.image.height as f64 / 1e6
}

fn is_large(src: &Source) -> bool {
    megapixels(src) > LARGE_MP
}

/// For a preview of a large image: the part on screen, shrunk around its centre to
/// PREVIEW_MP at most, as fractions (x0, y0, x1, y1). Then the region to encode: a bit
/// larger, so small moves need no new encode, on a 16-pixel grid like the codecs' blocks,
/// in pixels and as fractions.
fn preview_region(visible: [f32; 4], src: &Source) -> ([f32; 4], Region, [f32; 4]) {
    let (w, h) = (src.image.width as f64, src.image.height as f64);
    let v = visible.map(|f| (f as f64).clamp(0.0, 1.0));
    let (vw, vh) = ((v[2] - v[0]).max(1e-6), (v[3] - v[1]).max(1e-6));
    let mp = vw * w * vh * h / 1e6;
    let k = if mp > PREVIEW_MP {
        (PREVIEW_MP / mp).sqrt()
    } else {
        1.0
    };
    let (cx, cy) = ((v[0] + v[2]) / 2.0, (v[1] + v[3]) / 2.0);
    let (hw, hh) = (vw * k / 2.0, vh * k / 2.0);
    let want = [cx - hw, cy - hh, cx + hw, cy + hh].map(|f| f.clamp(0.0, 1.0));
    let (mx, my) = (hw * 0.2, hh * 0.2);
    let down = |f: f64, size: f64| ((f.clamp(0.0, 1.0) * size / 16.0).floor() * 16.0) as u32;
    let up = |f: f64, size: f64| ((f.clamp(0.0, 1.0) * size / 16.0).ceil() * 16.0).min(size) as u32;
    let x0 = down(want[0] - mx, w).min(w as u32 - 1);
    let y0 = down(want[1] - my, h).min(h as u32 - 1);
    let x1 = up(want[2] + mx, w).max(x0 + 1);
    let y1 = up(want[3] + my, h).max(y0 + 1);
    let covers = [x0 as f64 / w, y0 as f64 / h, x1 as f64 / w, y1 as f64 / h];
    (
        want.map(|f| f as f32),
        [x0, y0, x1 - x0, y1 - y0],
        covers.map(|f| f as f32),
    )
}

fn contains(outer: [f32; 4], inner: [f32; 4]) -> bool {
    let e = 1e-4;
    inner[0] >= outer[0] - e
        && inner[1] >= outer[1] - e
        && inner[2] <= outer[2] + e
        && inner[3] <= outer[3] + e
}

/// Things the top section asks for, done after drawing it.
#[derive(Clone, Copy)]
enum Action {
    Cancel,
    /// Compute the score of the shown result.
    Score,
    /// Encode the whole image instead of the part on screen.
    Whole,
    Save(Destination),
}

/// The ⚙ Settings window, kept between runs.
#[derive(Clone, Copy)]
struct Prefs {
    /// Settings that do not apply are greyed out instead of hidden.
    show_unavailable: bool,
    help: help::Config,
    /// Compute the SSIMULACRA2 score after each encode.
    measure: bool,
    /// What metadata both sides copy from the original.
    metadata: meta::Keep,
    /// Ctrl+C copies the right side's file.
    copy_shortcut: bool,
    /// Which clipboard format a pasted image is read in, when it is there.
    paste_as: crate::clipboard::PasteAs,
}

impl Prefs {
    fn load(stored: &Stored) -> Self {
        let d = help::Config::default();
        Self {
            show_unavailable: stored.get("show_unavailable").unwrap_or(true),
            help: help::Config {
                enabled: stored.get("help").unwrap_or(d.enabled),
                delay: stored.get("help_delay").unwrap_or(d.delay),
                panel_width: PANEL_WIDTH,
            },
            measure: stored.get("score").unwrap_or(true),
            metadata: stored
                .get_str("metadata")
                .and_then(meta::Keep::from_key)
                .unwrap_or_default(),
            copy_shortcut: stored.get("copy_shortcut").unwrap_or(true),
            paste_as: stored
                .get_str("paste_as")
                .and_then(crate::clipboard::PasteAs::from_key)
                .unwrap_or_default(),
        }
    }

    fn save(&self, stored: &mut Stored) {
        stored.set("show_unavailable", self.show_unavailable);
        stored.set("help", self.help.enabled);
        stored.set("help_delay", self.help.delay);
        stored.set("score", self.measure);
        stored.set("metadata", self.metadata.key());
        stored.set("copy_shortcut", self.copy_shortcut);
        stored.set("paste_as", self.paste_as.key());
    }
}

type Config = (codec::Settings, Resize);

/// What the encoder works with: two configs with the same key give the same file.
fn key((settings, resize): &Config, src: Option<&Source>) -> Config {
    let resized = src.and_then(|s| resize.target(s.image.width, s.image.height));
    let jpeg_444 = src
        .filter(|s| s.jpeg.is_some() && resized.is_none())
        .map(|s| s.jpeg_444);
    let resize = if resized.is_some() {
        resize.clone()
    } else {
        Resize::default()
    };
    (settings.effective(jpeg_444), resize)
}

/// The settings apart from target and quality: a size floor found for these still holds.
fn floor_key(c: &Config, src: Option<&Source>) -> Config {
    let mut s = c.0.with_quality(0.0);
    s.target = Target::Off;
    key(&(s, c.1.clone()), src)
}

/// One encoded side of the comparison.
struct Side {
    worker: Worker,
    settings: codec::Settings,
    resize: Resize,
    result: Option<Encoded>,
    error: Option<String>,
    /// Results carrying another id are ignored. 0 means none expected.
    job: u64,
    busy: bool,
    /// The shown result no longer matches the settings.
    cancelled: bool,
    started: Instant,
    changed_at: Option<Instant>,
    /// Where the current result was last saved, and the file name.
    saved: Option<(Destination, String)>,
    /// The settings as last looked at, to notice changes.
    seen: Config,
    /// The settings of the running or shown encode.
    sent: Option<Config>,
    /// After a target search: the same encode as a fixed quality.
    found: Option<Config>,
    /// Job id of the shown result, to match its score when that arrives.
    result_id: u64,
    /// For a large image: encode all of it, not only the part on screen.
    full: bool,
    /// The part of the image the running or shown encode covers, as fractions; None for all.
    region: Option<[f32; 4]>,
    /// Save once the whole image is encoded.
    save_after: Option<Destination>,
    /// The smallest size the settings reach (kB), found by a size target that was too low.
    floor: Option<(Config, f32)>,
}

impl Side {
    fn new(ctx: &egui::Context, limit: u32) -> Self {
        Self {
            worker: Worker::new(ctx.clone(), limit),
            settings: codec::Settings::default(),
            resize: Resize::default(),
            result: None,
            error: None,
            job: 0,
            busy: false,
            cancelled: false,
            started: Instant::now(),
            changed_at: None,
            saved: None,
            seen: (codec::Settings::default(), Resize::default()),
            sent: None,
            found: None,
            result_id: 0,
            full: false,
            region: None,
            save_after: None,
            floor: None,
        }
    }

    fn config(&self) -> Config {
        (self.settings.clone(), self.resize.clone())
    }

    /// `region`: only this part, in pixels and as fractions.
    fn encode(&mut self, id: u64, src: &Arc<Source>, region: Option<(Region, [f32; 4])>) {
        self.job = id;
        self.busy = true;
        self.cancelled = false;
        self.changed_at = None;
        self.started = Instant::now();
        self.error = None;
        self.saved = None;
        self.sent = Some(self.config());
        self.found = None;
        self.region = region.map(|r| r.1);
        let (s, r) = self.config();
        self.worker
            .encode(id, src.clone(), s, r, region.map(|r| r.0));
    }

    /// Stops the running encode but keeps showing the last result.
    fn cancel(&mut self) {
        self.worker.cancel();
        self.job = 0;
        self.busy = false;
        self.changed_at = None;
        self.cancelled = self.result.is_some();
        self.sent = None;
        self.found = None;
    }

    /// Stops and forgets everything, for example when a new image is opened.
    fn reset(&mut self) {
        self.cancel();
        self.result = None;
        self.error = None;
        self.cancelled = false;
    }

    /// Notices changed settings. Changes that make no difference to the file
    /// (Auto that already meant On, or the quality a target search found) need no encode.
    fn sync(&mut self, src: Option<&Source>) {
        let now = self.config();
        if now == self.seen {
            return;
        }
        let new = key(&now, src);
        self.seen = now;
        let same = |c: &Option<Config>| c.as_ref().is_some_and(|c| key(c, src) == new);
        if same(&self.sent) || same(&self.found) {
            self.changed_at = None;
        } else {
            self.changed_at = Some(Instant::now());
            // New settings are previewed again first on a large image.
            self.full = false;
            self.save_after = None;
        }
    }

    /// True when this event belonged to this side and was taken.
    fn take(&mut self, id: u64, r: Result<Encoded, String>, src: Option<&Source>) -> bool {
        if id != self.job {
            return false;
        }
        self.job = 0;
        self.busy = false;
        match r {
            Ok(mut e) => {
                if let Some(q) = e.found_quality.filter(|_| !e.missed) {
                    self.found = self.sent.as_ref().map(|(s, r)| {
                        let mut s = s.with_quality(q);
                        s.target = Target::Off;
                        (s, r.clone())
                    });
                }
                // A size target below what these settings can reach: this result is the
                // smallest they make, so the target and the slider's bottom move to it.
                if e.missed
                    && let Some(sent) = &mut self.sent
                    && let Target::Size(_) = sent.0.target
                    && sent.0 == self.settings
                {
                    let kb = (e.bytes.len() as f64 / e.fraction / 100.0).ceil() as f32 / 10.0;
                    sent.0.target = Target::Size(kb);
                    self.settings.target = Target::Size(kb);
                    self.floor = Some((floor_key(sent, src), kb));
                    e.missed = false;
                }
                self.result = Some(e);
                self.result_id = id;
            }
            Err(e) => {
                self.result = None;
                self.error = Some(e);
                self.save_after = None;
            }
        }
        true
    }

    /// The score of the shown result, which arrives after it.
    fn scored(&mut self, id: u64, score: Option<f64>, time: Duration) {
        if let Some(r) = self.result.as_mut().filter(|_| id == self.result_id) {
            r.score = score;
            r.score_time = time;
            r.scoring = false;
        }
    }

    /// The result's preview with its true pixel size, for the viewer.
    fn shown(&self) -> Option<Shown<'_>> {
        self.result
            .as_ref()
            .map(|r| (&r.preview, r.width, r.height, r.region))
    }

    /// The result matches the settings and can be saved.
    fn current(&self) -> bool {
        self.result.is_some() && !self.busy && !self.cancelled && self.changed_at.is_none()
    }

    /// What the last encode found, for the mode line.
    fn last(&self, src: Option<&Source>) -> Last {
        let r = self.result.as_ref();
        let floor = self.floor.as_ref();
        let floor = floor.filter(|(k, _)| *k == floor_key(&self.config(), src));
        Last {
            quality: r.and_then(|r| r.found_quality),
            kb: r.map(|r| (r.bytes.len() as f64 / r.fraction / 1000.0) as f32),
            score: r.and_then(|r| r.score).map(|s| s as f32),
            original_kb: src.map(|s| s.file_size as f32 / 1000.0),
            floor_kb: floor.map(|f| f.1),
            missed: r.is_some_and(|r| r.missed),
        }
    }

    /// What this side shows, for the label on the image.
    fn describe(&self, src: Option<&Source>) -> String {
        let jpeg_input = src.is_some_and(|s| s.jpeg.is_some() && !self.resizes(s));
        let mut text = self.settings.describe(jpeg_input);
        if let Some(src) = src
            && let Some((w, h)) = self.resize.target(src.image.width, src.image.height)
        {
            text += &format!(" · {w}×{h}");
        }
        text
    }

    fn resizes(&self, src: &Source) -> bool {
        let i = &src.image;
        self.resize.target(i.width, i.height).is_some()
    }
}

/// Both sides' settings, for undo.
#[derive(Clone, PartialEq)]
struct Snapshot {
    left: Config,
    right: Config,
}

struct History {
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The state the last undo step ends at.
    committed: Snapshot,
}

pub struct App {
    viewer: Viewer,
    right: Side,
    left: Side,
    /// The left settings panel is shown.
    left_open: bool,
    /// The left side shows an encode instead of the original.
    left_encoded: bool,
    source: Option<Arc<Source>>,
    /// Since when the image is opening, and the word shown: "Opening", or "Pasting" from
    /// Ctrl+V on, so the timer runs on instead of starting again.
    opening: Option<(Instant, &'static str)>,
    open_job: u64,
    open_error: Option<String>,
    last_id: u64,
    prefs: Prefs,
    prefs_open: bool,
    history: History,
    /// Kept between runs.
    stored: Stored,
    startup: Startup,
    created: Instant,
    first_frame: bool,
    /// Graphics card and API in use.
    gpu: String,
    /// The graphics API this start uses, as saved ("gl", "dx12" or "vulkan").
    graphics: String,
    /// The graphics API test, while it runs.
    gpu_test: Option<mpsc::Receiver<Vec<Measured>>>,
    /// Ctrl+V reading the clipboard in the background: since when, and the file it gives.
    pasting: Option<(Instant, mpsc::Receiver<Result<PathBuf, String>>)>,
    /// Time to build a frame on the CPU, smoothed, in ms.
    frame_ms: f32,
    /// Frames drawn so far.
    frames: u32,
    /// The window, while its open animation is turned off (see splash::animations).
    hwnd: Option<isize>,
    /// Save a screenshot here for the splash, then quit (SCHRINK_CAPTURE_SPLASH).
    capture: Option<PathBuf>,
    /// Adding Schrink to Windows 11's right-click menu.
    setup: crate::setup::Setup,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        stored: Stored,
        startup: Startup,
        capture: Option<PathBuf>,
    ) -> Result<Self, String> {
        // Always dark, whatever Windows uses: the splash is a picture of the dark window.
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        let rs = cc
            .wgpu_render_state
            .clone()
            .ok_or_else(|| "no GPU renderer available".to_owned())?;
        let limit = Viewer::texture_limit(&rs);
        let info = rs.adapter.get_info();
        let gpu = format!("{} ({})", info.name, info.backend.to_str());
        let left = Side::new(&cc.egui_ctx, limit);
        let right = Side::new(&cc.egui_ctx, limit);
        let committed = Snapshot {
            left: left.config(),
            right: right.config(),
        };
        let graphics = stored.get_str("graphics").unwrap_or("gl").to_owned();
        // The window is still hidden here; it appears after its first frame.
        let hwnd = crate::splash::hwnd_of(cc);
        if let Some(h) = hwnd {
            crate::splash::animations(h, false);
        }
        let file = std::env::args_os().nth(1);
        let setup = crate::setup::Setup::new(&stored, file.is_some(), capture.is_some());
        let mut app = Self {
            setup,
            graphics,
            viewer: Viewer::new(rs),
            right,
            left,
            left_open: false,
            left_encoded: true,
            source: None,
            opening: None,
            open_job: 0,
            open_error: None,
            last_id: 0,
            prefs: Prefs::load(&stored),
            prefs_open: false,
            history: History {
                undo: Vec::new(),
                redo: Vec::new(),
                committed,
            },
            stored,
            startup,
            created: Instant::now(),
            first_frame: true,
            gpu,
            gpu_test: None,
            pasting: None,
            frame_ms: 0.0,
            frames: 0,
            hwnd,
            capture,
        };
        // A file dropped onto the exe arrives as an argument.
        if let Some(path) = file {
            app.open(path.into());
        }
        Ok(app)
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    fn left_active(&self) -> bool {
        self.left_open && self.left_encoded
    }

    fn open(&mut self, path: PathBuf) {
        self.pasting = None;
        self.open_job = self.next_id();
        self.opening = Some((Instant::now(), "Opening"));
        self.open_error = None;
        self.left.reset();
        // Opening runs on the right side's worker, which stops its encode.
        self.right.reset();
        self.right.worker.open(self.open_job, path);
    }

    fn pick_and_open(&mut self) {
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.open(path);
        }
    }

    /// The region to encode for a side, when it previews a large image.
    fn region_for(&self, left: bool) -> Option<([f32; 4], Region, [f32; 4])> {
        let src = self.source.as_deref()?;
        let side = if left { &self.left } else { &self.right };
        let jpeg = src.jpeg.as_deref().filter(|_| !side.resizes(src));
        // JPEG recompression needs the whole file; it is quick anyway.
        if !is_large(src) || side.full || side.settings.recompresses(jpeg) {
            return None;
        }
        let visible = self.viewer.visible().unwrap_or([0.0, 0.0, 1.0, 1.0]);
        Some(preview_region(visible, src))
    }

    fn encode_side(&mut self, left: bool) {
        let id = self.next_id();
        let Some(src) = self.source.clone() else {
            return;
        };
        let region = self.region_for(left);
        // On a whole large image the score takes long, so it waits to be asked for.
        let measure = self.prefs.measure && (region.is_some() || !is_large(&src));
        let side = if left {
            &mut self.left
        } else {
            &mut self.right
        };
        side.settings.measure = measure;
        side.encode(id, &src, region.map(|r| (r.1, r.2)));
    }

    fn encode_right(&mut self) {
        self.encode_side(false);
    }

    fn encode_left(&mut self) {
        self.encode_side(true);
    }

    /// Encodes again when a preview no longer covers what is on screen.
    fn follow_view(&mut self) {
        for left in [false, true] {
            if left && !self.left_active() {
                continue;
            }
            let Some((want, _, _)) = self.region_for(left) else {
                continue;
            };
            let side = if left {
                &mut self.left
            } else {
                &mut self.right
            };
            let stale = side.region.is_none_or(|r| !contains(r, want));
            if stale && side.changed_at.is_none() && (side.result.is_some() || side.busy) {
                side.changed_at = Some(Instant::now());
            }
        }
    }

    /// Saving a preview encodes the whole image first; this saves it once that arrives.
    fn after_encode(&mut self, left: bool) {
        let src = self.source.clone();
        let side = if left {
            &mut self.left
        } else {
            &mut self.right
        };
        if side.result.as_ref().is_some_and(|r| r.region.is_none())
            && let Some(dest) = side.save_after.take()
        {
            save(src.as_deref(), side, dest);
        }
    }

    fn act(&mut self, left: bool, action: Action) {
        let src = self.source.clone();
        let side = if left {
            &mut self.left
        } else {
            &mut self.right
        };
        match action {
            Action::Cancel => side.cancel(),
            Action::Whole => {
                side.full = true;
                side.changed_at = Some(Instant::now());
            }
            Action::Score => {
                if let (Some(src), Some(r), Some((s, rz))) = (&src, &mut side.result, &side.sent) {
                    r.scoring = true;
                    let (bytes, s, rz) = (r.bytes.clone(), s.clone(), rz.clone());
                    side.worker.score(side.result_id, src.clone(), bytes, s, rz);
                }
            }
            Action::Save(dest) => {
                if side.result.as_ref().is_some_and(|r| r.region.is_some()) {
                    side.full = true;
                    side.save_after = Some(dest);
                    side.changed_at = Some(Instant::now());
                } else {
                    save(src.as_deref(), side, dest);
                }
            }
        }
    }

    fn opened(&mut self, id: u64, r: Result<Arc<Source>, String>) {
        if id != self.open_job {
            return;
        }
        self.opening = None;
        match r {
            Ok(src) => {
                self.viewer
                    .set_original(&src.preview, src.image.width, src.image.height);
                let (w, h) = (src.image.width, src.image.height);
                self.left.resize.fit_to(w, h);
                self.right.resize.fit_to(w, h);
                self.source = Some(src);
                // The new image's size is not an undo step.
                self.history.committed = self.snapshot();
            }
            Err(e) => self.open_error = Some(e),
        }
        // Also needed after a failure: opening replaced the old image's encode.
        self.encode_right();
        if self.left_active() {
            self.encode_left();
        }
    }

    fn poll(&mut self) {
        while let Some(event) = self.right.worker.poll() {
            match event {
                Event::Opened(id, r) => self.opened(id, r),
                Event::Encoded(id, r) => {
                    let src = self.source.clone();
                    if self.right.take(id, r, src.as_deref()) {
                        self.viewer.set_right(self.right.shown());
                        self.after_encode(false);
                    }
                }
                Event::Scored(id, score, time) => self.right.scored(id, score, time),
            }
        }
        while let Some(event) = self.left.worker.poll() {
            match event {
                Event::Encoded(id, r) => {
                    let src = self.source.clone();
                    if self.left.take(id, r, src.as_deref()) && self.left_active() {
                        self.viewer.set_left(self.left.shown());
                        self.after_encode(true);
                    }
                }
                Event::Scored(id, score, time) => self.left.scored(id, score, time),
                Event::Opened(..) => {}
            }
        }
    }

    fn set_left_open(&mut self, open: bool) {
        if self.left_open != open {
            self.left_open = open;
            self.left_changed();
        }
    }

    /// After the left panel or its mode changed.
    fn left_changed(&mut self) {
        if self.left_active() {
            self.encode_left();
        } else {
            self.left.reset();
            self.viewer.set_left(None);
        }
    }

    /// Starts encodes once the settings stopped changing and no mouse button is held,
    /// so a slider takes effect when it is let go.
    fn debounce(&mut self, ctx: &egui::Context) {
        let holding = ctx.input(|i| i.pointer.any_down());
        let mut due = [false; 2];
        let left_active = self.left_active();
        for (i, side) in [&mut self.left, &mut self.right].into_iter().enumerate() {
            let Some(t) = side.changed_at else { continue };
            if holding {
                side.changed_at = Some(Instant::now());
                continue;
            }
            let waited = t.elapsed();
            if waited < DEBOUNCE {
                ctx.request_repaint_after(DEBOUNCE - waited);
            } else {
                side.changed_at = None;
                due[i] = i == 1 || left_active;
            }
        }
        // While a file is opening, it will be encoded with the new settings anyway.
        if self.opening.is_none() {
            if due[0] {
                self.encode_left();
            }
            if due[1] {
                self.encode_right();
            }
        }
    }

    fn snapshot(&self) -> Snapshot {
        // The score preference is not part of an undo step.
        let plain = |side: &Side| {
            let (mut s, r) = side.config();
            s.measure = true;
            (s, r)
        };
        Snapshot {
            left: plain(&self.left),
            right: plain(&self.right),
        }
    }

    fn restore(&mut self, snap: Snapshot) {
        (self.left.settings, self.left.resize) = snap.left;
        (self.right.settings, self.right.resize) = snap.right;
        self.left.settings.measure = self.prefs.measure;
        self.right.settings.measure = self.prefs.measure;
    }

    /// Makes the current settings an undo step if they differ from the last one.
    /// `settled`: wait while a slider is dragged or a number typed, so that is one step.
    fn commit(&mut self, ctx: &egui::Context, settled: bool) {
        if settled && (ctx.input(|i| i.pointer.any_down()) || ctx.egui_wants_keyboard_input()) {
            return;
        }
        let now = self.snapshot();
        if now != self.history.committed {
            let old = std::mem::replace(&mut self.history.committed, now);
            self.history.undo.push(old);
            if self.history.undo.len() > HISTORY {
                self.history.undo.remove(0);
            }
            self.history.redo.clear();
        }
    }

    /// Ctrl+Z, Ctrl+Y and Ctrl+Shift+Z, unless a text field is being edited.
    fn undo_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let shortcut = |m, k| KeyboardShortcut::new(m, k);
        let (undo, redo) = ctx.input_mut(|i| {
            // Shift first: Ctrl+Z would also match Ctrl+Shift+Z.
            let redo = i.consume_shortcut(&shortcut(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z))
                || i.consume_shortcut(&shortcut(Modifiers::COMMAND, Key::Y));
            let undo = i.consume_shortcut(&shortcut(Modifiers::COMMAND, Key::Z));
            (undo, redo)
        });
        if !undo && !redo {
            return;
        }
        self.commit(ctx, false);
        let h = &mut self.history;
        let (from, to) = if undo {
            (&mut h.undo, &mut h.redo)
        } else {
            (&mut h.redo, &mut h.undo)
        };
        if let Some(snap) = from.pop() {
            to.push(std::mem::replace(&mut h.committed, snap.clone()));
            self.restore(snap);
        }
    }

    /// Ctrl+V outside a text field: a copied file, an image, or a path as text. Read in the
    /// background: a large image takes a moment to read and write to the temp folder.
    fn paste_keys(&mut self, ctx: &egui::Context) {
        if let Some((_, rx)) = &self.pasting {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    let started = self.pasting.as_ref().map(|p| p.0);
                    self.open(path);
                    self.opening = started.map(|t| (t, "Pasting"));
                }
                Ok(Err(e)) => {
                    self.pasting = None;
                    self.open_error = Some(e);
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.pasting = None,
            }
        }
        if ctx.egui_wants_keyboard_input() || !shortcut(ctx, egui::Key::V) {
            return;
        }
        self.open_error = None;
        let (tx, rx) = mpsc::channel();
        let (ctx, prefer) = (ctx.clone(), self.prefs.paste_as);
        std::thread::spawn(move || {
            let _ = tx.send(pasted(prefer));
            ctx.request_repaint();
        });
        self.pasting = Some((Instant::now(), rx));
    }

    /// Ctrl+C outside a text field copies the right side's file, if that is turned on.
    fn copy_keys(&mut self, ctx: &egui::Context) {
        if !self.prefs.copy_shortcut || ctx.egui_wants_keyboard_input() {
            return;
        }
        if shortcut(ctx, egui::Key::C) && self.right.current() {
            self.act(false, Action::Save(Destination::Clipboard));
        }
    }

    /// For SCHRINK_CAPTURE_SPLASH: once the window has settled, saves what it shows as the
    /// splash picture and quits.
    fn capture_splash(&mut self, ctx: &egui::Context) {
        let Some(path) = self.capture.clone() else {
            return;
        };
        ctx.request_repaint();
        if self.frames != 30 {
            return;
        }
        ctx.request_screenshot(move |shot| {
            let rgba: Vec<u8> = shot.pixels.iter().flat_map(|c| c.to_array()).collect();
            let [w, h] = shot.size;
            let saved = image::save_buffer(
                &path,
                &rgba,
                w as u32,
                h as u32,
                image::ExtendedColorType::Rgba8,
            );
            std::process::exit(if saved.is_ok() { 0 } else { 1 });
        });
    }

    /// The pinned colour waiting for the eyedropper, if any; Esc cancels it.
    fn eyedropper(&mut self, ctx: &egui::Context, have_image: bool) -> Option<egui::Id> {
        let key = egui::Id::unique(controls::EYEDROPPER);
        let mut target = ctx.data(|d| d.get_temp::<egui::Id>(key));
        if target.is_some() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.data_mut(|d| d.remove::<egui::Id>(key));
            target = None;
        }
        self.viewer.picking = target.is_some() && have_image;
        target
    }

    /// Hands a colour clicked in the viewer to the pinned colour that asked for it.
    fn picked(&mut self, ctx: &egui::Context, target: egui::Id, src: Option<&Source>) {
        let (Some(f), Some(src)) = (self.viewer.take_pick(), src) else {
            return;
        };
        let img = &src.image;
        let x = ((f[0] * img.width as f32) as u32).min(img.width - 1);
        let y = ((f[1] * img.height as f32) as u32).min(img.height - 1);
        let rgba = img.pixel(y as usize * img.width as usize + x as usize);
        ctx.data_mut(|d| {
            d.remove::<egui::Id>(egui::Id::unique(controls::EYEDROPPER));
            d.insert_temp(
                egui::Id::unique(controls::EYEDROPPER_RESULT),
                (target, rgba),
            );
        });
    }

    /// Tests the graphics APIs in the background.
    fn test_gpu(&mut self, ctx: &egui::Context) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(gpu_test::run());
            ctx.request_repaint();
        });
        self.gpu_test = Some(rx);
    }

    /// Keeps the fastest graphics API for the next start, once the test finished.
    fn gpu_test_done(&mut self) {
        let Some(results) = self.gpu_test.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return;
        };
        self.gpu_test = None;
        let lines: Vec<String> = results
            .iter()
            .map(|m| {
                let name = match m.backend {
                    eframe::egui_wgpu::wgpu::Backend::Vulkan => "Vulkan",
                    eframe::egui_wgpu::wgpu::Backend::Dx12 => "DX12",
                    _ => "OpenGL",
                };
                match (m.frame, m.start) {
                    (Some(f), Some(s)) => format!(
                        "{name}: works, {:.2} ms per frame, GPU setup {:.2} s",
                        f.as_secs_f64() * 1000.0,
                        s.as_secs_f64()
                    ),
                    _ => format!("{name}: {}", m.detail),
                }
            })
            .collect();
        self.stored.set("gpu_results", lines.join(" | "));
    }

    // ---- Panels ----

    fn prefs_window(&mut self, ctx: &egui::Context) {
        let mut open = self.prefs_open;
        let mut reset_all = false;
        let p = &mut self.prefs;
        let startup = self.startup;
        let gpu = &self.gpu;
        let frame_ms = self.frame_ms;
        let gpu_results = self.stored.get_str("gpu_results").map(str::to_owned);
        let testing = self.gpu_test.is_some();
        let running = self.graphics.clone();
        let mut graphics = self
            .stored
            .get_str("graphics")
            .unwrap_or(&running)
            .to_owned();
        let mut test_again = false;
        let setup = &mut self.setup;
        egui::Window::new("Settings")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.checkbox(&mut p.show_unavailable, "Show settings that don't apply")
                    .on_hover_text("Greyed out instead of hidden");
                ui.checkbox(
                    &mut p.help.enabled,
                    "Explain settings when hovering their names",
                );
                ui.add_enabled_ui(p.help.enabled, |ui| {
                    let delay = Slider::new(&mut p.help.delay, 0.2..=3.0).suffix(" s");
                    ui.add(delay.text("help delay"));
                });
                ui.separator();
                ui.checkbox(&mut p.measure, "Compute a quality score (SSIMULACRA2)")
                    .on_hover_text("Shown next to the times, after the image. For a whole image over 16 MP, only when you ask.");
                ui.horizontal(|ui| {
                    let label = ui.label("Metadata to keep");
                    help::attach(&label, help::METADATA);
                    let current = meta::Keep::ALL
                        .iter()
                        .find(|k| k.0 == p.metadata)
                        .map_or("", |k| k.2);
                    egui::ComboBox::from_id_salt("metadata pref")
                        .selected_text(current)
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for (k, _, name) in meta::Keep::ALL {
                                ui.selectable_value(&mut p.metadata, k, name);
                            }
                        });
                });
                ui.checkbox(&mut p.copy_shortcut, "Ctrl+C copies the compressed file")
                    .on_hover_text("Like the copy button next to Save: the file itself, so pasting                                     into Explorer, Discord or a chat gives the compressed file.");
                ui.horizontal(|ui| {
                    let label = ui.label("Paste images as");
                    help::attach(&label, help::PASTE_AS);
                    egui::ComboBox::from_id_salt("paste as pref")
                        .selected_text(p.paste_as.name())
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for (f, _, name) in crate::clipboard::PasteAs::ALL {
                                ui.selectable_value(&mut p.paste_as, f, name);
                            }
                        });
                });
                ui.separator();
                setup.settings_section(ui);
                ui.separator();
                ui.weak("Right-click a setting to reset it. Ctrl+Z undoes, Ctrl+Y redoes.");
                ui.horizontal(|ui| {
                    ui.weak("Schrink is free software (GPL-3.0-or-later).");
                    let open = ui.button("Licenses").on_hover_text(
                        "The licenses of Schrink and of every library inside it",
                    );
                    if open.clicked() {
                        open_licenses();
                    }
                });
                ui.separator();
                let secs = |d: Duration| format!("{:.2} s", d.as_secs_f32());
                let load = startup.load.map_or("?".to_owned(), secs);
                ui.label(format!(
                    "Start: loading {load}, window and GPU {}, first frame {}",
                    secs(startup.window),
                    secs(startup.first_frame)
                ));
                ui.label(format!("GPU: {gpu}"));
                ui.horizontal(|ui| {
                    ui.label("Graphics API").on_hover_text(
                        "How Schrink talks to the graphics card. OpenGL starts fastest and \
                         uses the least memory. If Schrink does not start or shows errors, \
                         try another one. It can also be changed in settings.txt.",
                    );
                    for (key, name) in config::GRAPHICS {
                        ui.selectable_value(&mut graphics, key.to_owned(), name);
                    }
                });
                if graphics != running {
                    ui.weak("Used from the next start.");
                }
                ui.weak(format!("Building a frame: {frame_ms:.1} ms"));
                let tested = gpu_results.is_some();
                match gpu_results {
                    _ if testing => {
                        ui.horizontal(|ui| {
                            ui.add(Spinner::new());
                            ui.weak("Testing graphics APIs…");
                        });
                    }
                    Some(r) => {
                        for line in r.split(" | ") {
                            ui.weak(line);
                        }
                    }
                    None => {}
                }
                let label = if tested {
                    "Test graphics APIs again"
                } else {
                    "Test graphics APIs"
                };
                if !testing && ui.button(label).on_hover_text(
                    "Checks which graphics APIs work on this PC and how fast each draws work \
                     like the viewer's. Each runs in a separate copy of Schrink, so a broken \
                     driver cannot crash this one. Changes nothing by itself.",
                ).clicked()
                {
                    test_again = true;
                }
                if let Some((private, working)) = config::memory() {
                    let mb = |b: usize| b as f64 / 1e6;
                    ui.label(format!(
                        "Memory: {:.0} MB private, {:.0} MB in use",
                        mb(private),
                        mb(working)
                    ));
                }
                ui.separator();
                let reset = ui.button("Reset everything").on_hover_text(
                    "Deletes the saved settings: these options, both sides' settings \
                     and the remembered graphics API, which is tested again on the next start.",
                );
                reset_all = reset.clicked();
            });
        self.prefs_open = open;
        if graphics != self.stored.get_str("graphics").unwrap_or(&running) {
            self.stored.set("graphics", graphics);
        }
        if test_again {
            self.test_gpu(ctx);
        }
        if reset_all {
            self.stored.clear();
            self.prefs = Prefs::load(&self.stored);
            let src = self.source.clone();
            Self::reset(&mut self.left, src.as_deref());
            Self::reset(&mut self.right, src.as_deref());
        } else {
            self.prefs.save(&mut self.stored);
        }
    }

    fn unload(&mut self) {
        self.open_job = self.next_id(); // ignores an image that is still opening
        self.pasting = None;
        self.opening = None;
        self.open_error = None;
        self.left.reset();
        self.right.reset();
        self.source = None;
        self.viewer.clear();
    }

    /// Back to the default settings for one side.
    fn reset(side: &mut Side, src: Option<&Source>) {
        side.settings = codec::Settings::default();
        side.resize = Resize::default();
        if let Some(src) = src {
            side.resize.fit_to(src.image.width, src.image.height);
        }
    }

    fn right_top(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let src = self.source.clone();
        let loaded = src.is_some() || self.opening.is_some() || self.pasting.is_some();
        let (mut open, mut unload) = (false, false);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                unload = ui.add_enabled(loaded, Button::new("Unload")).clicked();
                open = ui.button("Open…").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    file_name(ui, src.as_deref());
                });
            });
        });
        file_details(ui, src.as_deref());
        if open {
            self.pick_and_open();
        }
        if unload {
            self.unload();
        }
        ui.separator();
        self.side_top(ui, false);
    }

    /// Sizes, times and score, the preview note for large images, and saving.
    fn side_top(&mut self, ui: &mut egui::Ui, left: bool) {
        let src = self.source.clone();
        let src = src.as_deref();
        let pasting = self.pasting.as_ref().map(|p| (p.0, "Pasting"));
        let opening = if left {
            None
        } else {
            pasting.or(self.opening)
        };
        let shown = !left || self.left_encoded;
        let side = if left { &self.left } else { &self.right };
        let result = side.result.as_ref().filter(|_| shown);
        let mut actions = Vec::new();
        sizes(ui, src, result);
        stats(ui, side, result, opening, self.prefs.measure, &mut actions);
        if let Some(src) = src.filter(|s| is_large(s)) {
            preview_note(ui, result, src, self.viewer.visible(), &mut actions);
        }
        save_buttons(ui, side, shown, &mut actions);
        ui.add_space(2.0);
        for a in actions {
            self.act(left, a);
        }
    }

    fn right_settings(&mut self, ui: &mut egui::Ui) {
        let show = self.prefs.show_unavailable;
        let src = self.source.clone();
        side_settings(ui, &mut self.right, src.as_deref(), show);

        if let Some(e) = &self.open_error {
            ui.separator();
            ui.colored_label(RED, format!("Could not open: {e}"));
        }
        if let Some(src) = &self.source
            && !src.notes.is_empty()
        {
            ui.separator();
            for note in &src.notes {
                ui.weak(note.as_str());
            }
        }
    }

    fn left_top(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let was = self.left_encoded;
        let mut hide = false;
        ui.horizontal(|ui| {
            ui.strong("Left");
            ui.selectable_value(&mut self.left_encoded, false, "Original");
            ui.selectable_value(&mut self.left_encoded, true, "Encoded");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                hide = ui.button("Hide").clicked();
            });
        });
        if was != self.left_encoded {
            self.left_changed();
        }
        if hide {
            self.set_left_open(false);
        }
        // As tall as the file details on the right, so both panels line up.
        ui.label(" ");
        ui.separator();
        self.side_top(ui, true);
    }

    fn left_settings(&mut self, ui: &mut egui::Ui) {
        let show = self.prefs.show_unavailable;
        let src = self.source.clone();
        let needs = "Encoded selected above";
        gated(ui, show, self.left_encoded, needs, |ui| {
            side_settings(ui, &mut self.left, src.as_deref(), show);
        });
    }

    /// Reset, copying to the other side, and ⚙ Settings, pinned to the bottom of a panel.
    fn panel_bar(&mut self, ui: &mut egui::Ui, left: bool) {
        ui.horizontal(|ui| {
            let src = self.source.clone();
            let reset = ui
                .button("Reset")
                .on_hover_text("This side's settings back to their defaults");
            if reset.clicked() {
                let side = if left {
                    &mut self.left
                } else {
                    &mut self.right
                };
                Self::reset(side, src.as_deref());
            }
            if left {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let copy = ui
                        .button("→|")
                        .on_hover_text("Copy these settings to the right side");
                    if copy.clicked() {
                        (self.right.settings, self.right.resize) = self.left.config();
                    }
                });
            } else {
                if self.left_open {
                    let copy = ui
                        .button("|←")
                        .on_hover_text("Copy these settings to the left side");
                    if copy.clicked() {
                        (self.left.settings, self.left.resize) = self.right.config();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let settings = ui.button("⚙ Settings");
                    self.setup.settings_button(&settings);
                    if settings.clicked() {
                        self.prefs_open = !self.prefs_open;
                    }
                });
            }
        });
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        text_field_shortcuts(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame_started = Instant::now();
        let ctx = ui.ctx().clone();
        help::configure(&ctx, self.prefs.help);
        self.poll();
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.open(path);
        }
        self.undo_keys(&ctx);
        self.paste_keys(&ctx);
        self.copy_keys(&ctx);
        // A preference for both sides, not part of either side's settings.
        self.left.settings.metadata = self.prefs.metadata;
        self.right.settings.metadata = self.prefs.metadata;

        egui::Panel::right("settings")
            .resizable(false)
            .exact_size(PANEL_WIDTH)
            .show(ui, |ui| {
                egui::Panel::bottom("right_bar").show(ui, |ui| self.panel_bar(ui, false));
                egui::Panel::top("right_top").show(ui, |ui| self.right_top(ui));
                fixed_width(ui, |ui| self.right_settings(ui));
            });
        if self.left_open {
            egui::Panel::left("left settings")
                .resizable(false)
                .exact_size(PANEL_WIDTH)
                .show(ui, |ui| {
                    egui::Panel::bottom("left_bar").show(ui, |ui| self.panel_bar(ui, true));
                    egui::Panel::top("left_top").show(ui, |ui| self.left_top(ui));
                    fixed_width(ui, |ui| self.left_settings(ui));
                });
        }

        let src = self.source.clone();
        let src = src.as_deref();
        let left = if self.left_active() {
            self.left.describe(src)
        } else {
            let kind = src.map_or("", |s| s.kind.as_str());
            format!("Original {kind}")
        };
        let right = self.right.describe(src);
        let picking = self.eyedropper(&ctx, src.is_some());
        let clicked = egui::CentralPanel::no_frame()
            .show(ui, |ui| self.viewer.show(ui, &left, &right))
            .inner;
        if clicked {
            self.set_left_open(!self.left_open);
        }
        if let Some(target) = picking {
            self.picked(&ctx, target, src);
        }

        self.prefs_window(&ctx);
        self.setup
            .show(&ctx, &mut self.stored, self.frames > SPLASH_FRAMES + 1);
        if self.first_frame {
            self.first_frame = false;
            self.startup.first_frame = self.created.elapsed();
            // The graphics API works; errors from now on are not about it.
            crate::crash::started();
            // The codec libraries load on first use. Loading them now, while you pick
            // an image, keeps that wait out of the first encode.
            std::thread::spawn(|| {
                jxl::warm_up();
                avif::warm_up();
            });
        }
        self.gpu_test_done();
        self.left.sync(src);
        self.right.sync(src);
        self.follow_view();
        self.commit(&ctx, true);
        self.debounce(&ctx);
        self.frames += 1;
        // The window shows after its first frame, behind the splash. The first frames can
        // still be incomplete (text missing, or OpenGL's white window), so the splash stays
        // a few more; frames are requested until then.
        if self.frames < SPLASH_FRAMES {
            ctx.request_repaint();
        } else if self.frames == SPLASH_FRAMES {
            crate::splash::close();
        }
        // Shown by now: minimising and maximising animate as usual again.
        if self.frames == SPLASH_FRAMES + 1
            && let Some(h) = self.hwnd.take()
        {
            crate::splash::animations(h, true);
        }
        self.capture_splash(&ctx);
        let ms = frame_started.elapsed().as_secs_f32() * 1000.0;
        self.frame_ms += (ms - self.frame_ms) * 0.1;
    }
}

/// Frames drawn before the splash closes.
const SPLASH_FRAMES: u32 = 5;

/// Contents that are too wide get clipped. If they grew the panel instead,
/// egui would slide the image area over it.
fn fixed_width(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    let rect = ui.available_rect_before_wrap();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(&mut child, add);
}

/// The file name, with its full path and details on hover.
fn file_name(ui: &mut egui::Ui, src: Option<&Source>) {
    let Some(src) = src else {
        ui.strong("No image");
        return;
    };
    let name = src.path.file_name().map(|n| n.to_string_lossy());
    let name = name.unwrap_or_default();
    let resp = ui.add(Label::new(RichText::new(name).strong()).truncate());
    let mut details = src.path.display().to_string();
    details += &format!("\n\nDetected format: {}\n", src.kind);
    for line in &src.details {
        details += &format!("\n{line}");
    }
    help::attach(&resp, &details);
}

/// One line under the name: format, bit depth, alpha, size.
fn file_details(ui: &mut egui::Ui, src: Option<&Source>) {
    let text = match src {
        Some(src) => {
            let i = &src.image;
            let alpha = if i.channels == 4 { " · alpha" } else { "" };
            format!(
                "{} · {}-bit{alpha} · {} × {} · {:.1} MP",
                src.kind,
                i.bits,
                i.width,
                i.height,
                megapixels(src)
            )
        }
        None => "Open one, or drop it on the window".to_owned(),
    };
    ui.add(Label::new(RichText::new(text).weak()).truncate());
}

#[derive(Clone, Copy, PartialEq)]
enum Destination {
    /// Next to the original.
    Beside,
    Downloads,
    Ask,
    /// The file onto the clipboard, as if copied in Explorer.
    Clipboard,
}

/// Three equal buttons. The first two never overwrite: the name gets "-compressed",
/// and a number if needed. A button shows "Saved ✔" once it saved this result.
fn save_buttons(ui: &mut egui::Ui, side: &Side, available: bool, actions: &mut Vec<Action>) {
    let ready = available && side.current();
    let preview = side.result.as_ref().is_some_and(|r| r.region.is_some());
    let buttons = [
        (
            "Save copy",
            Destination::Beside,
            "Next to the original, as name-compressed",
        ),
        (
            "To Downloads",
            Destination::Downloads,
            "Into your Downloads folder",
        ),
        ("Save as…", Destination::Ask, "Choose where"),
    ];
    ui.horizontal(|ui| {
        ui.spacing_mut().button_padding.x = 2.0;
        let gap = ui.spacing().item_spacing.x;
        let height = ui.spacing().interact_size.y;
        // Three equal buttons and a square one.
        let width = ((ui.available_width() - height - 3.0 * gap) / 3.0).floor();
        let saved_as = |dest| side.saved.as_ref().filter(|(d, _)| *d == dest);
        let with_note = |hover: String| {
            if preview {
                hover + ". Encodes the whole image first, which can take a while."
            } else {
                hover
            }
        };
        for (label, dest, hover) in buttons {
            let saved = saved_as(dest);
            let label = if saved.is_some() { "Saved ✔" } else { label };
            let hover = match saved {
                Some((_, name)) => format!("Saved as {name}"),
                None => hover.to_owned(),
            };
            let button = ui
                .add_enabled_ui(ready, |ui| {
                    ui.add_sized(vec2(width, height), Button::new(label))
                })
                .inner;
            if button.on_hover_text(with_note(hover)).clicked() {
                actions.push(Action::Save(dest));
            }
        }
        let copied = saved_as(Destination::Clipboard);
        let hover = match copied {
            Some((_, name)) => format!("Copied {name}"),
            None => "Copy the compressed file, to paste into Explorer, Discord or a chat (Ctrl+C)"
                .to_owned(),
        };
        let button = ui
            .add_enabled_ui(ready, |ui| {
                ui.add_sized(vec2(height, height), Button::new(""))
            })
            .inner;
        copy_icon(ui, button.rect, copied.is_some(), ready);
        if button.on_hover_text(with_note(hover)).clicked() {
            actions.push(Action::Save(Destination::Clipboard));
        }
    });
}

/// Two overlapping pages, or a tick once copied.
fn copy_icon(ui: &egui::Ui, rect: egui::Rect, done: bool, enabled: bool) {
    let visuals = ui.visuals();
    let color = if enabled {
        visuals.text_color()
    } else {
        visuals.weak_text_color()
    };
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.2, color);
    let c = rect.center();
    if done {
        let points = vec![
            c + vec2(-4.5, 0.0),
            c + vec2(-1.5, 3.5),
            c + vec2(4.5, -3.5),
        ];
        painter.add(egui::Shape::line(points, egui::Stroke::new(1.6, color)));
        return;
    }
    let page = vec2(7.0, 8.5);
    let back = egui::Rect::from_min_size(c + vec2(-5.0, -5.5), page);
    let front = egui::Rect::from_min_size(c + vec2(-2.0, -2.5), page);
    painter.rect_stroke(back, 1.5, stroke, egui::StrokeKind::Middle);
    painter.rect_filled(front, 1.5, visuals.widgets.inactive.weak_bg_fill);
    painter.rect_stroke(front, 1.5, stroke, egui::StrokeKind::Middle);
}

fn save(src: Option<&Source>, side: &mut Side, dest: Destination) {
    let (Some(src), Some(res)) = (src, &side.result) else {
        return;
    };
    let ext = res.format.ext();
    let downloads = || {
        std::env::var_os("USERPROFILE")
            .map(|home| PathBuf::from(home).join("Downloads"))
            .filter(|d| d.is_dir())
    };
    // A pasted image lives in the temp folder: "next to the original" means Downloads.
    let pasted = src.path.starts_with(std::env::temp_dir());
    let target = match dest {
        Destination::Beside if pasted => Destination::Downloads,
        d => d,
    };
    if target == Destination::Clipboard {
        match copy_file(&src.path, ext, &res.bytes) {
            Ok(name) => side.saved = Some((dest, name)),
            Err(e) => side.error = Some(format!("could not copy: {e}")),
        }
        return;
    }
    let path = match target {
        Destination::Beside => free_name(&src.path, src.path.parent(), ext),
        Destination::Downloads => match downloads() {
            Some(dir) => free_name(&src.path, Some(&dir), ext),
            None => {
                side.error = Some("Downloads folder not found".into());
                return;
            }
        },
        Destination::Clipboard => return,
        Destination::Ask => {
            let mut dialog = rfd::FileDialog::new().add_filter(res.format.name(), &[ext]);
            if let Some(name) = src.path.with_extension(ext).file_name() {
                dialog = dialog.set_file_name(name.to_string_lossy());
            }
            if let Some(dir) = src.path.parent() {
                dialog = dialog.set_directory(dir);
            }
            match dialog.save_file() {
                Some(p) => p,
                None => return,
            }
        }
    };
    match std::fs::write(&path, &res.bytes) {
        Ok(()) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            side.saved = name.map(|n| (dest, n));
        }
        Err(e) => side.error = Some(format!("could not save: {e}")),
    }
}

/// Opens the third-party licenses, which sit next to the exe, in the default text editor.
fn open_licenses() {
    let file = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("THIRD_PARTY_LICENSES.txt")));
    if let Some(file) = file.filter(|f| f.exists()) {
        let _ = std::process::Command::new("explorer").arg(file).spawn();
    }
}

/// Writes the file to a temp folder and puts it on the clipboard as a file, like copying
/// it in Explorer. Returns its name.
fn copy_file(original: &std::path::Path, ext: &str, bytes: &[u8]) -> Result<String, String> {
    let dir = std::env::temp_dir().join("schrink").join("copied");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let stem = original
        .file_stem()
        .map_or("image".into(), |s| s.to_string_lossy().into_owned());
    let name = format!("{stem}-compressed.{ext}");
    let path = dir.join(&name);
    std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    clipboard
        .set()
        .file_list(&[&path])
        .map_err(|e| e.to_string())?;
    Ok(name)
}

/// Ctrl and `key` were pressed this frame; holding them counts once.
fn shortcut(ctx: &egui::Context, key: egui::Key) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers, .. }
                if *k == key && modifiers.command)
        })
    })
}

/// egui's own Ctrl+C, X and V handling is off (see main.rs): on Ctrl+V it read the whole
/// clipboard image on the UI thread, which stalled the window and could make Schrink miss
/// the paste. Text fields still need these keys, so they get them here.
fn text_field_shortcuts(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if !ctx.egui_wants_keyboard_input() {
        return;
    }
    for e in &mut raw.events {
        let egui::Event::Key { key, pressed: true, modifiers, .. } = e else {
            continue;
        };
        if !modifiers.command {
            continue;
        }
        match key {
            egui::Key::C => *e = egui::Event::Copy,
            egui::Key::X => *e = egui::Event::Cut,
            egui::Key::V => {
                let text = arboard::Clipboard::new().and_then(|mut c| c.get_text());
                if let Ok(text) = text {
                    *e = egui::Event::Paste(text.replace("\r\n", "\n"));
                }
            }
            _ => {}
        }
    }
}

/// Name of the file a pasted image is written to, in the temp folder, without extension.
const PASTED: &str = "pasted";

/// The clipboard as a file to open: a copied file, an image (saved to the temp folder as
/// the PNG or bitmap it was), or text naming a file.
fn pasted(prefer: crate::clipboard::PasteAs) -> Result<PathBuf, String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    if let Ok(files) = clipboard.get().file_list()
        && let Some(first) = files.into_iter().next()
    {
        return Ok(first);
    }
    if let Some(image) = crate::clipboard::image(prefer)? {
        let dir = std::env::temp_dir().join("schrink");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{PASTED}.{}", image.ext));
        std::fs::write(&path, image.bytes)
            .map_err(|e| format!("could not keep the pasted image: {e}"))?;
        return Ok(path);
    }
    if let Ok(text) = clipboard.get_text() {
        let path = PathBuf::from(text.trim().trim_matches('"'));
        if path.is_file() {
            return Ok(path);
        }
    }
    Err("nothing to paste: copy an image or an image file first".into())
}

/// photo.jpg -> photo-compressed.avif, or photo-compressed-2.avif if that exists.
fn free_name(original: &std::path::Path, dir: Option<&std::path::Path>, ext: &str) -> PathBuf {
    let stem = original
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned());
    let stem = stem.unwrap_or_else(|| "image".into());
    let dir = dir.map(PathBuf::from).unwrap_or_default();
    (1..)
        .map(|n| {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            dir.join(format!("{stem}-compressed{suffix}.{ext}"))
        })
        .find(|p| !p.exists() && p != original)
        .expect("some name is free")
}

/// Two lines, always present: encode and decode times (or what is happening) on the left,
/// the score on the right.
fn stats(
    ui: &mut egui::Ui,
    side: &Side,
    result: Option<&Encoded>,
    opening: Option<(Instant, &str)>,
    measure: bool,
    actions: &mut Vec<Action>,
) {
    let weak = ui.visuals().weak_text_color();
    let secs = |d: Duration| format!("{:.2} s", d.as_secs_f32());
    let text = |ui: &mut egui::Ui, t: String, color: Color32| {
        ui.add(Label::new(RichText::new(t).color(color)).truncate())
    };
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(150.0);
            if let Some((t, doing)) = opening {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new());
                    text(ui, format!("{doing}… {} s", t.elapsed().as_secs()), weak);
                });
                ui.label(" ");
            } else if side.busy {
                ui.horizontal(|ui| {
                    ui.add(Spinner::new());
                    let t = side.started.elapsed().as_secs();
                    text(ui, format!("Encoding… {t} s"), weak);
                });
                if ui.add(Button::new("Cancel").small()).clicked() {
                    actions.push(Action::Cancel);
                }
            } else if let Some(e) = &side.error {
                text(ui, e.clone(), RED).on_hover_text(e.as_str());
                ui.label(" ");
            } else if side.cancelled {
                text(ui, "Cancelled".into(), weak);
                text(ui, "showing the previous result".into(), weak);
            } else if let Some(r) = result {
                let enc = format!("enc {} ({})", secs(r.time), secs(r.total));
                let tooltip = |text: String| {
                    move |ui: &mut egui::Ui| {
                        ui.label(RichText::new(text).monospace());
                    }
                };
                text(ui, enc, weak).on_hover_ui(tooltip(encode_tooltip(r)));
                text(ui, format!("dec {}", secs(r.decode_time)), weak)
                    .on_hover_ui(tooltip(decode_tooltip(r)));
            } else {
                ui.label(" ");
                ui.label(" ");
            }
        });
        if !measure {
            return;
        }
        ui.separator();
        ui.vertical(|ui| {
            let hover = "SSIMULACRA2 against the source, and in brackets how long it took. \
                         100 identical, ~90 very hard to tell apart, ~70 visible on close look, \
                         below 50 clearly degraded.";
            match result {
                Some(r) if r.score.is_some() => {
                    let v = r.score.unwrap_or_default();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(format!("score {v:.1}")).on_hover_text(hover);
                        ui.weak(format!("({})", secs(r.score_time)))
                            .on_hover_text(hover);
                    });
                }
                Some(r) if r.scoring => {
                    ui.horizontal(|ui| {
                        ui.add(Spinner::new());
                        ui.weak("score");
                    });
                }
                Some(_) if !side.busy => {
                    let button = ui.add(Button::new("Compute score").small()).on_hover_text(
                        "Large image: the score takes a while on all of it, so it is computed \
                         when you ask.",
                    );
                    if button.clicked() {
                        actions.push(Action::Score);
                    }
                }
                _ => {
                    ui.label(" ");
                }
            }
        });
    });
}

/// One line of a timing tooltip.
enum TimeRow {
    /// Name, time, and text after the time.
    Line(String, Duration, String),
    /// A line across, above the totals.
    Rule,
}

/// "0.84 s" and "(843 ms)".
fn seconds_and_ms(d: Duration) -> (String, String) {
    let s = d.as_secs_f64();
    (format!("{s:.2} s"), format!("({:.0} ms)", s * 1000.0))
}

/// The rows as aligned monospace text: names on the left, times right-aligned.
fn time_table(rows: &[TimeRow]) -> String {
    let lines: Vec<_> = rows
        .iter()
        .filter_map(|r| match r {
            TimeRow::Line(name, d, extra) => {
                let (s, ms) = seconds_and_ms(*d);
                Some((name, s, ms, extra))
            }
            TimeRow::Rule => None,
        })
        .collect();
    let width = |f: &dyn Fn(&(&String, String, String, &String)) -> usize| {
        lines.iter().map(f).max().unwrap_or(0)
    };
    let name_w = width(&|l| l.0.chars().count());
    let s_w = width(&|l| l.1.len());
    let ms_w = width(&|l| l.2.len());
    let rule = "─".repeat(name_w + 2 + s_w + 1 + ms_w);
    let mut lines = lines.into_iter();
    let mut out = Vec::new();
    for r in rows {
        match r {
            TimeRow::Rule => out.push(rule.clone()),
            TimeRow::Line(..) => {
                let Some((name, s, ms, extra)) = lines.next() else {
                    continue;
                };
                let pad = name_w - name.chars().count();
                let mut line = format!("{name}{}  {s:>s_w$} {ms:>ms_w$}", " ".repeat(pad));
                if !extra.is_empty() {
                    line += "   ";
                    line += extra;
                }
                out.push(line);
            }
        }
    }
    out.join("\n")
}

fn decode_total(r: &Encoded) -> Duration {
    r.decode_time + r.to_8bit_time + r.mips_time
}

/// The totals under both tooltips; the first one is the tooltip's own.
fn totals(r: &Encoded, encode_first: bool) -> Vec<TimeRow> {
    let line = |name: &str, d| TimeRow::Line(name.to_owned(), d, String::new());
    let enc = line("Encode total", r.time);
    let dec = line("Decode total", decode_total(r));
    let (first, second) = if encode_first { (enc, dec) } else { (dec, enc) };
    vec![
        TimeRow::Rule,
        first,
        second,
        line("Combined total", r.total),
    ]
}

/// The "enc" tooltip: every step of the encode, or every try of a target search.
fn encode_tooltip(r: &Encoded) -> String {
    let mut rows: Vec<TimeRow> = r
        .steps
        .iter()
        .map(|(name, d)| TimeRow::Line(name.clone(), *d, String::new()))
        .collect();
    if r.found_quality.is_some() {
        let mut used_shown = false;
        for (i, a) in r.attempts.iter().enumerate() {
            let quality = a.quality.map_or("–".to_owned(), |q| format!("{q:.0}"));
            let outcome = match a.score {
                Some(score) => format!("score {score:.1}"),
                None => size_text(a.size),
            };
            let mut name = format!("Try {}: quality {quality} → {outcome}", i + 1);
            let mut extra = String::new();
            if a.check > Duration::ZERO {
                name += "   encode";
                let (s, ms) = seconds_and_ms(a.check);
                extra = format!("check {s} {ms}");
            }
            let used = !used_shown && a.quality == r.found_quality && a.size == r.bytes.len();
            if used {
                used_shown = true;
                if !extra.is_empty() {
                    extra += "  ";
                }
                extra += "← used";
            }
            rows.push(TimeRow::Line(name, a.time, extra));
        }
    }
    rows.extend(totals(r, true));
    time_table(&rows)
}

/// The "dec" tooltip: decoding the result and preparing it for display.
fn decode_tooltip(r: &Encoded) -> String {
    let line = |name: &str, d| TimeRow::Line(name.to_owned(), d, String::new());
    let note = if r.decode_reused {
        "done while checking the last try; counted once"
    } else {
        ""
    };
    let mut rows = vec![
        TimeRow::Line("Decode the file".to_owned(), r.decode_time, note.to_owned()),
        line("Convert to 8-bit", r.to_8bit_time),
        line("Zoomed-out copies", r.mips_time),
    ];
    rows.extend(totals(r, false));
    time_table(&rows)
}

/// For large images: what part was encoded, and a button to encode all of it.
fn preview_note(
    ui: &mut egui::Ui,
    result: Option<&Encoded>,
    src: &Source,
    visible: Option<[f32; 4]>,
    actions: &mut Vec<Action>,
) {
    let mp = megapixels(src);
    ui.horizontal(|ui| {
        let Some(region) = result.and_then(|r| r.region) else {
            ui.weak(format!("Whole image, {mp:.0} MP"));
            return;
        };
        let part = |v: [f32; 4]| (v[2] - v[0]) as f64 * (v[3] - v[1]) as f64 * mp;
        let covered = part(region);
        let zoomed_out = visible.is_some_and(|v| part(v) > covered * 1.2);
        let hover = "Large image: only the part on screen is encoded, so changes show quickly. \
                     Sizes are estimated from it. Saving encodes the whole image first.";
        if zoomed_out {
            let t = format!("Zoomed out: previewing the middle {covered:.1} MP");
            ui.colored_label(ORANGE, t).on_hover_text(hover);
        } else {
            let t = format!("Preview of {covered:.1} of {mp:.0} MP, sizes estimated");
            ui.weak(t).on_hover_text(hover);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let all = ui.add(Button::new("Encode all").small());
            if all.on_hover_text("Encode the whole image").clicked() {
                actions.push(Action::Whole);
            }
        });
    });
}

/// Two lines, always present: sizes, then the change. A preview's size is estimated
/// from the part that was encoded.
fn sizes(ui: &mut egui::Ui, src: Option<&Source>, res: Option<&Encoded>) {
    let big = |t: String| RichText::new(t).size(20.0);
    let huge = |t: String| RichText::new(t).size(30.0).strong();
    let Some(src) = src else {
        ui.label(big("–".into()).weak());
        ui.label(huge("–".into()).weak());
        return;
    };
    let old = src.file_size;
    let Some(res) = res else {
        ui.label(big(size_text(old)));
        ui.label(huge("–".into()).weak());
        return;
    };
    let new = (res.bytes.len() as f64 / res.fraction) as usize;
    let about = if res.region.is_some() { "~" } else { "" };
    let percent = (new as f64 / old.max(1) as f64 - 1.0) * 100.0;
    let color = match new.cmp(&old) {
        Ordering::Less => GREEN,
        Ordering::Equal => ui.visuals().text_color(),
        Ordering::Greater => RED,
    };
    ui.label(big(format!(
        "{} → {about}{}",
        size_text(old),
        size_text(new)
    )));
    ui.label(huge(format!("{about}{percent:+.1}%")).color(color));
}

/// The settings of one side. Changes are noticed afterwards, by `Side::sync`.
fn side_settings(ui: &mut egui::Ui, side: &mut Side, src: Option<&Source>, show: bool) {
    // Some(4:4:4?) when the source is a JPEG that can be recompressed.
    let jpeg_444 = src
        .filter(|s| s.jpeg.is_some() && !side.resizes(s))
        .map(|s| s.jpeg_444);
    let last = side.last(src);
    let original = src.map(|s| codec::Format::of_kind(&s.kind));
    format_ui(ui, &mut side.settings, jpeg_444, original, last, show);
    ui.separator();
    resize_ui(ui, &mut side.resize, src, show);
}

fn size_text(n: usize) -> String {
    let f = n as f64;
    if f >= 1e6 {
        format!("{:.2} MB", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.1} kB", f / 1e3)
    } else {
        format!("{n} B")
    }
}
