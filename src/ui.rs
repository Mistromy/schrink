//! Window contents: settings panel and size readout.
use crate::{
    codec::jxl,
    help,
    pixels::Source,
    viewer::{Mode, Viewer},
    worker::{Encoded, Event, Worker},
};
use eframe::egui::{self, Button, Color32, RichText, Slider};
use std::{
    cmp::Ordering,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const PANEL_WIDTH: f32 = 310.0;
const DEBOUNCE: Duration = Duration::from_millis(150);
const GREEN: Color32 = Color32::from_rgb(90, 200, 110);
/// From this effort on, encoding waits for a click.
const SLOW_EFFORT: u8 = 8;
const RED: Color32 = Color32::from_rgb(235, 95, 85);

pub struct App {
    viewer: Viewer,
    worker: Worker,
    settings: jxl::Settings,
    detailed_help: bool,
    source: Option<Arc<Source>>,
    result: Option<Encoded>,
    error: Option<String>,
    /// Results carrying an older id are ignored.
    job: u64,
    busy: bool,
    opening: bool,
    /// Waiting for the Encode button.
    needs_click: bool,
    started: Instant,
    changed_at: Option<Instant>,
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
            worker: Worker::new(cc.egui_ctx.clone(), limit),
            settings: jxl::Settings::default(),
            detailed_help: true,
            source: None,
            result: None,
            error: None,
            job: 0,
            busy: false,
            opening: false,
            needs_click: false,
            started: Instant::now(),
            changed_at: None,
        };
        // A file dropped onto the exe arrives as an argument.
        if let Some(path) = std::env::args_os().nth(1) {
            app.open(path.into());
        }
        Ok(app)
    }

    fn open(&mut self, path: PathBuf) {
        self.job += 1;
        self.busy = true;
        self.opening = true;
        self.needs_click = false;
        self.started = Instant::now();
        self.error = None;
        self.changed_at = None;
        self.worker.open(self.job, path);
    }

    /// Encodes now, or stops and waits for a click if it could take long.
    fn update(&mut self) {
        if self.settings.effort >= SLOW_EFFORT && self.source.is_some() {
            self.error = None;
            self.stop();
        } else {
            self.encode();
        }
    }

    fn stop(&mut self) {
        self.worker.cancel();
        self.job += 1; // ignores a result that is already on its way
        self.busy = false;
        self.needs_click = true;
        self.changed_at = None;
    }

    fn encode(&mut self) {
        let Some(src) = self.source.clone() else {
            return;
        };
        self.job += 1;
        self.busy = true;
        self.needs_click = false;
        self.changed_at = None;
        self.started = Instant::now();
        self.error = None;
        self.worker.encode(self.job, src, self.settings.clone());
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Opened(id, r) if id == self.job => {
                self.busy = false;
                self.opening = false;
                match r {
                    Ok(src) => {
                        self.viewer.set_original(&src.preview);
                        self.result = None;
                        self.source = Some(src);
                        self.update();
                    }
                    Err(e) => {
                        // Opening may have replaced a waiting encode of the old image.
                        self.update();
                        self.error = Some(e);
                    }
                }
            }
            Event::Encoded(id, r) if id == self.job => {
                self.busy = false;
                match r {
                    Ok(e) => {
                        self.viewer.set_result(&e.preview);
                        self.result = Some(e);
                    }
                    Err(e) => {
                        self.viewer.clear_result();
                        self.result = None;
                        self.error = Some(e);
                    }
                }
            }
            _ => {}
        }
    }

    fn save(&mut self) {
        let (Some(src), Some(res)) = (&self.source, &self.result) else {
            return;
        };
        let mut dialog = rfd::FileDialog::new().add_filter("JPEG XL", &["jxl"]);
        if let Some(name) = src.path.with_extension("jxl").file_name() {
            dialog = dialog.set_file_name(name.to_string_lossy());
        }
        if let Some(dir) = src.path.parent() {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.save_file()
            && let Err(e) = std::fs::write(&path, &res.bytes)
        {
            self.error = Some(format!("could not save: {e}"));
        }
    }

    fn panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        self.sizes(ui);
        ui.separator();

        ui.horizontal(|ui| {
            if ui.button("Open…").clicked()
                && let Some(path) = rfd::FileDialog::new().pick_file()
            {
                self.open(path);
            }
            let current = !self.busy && !self.needs_click && self.changed_at.is_none();
            let ready = self.result.is_some() && current;
            if ui.add_enabled(ready, Button::new("Save JXL…")).clicked() {
                self.save();
            }
        });
        self.status(ui);
        ui.separator();

        let before = self.settings.clone();
        let is_jpeg = self.source.as_ref().is_some_and(|s| s.jpeg.is_some());
        settings_ui(ui, &mut self.settings, is_jpeg, &mut self.detailed_help);
        if before != self.settings {
            self.changed_at = Some(Instant::now());
        }

        ui.separator();
        ui.label("Compare");
        ui.horizontal_wrapped(|ui| {
            let mode = &mut self.viewer.mode;
            ui.selectable_value(mode, Mode::Split, "Split");
            ui.selectable_value(mode, Mode::Original, "Original");
            ui.selectable_value(mode, Mode::Result, "Result");
            ui.selectable_value(mode, Mode::Difference, "Difference");
        });
        if self.viewer.mode == Mode::Difference {
            let gain = &mut self.viewer.gain;
            ui.add(Slider::new(gain, 1.0..=64.0).logarithmic(true).text("gain"));
            if is_jpeg && self.settings.recompress_jpeg {
                ui.weak("Differences here come from using two JPEG decoders, not from loss.");
            }
        }
        ui.weak("Hold Space: original. Scroll: zoom. Double-click: fit.");

        ui.separator();
        if let Some(e) = &self.error {
            ui.colored_label(RED, e.as_str());
        }
        if let Some(src) = &self.source {
            let i = &src.image;
            ui.weak(format!("{} × {}, {}-bit", i.width, i.height, i.bits));
            for note in &src.notes {
                ui.weak(note.as_str());
            }
            let zoom = self.viewer.zoom(ui.ctx().pixels_per_point());
            ui.weak(format!("Zoom {:.0}%", zoom * 100.0));
        }
        if let Some(r) = &self.result {
            ui.weak(format!("Encoded in {:.2} s", r.time.as_secs_f32()));
            if r.verified {
                ui.colored_label(GREEN, "Rebuilds the original JPEG exactly");
            }
        }
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        if self.busy {
            ui.horizontal(|ui| {
                ui.spinner();
                let what = if self.opening { "Opening" } else { "Encoding" };
                let seconds = self.started.elapsed().as_secs();
                ui.label(format!("{what}… {seconds} s"));
                if !self.opening && ui.button("Cancel").clicked() {
                    self.stop();
                }
            });
        } else if self.needs_click {
            ui.horizontal(|ui| {
                if ui.button("Encode").clicked() {
                    self.encode();
                }
                ui.weak(format!("effort {}", self.settings.effort));
            });
            if let Some(r) = &self.result {
                let old = r.settings.effort;
                ui.weak(format!("Still showing the previous result (effort {old})"));
            }
        }
    }

    fn sizes(&self, ui: &mut egui::Ui) {
        let Some(src) = &self.source else {
            ui.label(RichText::new("No image").size(20.0).weak());
            return;
        };
        let old = src.file_size;
        let Some(res) = &self.result else {
            ui.label(RichText::new(size_text(old)).size(20.0));
            ui.label(RichText::new("…").size(30.0));
            return;
        };
        let new = res.bytes.len();
        let percent = (new as f64 / old.max(1) as f64 - 1.0) * 100.0;
        let color = match new.cmp(&old) {
            Ordering::Less => GREEN,
            Ordering::Equal => ui.visuals().text_color(),
            Ordering::Greater => RED,
        };
        let sizes = format!("{} → {}", size_text(old), size_text(new));
        ui.label(RichText::new(sizes).size(20.0));
        let percent = RichText::new(format!("{percent:+.1}%")).size(30.0);
        ui.label(percent.strong().color(color));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        while let Some(event) = self.worker.poll() {
            self.handle(event);
        }
        let dropped = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.open(path);
        }

        egui::Panel::right("settings")
            .resizable(false)
            .exact_size(PANEL_WIDTH)
            .show(ui, |ui| {
                // A detached child: contents that are too wide get clipped. If they grew
                // the panel instead, egui would slide the image area over it.
                let rect = ui.available_rect_before_wrap();
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(&mut child, |ui| self.panel(ui));
            });
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewer.show(ui));

        // Wait until the settings stop changing.
        if let Some(t) = self.changed_at {
            let waited = t.elapsed();
            if waited < DEBOUNCE {
                ui.ctx().request_repaint_after(DEBOUNCE - waited);
            } else {
                self.changed_at = None;
                // While a file is opening, it will be encoded with these settings anyway.
                if !self.opening {
                    self.update();
                }
            }
        }
    }
}

fn settings_ui(ui: &mut egui::Ui, s: &mut jxl::Settings, is_jpeg: bool, detailed: &mut bool) {
    let tips = Tips {
        enabled: *detailed,
        left_of: ui.ctx().content_rect().right() - PANEL_WIDTH,
    };
    if is_jpeg {
        let text = "Recompress JPEG losslessly";
        tips.checkbox(ui, &mut s.recompress_jpeg, text, help::RECOMPRESS);
    }
    let recompress = is_jpeg && s.recompress_jpeg;
    if !recompress {
        tips.checkbox(ui, &mut s.lossless, "Lossless", help::LOSSLESS);
        if !s.lossless {
            let slider = Slider::new(&mut s.quality, 5.0..=100.0);
            let slider = slider.step_by(1.0).fixed_decimals(0);
            tips.slider(ui, slider, "quality", help::QUALITY);
            if s.is_lossless() {
                ui.weak("Quality 100 is lossless");
            }
        }
    }
    let effort = Slider::new(&mut s.effort, 1..=10);
    tips.slider(ui, effort, "effort", help::EFFORT);

    ui.collapsing("Advanced", |ui| {
        let threads = Slider::new(&mut s.threads, 0..=jxl::max_threads());
        tips.slider(ui, threads, "threads", help::THREADS);
        if recompress {
            tips.tri(ui, "LF smoothing", &mut s.lf_smoothing, help::LF_SMOOTHING);
            let brotli = Slider::new(&mut s.brotli, -1..=11);
            tips.slider(ui, brotli, "brotli", help::BROTLI);
        } else {
            let text = "Progressive";
            tips.checkbox(ui, &mut s.progressive, text, help::PROGRESSIVE);
            let speed = Slider::new(&mut s.decode_speed, 0..=4);
            tips.slider(ui, speed, "faster decoding", help::DECODE_SPEED);
            tips.tri(ui, "Patches", &mut s.patches, help::PATCHES);
            if !s.is_lossless() {
                tips.tri(ui, "Modular", &mut s.modular, help::MODULAR);
                tips.tri(ui, "Gaborish", &mut s.gaborish, help::GABORISH);
                let epf = Slider::new(&mut s.epf, -1..=3);
                tips.slider(ui, epf, "edge filter", help::EDGE_FILTER);
                let noise = Slider::new(&mut s.photon_noise, 0..=6400).step_by(100.0);
                tips.slider(ui, noise, "noise ISO", help::NOISE);
            }
        }
        ui.separator();
        ui.checkbox(detailed, "Explain settings on hover");
    });
}

/// Draws settings whose names explain themselves when hovered.
struct Tips {
    enabled: bool,
    left_of: f32,
}

impl Tips {
    fn name(&self, ui: &mut egui::Ui, name: &str, text: &str) {
        let resp = ui.add(egui::Label::new(name).selectable(false));
        help::attach(&resp, self.enabled, self.left_of, text);
    }

    fn slider(&self, ui: &mut egui::Ui, slider: Slider<'_>, name: &str, text: &str) {
        ui.horizontal(|ui| {
            ui.add(slider);
            self.name(ui, name, text);
        });
    }

    fn checkbox(&self, ui: &mut egui::Ui, on: &mut bool, name: &str, text: &str) {
        let resp = ui.checkbox(on, name);
        help::attach(&resp, self.enabled, self.left_of, text);
    }

    fn tri(&self, ui: &mut egui::Ui, name: &str, v: &mut i8, text: &str) {
        ui.horizontal(|ui| {
            ui.selectable_value(v, -1, "Auto");
            ui.selectable_value(v, 0, "Off");
            ui.selectable_value(v, 1, "On");
            self.name(ui, name, text);
        });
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
