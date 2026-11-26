//! Window contents: the settings for each side, size readouts, undo.
//! Lines never appear or vanish on their own: only your own clicks change the layout.
use crate::{
    codec::{self, Target},
    controls::{Last, format_ui, gated, resize_ui},
    help,
    pixels::{Resize, Source},
    viewer::Viewer,
    worker::{Encoded, Event, Worker},
};
use eframe::egui::{
    self, Align, Button, Color32, Key, KeyboardShortcut, Label, Layout, Modifiers, RichText,
    Slider, Spinner, vec2,
};
use std::{
    cmp::Ordering,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const PANEL_WIDTH: f32 = 310.0;
const DEBOUNCE: Duration = Duration::from_millis(150);
const HISTORY: usize = 200;
const GREEN: Color32 = Color32::from_rgb(90, 200, 110);
const RED: Color32 = Color32::from_rgb(235, 95, 85);

/// The ⚙ Settings window.
struct Prefs {
    /// Settings that do not apply are greyed out instead of hidden.
    show_unavailable: bool,
    help: help::Config,
    /// Compute the SSIMULACRA2 score after each encode.
    measure: bool,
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
    /// File name of the last save of the current result.
    saved: Option<String>,
    /// The settings as last looked at, to notice changes.
    seen: Config,
    /// The settings of the running or shown encode.
    sent: Option<Config>,
    /// After a target search: the same encode as a fixed quality.
    found: Option<Config>,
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
        }
    }

    fn config(&self) -> Config {
        (self.settings.clone(), self.resize.clone())
    }

    fn encode(&mut self, id: u64, src: &Arc<Source>) {
        self.job = id;
        self.busy = true;
        self.cancelled = false;
        self.changed_at = None;
        self.started = Instant::now();
        self.error = None;
        self.saved = None;
        self.sent = Some(self.config());
        self.found = None;
        let (s, r) = self.config();
        self.worker.encode(id, src.clone(), s, r);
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
        self.changed_at = if same(&self.sent) || same(&self.found) {
            None
        } else {
            Some(Instant::now())
        };
    }

    /// True when this event belonged to this side and was taken.
    fn take(&mut self, id: u64, r: Result<Encoded, String>) -> bool {
        if id != self.job {
            return false;
        }
        self.job = 0;
        self.busy = false;
        match r {
            Ok(e) => {
                if let Some(q) = e.found_quality.filter(|_| !e.missed) {
                    self.found = self.sent.as_ref().map(|(s, r)| {
                        let mut s = s.with_quality(q);
                        s.target = Target::Off;
                        (s, r.clone())
                    });
                }
                self.result = Some(e);
            }
            Err(e) => {
                self.result = None;
                self.error = Some(e);
            }
        }
        true
    }

    /// The result's preview with its true pixel size, for the viewer.
    fn shown(&self) -> Option<(&crate::pixels::Preview, u32, u32)> {
        self.result
            .as_ref()
            .map(|r| (&r.preview, r.width, r.height))
    }

    /// The result matches the settings and can be saved.
    fn current(&self) -> bool {
        self.result.is_some() && !self.busy && !self.cancelled && self.changed_at.is_none()
    }

    /// What the last encode found, for the mode line.
    fn last(&self) -> Last {
        self.result.as_ref().map_or(Last::default(), |r| Last {
            quality: r.found_quality,
            kb: Some(r.bytes.len() as f32 / 1000.0),
            score: r.score.map(|s| s as f32),
        })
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
    opening: Option<Instant>,
    open_job: u64,
    open_error: Option<String>,
    last_id: u64,
    prefs: Prefs,
    prefs_open: bool,
    history: History,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let rs = cc
            .wgpu_render_state
            .clone()
            .ok_or_else(|| "no GPU renderer available".to_owned())?;
        let limit = Viewer::texture_limit(&rs);
        let left = Side::new(&cc.egui_ctx, limit);
        let right = Side::new(&cc.egui_ctx, limit);
        let committed = Snapshot {
            left: left.config(),
            right: right.config(),
        };
        let mut app = Self {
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
            prefs: Prefs {
                show_unavailable: true,
                help: help::Config {
                    panel_width: PANEL_WIDTH,
                    ..help::Config::default()
                },
                measure: true,
            },
            prefs_open: false,
            history: History {
                undo: Vec::new(),
                redo: Vec::new(),
                committed,
            },
        };
        // A file dropped onto the exe arrives as an argument.
        if let Some(path) = std::env::args_os().nth(1) {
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
        self.open_job = self.next_id();
        self.opening = Some(Instant::now());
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

    fn encode_right(&mut self) {
        let id = self.next_id();
        self.right.settings.measure = self.prefs.measure;
        if let Some(src) = &self.source {
            self.right.encode(id, src);
        }
    }

    fn encode_left(&mut self) {
        let id = self.next_id();
        self.left.settings.measure = self.prefs.measure;
        if let Some(src) = &self.source {
            self.left.encode(id, src);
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
                    if self.right.take(id, r) {
                        self.viewer.set_right(self.right.shown());
                    }
                }
            }
        }
        while let Some(event) = self.left.worker.poll() {
            if let Event::Encoded(id, r) = event
                && self.left.take(id, r)
                && self.left_active()
            {
                self.viewer.set_left(self.left.shown());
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

    /// Starts encodes once the settings stopped changing.
    fn debounce(&mut self, ctx: &egui::Context) {
        let mut due = [false; 2];
        let left_active = self.left_active();
        for (i, side) in [&mut self.left, &mut self.right].into_iter().enumerate() {
            let Some(t) = side.changed_at else { continue };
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

    // ---- Undo ----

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

    // ---- Panels ----

    fn prefs_window(&mut self, ctx: &egui::Context) {
        let p = &mut self.prefs;
        egui::Window::new("Settings")
            .open(&mut self.prefs_open)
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
                    .on_hover_text("Shown under the sizes. Takes a moment on large images.");
                ui.separator();
                ui.weak("Right-click a setting to reset it. Ctrl+Z undoes, Ctrl+Y redoes.");
                ui.weak("Not saved yet: these reset when the app restarts.");
            });
    }

    fn unload(&mut self) {
        self.open_job = self.next_id(); // ignores an image that is still opening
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
        ui.add_space(6.0);
        let src = self.source.clone();
        let loaded = src.is_some() || self.opening.is_some();
        let (mut open, mut unload) = (false, false);
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                unload = ui
                    .add_enabled(loaded, Button::new("Unload").small())
                    .clicked();
                open = ui.add(Button::new("Open…").small()).clicked();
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
        ui.add_space(6.0);
        sizes(ui, self.source.as_deref(), self.right.result.as_ref());
        ui.add_space(4.0);
        status(ui, &mut self.right, self.opening);
        save_buttons(ui, self.source.as_deref(), &mut self.right, true);
        ui.add_space(4.0);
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
        ui.add_space(6.0);
        let was = self.left_encoded;
        let mut hide = false;
        ui.horizontal(|ui| {
            ui.strong("Left");
            ui.selectable_value(&mut self.left_encoded, false, "Original");
            ui.selectable_value(&mut self.left_encoded, true, "Encoded");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                hide = ui.add(Button::new("Hide").small()).clicked();
            });
        });
        if was != self.left_encoded {
            self.left_changed();
        }
        if hide {
            self.set_left_open(false);
        }
        // Same height as the file details on the right, so both panels line up.
        ui.label(RichText::new(" ").small());
        ui.add_space(6.0);
        let result = self.left.result.as_ref().filter(|_| self.left_encoded);
        sizes(ui, self.source.as_deref(), result);
        ui.add_space(4.0);
        status(ui, &mut self.left, None);
        let ready = self.left_encoded;
        save_buttons(ui, self.source.as_deref(), &mut self.left, ready);
        ui.add_space(4.0);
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
                        .button("Copy to right →")
                        .on_hover_text("Give the right side these settings");
                    if copy.clicked() {
                        (self.right.settings, self.right.resize) = self.left.config();
                    }
                });
            } else {
                if self.left_open {
                    let copy = ui
                        .button("← Copy to left")
                        .on_hover_text("Give the left side these settings");
                    if copy.clicked() {
                        (self.left.settings, self.left.resize) = self.right.config();
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("⚙ Settings").clicked() {
                        self.prefs_open = !self.prefs_open;
                    }
                });
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        help::configure(&ctx, self.prefs.help);
        self.poll();
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.open(path);
        }
        self.undo_keys(&ctx);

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
        let clicked = egui::CentralPanel::no_frame()
            .show(ui, |ui| self.viewer.show(ui, &left, &right))
            .inner;
        if clicked {
            self.set_left_open(!self.left_open);
        }

        self.prefs_window(&ctx);
        self.left.sync(src);
        self.right.sync(src);
        self.commit(&ctx, true);
        self.debounce(&ctx);
    }
}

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

/// One small line under the name: format, bit depth, alpha, size.
fn file_details(ui: &mut egui::Ui, src: Option<&Source>) {
    let text = match src {
        Some(src) => {
            let i = &src.image;
            let alpha = if i.channels == 4 { " · alpha" } else { "" };
            format!(
                "{} · {}-bit{alpha} · {} × {}",
                src.kind, i.bits, i.width, i.height
            )
        }
        None => "Open one, or drop it on the window".to_owned(),
    };
    ui.add(Label::new(RichText::new(text).small().weak()).truncate());
}

#[derive(Clone, Copy)]
enum Destination {
    /// Next to the original.
    Beside,
    Downloads,
    Ask,
}

/// Three equal buttons. The first two never overwrite: the name gets "-compressed",
/// and a number if needed.
fn save_buttons(ui: &mut egui::Ui, src: Option<&Source>, side: &mut Side, available: bool) {
    let ready = available && side.current();
    let gap = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() - 2.0 * gap) / 3.0).floor();
    ui.horizontal(|ui| {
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
        for (label, dest, hover) in buttons {
            let button = Button::new(label).min_size(vec2(width, 0.0));
            if ui.add_enabled(ready, button).on_hover_text(hover).clicked() {
                save(src, side, dest);
            }
        }
    });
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
    let path = match dest {
        Destination::Beside => free_name(&src.path, src.path.parent(), ext),
        Destination::Downloads => match downloads() {
            Some(dir) => free_name(&src.path, Some(&dir), ext),
            None => {
                side.error = Some("Downloads folder not found".into());
                return;
            }
        },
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
            side.saved = name;
        }
        Err(e) => side.error = Some(format!("could not save: {e}")),
    }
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

/// One line, always present: what is happening, and Cancel while encoding.
fn status(ui: &mut egui::Ui, side: &mut Side, opening: Option<Instant>) {
    let weak = ui.visuals().weak_text_color();
    ui.horizontal(|ui| {
        let busy = side.busy || opening.is_some();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if busy {
                if ui
                    .add_enabled(side.busy, Button::new("Cancel").small())
                    .clicked()
                {
                    side.cancel();
                }
                ui.add(Spinner::new());
            }
            let (text, hover) = if let Some(t) = opening {
                let text = format!("Opening… {} s", t.elapsed().as_secs());
                (RichText::new(text).color(weak), None)
            } else if side.busy {
                let text = format!("Encoding… {} s", side.started.elapsed().as_secs());
                (RichText::new(text).color(weak), None)
            } else if let Some(e) = &side.error {
                (RichText::new(e.as_str()).color(RED), Some(e.clone()))
            } else if side.cancelled {
                let text = "Cancelled, showing the previous result";
                (RichText::new(text).color(weak), None)
            } else if let Some(name) = &side.saved {
                (RichText::new(format!("Saved as {name}")).color(GREEN), None)
            } else if let Some(r) = &side.result {
                let enc = r.time.as_secs_f32();
                let dec = r.decode_time.as_secs_f32();
                let mut text = format!("enc {enc:.2} s   dec {dec:.2} s");
                if r.found_quality.is_some() {
                    text += &format!("   {} tries", r.tries);
                }
                if r.verified {
                    text += "   JPEG rebuilt ✔";
                }
                if r.missed {
                    text += "   target not reachable";
                }
                let color = if r.missed { RED } else { weak };
                let hover = "Encoding time, and the time to decode the result as a viewer would. \
                             A target search encodes several times; its time is the total.";
                (RichText::new(text).color(color), Some(hover.to_owned()))
            } else {
                (RichText::new(" "), None)
            };
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let label = ui.add(Label::new(text).truncate());
                if let Some(h) = hover {
                    label.on_hover_text(h);
                }
            });
        });
    });
}

/// Two lines, always present: sizes with the change, then bits per pixel and score.
fn sizes(ui: &mut egui::Ui, src: Option<&Source>, res: Option<&Encoded>) {
    let big = |t: String| RichText::new(t).size(18.0);
    let percent_text = |t: String| RichText::new(t).size(24.0).strong();
    let bpp = |bytes: usize, w: u32, h: u32| bytes as f64 * 8.0 / (w as f64 * h as f64).max(1.0);
    let line = |ui: &mut egui::Ui, left: RichText, right: RichText| {
        ui.horizontal(|ui| {
            ui.label(left);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(right));
        });
    };
    let small = |t: String| RichText::new(t).small().weak();

    let Some(src) = src else {
        line(ui, big("–".into()).weak(), percent_text("–".into()).weak());
        ui.label(small(" ".into()));
        return;
    };
    let old = src.file_size;
    let old_bpp = bpp(old, src.image.width, src.image.height);
    let Some(res) = res else {
        let left = big(format!("{} → –", size_text(old)));
        line(ui, left, percent_text("–".into()).weak());
        ui.label(small(format!("{old_bpp:.2} bits per pixel")));
        return;
    };
    let new = res.bytes.len();
    let percent = (new as f64 / old.max(1) as f64 - 1.0) * 100.0;
    let color = match new.cmp(&old) {
        Ordering::Less => GREEN,
        Ordering::Equal => ui.visuals().text_color(),
        Ordering::Greater => RED,
    };
    let left = big(format!("{} → {}", size_text(old), size_text(new)));
    line(
        ui,
        left,
        percent_text(format!("{percent:+.1}%")).color(color),
    );
    let new_bpp = bpp(new, res.width, res.height);
    let score = res
        .score
        .map_or(String::new(), |v| format!("   score {v:.1}"));
    ui.label(small(format!(
        "{old_bpp:.2} → {new_bpp:.2} bits per pixel{score}"
    )))
    .on_hover_text(
        "Score: SSIMULACRA2 against the source. 100 identical, ~90 very hard to tell \
         apart, ~70 visible on close look, below 50 clearly degraded.",
    );
}

/// The settings of one side. Changes are noticed afterwards, by `Side::sync`.
fn side_settings(ui: &mut egui::Ui, side: &mut Side, src: Option<&Source>, show: bool) {
    // Some(4:4:4?) when the source is a JPEG that can be recompressed.
    let jpeg_444 = src
        .filter(|s| s.jpeg.is_some() && !side.resizes(s))
        .map(|s| s.jpeg_444);
    let last = side.last();
    format_ui(ui, &mut side.settings, jpeg_444, last, show);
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
