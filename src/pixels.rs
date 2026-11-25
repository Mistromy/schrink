//! Opening files and preparing pixels.
use crate::codec::jxl::{self, Cancel};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

/// Interleaved RGB or RGBA, 8 or 16 bits (native endian).
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub channels: u8,
    pub bits: u8,
    pub data: Vec<u8>,
    pub icc: Option<Vec<u8>>,
}

/// 8-bit RGBA for the GPU. Shrunk by a whole number if it exceeds the texture limit.
pub struct Preview {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    fn pixel(&self, i: usize) -> [u8; 4] {
        let step = self.bits as usize / 8;
        let base = i * self.channels as usize * step;
        let channel = |c: usize| {
            let p = base + c * step;
            if step == 2 {
                let v = u16::from_ne_bytes([self.data[p], self.data[p + 1]]) as u32;
                ((v * 255 + 32767) / 65535) as u8
            } else {
                self.data[p]
            }
        };
        let alpha = if self.channels == 4 { channel(3) } else { 255 };
        [channel(0), channel(1), channel(2), alpha]
    }

    pub fn preview(&self, limit: u32) -> Preview {
        let f = self.width.max(self.height).div_ceil(limit).max(1);
        let (width, height) = (self.width.div_ceil(f), self.height.div_ceil(f));
        let count = width as usize * height as usize;
        let mut rgba = Vec::with_capacity(count * 4);
        if f == 1 {
            for i in 0..count {
                rgba.extend_from_slice(&self.pixel(i));
            }
        } else {
            // Box average.
            for y in 0..height {
                for x in 0..width {
                    let mut sum = [0u32; 4];
                    let mut n = 0;
                    for sy in y * f..((y + 1) * f).min(self.height) {
                        for sx in x * f..((x + 1) * f).min(self.width) {
                            let i = sy as usize * self.width as usize + sx as usize;
                            for (s, v) in sum.iter_mut().zip(self.pixel(i)) {
                                *s += v as u32;
                            }
                            n += 1;
                        }
                    }
                    rgba.extend(sum.map(|s| (s / n) as u8));
                }
            }
        }
        Preview {
            width,
            height,
            rgba,
        }
    }
}

pub struct Source {
    pub path: PathBuf,
    pub file_size: usize,
    /// Original bytes, kept only for JPEG input.
    pub jpeg: Option<Vec<u8>>,
    pub image: Image,
    pub preview: Preview,
    pub notes: Vec<String>,
}

pub fn open(path: &Path, limit: u32, cancel: &Cancel) -> Result<Source, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file_size = bytes.len();
    let mut notes = Vec::new();

    let is_jxl = bytes.starts_with(&[0xff, 0x0a]) || bytes.get(4..8) == Some(&b"JXL "[..]);
    let (mut image, is_jpeg) = if is_jxl {
        (jxl::decode(&bytes, None, 0, cancel)?, false)
    } else {
        decode_other(&bytes, &mut notes).map_err(|e| e.to_string())?
    };

    // Pixels are always RGB here, so grey and CMYK profiles no longer apply.
    let not_rgb = |icc: &Vec<u8>| icc.get(16..20) != Some(&b"RGB "[..]);
    if image.icc.as_ref().is_some_and(not_rgb) {
        image.icc = None;
        notes.push("Non-RGB colour profile ignored; colours may shift".into());
    }

    let preview = image.preview(limit);
    if preview.width != image.width {
        notes.push("Preview is shrunk to fit the GPU; the saved file is full size".into());
    }
    Ok(Source {
        path: path.to_owned(),
        file_size,
        jpeg: is_jpeg.then_some(bytes),
        image,
        preview,
        notes,
    })
}

fn decode_other(bytes: &[u8], notes: &mut Vec<String>) -> image::ImageResult<(Image, bool)> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.no_limits();
    let is_jpeg = reader.format() == Some(ImageFormat::Jpeg);
    let mut decoder = reader.into_decoder()?;
    let icc = decoder.icc_profile().ok().flatten();
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);

    let (width, height, alpha) = (img.width(), img.height(), img.has_alpha());
    let color = img.color();
    let depth = color.bits_per_pixel() / color.channel_count() as u16;
    if depth > 16 {
        notes.push("Float image reduced to 16 bits".into());
    }
    let wide = |v: Vec<u16>| -> Vec<u8> { v.into_iter().flat_map(u16::to_ne_bytes).collect() };
    let data = match (depth > 8, alpha) {
        (false, false) => img.into_rgb8().into_raw(),
        (false, true) => img.into_rgba8().into_raw(),
        (true, false) => wide(img.into_rgb16().into_raw()),
        (true, true) => wide(img.into_rgba16().into_raw()),
    };
    let image = Image {
        width,
        height,
        channels: if alpha { 4 } else { 3 },
        bits: if depth > 8 { 16 } else { 8 },
        data,
        icc,
    };
    Ok((image, is_jpeg))
}
