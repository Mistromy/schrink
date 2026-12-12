//! Opening files and preparing pixels.
use crate::codec::{
    avif,
    jxl::{self, Cancel},
};
use fast_image_resize as fir;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    time::{Duration, Instant},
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
    /// Halved copies, each half the size of the one before (width, height, RGBA), so the
    /// GPU reads a small copy when the image is shown small.
    pub mips: Vec<(u32, u32, Vec<u8>)>,
}

/// Halves RGBA pixels with a 2x2 average, down to 1 pixel.
fn mips(mut width: u32, mut height: u32, rgba: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut levels: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    while width > 1 || height > 1 {
        let src = levels.last().map_or(rgba, |l| l.2.as_slice());
        // The sizes the GPU expects for each level: halved, rounded down, at least 1.
        let (w, h) = ((width / 2).max(1), (height / 2).max(1));
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            let (y0, y1) = ((y * 2) as usize, ((y * 2 + 1).min(height - 1)) as usize);
            for x in 0..w {
                let (x0, x1) = ((x * 2) as usize, ((x * 2 + 1).min(width - 1)) as usize);
                let at =
                    |x: usize, y: usize, c: usize| src[(y * width as usize + x) * 4 + c] as u32;
                for c in 0..4 {
                    let sum = at(x0, y0, c) + at(x1, y0, c) + at(x0, y1, c) + at(x1, y1, c);
                    out.push(((sum + 2) / 4) as u8);
                }
            }
        }
        levels.push((w, h, out));
        (width, height) = (w, h);
    }
    levels
}

impl Image {
    /// 8-bit RGBA, for encoders that only take that.
    pub fn to_rgba8(&self) -> Vec<u8> {
        let count = self.width as usize * self.height as usize;
        (0..count).flat_map(|i| self.pixel(i)).collect()
    }

    /// 8-bit RGB with transparency blended onto white, for formats without alpha.
    pub fn to_rgb8_on_white(&self) -> Vec<u8> {
        let count = self.width as usize * self.height as usize;
        (0..count)
            .flat_map(|i| {
                let [r, g, b, a] = self.pixel(i).map(u32::from);
                let over = |c: u32| ((c * a + 255 * (255 - a) + 127) / 255) as u8;
                [over(r), over(g), over(b)]
            })
            .collect()
    }

    /// Removes the alpha channel if every pixel is fully opaque.
    pub fn drop_opaque_alpha(&mut self) {
        if self.channels != 4 {
            return;
        }
        let step = self.bits as usize / 8;
        let opaque = self.data.chunks_exact(4 * step).all(|p| {
            if step == 2 {
                u16::from_ne_bytes([p[6], p[7]]) == u16::MAX
            } else {
                p[3] == 255
            }
        });
        if !opaque {
            return;
        }
        self.data = self
            .data
            .chunks_exact(4 * step)
            .flat_map(|p| p[..3 * step].to_vec())
            .collect();
        self.channels = 3;
    }

    /// 8-bit RGBA of the pixel at index `i` (row by row).
    pub fn pixel(&self, i: usize) -> [u8; 4] {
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
        self.preview_timed(limit).0
    }

    /// The preview, how long the 8-bit copy took and how long the zoomed-out copies took.
    pub fn preview_timed(&self, limit: u32) -> (Preview, Duration, Duration) {
        let started = Instant::now();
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
        let to_8bit = started.elapsed();
        let started = Instant::now();
        let mips = mips(width, height, &rgba);
        let preview = Preview {
            width,
            height,
            rgba,
            mips,
        };
        (preview, to_8bit, started.elapsed())
    }

    /// The `w` x `h` pixels starting at `x`, `y`.
    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> Image {
        let px = self.channels as usize * self.bits as usize / 8;
        let row = self.width as usize * px;
        let mut data = Vec::with_capacity(w as usize * h as usize * px);
        for line in y..y + h {
            let start = line as usize * row + x as usize * px;
            data.extend_from_slice(&self.data[start..start + w as usize * px]);
        }
        Image {
            width: w,
            height: h,
            channels: self.channels,
            bits: self.bits,
            data,
            icc: self.icc.clone(),
        }
    }
}

pub struct Source {
    pub path: PathBuf,
    pub file_size: usize,
    /// Original bytes, kept only for JPEG input.
    pub jpeg: Option<Vec<u8>>,
    /// A JPEG source with full colour resolution (4:4:4) or greyscale.
    pub jpeg_444: bool,
    /// The detected format as an extension, for example ".png".
    pub kind: String,
    /// Facts about the file, one per line.
    pub details: Vec<String>,
    pub image: Image,
    pub preview: Preview,
    pub notes: Vec<String>,
    /// EXIF and XMP, to copy into results.
    pub meta: crate::codec::meta::Metadata,
}

pub fn open(path: &Path, limit: u32, cancel: &Cancel) -> Result<Source, String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file_size = bytes.len();
    let mut notes = Vec::new();
    let mut meta = crate::codec::meta::Metadata::default();

    let is_jxl = bytes.starts_with(&[0xff, 0x0a]) || bytes.get(4..8) == Some(&b"JXL "[..]);
    let brand = bytes.get(8..12);
    let is_avif = bytes.get(4..8) == Some(&b"ftyp"[..])
        && (brand == Some(&b"avif"[..]) || brand == Some(&b"avis"[..]));
    let mut details = Vec::new();
    let (mut image, is_jpeg, kind) = if is_jxl {
        let image;
        (image, meta) = jxl::decode_with_metadata(&bytes, cancel)?;
        (image, false, ".jxl".to_owned())
    } else if is_avif {
        let mut image;
        (image, meta) = avif::decode_with_metadata(&bytes, jxl::resolve_threads(0))?;
        image.drop_opaque_alpha();
        (image, false, ".avif".to_owned())
    } else {
        decode_other(&bytes, &mut details, &mut notes, &mut meta).map_err(|e| e.to_string())?
    };
    if is_jpeg && let Some(line) = jpeg_details(&bytes) {
        details.push(line);
    }
    details.push(match image.icc.as_deref() {
        Some(icc) => {
            let name = icc_name(icc).unwrap_or_else(|| "unnamed".into());
            format!("Colour profile: {name}")
        }
        None => "No colour profile (sRGB assumed)".into(),
    });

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
        jpeg_444: details
            .iter()
            .any(|d| d.starts_with("JPEG: 4:4:4") || d.starts_with("JPEG: greyscale")),
        jpeg: is_jpeg.then_some(bytes),
        kind,
        details,
        image,
        preview,
        notes,
        meta,
    })
}

fn decode_other(
    bytes: &[u8],
    details: &mut Vec<String>,
    notes: &mut Vec<String>,
    meta: &mut crate::codec::meta::Metadata,
) -> image::ImageResult<(Image, bool, String)> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.no_limits();
    let format = reader.format();
    let is_jpeg = format == Some(ImageFormat::Jpeg);
    let format = match format {
        Some(ImageFormat::Png) => ".png".to_owned(),
        Some(ImageFormat::Jpeg) => ".jpeg".to_owned(),
        Some(ImageFormat::WebP) => ".webp".to_owned(),
        Some(ImageFormat::Tiff) => ".tiff".to_owned(),
        Some(ImageFormat::Bmp) => ".bmp".to_owned(),
        Some(f) => format!(".{f:?}").to_lowercase(),
        None => "unknown".to_owned(),
    };
    let mut decoder = reader.into_decoder()?;
    let icc = decoder.icc_profile().ok().flatten();
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    details.push(format!("Stored as {:?}", decoder.original_color_type()));
    let exif_data = decoder.exif_metadata().ok().flatten();
    let xmp_data = decoder.xmp_metadata().ok().flatten();
    let (exif, xmp) = (exif_data.is_some(), xmp_data.is_some());
    *meta = crate::codec::meta::Metadata::new(exif_data, xmp_data);
    details.push(match (exif, xmp) {
        (true, true) => "Metadata: EXIF, XMP".into(),
        (true, false) => "Metadata: EXIF".into(),
        (false, true) => "Metadata: XMP".into(),
        (false, false) => "Metadata: none".into(),
    });
    if orientation != Orientation::NoTransforms {
        details.push("Rotated according to EXIF".into());
    }
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    let color = img.color();
    if color.bits_per_pixel() / color.channel_count() as u16 > 16 {
        notes.push("Float image reduced to 16 bits".into());
    }
    Ok((from_dynamic(img, icc), is_jpeg, format))
}

/// Decodes PNG, JPEG, WebP and the like, ignoring metadata. For showing results.
pub fn decode_simple(bytes: &[u8]) -> Result<Image, String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    Ok(from_dynamic(img, None))
}

fn from_dynamic(img: DynamicImage, icc: Option<Vec<u8>>) -> Image {
    let (width, height, alpha) = (img.width(), img.height(), img.has_alpha());
    let color = img.color();
    let depth = color.bits_per_pixel() / color.channel_count() as u16;
    let wide = |v: Vec<u16>| -> Vec<u8> { v.into_iter().flat_map(u16::to_ne_bytes).collect() };
    let data = match (depth > 8, alpha) {
        (false, false) => img.into_rgb8().into_raw(),
        (false, true) => img.into_rgba8().into_raw(),
        (true, false) => wide(img.into_rgb16().into_raw()),
        (true, true) => wide(img.into_rgba16().into_raw()),
    };
    Image {
        width,
        height,
        channels: if alpha { 4 } else { 3 },
        bits: if depth > 8 { 16 } else { 8 },
        data,
        icc,
    }
}

/// Chroma subsampling and coding mode, read from the frame header.
fn jpeg_details(b: &[u8]) -> Option<String> {
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xDA {
            return None; // image data starts, no frame header found
        }
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        let is_frame = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_frame {
            let seg = b.get(i + 4..i + 2 + len)?;
            let count = *seg.get(5)? as usize;
            let factors: Vec<(u8, u8)> = (0..count)
                .filter_map(|c| seg.get(7 + c * 3).map(|f| (f >> 4, f & 15)))
                .collect();
            let coding = match marker {
                0xC0 | 0xC1 => "baseline",
                0xC2 | 0xC6 | 0xCA | 0xCE => "progressive",
                _ => "lossless or arithmetic",
            };
            let layout = match factors.as_slice() {
                [_] => "greyscale".to_owned(),
                [_, _, _, _] => "CMYK".to_owned(),
                [(h0, v0), (h1, v1), ..] => {
                    let ratio = (h0 / (*h1).max(1), v0 / (*v1).max(1));
                    match ratio {
                        (1, 1) => "4:4:4",
                        (2, 1) => "4:2:2",
                        (2, 2) => "4:2:0",
                        (1, 2) => "4:4:0",
                        (4, 1) => "4:1:1",
                        _ => "unusual subsampling",
                    }
                    .to_owned()
                }
                [] => return None,
            };
            return Some(format!("JPEG: {layout}, {coding}"));
        }
        i += 2 + len;
    }
    None
}

/// The profile's description, from its "desc" tag.
fn icc_name(icc: &[u8]) -> Option<String> {
    let be32 = |o: usize| -> Option<usize> {
        let b = icc.get(o..o + 4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let tags = be32(128)?.min(200);
    for t in 0..tags {
        let entry = 132 + t * 12;
        if icc.get(entry..entry + 4)? != b"desc" {
            continue;
        }
        let off = be32(entry + 4)?;
        let name = match icc.get(off..off + 4)? {
            // ICC v2: plain ASCII.
            b"desc" => {
                let len = be32(off + 8)?;
                String::from_utf8_lossy(icc.get(off + 12..off + 12 + len)?).into_owned()
            }
            // ICC v4: UTF-16, first language record.
            b"mluc" => {
                let len = be32(off + 20)?;
                let start = off + be32(off + 24)?;
                let units: Vec<u16> = icc
                    .get(start..start + len)?
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            _ => return None,
        };
        let name = name.trim_matches(char::from(0)).trim().to_owned();
        return (!name.is_empty()).then_some(name);
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
pub enum Filter {
    Lanczos3,
    Mitchell,
    CatmullRom,
    Hamming,
    Bilinear,
    Box,
    Nearest,
}

impl Filter {
    pub const ALL: [Filter; 7] = [
        Filter::Lanczos3,
        Filter::Mitchell,
        Filter::CatmullRom,
        Filter::Hamming,
        Filter::Bilinear,
        Filter::Box,
        Filter::Nearest,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Filter::Lanczos3 => "Lanczos3",
            Filter::Mitchell => "Mitchell",
            Filter::CatmullRom => "Catmull-Rom",
            Filter::Hamming => "Hamming",
            Filter::Bilinear => "Bilinear",
            Filter::Box => "Box",
            Filter::Nearest => "Nearest",
        }
    }

    fn algorithm(self) -> fir::ResizeAlg {
        use fir::{FilterType as F, ResizeAlg::Convolution as C};
        match self {
            Filter::Lanczos3 => C(F::Lanczos3),
            Filter::Mitchell => C(F::Mitchell),
            Filter::CatmullRom => C(F::CatmullRom),
            Filter::Hamming => C(F::Hamming),
            Filter::Bilinear => C(F::Bilinear),
            Filter::Box => C(F::Box),
            Filter::Nearest => fir::ResizeAlg::Nearest,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Resize {
    pub enabled: bool,
    pub width: u32,
    pub height: u32,
    pub keep_aspect: bool,
    pub filter: Filter,
}

impl Default for Resize {
    fn default() -> Self {
        Self {
            enabled: false,
            width: 1920,
            height: 1080,
            keep_aspect: true,
            filter: Filter::Lanczos3,
        }
    }
}

impl Resize {
    /// The new size, if resizing is on and changes anything.
    pub fn target(&self, width: u32, height: u32) -> Option<(u32, u32)> {
        let size = (self.width.max(1), self.height.max(1));
        (self.enabled && size != (width, height)).then_some(size)
    }

    /// Adapts the size to a newly opened image.
    pub fn fit_to(&mut self, width: u32, height: u32) {
        if !self.enabled {
            (self.width, self.height) = (width, height);
        } else if self.keep_aspect {
            self.height = scale(self.width, height, width);
        }
    }
}

/// `value * num / den`, rounded, at least 1.
pub fn scale(value: u32, num: u32, den: u32) -> u32 {
    ((value as f64 * num as f64 / den.max(1) as f64).round() as u32).max(1)
}

pub fn resize(img: &Image, width: u32, height: u32, filter: Filter) -> Result<Image, String> {
    use fir::{PixelType as P, images};
    let pixel = match (img.channels, img.bits) {
        (3, 8) => P::U8x3,
        (4, 8) => P::U8x4,
        (3, _) => P::U16x3,
        _ => P::U16x4,
    };
    let err = |e: &dyn std::fmt::Display| format!("resize: {e}");
    let src =
        images::ImageRef::new(img.width, img.height, &img.data, pixel).map_err(|e| err(&e))?;
    let mut dst = images::Image::new(width, height, pixel);
    // Alpha is premultiplied around the resize by default.
    let options = fir::ResizeOptions::new().resize_alg(filter.algorithm());
    fir::Resizer::new()
        .resize(&src, &mut dst, &options)
        .map_err(|e| err(&e))?;
    Ok(Image {
        width,
        height,
        channels: img.channels,
        bits: img.bits,
        data: dst.into_vec(),
        icc: img.icc.clone(),
    })
}

#[cfg(test)]
mod tests {
    /// The GPU rejects (and the app crashed on) halved copies of the wrong size or count.
    #[test]
    fn mip_sizes_match_the_gpu() {
        for (w, h) in [(6000u32, 4000u32), (1, 1), (5, 3), (1024, 1)] {
            let levels = super::mips(w, h, &vec![0u8; (w * h * 4) as usize]);
            let count = 32 - w.max(h).leading_zeros(); // floor(log2) + 1
            assert_eq!(levels.len() as u32 + 1, count, "{w}x{h}");
            for (i, (lw, lh, data)) in levels.iter().enumerate() {
                let l = i as u32 + 1;
                assert_eq!((*lw, *lh), ((w >> l).max(1), (h >> l).max(1)));
                assert_eq!(data.len(), (*lw * *lh * 4) as usize);
            }
        }
    }
}
