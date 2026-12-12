//! Colour palettes through libimagequant, for PNG palette reduction and GIF.

/// How the palette is chosen.
#[derive(Clone, PartialEq)]
pub struct Palette {
    /// 2 to 256.
    pub colors: u16,
    /// 0 none to 1 full: dots of mixed colours that fake the missing shades.
    pub dither: f32,
    /// The lowest quality allowed (0-100). If even the full palette cannot reach it, the
    /// encode fails instead of producing a poor image.
    pub quality_min: u8,
    /// Stops adding colours once this quality is reached, which can give a smaller file.
    pub quality_max: u8,
    /// 1 slowest and best to 10 fastest.
    pub speed: u8,
    /// Drops this many low bits of each channel (0-4): fewer, flatter shades. For pixel art
    /// and graphics, or displays with few colours.
    pub posterize: u8,
    /// Colours that must be in the palette, as RGBA.
    pub fixed: Vec<[u8; 4]>,
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            colors: 256,
            dither: 1.0,
            quality_min: 0,
            quality_max: 100,
            speed: 4,
            posterize: 0,
            fixed: Vec::new(),
        }
    }
}

/// The palette (RGBA) and one palette index per pixel.
pub fn quantize(
    rgba: &[u8],
    width: u32,
    height: u32,
    p: &Palette,
) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
    let started = std::time::Instant::now();
    let out = quantize_inner(rgba, width, height, p)?;
    let name = format!("Choose palette ({} colours)", out.0.len());
    super::timing::record(name, started.elapsed());
    Ok(out)
}

fn quantize_inner(
    rgba: &[u8],
    width: u32,
    height: u32,
    p: &Palette,
) -> Result<(Vec<[u8; 4]>, Vec<u8>), String> {
    let err = |e: imagequant::Error| format!("palette: {e}");
    let pixels: Vec<imagequant::RGBA> = rgba
        .chunks_exact(4)
        .map(|c| imagequant::RGBA::new(c[0], c[1], c[2], c[3]))
        .collect();
    let mut attr = imagequant::new();
    attr.set_max_colors(p.colors.clamp(2, 256) as u32)
        .map_err(err)?;
    let (min, max) = (p.quality_min.min(100), p.quality_max.clamp(1, 100));
    attr.set_quality(min.min(max), max).map_err(err)?;
    attr.set_speed(p.speed.clamp(1, 10) as i32).map_err(err)?;
    attr.set_min_posterization(p.posterize.min(4))
        .map_err(err)?;
    let mut image = attr
        .new_image(pixels, width as usize, height as usize, 0.0)
        .map_err(err)?;
    for c in &p.fixed {
        image
            .add_fixed_color(imagequant::RGBA::new(c[0], c[1], c[2], c[3]))
            .map_err(err)?;
    }
    let mut result = attr.quantize(&mut image).map_err(|e| match e {
        imagequant::Error::QualityTooLow => {
            "palette: the minimum quality cannot be reached with this many colours".to_owned()
        }
        e => err(e),
    })?;
    result
        .set_dithering_level(p.dither.clamp(0.0, 1.0))
        .map_err(err)?;
    let (palette, indices) = result.remapped(&mut image).map_err(err)?;
    Ok((
        palette.iter().map(|c| [c.r, c.g, c.b, c.a]).collect(),
        indices,
    ))
}

/// "#rrggbb" or "#rrggbbaa" (the # is optional).
pub fn parse_hex(text: &str) -> Option<[u8; 4]> {
    let t = text.trim().trim_start_matches('#');
    let byte = |i: usize| u8::from_str_radix(t.get(i..i + 2)?, 16).ok();
    match t.len() {
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 255]),
        8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
        _ => None,
    }
}

pub fn to_hex(c: [u8; 4]) -> String {
    if c[3] == 255 {
        format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
    }
}
