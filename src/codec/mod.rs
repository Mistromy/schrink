//! Output formats: one settings struct per format, and one place that picks the encoder.
pub mod avif;
pub mod jpeg;
pub mod jxl;
mod jxl_sys;
pub mod png;
pub mod webp;

use crate::pixels::{self, Image};
use jxl::Cancel;
use std::ffi::c_char;

#[derive(Clone, Copy, PartialEq)]
pub enum Format {
    Jxl,
    Avif,
    Webp,
    Jpeg,
    Png,
}

impl Format {
    pub const ALL: [Format; 5] = [
        Format::Jxl,
        Format::Avif,
        Format::Webp,
        Format::Jpeg,
        Format::Png,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Format::Jxl => "JPEG XL",
            Format::Avif => "AVIF",
            Format::Webp => "WebP",
            Format::Jpeg => "JPEG",
            Format::Png => "PNG",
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
        }
    }
}

/// Every format keeps its own settings, so switching back and forth loses nothing.
#[derive(Clone, PartialEq)]
pub struct Settings {
    pub format: Format,
    /// 0 = automatic.
    pub threads: usize,
    pub jxl: jxl::Settings,
    pub avif: avif::Settings,
    pub webp: webp::Settings,
    pub jpeg: jpeg::Settings,
    pub png: png::Settings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Jxl,
            threads: 0,
            jxl: jxl::Settings::default(),
            avif: avif::Settings::default(),
            webp: webp::Settings::default(),
            jpeg: jpeg::Settings::default(),
            png: png::Settings::default(),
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
                let mode = if s.fast { "fast" } else { "mozjpeg" };
                format!(".jpg q{} · {mode}", s.quality)
            }
            Format::Png => {
                let s = &self.png;
                let colors = if s.reduce_palette {
                    format!(" · {} colours", s.colors)
                } else {
                    String::new()
                };
                format!(".png o{}{colors}", s.level)
            }
        }
    }
}

/// Encodes `img`. `jpeg` is the original file when the source was a JPEG and was not resized.
/// Returns the file and whether a recompressed JPEG was rebuilt and matched.
pub fn encode(
    img: &Image,
    jpeg: Option<&[u8]>,
    s: &Settings,
    cancel: &Cancel,
) -> Result<(Vec<u8>, bool), String> {
    let threads = jxl::resolve_threads(s.threads);
    let bytes = match s.format {
        Format::Jxl => {
            let mut js = s.jxl.clone();
            js.threads = s.threads;
            if let Some(j) = jpeg.filter(|_| s.recompresses(jpeg)) {
                let bytes = jxl::recompress_jpeg(j, &js, cancel)?;
                if jxl::reconstruct_jpeg(&bytes, s.threads, cancel)? != j {
                    return Err("check failed: the rebuilt JPEG differs from the original".into());
                }
                return Ok((bytes, true));
            }
            jxl::encode(img, &js, cancel)?
        }
        Format::Avif => avif::encode(img, &s.avif, threads)?,
        Format::Webp => webp::encode(img, &s.webp)?,
        Format::Jpeg => jpeg::encode(img, &s.jpeg)?,
        Format::Png => png::encode(img, &s.png)?,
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
        Format::Webp | Format::Jpeg | Format::Png => pixels::decode_simple(bytes),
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
