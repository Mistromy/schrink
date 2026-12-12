//! Output formats: one settings struct per format, and one place that picks the encoder.
pub mod avif;
pub mod gif;
pub mod jpeg;
pub mod jxl;
mod jxl_sys;
pub mod meta;
pub mod png;
pub mod quant;
pub mod score;
pub mod timing;
pub mod webp;

use crate::pixels::{self, Image};
use jxl::Cancel;
use std::ffi::c_char;

/// What an encode should aim for, by searching the quality.
#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Off,
    /// File size in kB.
    Size(f32),
    /// SSIMULACRA2 score.
    Score(f32),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Jxl,
    Avif,
    Webp,
    Jpeg,
    Png,
    Gif,
}

impl Format {
    pub const ALL: [Format; 6] = [
        Format::Webp,
        Format::Avif,
        Format::Jxl,
        Format::Jpeg,
        Format::Png,
        Format::Gif,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Format::Jxl => "JPEG XL",
            Format::Avif => "AVIF",
            Format::Webp => "WebP",
            Format::Jpeg => "JPEG",
            Format::Png => "PNG",
            Format::Gif => "GIF",
        }
    }

    /// The output format matching a source, from its detected kind such as ".jpeg".
    /// Formats this app cannot write become PNG, which keeps every pixel.
    pub fn of_kind(kind: &str) -> Format {
        match kind {
            ".jpeg" | ".jpg" => Format::Jpeg,
            ".webp" => Format::Webp,
            ".avif" => Format::Avif,
            ".jxl" => Format::Jxl,
            ".gif" => Format::Gif,
            _ => Format::Png,
        }
    }

    /// File extension without the dot.
    pub fn ext(self) -> &'static str {
        match self {
            Format::Jxl => "jxl",
            Format::Avif => "avif",
            Format::Webp => "webp",
            Format::Jpeg => "jpg",
            Format::Png => "png",
            Format::Gif => "gif",
        }
    }
}

/// Every format keeps its own settings, so switching back and forth loses nothing.
#[derive(Clone, PartialEq)]
pub struct Settings {
    pub format: Format,
    /// Use the source's format; `format` then follows it.
    pub keep_format: bool,
    /// 0 = automatic.
    pub threads: usize,
    pub target: Target,
    /// Compute the SSIMULACRA2 score of the result.
    pub measure: bool,
    /// Which EXIF and XMP data to keep.
    pub metadata: meta::Keep,
    pub jxl: jxl::Settings,
    pub avif: avif::Settings,
    pub webp: webp::Settings,
    pub jpeg: jpeg::Settings,
    pub png: png::Settings,
    pub gif: gif::Settings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Webp,
            keep_format: false,
            threads: 0,
            target: Target::Off,
            measure: true,
            metadata: meta::Keep::default(),
            jxl: jxl::Settings::default(),
            avif: avif::Settings::default(),
            webp: webp::Settings::default(),
            jpeg: jpeg::Settings::default(),
            png: png::Settings::default(),
            gif: gif::Settings::default(),
        }
    }
}

impl Settings {
    /// True when this encode will repack the original JPEG losslessly.
    pub fn recompresses(&self, jpeg: Option<&[u8]>) -> bool {
        self.format == Format::Jxl && self.jxl.recompress_jpeg && jpeg.is_some()
    }

    /// Short description for the label on the image.
    pub fn describe(&self, jpeg_input: bool) -> String {
        match self.format {
            Format::Jxl => {
                let s = &self.jxl;
                if jpeg_input && s.recompress_jpeg {
                    format!(".jxl from JPEG · e{}", s.effort)
                } else if s.is_lossless() {
                    format!(".jxl lossless · e{}", s.effort)
                } else {
                    format!(".jxl q{:.0} · e{}", s.quality, s.effort)
                }
            }
            Format::Avif => {
                let s = &self.avif;
                let q = if s.lossless {
                    "lossless".to_owned()
                } else {
                    format!("q{}", s.quality)
                };
                let encoder = match s.resolved_encoder() {
                    avif::Encoder::Svt => "SVT",
                    _ => "aom",
                };
                format!(".avif {q} · s{} · {encoder}", s.speed)
            }
            Format::Webp => {
                let s = &self.webp;
                let q = if s.lossless {
                    "lossless".to_owned()
                } else {
                    format!("q{:.0}", s.quality)
                };
                format!(".webp {q} · m{}", s.method)
            }
            Format::Jpeg => {
                let s = &self.jpeg;
                let mode = match s.encoder {
                    jpeg::Encoder::MozJpeg => "mozjpeg",
                    jpeg::Encoder::Turbo => "turbo",
                    jpeg::Encoder::Jpegli => "jpegli",
                };
                if s.lossless && jpeg_input {
                    ".jpg lossless repack".to_owned()
                } else {
                    format!(".jpg q{} · {mode}", s.quality)
                }
            }
            Format::Png => {
                let s = &self.png;
                let colors = if s.reduce_palette {
                    format!(" · {} colours", s.palette.colors)
                } else {
                    String::new()
                };
                format!(".png o{}{colors}", s.level)
            }
            Format::Gif => format!(".gif {} colours", self.gif.palette.colors),
        }
    }
}

impl Settings {
    /// The quality setting a target search can move, with its range. None when the
    /// current mode has no such setting (lossless, JPEG recompression, PNG).
    pub fn quality_knob(&self, jpeg: Option<&[u8]>) -> Option<(f32, f32, f32)> {
        match self.format {
            Format::Jxl if !self.recompresses(jpeg) && !self.jxl.is_lossless() => {
                Some((self.jxl.quality.min(99.0), 5.0, 99.0))
            }
            Format::Avif if !self.avif.lossless => Some((self.avif.quality as f32, 0.0, 99.0)),
            Format::Webp if !self.webp.lossless => Some((self.webp.quality, 0.0, 100.0)),
            Format::Jpeg if !(self.jpeg.lossless && jpeg.is_some()) => {
                Some((self.jpeg.quality as f32, 1.0, 100.0))
            }
            _ => None,
        }
    }

    /// What the encoder actually works with: Auto choices with a known outcome resolved,
    /// and the other formats' settings left out. Two settings with the same `effective`
    /// give the same file, so switching between them needs no new encode.
    /// `jpeg_444` as in `controls::format_ui`.
    pub fn effective(&self, jpeg_444: Option<bool>) -> Settings {
        let mut e = Settings {
            format: self.format,
            threads: self.threads,
            target: self.target,
            measure: self.measure,
            metadata: self.metadata,
            ..Settings::default()
        };
        match self.format {
            Format::Jxl => e.jxl = self.jxl.effective(jpeg_444),
            Format::Avif => e.avif = self.avif.clone(),
            Format::Webp => e.webp = self.webp.clone(),
            Format::Jpeg => e.jpeg = self.jpeg.clone(),
            Format::Png => e.png = self.png.clone(),
            Format::Gif => e.gif = self.gif.clone(),
        }
        e
    }

    /// Copy with the quality set to `q`.
    pub fn with_quality(&self, q: f32) -> Settings {
        let mut s = self.clone();
        match s.format {
            Format::Jxl => s.jxl.quality = q.round(),
            Format::Avif => s.avif.quality = q.round() as u8,
            Format::Webp => s.webp.quality = q.round(),
            Format::Jpeg => s.jpeg.quality = q.round() as u8,
            Format::Png | Format::Gif => {}
        }
        s
    }
}

/// Encodes `img`. `jpeg` is the original file when the source was a JPEG and was not resized.
/// Returns the file and whether a recompressed JPEG was rebuilt and matched.
/// `meta`: the source's metadata, already prepared for `s.metadata`.
pub fn encode(
    img: &Image,
    jpeg: Option<&[u8]>,
    meta: &meta::Metadata,
    s: &Settings,
    cancel: &Cancel,
) -> Result<(Vec<u8>, bool), String> {
    let threads = jxl::resolve_threads(s.threads);
    let bytes = match s.format {
        Format::Jxl => {
            let mut js = s.jxl.clone();
            js.threads = s.threads;
            if let Some(j) = jpeg.filter(|_| s.recompresses(jpeg)) {
                // The JPEG with its metadata kept, scrubbed or dropped; that version is what
                // the JPEG XL file rebuilds exactly.
                let j = meta::filter_jpeg(j, s.metadata);
                let bytes = timing::step("Recompress JPEG (libjxl)", || {
                    jxl::recompress_jpeg(&j, &js, cancel)
                })?;
                let rebuilt = timing::step("Check JPEG rebuild", || {
                    jxl::reconstruct_jpeg(&bytes, s.threads, cancel)
                })?;
                if rebuilt != j {
                    return Err("check failed: the rebuilt JPEG differs from the original".into());
                }
                return Ok((bytes, true));
            }
            timing::step("Encode (libjxl)", || jxl::encode(img, &js, meta, cancel))?
        }
        Format::Avif => {
            let name = match s.avif.resolved_encoder() {
                avif::Encoder::Aom => "Encode (aom)",
                _ => "Encode (SVT-AV1)",
            };
            timing::step(name, || avif::encode(img, &s.avif, threads, meta))?
        }
        Format::Webp => webp::encode(img, &s.webp, meta)?,
        Format::Jpeg => match jpeg.filter(|_| s.jpeg.lossless) {
            Some(j) => jpeg::repack(j, &s.jpeg, s.metadata)?,
            None => jpeg::encode(img, &s.jpeg, meta)?,
        },
        Format::Png => png::encode(img, &s.png, meta)?,
        Format::Gif => gif::encode(img, &s.gif)?,
    };
    Ok((bytes, false))
}

/// Decodes an encoded result for display.
/// `target_icc` converts lossy JXL back to the source profile, for a fair comparison.
pub fn decode(
    bytes: &[u8],
    format: Format,
    target_icc: Option<&[u8]>,
    threads: usize,
    cancel: &Cancel,
) -> Result<Image, String> {
    match format {
        Format::Jxl => jxl::decode(bytes, target_icc, threads, cancel),
        Format::Avif => avif::decode(bytes, jxl::resolve_threads(threads)),
        Format::Webp | Format::Jpeg | Format::Png | Format::Gif => pixels::decode_simple(bytes),
    }
}

/// Text from a C message buffer.
fn c_message(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    let text = String::from_utf8_lossy(&bytes).trim().to_owned();
    if text.is_empty() {
        "unknown error".into()
    } else {
        text
    }
}
