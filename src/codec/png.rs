//! PNG through oxipng, with optional palette reduction through libimagequant.
use crate::pixels::Image;
use oxipng::{BitDepth, ColorType, Deflater, Options, RawImage, ZopfliOptions};

#[derive(Clone, PartialEq)]
pub struct Settings {
    /// oxipng preset, 0 fastest - 6 smallest.
    pub level: u8,
    pub interlace: bool,
    /// Much slower final compression, a few percent smaller.
    pub zopfli: bool,
    /// Lossy: limit to a palette of `colors`.
    pub reduce_palette: bool,
    pub colors: u16,
    pub dither: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            level: 2,
            interlace: false,
            zopfli: false,
            reduce_palette: false,
            colors: 256,
            dither: 1.0,
        }
    }
}

pub fn encode(img: &Image, s: &Settings) -> Result<Vec<u8>, String> {
    let err = |e: &dyn std::fmt::Display| format!("PNG: {e}");
    let mut raw = if s.reduce_palette {
        quantize(img, s)?
    } else {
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
        RawImage::new(img.width, img.height, color, depth, data).map_err(|e| err(&e))?
    };
    if let Some(icc) = &img.icc {
        raw.add_icc_profile(icc);
    }
    let mut opts = Options::from_preset(s.level.min(6));
    opts.interlace = Some(s.interlace);
    if s.zopfli {
        opts.deflater = Deflater::Zopfli(ZopfliOptions::default());
    }
    raw.create_optimized_png(&opts).map_err(|e| err(&e))
}

fn quantize(img: &Image, s: &Settings) -> Result<RawImage, String> {
    let err = |e: imagequant::Error| format!("palette: {e}");
    let rgba = img.to_rgba8();
    let pixels: Vec<imagequant::RGBA> = rgba
        .chunks_exact(4)
        .map(|p| imagequant::RGBA::new(p[0], p[1], p[2], p[3]))
        .collect();
    let mut attr = imagequant::new();
    attr.set_max_colors(s.colors.clamp(2, 256) as u32)
        .map_err(err)?;
    let (w, h) = (img.width as usize, img.height as usize);
    let mut image = attr.new_image(pixels, w, h, 0.0).map_err(err)?;
    let mut result = attr.quantize(&mut image).map_err(err)?;
    result
        .set_dithering_level(s.dither.clamp(0.0, 1.0))
        .map_err(err)?;
    let (palette, indices) = result.remapped(&mut image).map_err(err)?;
    let palette = palette
        .iter()
        .map(|c| oxipng::RGBA8::new(c.r, c.g, c.b, c.a))
        .collect();
    let color = ColorType::Indexed { palette };
    RawImage::new(img.width, img.height, color, BitDepth::Eight, indices)
        .map_err(|e| format!("PNG: {e}"))
}
