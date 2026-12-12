//! PNG through oxipng, with optional palette reduction through libimagequant.
use crate::pixels::Image;
use oxipng::{BitDepth, ColorType, Deflater, Options, RawImage, ZopfliOptions};

#[derive(Clone, Copy, PartialEq)]
pub enum Filters {
    /// The set the effort level tries.
    Auto,
    None,
    Sub,
    Up,
    Average,
    Paeth,
    MinSum,
    Entropy,
    Bigrams,
    BigEnt,
    Brute,
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    /// oxipng preset, 0 fastest - 6 smallest.
    pub level: u8,
    pub interlace: bool,
    /// Much slower final compression, a few percent smaller.
    pub zopfli: bool,
    pub zopfli_iterations: u8,
    /// Lossy: limit the colours to a palette.
    pub reduce_palette: bool,
    pub palette: super::quant::Palette,
    pub filters: Filters,
    /// Gives fully transparent pixels whatever colour compresses best. Looks the same.
    pub optimize_alpha: bool,
    /// Lossless reductions oxipng may try.
    pub bit_depth_reduction: bool,
    pub color_type_reduction: bool,
    pub palette_reduction: bool,
    pub grayscale_reduction: bool,
    /// Lossy: 16 bits per channel down to 8.
    pub scale_16: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            level: 2,
            interlace: false,
            zopfli: false,
            zopfli_iterations: 15,
            reduce_palette: false,
            palette: super::quant::Palette::default(),
            filters: Filters::Auto,
            optimize_alpha: false,
            bit_depth_reduction: true,
            color_type_reduction: true,
            palette_reduction: true,
            grayscale_reduction: true,
            scale_16: false,
        }
    }
}

pub fn encode(img: &Image, s: &Settings, meta: &super::meta::Metadata) -> Result<Vec<u8>, String> {
    use super::timing::step;
    let err = |e: &dyn std::fmt::Display| format!("PNG: {e}");
    let mut raw = if s.reduce_palette {
        quantize(img, s)?
    } else {
        step("Convert pixels", || -> Result<RawImage, String> {
            let color = match img.channels {
                4 => ColorType::RGBA,
                _ => ColorType::RGB {
                    transparent_color: None,
                },
            };
            let (depth, data) = if img.bits == 16 {
                // PNG stores 16-bit samples big-endian.
                let data = img
                    .data
                    .chunks_exact(2)
                    .flat_map(|c| u16::from_ne_bytes([c[0], c[1]]).to_be_bytes())
                    .collect();
                (BitDepth::Sixteen, data)
            } else {
                (BitDepth::Eight, img.data.clone())
            };
            RawImage::new(img.width, img.height, color, depth, data).map_err(|e| err(&e))
        })?
    };
    if img.icc.is_some() || !meta.is_empty() {
        step("Add metadata", || {
            if let Some(icc) = &img.icc {
                raw.add_icc_profile(icc);
            }
            if let Some(exif) = &meta.exif {
                raw.add_png_chunk(*b"eXIf", exif.clone());
            }
            if let Some(xmp) = &meta.xmp {
                // iTXt: keyword, no compression, empty language and translated keyword, then
                // the XML.
                let mut chunk = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
                chunk.extend_from_slice(xmp);
                raw.add_png_chunk(*b"iTXt", chunk);
            }
        });
    }
    let mut opts = Options::from_preset(s.level.min(6));
    opts.interlace = Some(s.interlace);
    if s.zopfli {
        let iterations = std::num::NonZeroU64::new(s.zopfli_iterations.max(1) as u64);
        opts.deflater = Deflater::Zopfli(ZopfliOptions {
            iteration_count: iterations.unwrap_or(std::num::NonZeroU64::MIN),
            ..ZopfliOptions::default()
        });
    }
    use oxipng::{FilterStrategy as F, RowFilter as R};
    let filter = match s.filters {
        Filters::Auto => None,
        Filters::None => Some(F::Basic(R::None)),
        Filters::Sub => Some(F::Basic(R::Sub)),
        Filters::Up => Some(F::Basic(R::Up)),
        Filters::Average => Some(F::Basic(R::Average)),
        Filters::Paeth => Some(F::Basic(R::Paeth)),
        Filters::MinSum => Some(F::MinSum),
        Filters::Entropy => Some(F::Entropy),
        Filters::Bigrams => Some(F::Bigrams),
        Filters::BigEnt => Some(F::BigEnt),
        Filters::Brute => Some(F::Brute {
            num_lines: 4,
            level: 1,
        }),
    };
    if let Some(f) = filter {
        opts.filters = oxipng::indexset! { f };
    }
    opts.optimize_alpha = s.optimize_alpha;
    opts.bit_depth_reduction = s.bit_depth_reduction;
    opts.color_type_reduction = s.color_type_reduction;
    opts.palette_reduction = s.palette_reduction;
    opts.grayscale_reduction = s.grayscale_reduction;
    opts.scale_16 = s.scale_16;
    step("Compress (oxipng)", || raw.create_optimized_png(&opts)).map_err(|e| err(&e))
}

fn quantize(img: &Image, s: &Settings) -> Result<RawImage, String> {
    let rgba = super::timing::step("Convert pixels", || img.to_rgba8());
    let (palette, indices) = super::quant::quantize(&rgba, img.width, img.height, &s.palette)?;
    let palette = palette
        .iter()
        .map(|c| oxipng::RGBA8::new(c[0], c[1], c[2], c[3]))
        .collect();
    let color = ColorType::Indexed { palette };
    RawImage::new(img.width, img.height, color, BitDepth::Eight, indices)
        .map_err(|e| format!("PNG: {e}"))
}
