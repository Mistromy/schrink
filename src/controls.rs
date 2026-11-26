//! The settings controls for every format, and resizing.
use crate::{
    codec::{self, Format, avif, jpeg, jxl, png, webp},
    help,
    pixels::{Filter, Resize, Source, scale},
};
use eframe::egui::{self, Button, ComboBox, DragValue, Label, Slider};

/// Shows `add` normally, greyed out, or not at all.
pub fn gated(
    ui: &mut egui::Ui,
    show_unavailable: bool,
    available: bool,
    add: impl FnOnce(&mut egui::Ui),
) {
    if available {
        add(ui);
    } else if show_unavailable {
        ui.add_enabled_ui(false, add);
    }
}

/// A setting's name, which explains itself when the pointer rests on it.
pub fn name(ui: &mut egui::Ui, name: &str, text: &str) {
    let resp = ui.add(Label::new(name).selectable(false));
    help::attach(&resp, text);
}

fn slider_row(ui: &mut egui::Ui, slider: Slider<'_>, label: &str, text: &str) {
    ui.horizontal(|ui| {
        ui.add(slider);
        name(ui, label, text);
    });
}

fn checkbox(ui: &mut egui::Ui, on: &mut bool, label: &str, text: &str) {
    let resp = ui.checkbox(on, label);
    help::attach(&resp, text);
}

fn tri(ui: &mut egui::Ui, label: &str, v: &mut i8, text: &str) {
    ui.horizontal(|ui| {
        ui.selectable_value(v, -1, "Auto");
        ui.selectable_value(v, 0, "Off");
        ui.selectable_value(v, 1, "On");
        name(ui, label, text);
    });
}

/// A drop-down list of `options` as (value, label).
fn choice<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, &str)],
    label: &str,
    text: &str,
) {
    let current = options
        .iter()
        .find(|(v, _)| v == value)
        .map_or("", |(_, l)| *l);
    ui.horizontal(|ui| {
        ComboBox::from_id_salt(label)
            .selected_text(current)
            .show_ui(ui, |ui| {
                for &(v, l) in options {
                    ui.selectable_value(value, v, l);
                }
            });
        name(ui, label, text);
    });
}

fn threads(ui: &mut egui::Ui, threads: &mut usize) {
    let slider = Slider::new(threads, 0..=jxl::max_threads());
    slider_row(ui, slider, "threads", help::THREADS);
}

/// Format picker plus that format's settings.
pub fn format_ui(ui: &mut egui::Ui, s: &mut codec::Settings, can_recompress: bool, show: bool) {
    let formats: Vec<(Format, &str)> = Format::ALL.iter().map(|&f| (f, f.name())).collect();
    choice(ui, &mut s.format, &formats, "format", help::FORMAT);
    match s.format {
        Format::Jxl => jxl_ui(ui, &mut s.jxl, &mut s.threads, can_recompress, show),
        Format::Avif => avif_ui(ui, &mut s.avif, &mut s.threads, show),
        Format::Webp => webp_ui(ui, &mut s.webp, show),
        Format::Jpeg => jpeg_ui(ui, &mut s.jpeg, show),
        Format::Png => png_ui(ui, &mut s.png, show),
    }
}

fn jxl_ui(
    ui: &mut egui::Ui,
    s: &mut jxl::Settings,
    threads_: &mut usize,
    can_recompress: bool,
    show: bool,
) {
    let recompress = can_recompress && s.recompress_jpeg;
    gated(ui, show, can_recompress, |ui| {
        let label = "Recompress JPEG losslessly";
        checkbox(ui, &mut s.recompress_jpeg, label, help::RECOMPRESS);
    });
    gated(ui, show, !recompress, |ui| {
        checkbox(ui, &mut s.lossless, "Lossless", help::LOSSLESS);
    });
    gated(ui, show, !recompress && !s.lossless, |ui| {
        let label = if s.quality >= 100.0 {
            "quality: lossless"
        } else {
            "quality"
        };
        let slider = Slider::new(&mut s.quality, 5.0..=100.0)
            .step_by(1.0)
            .fixed_decimals(0);
        slider_row(ui, slider, label, help::QUALITY);
    });
    slider_row(
        ui,
        Slider::new(&mut s.effort, 1..=10),
        "effort",
        help::EFFORT,
    );

    ui.collapsing("Advanced", |ui| {
        threads(ui, threads_);
        gated(ui, show, recompress, |ui| {
            tri(ui, "LF smoothing", &mut s.lf_smoothing, help::LF_SMOOTHING);
            let brotli = Slider::new(&mut s.brotli, -1..=11);
            slider_row(ui, brotli, "brotli", help::BROTLI);
        });
        gated(ui, show, !recompress, |ui| {
            checkbox(ui, &mut s.progressive, "Progressive", help::PROGRESSIVE);
            let speed = Slider::new(&mut s.decode_speed, 0..=4);
            slider_row(ui, speed, "faster decoding", help::DECODE_SPEED);
            tri(ui, "Patches", &mut s.patches, help::PATCHES);
        });
        gated(ui, show, !recompress && !s.is_lossless(), |ui| {
            tri(ui, "Modular", &mut s.modular, help::MODULAR);
            tri(ui, "Gaborish", &mut s.gaborish, help::GABORISH);
            let epf = Slider::new(&mut s.epf, -1..=3);
            slider_row(ui, epf, "edge filter", help::EDGE_FILTER);
            let noise = Slider::new(&mut s.photon_noise, 0..=6400).step_by(100.0);
            slider_row(ui, noise, "noise ISO", help::NOISE);
        });
    });
}

fn avif_ui(ui: &mut egui::Ui, s: &mut avif::Settings, threads_: &mut usize, show: bool) {
    checkbox(ui, &mut s.lossless, "Lossless", help::AVIF_LOSSLESS);
    gated(ui, show, !s.lossless, |ui| {
        let slider = Slider::new(&mut s.quality, 0..=100);
        slider_row(ui, slider, "quality", help::AVIF_QUALITY);
    });
    slider_row(
        ui,
        Slider::new(&mut s.speed, 0..=10),
        "speed",
        help::AVIF_SPEED,
    );

    ui.collapsing("Advanced", |ui| {
        threads(ui, threads_);
        let encoders = [
            (avif::Encoder::Auto, "Auto"),
            (avif::Encoder::Svt, "SVT-AV1"),
            (avif::Encoder::Aom, "libaom"),
        ];
        choice(ui, &mut s.encoder, &encoders, "encoder", help::AVIF_ENCODER);
        let used = match s.resolved_encoder() {
            avif::Encoder::Svt => "Using SVT-AV1",
            _ => "Using libaom",
        };
        ui.weak(used);
        gated(ui, show, !s.lossless, |ui| {
            let modes = [
                (avif::Subsampling::S420, "4:2:0"),
                (avif::Subsampling::S422, "4:2:2"),
                (avif::Subsampling::S444, "4:4:4"),
                (avif::Subsampling::S400, "4:0:0 grey"),
            ];
            choice(ui, &mut s.subsampling, &modes, "chroma", help::AVIF_CHROMA);
        });
        let depths = [(8, "8-bit"), (10, "10-bit"), (12, "12-bit")];
        choice(ui, &mut s.depth, &depths, "bit depth", help::AVIF_DEPTH);
        gated(ui, show, !s.lossless, |ui| {
            let mut separate = s.quality_alpha.is_some();
            checkbox(
                ui,
                &mut separate,
                "Separate alpha quality",
                help::AVIF_ALPHA,
            );
            if separate != s.quality_alpha.is_some() {
                s.quality_alpha = separate.then_some(s.quality);
            }
            if let Some(q) = &mut s.quality_alpha {
                slider_row(
                    ui,
                    Slider::new(q, 0..=100),
                    "alpha quality",
                    help::AVIF_ALPHA,
                );
            }
        });
        let sharp_ok = !s.lossless && s.subsampling == avif::Subsampling::S420;
        gated(ui, show, sharp_ok, |ui| {
            checkbox(ui, &mut s.sharp_yuv, "Sharp YUV", help::SHARP_YUV);
        });
        gated(ui, show, s.resolved_encoder() == avif::Encoder::Aom, |ui| {
            let tunes = [
                (avif::Tune::Default, "Default"),
                (avif::Tune::Iq, "IQ (image quality)"),
                (avif::Tune::Ssim, "SSIM"),
                (avif::Tune::Psnr, "PSNR"),
            ];
            choice(ui, &mut s.tune, &tunes, "tune", help::AVIF_TUNE);
            let slider = Slider::new(&mut s.sharpness, 0..=7);
            slider_row(ui, slider, "sharpness", help::AVIF_SHARPNESS);
        });
        checkbox(
            ui,
            &mut s.auto_tiling,
            "Automatic tiling",
            help::AVIF_TILING,
        );
    });
}

fn webp_ui(ui: &mut egui::Ui, s: &mut webp::Settings, show: bool) {
    checkbox(ui, &mut s.lossless, "Lossless", help::WEBP_LOSSLESS);
    let label = if s.lossless {
        "lossless effort"
    } else {
        "quality"
    };
    let slider = Slider::new(&mut s.quality, 0.0..=100.0)
        .step_by(1.0)
        .fixed_decimals(0);
    slider_row(ui, slider, label, help::WEBP_QUALITY);
    slider_row(
        ui,
        Slider::new(&mut s.method, 0..=6),
        "effort",
        help::WEBP_METHOD,
    );

    ui.collapsing("Advanced", |ui| {
        checkbox(
            ui,
            &mut s.multithreaded,
            "Use a second thread",
            help::WEBP_THREADS,
        );
        gated(ui, show, s.lossless, |ui| {
            let slider = Slider::new(&mut s.near_lossless, 0..=100);
            slider_row(ui, slider, "near-lossless", help::WEBP_NEAR_LOSSLESS);
        });
        checkbox(ui, &mut s.exact, "Keep hidden colours", help::WEBP_EXACT);
        gated(ui, show, !s.lossless, |ui| {
            let alpha = Slider::new(&mut s.alpha_quality, 0..=100);
            slider_row(ui, alpha, "alpha quality", help::WEBP_ALPHA);
            checkbox(ui, &mut s.sharp_yuv, "Sharp YUV", help::SHARP_YUV);
            let sns = Slider::new(&mut s.sns, 0..=100);
            slider_row(ui, sns, "spatial noise shaping", help::WEBP_SNS);
            checkbox(ui, &mut s.autofilter, "Auto filter", help::WEBP_FILTER);
            gated(ui, show, !s.autofilter, |ui| {
                let strength = Slider::new(&mut s.filter_strength, 0..=100);
                slider_row(ui, strength, "filter strength", help::WEBP_FILTER);
            });
            let sharpness = Slider::new(&mut s.sharpness, 0..=7);
            slider_row(ui, sharpness, "filter sharpness", help::WEBP_FILTER);
            checkbox(ui, &mut s.strong_filter, "Strong filter", help::WEBP_FILTER);
            let segments = Slider::new(&mut s.segments, 1..=4);
            slider_row(ui, segments, "segments", help::WEBP_SEGMENTS);
            let partitions = Slider::new(&mut s.partitions, 0..=3);
            slider_row(ui, partitions, "partitions", help::WEBP_PARTITIONS);
            let passes = Slider::new(&mut s.passes, 1..=10);
            slider_row(ui, passes, "passes", help::WEBP_PASSES);
            ui.horizontal(|ui| {
                ui.add(
                    DragValue::new(&mut s.target_kb)
                        .range(0..=100_000)
                        .suffix(" kB"),
                );
                name(ui, "target size", help::WEBP_TARGET);
            });
        });
    });
}

fn jpeg_ui(ui: &mut egui::Ui, s: &mut jpeg::Settings, show: bool) {
    slider_row(
        ui,
        Slider::new(&mut s.quality, 1..=100),
        "quality",
        help::JPEG_QUALITY,
    );
    checkbox(
        ui,
        &mut s.fast,
        "Fast mode (libjpeg-turbo)",
        help::JPEG_FAST,
    );
    checkbox(
        ui,
        &mut s.progressive,
        "Progressive",
        help::JPEG_PROGRESSIVE,
    );

    ui.collapsing("Advanced", |ui| {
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
        );
        gated(ui, show, s.color_space == jpeg::ColorSpace::YCbCr, |ui| {
            let modes = [
                (jpeg::Subsampling::Auto, "Default (4:2:0)"),
                (jpeg::Subsampling::S444, "4:4:4"),
                (jpeg::Subsampling::S422, "4:2:2"),
                (jpeg::Subsampling::S420, "4:2:0"),
            ];
            choice(ui, &mut s.subsampling, &modes, "chroma", help::JPEG_CHROMA);
        });
        checkbox(
            ui,
            &mut s.optimize_coding,
            "Optimise Huffman tables",
            help::JPEG_HUFFMAN,
        );
        checkbox(
            ui,
            &mut s.arithmetic,
            "Arithmetic coding",
            help::JPEG_ARITHMETIC,
        );
        let smoothing = Slider::new(&mut s.smoothing, 0..=100);
        slider_row(ui, smoothing, "smoothing", help::JPEG_SMOOTHING);
        gated(ui, show, !s.fast, |ui| {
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
            );
            checkbox(
                ui,
                &mut s.trellis,
                "Trellis quantisation",
                help::JPEG_TRELLIS,
            );
            gated(ui, show, s.trellis, |ui| {
                checkbox(ui, &mut s.trellis_dc, "Trellis on DC", help::JPEG_TRELLIS);
                let text = "Trellis multipass";
                checkbox(ui, &mut s.trellis_multipass, text, help::JPEG_TRELLIS);
                checkbox(
                    ui,
                    &mut s.trellis_opt_zero,
                    "Optimise zero blocks",
                    help::JPEG_TRELLIS,
                );
                checkbox(
                    ui,
                    &mut s.trellis_opt_table,
                    "Optimise table",
                    help::JPEG_TRELLIS,
                );
                let loops = Slider::new(&mut s.trellis_loops, 1..=50);
                slider_row(ui, loops, "trellis loops", help::JPEG_TRELLIS);
            });
            checkbox(
                ui,
                &mut s.deringing,
                "Overshoot deringing",
                help::JPEG_DERINGING,
            );
        });
    });
}

fn png_ui(ui: &mut egui::Ui, s: &mut png::Settings, show: bool) {
    slider_row(
        ui,
        Slider::new(&mut s.level, 0..=6),
        "effort",
        help::PNG_LEVEL,
    );
    checkbox(
        ui,
        &mut s.reduce_palette,
        "Reduce palette (lossy)",
        help::PNG_PALETTE,
    );
    gated(ui, show, s.reduce_palette, |ui| {
        let colors = Slider::new(&mut s.colors, 2..=256);
        slider_row(ui, colors, "colours", help::PNG_PALETTE);
        let dither = Slider::new(&mut s.dither, 0.0..=1.0);
        slider_row(ui, dither, "dithering", help::PNG_DITHER);
    });
    ui.collapsing("Advanced", |ui| {
        checkbox(ui, &mut s.interlace, "Interlaced", help::PNG_INTERLACE);
        checkbox(ui, &mut s.zopfli, "Zopfli (very slow)", help::PNG_ZOPFLI);
    });
}

pub fn resize_ui(ui: &mut egui::Ui, r: &mut Resize, src: Option<&Source>, show: bool) {
    checkbox(ui, &mut r.enabled, "Resize", help::RESIZE);
    let size = src.map(|s| (s.image.width, s.image.height));
    gated(ui, show, r.enabled, |ui| {
        ui.horizontal(|ui| {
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
        });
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
            ui.checkbox(&mut r.keep_aspect, "keep ratio");
        });
        let filters: Vec<(Filter, &str)> = Filter::ALL.iter().map(|&f| (f, f.name())).collect();
        choice(ui, &mut r.filter, &filters, "filter", help::FILTER);
    });
}
