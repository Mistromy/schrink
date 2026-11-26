//! Window contents: menu, the settings for each side, size readouts.
//! Lines never appear or vanish on their own: only your own clicks change the layout.
use crate::{
    codec,
    controls::{format_ui, gated, resize_ui},
    help,
    pixels::{Resize, Source},
    viewer::Viewer,
    worker::{Encoded, Event, Worker},
};
use eframe::egui::{self, Button, Color32, Label, RichText, Slider, Spinner};
use std::{
    cmp::Ordering,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const PANEL_WIDTH: f32 = 310.0;
const DEBOUNCE: Duration = Duration::from_millis(150);
const GREEN: Color32 = Color32::from_rgb(90, 200, 110);
const RED: Color32 = Color32::from_rgb(235, 95, 85);

/// Edit > Settings.
struct Prefs {
    /// Settings that do not apply are greyed out instead of hidden.
    show_unavailable: bool,
    help: help::Config,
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
        }
    }

    fn encode(&mut self, id: u64, src: &Arc<Source>) {
        self.job = id;
        self.busy = true;
        self.cancelled = false;
        self.changed_at = None;
        self.started = Instant::now();
        self.error = None;
        let (s, r) = (self.settings.clone(), self.resize.clone());
        self.worker.encode(id, src.clone(), s, r);
    }

    /// Stops the running encode but keeps showing the last result.
    fn cancel(&mut self) {
        self.worker.cancel();
        self.job = 0;
        self.busy = false;
        self.changed_at = None;
        self.cancelled = self.result.is_some();
    }

    /// Stops and forgets everything, for example when a new image is opened.
    fn reset(&mut self) {
        self.cancel();
        self.result = None;
        self.error = None;
        self.cancelled = false;
    }

    /// True when this event belonged to this side and was taken.
    fn take(&mut self, id: u64, r: Result<Encoded, String>) -> bool {
        if id != self.job {
            return false;
        }
        self.job = 0;
        self.busy = false;
        match r {
            Ok(e) => self.result = Some(e),
            Err(e) => {
                self.result = None;
                self.error = Some(e);
            }
        }
        true
    }

    fn preview(&self) -> Option<&crate::pixels::Preview> {
        self.result.as_ref().map(|r| &r.preview)
    }

    /// The result matches the settings and can be saved.
    fn current(&self) -> bool {
        self.result.is_some() && !self.busy && !self.cancelled && self.changed_at.is_none()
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

pub struct App {
    viewer: Viewer,
    right: Side,
    left: Side,
    /// The left settings panel is shown.
    left_open: bool,
    /// The left side shows a JXL instead of the original.
    left_encoded: bool,
    source: Option<Arc<Source>>,
    opening: Option<Instant>,
    open_job: u64,
    open_error: Option<String>,
    last_id: u64,
    prefs: Prefs,
    prefs_open: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self, String> {
        let rs = cc
            .wgpu_render_state
            .clone()
            .ok_or_else(|| "no GPU renderer available".to_owned())?;
        let limit = Viewer::texture_limit(&rs);
        let mut app = Self {
            viewer: Viewer::new(rs),
            right: Side::new(&cc.egui_ctx, limit),
            left: Side::new(&cc.egui_ctx, limit),
            left_open: false,
            left_encoded: true,
            source: None,
            opening: None,
            open_job: 0,
            open_error: None,
            last_id: 0,
            prefs: Prefs {
                show_unavailable: true,
                help: help::Config::default(),
            },
            prefs_open: false,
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
        if let Some(src) = &self.source {
            self.right.encode(id, src);
        }
    }

    fn encode_left(&mut self) {
        let id = self.next_id();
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
                self.viewer.set_original(&src.preview);
                let (w, h) = (src.image.width, src.image.height);
                self.left.resize.fit_to(w, h);
                self.right.resize.fit_to(w, h);
                self.source = Some(src);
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
                        self.viewer.set_right(self.right.preview());
                    }
                }
            }
        }
        while let Some(event) = self.left.worker.poll() {
            if let Event::Encoded(id, r) = event
                && self.left.take(id, r)
                && self.left_active()
            {
                self.viewer.set_left(self.left.preview());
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

    fn menu(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open…").clicked() {
                    self.pick_and_open();
                }
                let src = self.source.clone();
                let right = self.right.current();
                if ui.add_enabled(right, Button::new("Save right…")).clicked() {
                    save(src.as_deref(), &mut self.right);
                }
                let left = self.left_active() && self.left.current();
                if ui.add_enabled(left, Button::new("Save left…")).clicked() {
                    save(src.as_deref(), &mut self.left);
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                if ui.button("Settings…").clicked() {
                    self.prefs_open = true;
                }
            });
            ui.menu_button("View", |ui| {
                let mut open = self.left_open;
                if ui.checkbox(&mut open, "Left side settings").clicked() {
                    self.set_left_open(open);
                }
                if ui.button("Fit to window").clicked() {
                    self.viewer.fit();
                }
            });
        });
    }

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
                ui.weak("Not saved yet: these reset when the app restarts.");
            });
    }

    fn right_panel(&mut self, ui: &mut egui::Ui) {
        let show = self.prefs.show_unavailable;
        ui.add_space(4.0);
        header(ui, self.source.as_deref());
        ui.separator();
        sizes(ui, self.source.as_deref(), self.right.result.as_ref());
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button("Open…").clicked() {
                self.pick_and_open();
            }
            let ready = self.right.current();
            if ui.add_enabled(ready, Button::new("Save…")).clicked() {
                save(self.source.as_deref(), &mut self.right);
            }
        });
        status(ui, &mut self.right, self.opening);
        ui.separator();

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

    fn left_panel(&mut self, ui: &mut egui::Ui) {
        let show = self.prefs.show_unavailable;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.strong("Left side");
            if ui.button("Hide").clicked() {
                self.set_left_open(false);
            }
        });
        ui.separator();
        let result = self.left.result.as_ref().filter(|_| self.left_encoded);
        sizes(ui, self.source.as_deref(), result);
        ui.separator();

        let was = self.left_encoded;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.left_encoded, false, "Original");
            ui.selectable_value(&mut self.left_encoded, true, "Encoded");
            let ready = self.left_encoded && self.left.current();
            if ui.add_enabled(ready, Button::new("Save…")).clicked() {
                save(self.source.as_deref(), &mut self.left);
            }
        });
        if was != self.left_encoded {
            self.left_changed();
        }
        status(ui, &mut self.left, None);
        ui.separator();

        let src = self.source.clone();
        gated(ui, show, self.left_encoded, |ui| {
            side_settings(ui, &mut self.left, src.as_deref(), show);
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        help::configure(ui.ctx(), self.prefs.help);
        self.poll();
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.open(path);
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu(ui));
        egui::Panel::right("settings")
            .resizable(false)
            .exact_size(PANEL_WIDTH)
            .show(ui, |ui| fixed_width(ui, |ui| self.right_panel(ui)));
        if self.left_open {
            egui::Panel::left("left settings")
                .resizable(false)
                .exact_size(PANEL_WIDTH)
                .show(ui, |ui| fixed_width(ui, |ui| self.left_panel(ui)));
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

        let ctx = ui.ctx().clone();
        self.prefs_window(&ctx);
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

/// File name and size, two lines, always present. More details on hover.
fn header(ui: &mut egui::Ui, src: Option<&Source>) {
    let Some(src) = src else {
        ui.strong("No image");
        ui.weak("Open, paste or drop one");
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
    let i = &src.image;
    let mp = i.width as f64 * i.height as f64 / 1e6;
    let alpha = if i.channels == 4 { " · alpha" } else { "" };
    ui.weak(format!(
        "{} × {} · {mp:.1} MP · {}-bit{alpha}",
        i.width, i.height, i.bits
    ));
}

fn save(src: Option<&Source>, side: &mut Side) {
    let (Some(src), Some(res)) = (src, &side.result) else {
        return;
    };
    let ext = res.format.ext();
    let mut dialog = rfd::FileDialog::new().add_filter(res.format.name(), &[ext]);
    if let Some(name) = src.path.with_extension(ext).file_name() {
        dialog = dialog.set_file_name(name.to_string_lossy());
    }
    if let Some(dir) = src.path.parent() {
        dialog = dialog.set_directory(dir);
    }
    if let Some(path) = dialog.save_file()
        && let Err(e) = std::fs::write(&path, &res.bytes)
    {
        side.error = Some(format!("could not save: {e}"));
    }
}

/// One line, always present: spinner, Cancel, then what is happening.
fn status(ui: &mut egui::Ui, side: &mut Side, opening: Option<Instant>) {
    ui.horizontal(|ui| {
        ui.add_visible(side.busy || opening.is_some(), Spinner::new());
        if ui.add_enabled(side.busy, Button::new("Cancel")).clicked() {
            side.cancel();
        }
        let (text, hover) = if let Some(t) = opening {
            let text = format!("Opening… {} s", t.elapsed().as_secs());
            (RichText::new(text), None)
        } else if side.busy {
            let text = format!("Encoding… {} s", side.started.elapsed().as_secs());
            (RichText::new(text), None)
        } else if let Some(e) = &side.error {
            (RichText::new(e.as_str()).color(RED), Some(e.clone()))
        } else if side.cancelled {
            let text = "Cancelled, showing the previous result";
            (RichText::new(text).weak(), None)
        } else if let Some(r) = &side.result {
            let check = if r.verified {
                " · JPEG rebuilt ✔"
            } else {
                ""
            };
            let text = format!("Encoded in {:.2} s{check}", r.time.as_secs_f32());
            (RichText::new(text).weak(), None)
        } else {
            (RichText::new(""), None)
        };
        let label = ui.add(Label::new(text).truncate());
        if let Some(h) = hover {
            label.on_hover_text(h);
        }
    });
}

/// Three lines, always present.
fn sizes(ui: &mut egui::Ui, src: Option<&Source>, res: Option<&Encoded>) {
    let big = |t: String| RichText::new(t).size(20.0);
    let huge = |t: String| RichText::new(t).size(30.0).strong();
    let Some(src) = src else {
        ui.label(big("–".into()).weak());
        ui.label(huge("–".into()).weak());
        ui.label(" ");
        return;
    };
    let old = src.file_size;
    let bpp = |bytes: usize, w: u32, h: u32| bytes as f64 * 8.0 / (w as f64 * h as f64).max(1.0);
    let old_bpp = bpp(old, src.image.width, src.image.height);
    let Some(res) = res else {
        ui.label(big(size_text(old)));
        ui.label(huge("–".into()).weak());
        ui.weak(format!("{old_bpp:.2} bits per pixel"));
        return;
    };
    let new = res.bytes.len();
    let percent = (new as f64 / old.max(1) as f64 - 1.0) * 100.0;
    let color = match new.cmp(&old) {
        Ordering::Less => GREEN,
        Ordering::Equal => ui.visuals().text_color(),
        Ordering::Greater => RED,
    };
    ui.label(big(format!("{} → {}", size_text(old), size_text(new))));
    ui.label(huge(format!("{percent:+.1}%")).color(color));
    let new_bpp = bpp(new, res.width, res.height);
    ui.weak(format!("{old_bpp:.2} → {new_bpp:.2} bits per pixel"));
}

/// The settings of one side; marks the side as changed when they change.
fn side_settings(ui: &mut egui::Ui, side: &mut Side, src: Option<&Source>, show: bool) {
    let before = (side.settings.clone(), side.resize.clone());
    let is_jpeg = src.is_some_and(|s| s.jpeg.is_some());
    let resizes = src.is_some_and(|s| side.resizes(s));
    format_ui(ui, &mut side.settings, is_jpeg && !resizes, show);
    ui.separator();
    resize_ui(ui, &mut side.resize, src, show);
    if before != (side.settings.clone(), side.resize.clone()) {
        side.changed_at = Some(Instant::now());
    }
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
