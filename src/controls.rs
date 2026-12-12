//! The settings controls for every format, and resizing.
//! The main settings stay short, like Squoosh; everything else sits one click away in Advanced.
//! Right-clicking a setting puts it back to its default.
use crate::{
    codec::{self, Format, Target, avif, gif, jpeg, jxl, png, quant, webp},
    help,
    pixels::{Filter, Resize, Source, scale},
};
use eframe::egui::{
    self, Align, Button, ComboBox, DragValue, Label, Layout, PointerButton, Rect, RichText, Shape,
    Slider, SliderClamping, Stroke, TextEdit, emath::Numeric,
};
use std::ops::RangeInclusive;

/// Width of the sliders in Advanced, leaving room for value and name.
const SMALL_SLIDER: f32 = 120.0;

/// Whether a setting's row was right-clicked this frame.
pub struct Row(bool);

impl Row {
    fn of(ui: &egui::Ui, rect: Rect) -> Self {
        let right = ui.input(|i| i.pointer.button_clicked(PointerButton::Secondary));
        Self(right && ui.rect_contains_pointer(rect))
    }

    /// Puts `value` back to `default` when the row was right-clicked.
    pub fn reset<T>(self, value: &mut T, default: T) {
        if self.0 {
            *value = default;
        }
    }
}

/// What the last encode found, for the line with the mode.
#[derive(Clone, Copy, Default)]
pub struct Last {
    /// The quality a target search settled on.
    pub quality: Option<f32>,
    pub kb: Option<f32>,
    pub score: Option<f32>,
    /// Size of the source file.
    pub original_kb: Option<f32>,
    /// The smallest size these settings can reach, once a size target found it.
    pub floor_kb: Option<f32>,
    /// The last target could not be met.
    pub missed: bool,
}

/// Shows `add` normally, or greyed out (saying on hover what it `needs`), or not at all.
pub fn gated(
    ui: &mut egui::Ui,
    show_unavailable: bool,
    available: bool,
    needs: &str,
    add: impl FnOnce(&mut egui::Ui),
) {
    if available {
        add(ui);
    } else if show_unavailable {
        // Greyed out; resting on it says what it needs.
        ui.add_enabled_ui(false, add)
            .response
            .on_disabled_hover_text(format!("Needs {needs}"));
    }
}

/// Settings that belong to the one above: indented under it, and greyed out (or hidden)
/// while that one is off.
fn child(
    ui: &mut egui::Ui,
    show_unavailable: bool,
    available: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    if available || show_unavailable {
        ui.indent("child", |ui| {
            ui.add_enabled_ui(available, add);
        });
    }
}

/// A setting's name, which explains itself when the pointer rests on it.
pub fn name(ui: &mut egui::Ui, name: &str, text: &str) {
    let resp = ui.add(Label::new(name).selectable(false));
    help::attach(&resp, text);
}

/// A name followed by what Auto currently resolves to, in grey brackets.
fn name_auto(ui: &mut egui::Ui, label: &str, text: &str, auto: Option<String>) {
    ui.spacing_mut().item_spacing.x = 4.0;
    name(ui, label, text);
    if let Some(a) = auto {
        ui.label(RichText::new(format!("({a})")).weak());
    }
}

/// A slider without its value box; whole-number sliders with few steps get a notch per step.
fn notched<T: Numeric>(ui: &mut egui::Ui, value: &mut T, range: RangeInclusive<T>) {
    let (lo, hi) = (range.start().to_f64(), range.end().to_f64());
    let steps = (hi - lo).round() as usize;
    // Reserved first so the notches are drawn underneath the handle.
    let slot = ui.painter().add(Shape::Noop);
    let resp = ui.add(Slider::new(value, range).show_value(false));
    if T::INTEGRAL && (1..=16).contains(&steps) {
        // Matches egui's slider: the handle's centre travels inside the rect by height / 2.5.
        let rect = resp.rect;
        let inset = rect.height() / 2.5;
        let (x0, x1) = (rect.left() + inset, rect.right() - inset);
        let color = ui
            .visuals()
            .widgets
            .noninteractive
            .fg_stroke
            .color
            .gamma_multiply(0.6);
        let y = rect.center().y;
        let ticks = (0..=steps).map(|i| {
            let x = x0 + (x1 - x0) * i as f32 / steps as f32;
            let ends = [egui::pos2(x, y - 4.0), egui::pos2(x, y + 4.0)];
            Shape::line_segment(ends, Stroke::new(1.0, color))
        });
        ui.painter().set(slot, Shape::Vec(ticks.collect()));
    }
}

/// A full-width slider under its line.
fn wide(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) -> Rect {
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = ui.available_width() - 4.0;
        add(ui);
    })
    .response
    .rect
}

/// The main settings: name and value on one line, the slider across the panel below.
fn main_slider<T: Numeric>(
    ui: &mut egui::Ui,
    value: &mut T,
    range: RangeInclusive<T>,
    label: &str,
    text: &str,
) -> Row {
    ui.add_space(2.0);
    let top = ui
        .horizontal(|ui| {
            name(ui, label, text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(DragValue::new(value).range(range.clone()).max_decimals(2));
            });
        })
        .response
        .rect;
    let bottom = wide(ui, |ui| notched(ui, value, range));
    Row::of(ui, top.union(bottom))
}

/// What the top slider sets.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Quality,
    Lossless,
    Size,
    Score,
}

/// The top setting: a mode (your own quality, lossless, or a size or score to aim for)
/// with its value and slider. `lossless` is None for formats without a lossless mode.
/// Returns true in lossless mode.
#[allow(clippy::too_many_arguments)]
fn quality_ui<T: Numeric>(
    ui: &mut egui::Ui,
    target: &mut Target,
    lossless: Option<(&mut bool, &str)>,
    quality: &mut T,
    range: RangeInclusive<T>,
    default_quality: T,
    text: &str,
    last: Last,
) -> bool {
    let mut no_lossless = false;
    let (lossless, lossless_text) = match lossless {
        Some((l, t)) => (l, Some(t)),
        None => (&mut no_lossless, None),
    };
    let mode = match *target {
        _ if *lossless => Mode::Lossless,
        Target::Off => Mode::Quality,
        Target::Size(_) => Mode::Size,
        Target::Score(_) => Mode::Score,
    };
    let mut modes = vec![(Mode::Quality, "Quality")];
    if lossless_text.is_some() {
        modes.push((Mode::Lossless, "Lossless"));
    }
    modes.push((Mode::Size, "Size"));
    modes.push((Mode::Score, "Score"));

    ui.add_space(2.0);
    let mut chosen = mode;
    let top = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for &(m, l) in &modes {
            let button = ui.selectable_value(&mut chosen, m, l);
            let explain = match m {
                Mode::Quality => text,
                Mode::Lossless => lossless_text.unwrap_or(text),
                Mode::Size | Mode::Score => help::TARGET,
            };
            help::attach(&button, explain);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match target {
            Target::Size(kb) => {
                let value = DragValue::new(kb).range(1.0..=1_000_000.0).speed(1.0);
                ui.add(value.suffix(" kB").max_decimals(1));
            }
            Target::Score(v) => {
                let value = DragValue::new(v).range(0.0..=100.0).speed(0.2);
                ui.add(value.max_decimals(1));
            }
            Target::Off if !*lossless => {
                ui.add(DragValue::new(quality).range(range.clone()).max_decimals(1));
            }
            Target::Off => {}
        });
    });
    let mut rect = top.response.rect;
    match target {
        Target::Size(kb) => {
            // Up to the source file's size, down to the smallest size these settings
            // reach once that is known, else 1% of the source.
            let top = last.original_kb.unwrap_or(10_000.0).max(2.0);
            let bottom = last.floor_kb.unwrap_or(top / 100.0).clamp(1.0, top * 0.99);
            let slider = Slider::new(kb, bottom..=top)
                .logarithmic(true)
                .clamping(SliderClamping::Edits)
                .show_value(false);
            rect = rect.union(wide(ui, |ui| {
                ui.add(slider);
            }));
        }
        Target::Score(v) => {
            let slider = Slider::new(v, 30.0..=100.0)
                .step_by(0.5)
                .clamping(SliderClamping::Edits)
                .show_value(false);
            rect = rect.union(wide(ui, |ui| {
                ui.add(slider);
            }));
        }
        Target::Off if !*lossless => {
            rect = rect.union(wide(ui, |ui| notched(ui, quality, range)));
        }
        Target::Off => {}
    }
    if matches!(mode, Mode::Size | Mode::Score) {
        // What the search settled on; everything else stays as set.
        let found = last.quality.map_or("–".to_owned(), |q| format!("{q:.0}"));
        let line = ui.horizontal(|ui| {
            ui.weak(format!("found quality {found}"));
            if last.missed {
                ui.colored_label(egui::Color32::from_rgb(235, 95, 85), "target not reachable");
            }
        });
        rect = rect.union(line.response.rect);
    }

    if chosen != mode {
        *lossless = chosen == Mode::Lossless;
        *target = match chosen {
            Mode::Size => Target::Size(last.kb.map_or(100.0, f32::round).max(1.0)),
            Mode::Score => Target::Score(last.score.map_or(80.0, |s| (s * 2.0).round() / 2.0)),
            _ => Target::Off,
        };
        // Keep what the search found, so the result does not change.
        if chosen == Mode::Quality
            && let Some(q) = last.quality
        {
            *quality = T::from_f64(q as f64);
        }
    }
    if Row::of(ui, rect).0 {
        *lossless = false;
        *target = Target::Off;
        *quality = default_quality;
    }
    *lossless
}

/// Like `row`, for settings where -1 means Auto; `auto` is what that resolves to.
fn row_auto(
    ui: &mut egui::Ui,
    value: &mut i8,
    range: RangeInclusive<i8>,
    label: &str,
    text: &str,
    auto: Option<u8>,
) -> Row {
    let r = ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = SMALL_SLIDER;
        notched(ui, value, range.clone());
        ui.add(DragValue::new(value).range(range));
        let shown = auto.filter(|_| *value < 0).map(|a| a.to_string());
        name_auto(ui, label, text, shown);
    });
    Row::of(ui, r.response.rect)
}

/// An Advanced setting: short slider, value, name.
fn row<T: Numeric>(
    ui: &mut egui::Ui,
    value: &mut T,
    range: RangeInclusive<T>,
    label: &str,
    text: &str,
) -> Row {
    let r = ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = SMALL_SLIDER;
        notched(ui, value, range.clone());
        ui.add(DragValue::new(value).range(range).max_decimals(1));
        name(ui, label, text);
    });
    Row::of(ui, r.response.rect)
}

fn slider_row(ui: &mut egui::Ui, slider: Slider<'_>, label: &str, text: &str) -> Row {
    let r = ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = SMALL_SLIDER;
        ui.add(slider);
        name(ui, label, text);
    });
    Row::of(ui, r.response.rect)
}

fn checkbox(ui: &mut egui::Ui, on: &mut bool, label: &str, text: &str) -> Row {
    let resp = ui.checkbox(on, label);
    help::attach(&resp, text);
    Row::of(ui, resp.rect)
}

/// Auto / Off / On. When Auto is selected and its outcome is known, it follows the name.
fn tri(ui: &mut egui::Ui, label: &str, v: &mut i8, text: &str, auto: Option<bool>) -> Row {
    let r = ui.horizontal(|ui| {
        ui.selectable_value(v, -1, "Auto");
        ui.selectable_value(v, 0, "Off");
        ui.selectable_value(v, 1, "On");
        let shown = auto
            .filter(|_| *v == -1)
            .map(|on| if on { "on" } else { "off" }.to_owned());
        name_auto(ui, label, text, shown);
    });
    Row::of(ui, r.response.rect)
}

/// A drop-down list of `options` as (value, label).
fn choice<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
    label: &str,
    text: &str,
) -> Row {
    let current = options
        .iter()
        .find(|(v, _)| v == value)
        .map_or("", |(_, l)| *l);
    let r = ui.horizontal(|ui| {
        ComboBox::from_id_salt(label)
            .selected_text(current)
            .show_ui(ui, |ui| {
                for &(v, l) in options {
                    ui.selectable_value(value, v, l);
                }
            });
        name(ui, label, text);
    });
    Row::of(ui, r.response.rect)
}

/// A checkbox that turns on a separate value, which otherwise follows `fallback`.
fn optional_value(
    ui: &mut egui::Ui,
    value: &mut Option<u8>,
    fallback: u8,
    label: &str,
    text: &str,
) -> Row {
    let mut on = value.is_some();
    let first = checkbox(ui, &mut on, &format!("Separate {label}"), text);
    if on != value.is_some() {
        *value = on.then_some(fallback);
    }
    let mut second = false;
    if let Some(v) = value {
        ui.indent("child", |ui| second = row(ui, v, 0..=100, label, text).0);
    }
    Row(first.0 || second)
}

fn threads(ui: &mut egui::Ui, threads: &mut usize) {
    row(
        ui,
        threads,
        0..=jxl::max_threads(),
        "threads",
        help::THREADS,
    )
    .reset(threads, 0);
}

/// Format picker and that format's settings. `original`: the source's format.
/// `jpeg_444`: Some when the source is a JPEG that is not resized, so it can be recompressed;
/// true when that JPEG is 4:4:4 or greyscale.
pub fn format_ui(
    ui: &mut egui::Ui,
    s: &mut codec::Settings,
    jpeg_444: Option<bool>,
    original: Option<Format>,
    last: Last,
    show: bool,
) {
    if s.keep_format
        && let Some(f) = original
    {
        s.format = f;
    }
    let original_label = match original {
        Some(f) => format!("Original ({})", f.name()),
        None => "Original".to_owned(),
    };
    let current = if s.keep_format {
        original_label.clone()
    } else {
        s.format.name().to_owned()
    };
    let row = ui.horizontal(|ui| {
        let combo = ComboBox::from_id_salt("format")
            .selected_text(current)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(s.keep_format, &original_label)
                    .clicked()
                {
                    s.keep_format = true;
                    if let Some(f) = original {
                        s.format = f;
                    }
                }
                for &f in &Format::ALL {
                    let on = !s.keep_format && s.format == f;
                    if ui.selectable_label(on, f.name()).clicked() {
                        s.keep_format = false;
                        s.format = f;
                    }
                }
            });
        help::attach(&combo.response, help::FORMAT);
        let reset = Row::of(ui, combo.response.rect).0;
        // Rarely needed, so it sits small next to the picker instead of among the settings.
        if s.format == Format::Webp {
            let d = webp::Settings::default();
            checkbox(ui, &mut s.webp.discord, "Discord", help::WEBP_DISCORD)
                .reset(&mut s.webp.discord, d.discord);
            if s.webp.discord {
                checkbox(
                    ui,
                    &mut s.webp.discord_invert,
                    "Invert",
                    help::WEBP_DISCORD_INVERT,
                )
                .reset(&mut s.webp.discord_invert, d.discord_invert);
            }
        }
        reset
    });
    if row.inner {
        s.keep_format = false;
        s.format = Format::Webp;
    }
    let t = &mut s.target;
    match s.format {
        Format::Jxl => jxl_ui(ui, &mut s.jxl, t, &mut s.threads, jpeg_444, last, show),
        Format::Avif => avif_ui(ui, &mut s.avif, t, &mut s.threads, last, show),
        Format::Webp => webp_ui(ui, &mut s.webp, t, last, show),
        Format::Jpeg => jpeg_ui(ui, &mut s.jpeg, t, jpeg_444.is_some(), last, show),
        Format::Png => png_ui(ui, &mut s.png, show),
        Format::Gif => gif_ui(ui, &mut s.gif, show),
    }
}

/// Palette settings, shared by PNG palette reduction and GIF.
fn palette_ui(ui: &mut egui::Ui, p: &mut quant::Palette, show: bool) {
    let d = quant::Palette::default();
    main_slider(ui, &mut p.colors, 2..=256, "colours", help::PALETTE_COLORS)
        .reset(&mut p.colors, d.colors);
    main_slider(ui, &mut p.dither, 0.0..=1.0, "dithering", help::PNG_DITHER)
        .reset(&mut p.dither, d.dither);
    pinned_colors(ui, &mut p.fixed);
    let _ = show;
    ui.collapsing("Palette", |ui| {
        row(
            ui,
            &mut p.quality_max,
            1..=100,
            "target quality",
            help::PALETTE_QUALITY,
        )
        .reset(&mut p.quality_max, d.quality_max);
        row(
            ui,
            &mut p.quality_min,
            0..=100,
            "minimum quality",
            help::PALETTE_QUALITY,
        )
        .reset(&mut p.quality_min, d.quality_min);
        row(ui, &mut p.speed, 1..=10, "speed", help::PALETTE_SPEED).reset(&mut p.speed, d.speed);
        row(
            ui,
            &mut p.posterize,
            0..=4,
            "posterise",
            help::PALETTE_POSTERIZE,
        )
        .reset(&mut p.posterize, d.posterize);
    });
}

/// Colours that must be in the palette: a picker and a hex box each.
fn pinned_colors(ui: &mut egui::Ui, fixed: &mut Vec<[u8; 4]>) {
    let line = ui.horizontal(|ui| {
        name(ui, "pinned colours", help::PALETTE_PINNED);
        if ui.small_button("Add").clicked() && fixed.len() < 256 {
            fixed.push([255, 255, 255, 255]);
        }
    });
    if Row::of(ui, line.response.rect).0 {
        fixed.clear();
    }
    let mut remove = None;
    let picked =
        ui.data(|d| d.get_temp::<(egui::Id, [u8; 4])>(egui::Id::unique(EYEDROPPER_RESULT)));
    for (i, c) in fixed.iter_mut().enumerate() {
        let id = ui.make_persistent_id(("pinned", i));
        // A colour picked from the image for this row.
        if let Some((target, rgba)) = picked
            && target == id
        {
            *c = rgba;
            ui.data_mut(|d| d.remove::<(egui::Id, [u8; 4])>(egui::Id::unique(EYEDROPPER_RESULT)));
        }
        ui.horizontal(|ui| {
            eyedropper_button(ui, id);
            color_swatch(ui, c, id);
            // The text being typed is kept between frames until it is a valid colour.
            let mut text = ui
                .data_mut(|d| d.get_temp::<String>(id))
                .unwrap_or_else(|| quant::to_hex(*c));
            let edit = ui.add(TextEdit::singleline(&mut text).desired_width(80.0));
            if edit.changed()
                && let Some(v) = quant::parse_hex(&text)
            {
                *c = v;
            }
            if !edit.has_focus() {
                text = quant::to_hex(*c);
            }
            ui.data_mut(|d| d.insert_temp(id, text));
            if ui.small_button("Remove").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        fixed.remove(i);
    }
}

/// Temp data key: the id of the pinned colour waiting for a colour from the image.
pub const EYEDROPPER: &str = "eyedropper";
/// Temp data key: (that id, the colour picked), for the row to take.
pub const EYEDROPPER_RESULT: &str = "eyedropper result";

/// Starts or stops picking a colour from the image for the row `id`.
fn eyedropper_button(ui: &mut egui::Ui, id: egui::Id) {
    let key = egui::Id::unique(EYEDROPPER);
    let picking = ui.data(|d| d.get_temp::<egui::Id>(key)) == Some(id);
    let side = ui.spacing().interact_size.y;
    let button = ui
        .add_sized(egui::vec2(side, side), Button::new("").selected(picking))
        .on_hover_text("Pick this colour from the original image. Esc cancels.");
    let color = ui.visuals().text_color();
    let c = button.rect.center();
    let painter = ui.painter();
    // A pipette: the tube from bottom left, the bulb top right.
    painter.line_segment(
        [c + egui::vec2(-4.5, 4.5), c + egui::vec2(1.5, -1.5)],
        Stroke::new(2.0, color),
    );
    painter.circle_filled(c + egui::vec2(3.0, -3.0), 2.6, color);
    if button.clicked() {
        ui.data_mut(|d| {
            if picking {
                d.remove::<egui::Id>(key);
            } else {
                d.insert_temp(key, id);
            }
        });
    }
}

/// A small colour swatch that opens egui's colour picker, smaller than egui's own popup,
/// with an eyedropper button inside.
fn color_swatch(ui: &mut egui::Ui, c: &mut [u8; 4], id: egui::Id) {
    use egui::color_picker::{Alpha, color_picker_color32, show_color_at};
    let popup_id = id.with("picker");
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let color = egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
    let size = egui::vec2(26.0, ui.spacing().interact_size.y);
    let (rect, swatch) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.style().interact_selectable(&swatch, open);
    let inner = rect.shrink(2.0);
    show_color_at(ui.painter(), color, inner);
    ui.painter().rect_stroke(
        inner.expand(1.0),
        2.0,
        visuals.bg_stroke,
        egui::StrokeKind::Outside,
    );
    let swatch = swatch.on_hover_text("Click to edit the colour");
    egui::Popup::menu(&swatch)
        .id(popup_id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            // egui's own popup is 275 wide, and the marker circle grows with it.
            ui.spacing_mut().slider_width = 170.0;
            let mut edited = color;
            if color_picker_color32(ui, &mut edited, Alpha::OnlyBlend) {
                *c = edited.to_srgba_unmultiplied();
            }
            ui.horizontal(|ui| {
                eyedropper_button(ui, id);
                ui.weak("Pick from the image");
            });
        });
}

fn gif_ui(ui: &mut egui::Ui, s: &mut gif::Settings, show: bool) {
    palette_ui(ui, &mut s.palette, show);
}

fn jxl_ui(
    ui: &mut egui::Ui,
    s: &mut jxl::Settings,
    target: &mut Target,
    threads_: &mut usize,
    jpeg_444: Option<bool>,
    last: Last,
    show: bool,
) {
    let d = jxl::Settings::default();
    let jpeg_src = jpeg_444.is_some();
    let recompress = jpeg_src && s.recompress_jpeg;
    gated(ui, show, jpeg_src, "a JPEG source, not resized", |ui| {
        let label = "Recompress JPEG losslessly";
        if jpeg_src {
            checkbox(ui, &mut s.recompress_jpeg, label, help::RECOMPRESS)
                .reset(&mut s.recompress_jpeg, d.recompress_jpeg);
        } else {
            // Not possible here, so show it off rather than the remembered choice.
            checkbox(ui, &mut false, label, help::RECOMPRESS);
        }
    });
    gated(ui, show, !recompress, "recompression off", |ui| {
        let lossless = Some((&mut s.lossless, help::LOSSLESS));
        let (q, dq) = (&mut s.quality, d.quality);
        quality_ui(ui, target, lossless, q, 5.0..=99.0, dq, help::QUALITY, last);
    });
    main_slider(ui, &mut s.effort, 1..=10, "effort", help::EFFORT).reset(&mut s.effort, d.effort);

    ui.collapsing("Advanced", |ui| {
        threads(ui, threads_);
        gated(ui, show, recompress, "JPEG recompression", |ui| {
            // libjxl turns it on for 4:4:4 and greyscale JPEGs (enc_frame.cc).
            let lfs = jpeg_444;
            tri(
                ui,
                "LF smoothing",
                &mut s.lf_smoothing,
                help::LF_SMOOTHING,
                lfs,
            )
            .reset(&mut s.lf_smoothing, d.lf_smoothing);
            row(ui, &mut s.brotli, -1..=11, "brotli", help::BROTLI).reset(&mut s.brotli, d.brotli);
        });
        gated(ui, show, !recompress, "recompression off", |ui| {
            checkbox(ui, &mut s.progressive, "Progressive", help::PROGRESSIVE)
                .reset(&mut s.progressive, d.progressive);
            row(
                ui,
                &mut s.decode_speed,
                0..=4,
                "faster decoding",
                help::DECODE_SPEED,
            )
            .reset(&mut s.decode_speed, d.decode_speed);
            // Decided by analysing the image while encoding; libjxl does not report it.
            tri(ui, "Patches", &mut s.patches, help::PATCHES, None)
                .reset(&mut s.patches, d.patches);
        });
        let lossy = !recompress && !s.is_lossless();
        gated(ui, show, lossy, "lossy mode", |ui| {
            tri(ui, "Modular", &mut s.modular, help::MODULAR, Some(false))
                .reset(&mut s.modular, d.modular);
            let gab = Some(s.auto_gaborish());
            tri(ui, "Gaborish", &mut s.gaborish, help::GABORISH, gab)
                .reset(&mut s.gaborish, d.gaborish);
            let epf = Some(s.auto_epf());
            row_auto(
                ui,
                &mut s.epf,
                -1..=3,
                "edge filter",
                help::EDGE_FILTER,
                epf,
            )
            .reset(&mut s.epf, d.epf);
            let noise = Slider::new(&mut s.photon_noise, 0..=6400).step_by(100.0);
            slider_row(ui, noise, "noise ISO", help::NOISE)
                .reset(&mut s.photon_noise, d.photon_noise);
        });
        gated(ui, show, !recompress, "recompression off", |ui| {
            ui.collapsing("Expert", |ui| jxl_expert(ui, s, &d, show, lossy));
        });
    });
}

fn jxl_expert(
    ui: &mut egui::Ui,
    s: &mut jxl::Settings,
    d: &jxl::Settings,
    show: bool,
    lossy: bool,
) {
    let text = help::JXL_EXPERT;
    gated(ui, show, lossy, "lossy mode", |ui| {
        let mut on = s.alpha_quality.is_some();
        checkbox(
            ui,
            &mut on,
            "Separate transparency quality",
            help::JXL_ALPHA,
        )
        .reset(&mut on, false);
        if on != s.alpha_quality.is_some() {
            s.alpha_quality = on.then_some(s.quality);
        }
        if let Some(q) = &mut s.alpha_quality {
            child(ui, show, true, |ui| {
                row(ui, q, 5.0..=100.0, "transparency quality", help::JXL_ALPHA);
            });
        }
    });
    let sizes = [
        (-1, "Auto"),
        (1, "Full"),
        (2, "1/2"),
        (4, "1/4"),
        (8, "1/8"),
    ];
    choice(
        ui,
        &mut s.resampling,
        &sizes,
        "stored size",
        help::JXL_RESAMPLING,
    )
    .reset(&mut s.resampling, d.resampling);
    tri(
        ui,
        "Keep hidden colours",
        &mut s.keep_invisible,
        help::JXL_INVISIBLE,
        None,
    )
    .reset(&mut s.keep_invisible, d.keep_invisible);
    let orders = [(-1, "Default"), (0, "Top to bottom"), (1, "Centre first")];
    choice(
        ui,
        &mut s.center_first,
        &orders,
        "loading order",
        help::JXL_ORDER,
    )
    .reset(&mut s.center_first, d.center_first);
    let transforms = [(-1, "Default"), (0, "XYB"), (1, "None (RGB)"), (2, "YCbCr")];
    choice(
        ui,
        &mut s.color_transform,
        &transforms,
        "colour transform",
        help::JXL_TRANSFORM,
    )
    .reset(&mut s.color_transform, d.color_transform);
    checkbox(
        ui,
        &mut s.no_perceptual,
        "No perceptual tuning",
        help::JXL_PERCEPTUAL,
    )
    .reset(&mut s.no_perceptual, d.no_perceptual);
    let buffering = [
        (-1, "Default"),
        (0, "Whole image"),
        (1, "Less"),
        (2, "Even less"),
        (3, "Least"),
    ];
    choice(
        ui,
        &mut s.buffering,
        &buffering,
        "memory use",
        help::JXL_BUFFERING,
    )
    .reset(&mut s.buffering, d.buffering);
    ui.separator();
    ui.weak("Lossless and Modular mode:");
    let predictors = [
        (-1, "Default"),
        (0, "Zero"),
        (1, "Left"),
        (2, "Top"),
        (3, "Average"),
        (4, "Select"),
        (5, "Gradient"),
        (6, "Weighted"),
        (7, "Top right"),
        (8, "Top left"),
        (9, "Left left"),
        (10, "Average 1"),
        (11, "Average 2"),
        (12, "Average 3"),
        (13, "Top top"),
        (14, "Gradient + weighted"),
        (15, "All (slowest)"),
    ];
    choice(
        ui,
        &mut s.predictor,
        &predictors,
        "predictor",
        help::JXL_PREDICTOR,
    )
    .reset(&mut s.predictor, d.predictor);
    row_auto(
        ui,
        &mut s.tree_learning,
        -1..=100,
        "tree learning %",
        help::JXL_TREE,
        None,
    )
    .reset(&mut s.tree_learning, d.tree_learning);
    let groups = [
        (-1, "Default"),
        (0, "128"),
        (1, "256"),
        (2, "512"),
        (3, "1024"),
    ];
    choice(ui, &mut s.group_size, &groups, "group size", text)
        .reset(&mut s.group_size, d.group_size);
    row(
        ui,
        &mut s.palette_colors,
        -1..=1024,
        "palette colours",
        help::JXL_PALETTE,
    )
    .reset(&mut s.palette_colors, d.palette_colors);
    tri(
        ui,
        "Lossy palette",
        &mut s.lossy_palette,
        help::JXL_PALETTE,
        None,
    )
    .reset(&mut s.lossy_palette, d.lossy_palette);
    row_auto(
        ui,
        &mut s.channel_colors_global,
        -1..=100,
        "channel palette %",
        help::JXL_PALETTE,
        None,
    )
    .reset(&mut s.channel_colors_global, d.channel_colors_global);
    row_auto(
        ui,
        &mut s.channel_colors_group,
        -1..=100,
        "group channel palette %",
        help::JXL_PALETTE,
        None,
    )
    .reset(&mut s.channel_colors_group, d.channel_colors_group);
    row_auto(
        ui,
        &mut s.modular_colorspace,
        -1..=41,
        "colour transform (RCT)",
        text,
        None,
    )
    .reset(&mut s.modular_colorspace, d.modular_colorspace);
    row_auto(
        ui,
        &mut s.prev_channels,
        -1..=11,
        "previous channels",
        text,
        None,
    )
    .reset(&mut s.prev_channels, d.prev_channels);
}

fn avif_ui(
    ui: &mut egui::Ui,
    s: &mut avif::Settings,
    target: &mut Target,
    threads_: &mut usize,
    last: Last,
    show: bool,
) {
    let d = avif::Settings::default();
    let lossless = Some((&mut s.lossless, help::AVIF_LOSSLESS));
    let (q, dq) = (&mut s.quality, d.quality);
    quality_ui(
        ui,
        target,
        lossless,
        q,
        0..=100,
        dq,
        help::AVIF_QUALITY,
        last,
    );
    main_slider(ui, &mut s.speed, 0..=10, "speed", help::AVIF_SPEED).reset(&mut s.speed, d.speed);

    ui.collapsing("Advanced", |ui| {
        threads(ui, threads_);
        let encoders = [
            (avif::Encoder::Auto, "Auto"),
            (avif::Encoder::Svt, "SVT-AV1"),
            (avif::Encoder::Aom, "libaom"),
        ];
        choice(ui, &mut s.encoder, &encoders, "encoder", help::AVIF_ENCODER)
            .reset(&mut s.encoder, d.encoder);
        let svt = s.resolved_encoder() == avif::Encoder::Svt;
        ui.weak(if svt { "Using SVT-AV1" } else { "Using libaom" });

        let lossy = !s.lossless;
        gated(ui, show, lossy, "lossless off", |ui| {
            let modes = [
                (avif::Subsampling::S420, "4:2:0"),
                (avif::Subsampling::S422, "4:2:2"),
                (avif::Subsampling::S444, "4:4:4"),
                (avif::Subsampling::S400, "4:0:0 grey"),
            ];
            choice(ui, &mut s.subsampling, &modes, "chroma", help::AVIF_CHROMA)
                .reset(&mut s.subsampling, d.subsampling);
            let quality = s.quality;
            let alpha = &mut s.quality_alpha;
            optional_value(ui, alpha, quality, "alpha quality", help::AVIF_ALPHA)
                .reset(alpha, d.quality_alpha);
        });
        let depths = [(8, "8-bit"), (10, "10-bit"), (12, "12-bit")];
        choice(ui, &mut s.depth, &depths, "bit depth", help::AVIF_DEPTH)
            .reset(&mut s.depth, d.depth);
        gated(ui, show, !s.lossless, "lossless off", |ui| {
            checkbox(ui, &mut s.limited_range, "Limited range", help::AVIF_RANGE)
                .reset(&mut s.limited_range, d.limited_range);
        });
        let sharp_ok = lossy && s.subsampling == avif::Subsampling::S420;
        gated(ui, show, sharp_ok, "lossy 4:2:0", |ui| {
            checkbox(ui, &mut s.sharp_yuv, "Sharp YUV", help::SHARP_YUV)
                .reset(&mut s.sharp_yuv, d.sharp_yuv);
        });

        ui.separator();
        gated(ui, show, lossy, "lossless off", |ui| {
            let mut tunes = vec![
                (avif::Tune::Default, "Default"),
                (avif::Tune::Iq, "IQ (image quality)"),
                (avif::Tune::Ssim, "SSIM"),
                (avif::Tune::Psnr, "PSNR"),
            ];
            if svt {
                tunes.push((avif::Tune::MsSsim, "MS-SSIM"));
                tunes.push((avif::Tune::VisualQuality, "Visual quality"));
            }
            choice(ui, &mut s.tune, &tunes, "tune", help::AVIF_TUNE).reset(&mut s.tune, d.tune);
            row(
                ui,
                &mut s.sharpness,
                0..=7,
                "sharpness",
                help::AVIF_SHARPNESS,
            )
            .reset(&mut s.sharpness, d.sharpness);
            row(
                ui,
                &mut s.grain,
                0..=50,
                "noise synthesis",
                help::AVIF_GRAIN,
            )
            .reset(&mut s.grain, d.grain);
            child(ui, show, s.grain > 0, |ui| {
                let text = "Remove original noise first";
                checkbox(ui, &mut s.grain_denoise, text, help::AVIF_GRAIN_DENOISE)
                    .reset(&mut s.grain_denoise, d.grain_denoise);
            });
            checkbox(
                ui,
                &mut s.quant_matrices,
                "Quantisation matrices",
                help::AVIF_QM,
            )
            .reset(&mut s.quant_matrices, d.quant_matrices);
            child(ui, show, s.quant_matrices, |ui| {
                row(ui, &mut s.qm_min, 0..=15, "QM min", help::AVIF_QM)
                    .reset(&mut s.qm_min, d.qm_min);
                row(ui, &mut s.qm_max, 0..=15, "QM max", help::AVIF_QM)
                    .reset(&mut s.qm_max, d.qm_max);
            });
        });
        gated(ui, show, svt, "SVT-AV1", |ui| {
            let text = help::AVIF_VARIANCE_BOOST;
            checkbox(ui, &mut s.variance_boost, "Variance boost", text)
                .reset(&mut s.variance_boost, d.variance_boost);
            child(ui, show, s.variance_boost, |ui| {
                row(ui, &mut s.variance_strength, 1..=4, "boost strength", text)
                    .reset(&mut s.variance_strength, d.variance_strength);
                row(ui, &mut s.variance_octile, 1..=8, "boost octile", text)
                    .reset(&mut s.variance_octile, d.variance_octile);
            });
        });
        gated(ui, show, !svt && lossy, "libaom, lossy", |ui| {
            let text = help::AVIF_CHROMA_DELTAQ;
            checkbox(ui, &mut s.chroma_deltaq, "Chroma delta Q", text)
                .reset(&mut s.chroma_deltaq, d.chroma_deltaq);
            let modes = [
                (-1, "Default"),
                (0, "Off"),
                (1, "Variance"),
                (2, "Complexity"),
                (3, "Cyclic refresh"),
            ];
            choice(
                ui,
                &mut s.aq_mode,
                &modes,
                "adaptive quantisation",
                help::AVIF_AQ,
            )
            .reset(&mut s.aq_mode, d.aq_mode);
        });

        ui.separator();
        checkbox(
            ui,
            &mut s.auto_tiling,
            "Automatic tiling",
            help::AVIF_TILING,
        )
        .reset(&mut s.auto_tiling, d.auto_tiling);
        child(ui, show, !s.auto_tiling, |ui| {
            row(
                ui,
                &mut s.tile_rows_log2,
                0..=6,
                "tile rows (log2)",
                help::AVIF_TILING,
            )
            .reset(&mut s.tile_rows_log2, d.tile_rows_log2);
            row(
                ui,
                &mut s.tile_cols_log2,
                0..=6,
                "tile columns (log2)",
                help::AVIF_TILING,
            )
            .reset(&mut s.tile_cols_log2, d.tile_cols_log2);
        });

        name(ui, "Extra encoder options", help::AVIF_EXTRA);
        let hint = if svt {
            "e.g. enable-cdef=0"
        } else {
            "e.g. deltaq-mode=3"
        };
        ui.add(
            TextEdit::multiline(&mut s.extra)
                .hint_text(hint)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
    });
}

fn webp_ui(ui: &mut egui::Ui, s: &mut webp::Settings, target: &mut Target, last: Last, show: bool) {
    let d = webp::Settings::default();
    let lossless = Some((&mut s.lossless, help::WEBP_LOSSLESS));
    let (q, dq) = (&mut s.quality, d.quality);
    if quality_ui(
        ui,
        target,
        lossless,
        q,
        0.0..=100.0,
        dq,
        help::WEBP_QUALITY,
        last,
    ) {
        // In lossless mode, libwebp reads the quality as compression effort.
        let text = help::WEBP_QUALITY;
        main_slider(ui, &mut s.quality, 0.0..=100.0, "lossless effort", text)
            .reset(&mut s.quality, d.quality);
    }
    main_slider(ui, &mut s.method, 0..=6, "effort", help::WEBP_METHOD)
        .reset(&mut s.method, d.method);

    ui.collapsing("Advanced", |ui| {
        checkbox(
            ui,
            &mut s.multithreaded,
            "Use a second thread",
            help::WEBP_THREADS,
        )
        .reset(&mut s.multithreaded, d.multithreaded);
        checkbox(ui, &mut s.low_memory, "Low memory", help::WEBP_LOW_MEMORY)
            .reset(&mut s.low_memory, d.low_memory);
        checkbox(ui, &mut s.exact, "Keep hidden colours", help::WEBP_EXACT)
            .reset(&mut s.exact, d.exact);
        gated(ui, show, s.lossless, "lossless on", |ui| {
            let text = help::WEBP_NEAR_LOSSLESS;
            row(ui, &mut s.near_lossless, 0..=100, "near-lossless", text)
                .reset(&mut s.near_lossless, d.near_lossless);
        });
        gated(ui, show, !s.lossless, "lossless off", |ui| {
            let hints = [
                (webp::Hint::Default, "Default"),
                (webp::Hint::Photo, "Photo"),
                (webp::Hint::Picture, "Picture (indoor)"),
                (webp::Hint::Graph, "Graphic"),
            ];
            choice(ui, &mut s.hint, &hints, "content", help::WEBP_HINT).reset(&mut s.hint, d.hint);
            checkbox(ui, &mut s.sharp_yuv, "Sharp YUV", help::SHARP_YUV)
                .reset(&mut s.sharp_yuv, d.sharp_yuv);
            row(ui, &mut s.sns, 0..=100, "noise shaping", help::WEBP_SNS).reset(&mut s.sns, d.sns);
            checkbox(ui, &mut s.autofilter, "Auto filter", help::WEBP_FILTER)
                .reset(&mut s.autofilter, d.autofilter);
            child(ui, show, !s.autofilter, |ui| {
                row(
                    ui,
                    &mut s.filter_strength,
                    0..=100,
                    "filter strength",
                    help::WEBP_FILTER,
                )
                .reset(&mut s.filter_strength, d.filter_strength);
            });
            row(
                ui,
                &mut s.sharpness,
                0..=7,
                "filter sharpness",
                help::WEBP_FILTER,
            )
            .reset(&mut s.sharpness, d.sharpness);
            checkbox(ui, &mut s.strong_filter, "Strong filter", help::WEBP_FILTER)
                .reset(&mut s.strong_filter, d.strong_filter);
            let modes = [(0, "Off"), (1, "Segment smoothing"), (2, "Dithering")];
            let text = help::WEBP_PREPROCESSING;
            choice(ui, &mut s.preprocessing, &modes, "preprocessing", text)
                .reset(&mut s.preprocessing, d.preprocessing);
            row(ui, &mut s.segments, 1..=4, "segments", help::WEBP_SEGMENTS)
                .reset(&mut s.segments, d.segments);
            row(
                ui,
                &mut s.partitions,
                0..=3,
                "partitions",
                help::WEBP_PARTITIONS,
            )
            .reset(&mut s.partitions, d.partitions);
            row(
                ui,
                &mut s.partition_limit,
                0..=100,
                "partition limit",
                help::WEBP_PARTITION_LIMIT,
            )
            .reset(&mut s.partition_limit, d.partition_limit);
            row(ui, &mut s.qmin, 0..=100, "min quality", help::WEBP_QRANGE)
                .reset(&mut s.qmin, d.qmin);
            row(ui, &mut s.qmax, 0..=100, "max quality", help::WEBP_QRANGE)
                .reset(&mut s.qmax, d.qmax);
            ui.separator();
            row(ui, &mut s.passes, 1..=10, "passes", help::WEBP_PASSES)
                .reset(&mut s.passes, d.passes);
            let r = ui.horizontal(|ui| {
                ui.add(
                    DragValue::new(&mut s.target_kb)
                        .range(0..=100_000)
                        .suffix(" kB"),
                );
                name(ui, "libwebp target size", help::WEBP_TARGET);
            });
            Row::of(ui, r.response.rect).reset(&mut s.target_kb, d.target_kb);
            let r = ui.horizontal(|ui| {
                ui.add(
                    DragValue::new(&mut s.target_psnr)
                        .range(0.0..=99.0)
                        .suffix(" dB"),
                );
                name(ui, "target PSNR", help::WEBP_TARGET);
            });
            Row::of(ui, r.response.rect).reset(&mut s.target_psnr, d.target_psnr);
            let text = help::WEBP_EMULATE_JPEG;
            checkbox(ui, &mut s.emulate_jpeg_size, "Emulate JPEG size", text)
                .reset(&mut s.emulate_jpeg_size, d.emulate_jpeg_size);
        });
        let modes = [(0, "None"), (1, "Fast"), (2, "Best")];
        choice(
            ui,
            &mut s.alpha_filtering,
            &modes,
            "alpha filtering",
            help::WEBP_ALPHA,
        )
        .reset(&mut s.alpha_filtering, d.alpha_filtering);
        checkbox(
            ui,
            &mut s.alpha_compression,
            "Compress alpha",
            help::WEBP_ALPHA,
        )
        .reset(&mut s.alpha_compression, d.alpha_compression);
        gated(ui, show, !s.lossless, "lossless off", |ui| {
            row(
                ui,
                &mut s.alpha_quality,
                0..=100,
                "alpha quality",
                help::WEBP_ALPHA,
            )
            .reset(&mut s.alpha_quality, d.alpha_quality);
        });
    });
}

/// `jpeg_src`: the source is a JPEG that is not resized, so it can be repacked losslessly.
fn jpeg_ui(
    ui: &mut egui::Ui,
    s: &mut jpeg::Settings,
    target: &mut Target,
    jpeg_src: bool,
    last: Last,
    show: bool,
) {
    let d = jpeg::Settings::default();
    let repack = jpeg_src && s.lossless;
    let encoders = [
        (jpeg::Encoder::MozJpeg, "MozJPEG"),
        (jpeg::Encoder::Jpegli, "jpegli"),
        (jpeg::Encoder::Turbo, "libjpeg-turbo (fast)"),
    ];
    gated(ui, show, !repack, "Quality, Size or Score mode", |ui| {
        choice(ui, &mut s.encoder, &encoders, "encoder", help::JPEG_ENCODER)
            .reset(&mut s.encoder, d.encoder);
    });
    if !repack && s.encoder == jpeg::Encoder::Jpegli && !jpeg::HAS_JPEGLI {
        let red = egui::Color32::LIGHT_RED;
        ui.colored_label(
            red,
            "jpegli is not built in: run fetch_jpegli.py, then rebuild",
        );
    }
    let lossless = jpeg_src.then_some((&mut s.lossless, help::JPEG_REPACK));
    let (q, dq) = (&mut s.quality, d.quality);
    quality_ui(
        ui,
        target,
        lossless,
        q,
        1..=100,
        dq,
        help::JPEG_QUALITY,
        last,
    );
    checkbox(
        ui,
        &mut s.progressive,
        "Progressive",
        help::JPEG_PROGRESSIVE,
    )
    .reset(&mut s.progressive, d.progressive);
    if repack {
        // Repacking only changes how the data is stored.
        ui.collapsing("Advanced", |ui| {
            checkbox(
                ui,
                &mut s.arithmetic,
                "Arithmetic coding",
                help::JPEG_ARITHMETIC,
            )
            .reset(&mut s.arithmetic, d.arithmetic);
        });
        return;
    }

    let jpegli = s.encoder == jpeg::Encoder::Jpegli;
    let moz = s.encoder == jpeg::Encoder::MozJpeg;
    ui.collapsing("Advanced", |ui| {
        gated(ui, show, !jpegli, "MozJPEG or libjpeg-turbo", |ui| {
            let spaces = [
                (jpeg::ColorSpace::YCbCr, "YCbCr"),
                (jpeg::ColorSpace::Grey, "Greyscale"),
                (jpeg::ColorSpace::Rgb, "RGB"),
            ];
            choice(
                ui,
                &mut s.color_space,
                &spaces,
                "channels",
                help::JPEG_CHANNELS,
            )
            .reset(&mut s.color_space, d.color_space);
        });
        let ycbcr = if jpegli {
            !s.xyb
        } else {
            s.color_space == jpeg::ColorSpace::YCbCr
        };
        gated(ui, show, ycbcr, "YCbCr channels, XYB off", |ui| {
            let modes = [
                (jpeg::Subsampling::Auto, "Default"),
                (jpeg::Subsampling::S444, "4:4:4"),
                (jpeg::Subsampling::S422, "4:2:2"),
                (jpeg::Subsampling::S420, "4:2:0"),
            ];
            choice(ui, &mut s.subsampling, &modes, "chroma", help::JPEG_CHROMA)
                .reset(&mut s.subsampling, d.subsampling);
        });
        checkbox(
            ui,
            &mut s.force_baseline,
            "Baseline tables",
            help::JPEG_BASELINE,
        )
        .reset(&mut s.force_baseline, d.force_baseline);
        gated(ui, show, jpegli, "jpegli", |ui| {
            checkbox(ui, &mut s.xyb, "XYB colour space", help::JPEGLI_XYB).reset(&mut s.xyb, d.xyb);
            checkbox(
                ui,
                &mut s.adaptive,
                "Adaptive quantisation",
                help::JPEGLI_ADAPTIVE,
            )
            .reset(&mut s.adaptive, d.adaptive);
            checkbox(
                ui,
                &mut s.standard_tables,
                "Standard tables",
                help::JPEGLI_TABLES,
            )
            .reset(&mut s.standard_tables, d.standard_tables);
            child(ui, show, s.progressive, |ui| {
                let text = help::JPEGLI_PROGRESSIVE;
                row(
                    ui,
                    &mut s.progressive_level,
                    1..=2,
                    "progressive level",
                    text,
                )
                .reset(&mut s.progressive_level, d.progressive_level);
            });
        });
        gated(ui, show, !jpegli, "MozJPEG or libjpeg-turbo", |ui| {
            let ycc = s.color_space == jpeg::ColorSpace::YCbCr;
            gated(ui, show, ycc, "YCbCr channels", |ui| {
                let quality = s.quality;
                let text = help::JPEG_CHROMA_QUALITY;
                optional_value(ui, &mut s.chroma_quality, quality, "chroma quality", text)
                    .reset(&mut s.chroma_quality, d.chroma_quality);
            });
            let text = help::JPEG_HUFFMAN;
            checkbox(ui, &mut s.optimize_coding, "Optimise Huffman tables", text)
                .reset(&mut s.optimize_coding, d.optimize_coding);
            checkbox(
                ui,
                &mut s.arithmetic,
                "Arithmetic coding",
                help::JPEG_ARITHMETIC,
            )
            .reset(&mut s.arithmetic, d.arithmetic);
            row(
                ui,
                &mut s.smoothing,
                0..=100,
                "smoothing",
                help::JPEG_SMOOTHING,
            )
            .reset(&mut s.smoothing, d.smoothing);
            row(
                ui,
                &mut s.restart_rows,
                0..=64,
                "restart interval",
                help::JPEG_RESTART,
            )
            .reset(&mut s.restart_rows, d.restart_rows);
        });
        gated(ui, show, moz, "MozJPEG", |ui| {
            let tables = [
                (0, "Annex K (standard)"),
                (1, "Flat"),
                (2, "MS-SSIM tuned"),
                (3, "ImageMagick (default)"),
                (4, "PSNR-HVS-M tuned"),
                (5, "Klein et al."),
                (6, "Watson et al."),
                (7, "Ahumada et al."),
                (8, "Peterson et al."),
            ];
            choice(
                ui,
                &mut s.quant_table,
                &tables,
                "quantisation table",
                help::JPEG_TABLE,
            )
            .reset(&mut s.quant_table, d.quant_table);
            let text = help::JPEG_TRELLIS;
            checkbox(ui, &mut s.trellis, "Trellis quantisation", text)
                .reset(&mut s.trellis, d.trellis);
            child(ui, show, s.trellis, |ui| {
                checkbox(ui, &mut s.trellis_dc, "Trellis on DC", text)
                    .reset(&mut s.trellis_dc, d.trellis_dc);
                checkbox(ui, &mut s.trellis_multipass, "Trellis multipass", text)
                    .reset(&mut s.trellis_multipass, d.trellis_multipass);
                checkbox(ui, &mut s.trellis_opt_zero, "Optimise zero blocks", text)
                    .reset(&mut s.trellis_opt_zero, d.trellis_opt_zero);
                checkbox(ui, &mut s.trellis_opt_table, "Optimise table", text)
                    .reset(&mut s.trellis_opt_table, d.trellis_opt_table);
                row(ui, &mut s.trellis_loops, 1..=50, "trellis loops", text)
                    .reset(&mut s.trellis_loops, d.trellis_loops);
            });
            checkbox(
                ui,
                &mut s.deringing,
                "Overshoot deringing",
                help::JPEG_DERINGING,
            )
            .reset(&mut s.deringing, d.deringing);
            ui.collapsing("Expert", |ui| {
                let text = help::JPEG_EXPERT;
                tri(ui, "Optimise scans", &mut s.optimize_scans, text, None)
                    .reset(&mut s.optimize_scans, d.optimize_scans);
                let modes = [
                    (-1, "Default"),
                    (0, "One scan"),
                    (1, "Per component"),
                    (2, "Optimised"),
                ];
                choice(ui, &mut s.dc_scan_mode, &modes, "DC scans", text)
                    .reset(&mut s.dc_scan_mode, d.dc_scan_mode);
                tri(ui, "Lambda weighting", &mut s.lambda_weights, text, None)
                    .reset(&mut s.lambda_weights, d.lambda_weights);
                row_auto(ui, &mut s.freq_split, -1..=63, "trellis split", text, None)
                    .reset(&mut s.freq_split, d.freq_split);
                let mut custom = s.lambda1.is_some();
                checkbox(ui, &mut custom, "Custom trellis lambdas", text);
                if custom != s.lambda1.is_some() {
                    (s.lambda1, s.lambda2) = if custom {
                        (Some(14.75), Some(16.5))
                    } else {
                        (None, None)
                    };
                }
                if let (Some(l1), Some(l2)) = (&mut s.lambda1, &mut s.lambda2) {
                    child(ui, show, true, |ui| {
                        row(ui, l1, 8.0..=24.0, "lambda 1", text);
                        row(ui, l2, 8.0..=24.0, "lambda 2", text);
                    });
                }
            });
        });
    });
}

fn png_ui(ui: &mut egui::Ui, s: &mut png::Settings, show: bool) {
    let d = png::Settings::default();
    main_slider(ui, &mut s.level, 0..=6, "effort", help::PNG_LEVEL).reset(&mut s.level, d.level);
    checkbox(
        ui,
        &mut s.reduce_palette,
        "Reduce palette (lossy)",
        help::PNG_PALETTE,
    )
    .reset(&mut s.reduce_palette, d.reduce_palette);
    child(ui, show, s.reduce_palette, |ui| {
        palette_ui(ui, &mut s.palette, show)
    });
    ui.collapsing("Advanced", |ui| {
        checkbox(ui, &mut s.interlace, "Interlaced", help::PNG_INTERLACE)
            .reset(&mut s.interlace, d.interlace);
        checkbox(ui, &mut s.zopfli, "Zopfli (very slow)", help::PNG_ZOPFLI)
            .reset(&mut s.zopfli, d.zopfli);
        child(ui, show, s.zopfli, |ui| {
            row(
                ui,
                &mut s.zopfli_iterations,
                1..=100,
                "iterations",
                help::PNG_ZOPFLI,
            )
            .reset(&mut s.zopfli_iterations, d.zopfli_iterations);
        });
        use png::Filters as F;
        let filters = [
            (F::Auto, "Auto (per effort)"),
            (F::None, "None"),
            (F::Sub, "Sub"),
            (F::Up, "Up"),
            (F::Average, "Average"),
            (F::Paeth, "Paeth"),
            (F::MinSum, "MinSum"),
            (F::Entropy, "Entropy"),
            (F::Bigrams, "Bigrams"),
            (F::BigEnt, "BigEnt"),
            (F::Brute, "Brute (slow)"),
        ];
        choice(ui, &mut s.filters, &filters, "filters", help::PNG_FILTERS)
            .reset(&mut s.filters, d.filters);
        checkbox(
            ui,
            &mut s.optimize_alpha,
            "Clean transparent pixels",
            help::PNG_ALPHA,
        )
        .reset(&mut s.optimize_alpha, d.optimize_alpha);
        let text = help::PNG_REDUCTIONS;
        checkbox(ui, &mut s.bit_depth_reduction, "Reduce bit depth", text)
            .reset(&mut s.bit_depth_reduction, d.bit_depth_reduction);
        checkbox(ui, &mut s.color_type_reduction, "Reduce colour type", text)
            .reset(&mut s.color_type_reduction, d.color_type_reduction);
        checkbox(ui, &mut s.palette_reduction, "Reduce palette size", text)
            .reset(&mut s.palette_reduction, d.palette_reduction);
        checkbox(ui, &mut s.grayscale_reduction, "Reduce to greyscale", text)
            .reset(&mut s.grayscale_reduction, d.grayscale_reduction);
        checkbox(
            ui,
            &mut s.scale_16,
            "16 bits to 8 (lossy)",
            help::PNG_SCALE16,
        )
        .reset(&mut s.scale_16, d.scale_16);
    });
}

/// Resize settings, with the source size next to them.
pub fn resize_ui(ui: &mut egui::Ui, r: &mut Resize, src: Option<&Source>, show: bool) {
    let size = src.map(|s| (s.image.width, s.image.height));
    let line = ui.horizontal(|ui| {
        checkbox(ui, &mut r.enabled, "Resize", help::RESIZE);
        if let Some((w, h)) = size {
            let mp = w as f64 * h as f64 / 1e6;
            ui.weak(format!("from {w} × {h} · {mp:.1} MP"));
        }
    });
    if Row::of(ui, line.response.rect).0 {
        r.enabled = false;
        if let Some((w, h)) = size {
            r.fit_to(w, h);
        }
    }
    child(ui, show, r.enabled, |ui| {
        let line = ui.horizontal(|ui| {
            let (w0, h0) = (r.width, r.height);
            ui.add(DragValue::new(&mut r.width).range(1..=65535));
            ui.label("×");
            ui.add(DragValue::new(&mut r.height).range(1..=65535));
            ui.label("px");
            if r.keep_aspect
                && let Some((sw, sh)) = size
            {
                if r.width != w0 {
                    r.height = scale(r.width, sh, sw);
                } else if r.height != h0 {
                    r.width = scale(r.height, sw, sh);
                }
            }
            ui.checkbox(&mut r.keep_aspect, "keep ratio");
        });
        if Row::of(ui, line.response.rect).0
            && let Some((w, h)) = size
        {
            (r.width, r.height) = (w, h);
        }
        ui.horizontal(|ui| {
            for percent in [25, 50, 75, 100] {
                let button = ui.add_enabled(size.is_some(), Button::new(format!("{percent}%")));
                if button.clicked()
                    && let Some((sw, sh)) = size
                {
                    r.width = scale(sw, percent, 100);
                    r.height = scale(sh, percent, 100);
                }
            }
        });
        let filters: Vec<(Filter, &str)> = Filter::ALL.iter().map(|&f| (f, f.name())).collect();
        choice(ui, &mut r.filter, &filters, "filter", help::FILTER)
            .reset(&mut r.filter, Resize::default().filter);
    });
}
