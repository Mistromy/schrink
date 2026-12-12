//! WebP through libwebp, compiled from source by the libwebp-sys crate.
use crate::pixels::Image;
use libwebp_sys as w;
use std::{ffi::c_int, mem::MaybeUninit};

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub quality: f32,
    /// 0 fastest - 6 smallest.
    pub method: u8,
    pub lossless: bool,
    /// 100 = off, lower = more pre-processing before lossless coding.
    pub near_lossless: u8,
    pub alpha_quality: u8,
    pub sns: u8,
    pub filter_strength: u8,
    pub sharpness: u8,
    pub strong_filter: bool,
    pub autofilter: bool,
    pub segments: u8,
    pub partitions: u8,
    pub passes: u8,
    pub sharp_yuv: bool,
    /// Keep the colour of fully transparent pixels.
    pub exact: bool,
    /// Size in kB to aim for. 0 = off, quality is used.
    pub target_kb: u32,
    /// Quality to aim for in dB of PSNR. 0 = off.
    pub target_psnr: f32,
    pub multithreaded: bool,
    pub alpha_compression: bool,
    /// 0 none, 1 fast, 2 best.
    pub alpha_filtering: u8,
    /// 0 none, 1 segment smoothing, 2 pseudo-random dithering.
    pub preprocessing: u8,
    pub emulate_jpeg_size: bool,
    pub hint: Hint,
    pub qmin: u8,
    pub qmax: u8,
    pub low_memory: bool,
    /// 0-100: lets the encoder drop detail where the first partition would overflow.
    pub partition_limit: u8,
    /// Two frames that look like one still image, so Discord lets it be saved as a GIF.
    pub discord: bool,
    /// Discord frames the other way round: a nearly empty frame first, then the image,
    /// played once, for viewers that stop on the last frame.
    pub discord_invert: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Hint {
    Default,
    Picture,
    Photo,
    Graph,
}

impl Default for Settings {
    /// Squoosh's defaults.
    fn default() -> Self {
        Self {
            quality: 75.0,
            method: 4,
            lossless: false,
            near_lossless: 100,
            alpha_quality: 100,
            sns: 50,
            filter_strength: 60,
            sharpness: 0,
            strong_filter: true,
            autofilter: false,
            segments: 4,
            partitions: 0,
            passes: 1,
            sharp_yuv: false,
            exact: false,
            target_kb: 0,
            target_psnr: 0.0,
            multithreaded: true,
            alpha_compression: true,
            alpha_filtering: 1,
            preprocessing: 0,
            emulate_jpeg_size: false,
            hint: Hint::Default,
            qmin: 0,
            qmax: 100,
            low_memory: false,
            partition_limit: 0,
            discord: false,
            discord_invert: false,
        }
    }
}

pub fn encode(img: &Image, s: &Settings, meta: &super::meta::Metadata) -> Result<Vec<u8>, String> {
    // libwebp takes 8-bit input only.
    let rgba = super::timing::step("Convert pixels", || img.to_rgba8());
    let mut config = w::WebPConfig::new().map_err(|_| "WebP: wrong libwebp version")?;
    config.lossless = s.lossless as c_int;
    config.quality = s.quality;
    config.method = s.method as c_int;
    config.near_lossless = s.near_lossless as c_int;
    config.alpha_quality = s.alpha_quality as c_int;
    config.sns_strength = s.sns as c_int;
    config.filter_strength = s.filter_strength as c_int;
    config.filter_sharpness = s.sharpness as c_int;
    config.filter_type = s.strong_filter as c_int;
    config.autofilter = s.autofilter as c_int;
    config.segments = s.segments as c_int;
    config.partitions = s.partitions as c_int;
    config.pass = s.passes as c_int;
    config.use_sharp_yuv = s.sharp_yuv as c_int;
    config.exact = s.exact as c_int;
    config.target_size = (s.target_kb as c_int).saturating_mul(1000);
    config.target_PSNR = s.target_psnr;
    config.thread_level = s.multithreaded as c_int;
    config.alpha_compression = s.alpha_compression as c_int;
    config.alpha_filtering = s.alpha_filtering as c_int;
    config.preprocessing = s.preprocessing as c_int;
    config.emulate_jpeg_size = s.emulate_jpeg_size as c_int;
    config.low_memory = s.low_memory as c_int;
    config.partition_limit = s.partition_limit.min(100) as c_int;
    config.qmin = s.qmin.min(s.qmax) as c_int;
    config.qmax = s.qmax as c_int;
    config.image_hint = match s.hint {
        Hint::Default => w::WebPImageHint::WEBP_HINT_DEFAULT,
        Hint::Picture => w::WebPImageHint::WEBP_HINT_PICTURE,
        Hint::Photo => w::WebPImageHint::WEBP_HINT_PHOTO,
        Hint::Graph => w::WebPImageHint::WEBP_HINT_GRAPH,
    };
    if unsafe { w::WebPValidateConfig(&config) } == 0 {
        return Err("WebP: invalid settings".into());
    }

    let bitstream = super::timing::step("Encode (libwebp)", || -> Result<Vec<u8>, String> {
        Ok(unsafe {
            let mut picture = w::WebPPicture::new().map_err(|_| "WebP: wrong libwebp version")?;
            picture.use_argb = s.lossless as c_int;
            picture.width = img.width as c_int;
            picture.height = img.height as c_int;
            let stride = img.width as c_int * 4;
            if w::WebPPictureImportRGBA(&mut picture, rgba.as_ptr(), stride) == 0 {
                w::WebPPictureFree(&mut picture);
                return Err("WebP: image too large or out of memory".into());
            }
            let mut writer = MaybeUninit::<w::WebPMemoryWriter>::uninit();
            w::WebPMemoryWriterInit(writer.as_mut_ptr());
            let mut writer = writer.assume_init();
            picture.writer = Some(w::WebPMemoryWrite);
            picture.custom_ptr = (&raw mut writer).cast();
            let ok = w::WebPEncode(&config, &mut picture) != 0;
            let code = picture.error_code;
            w::WebPPictureFree(&mut picture);
            if !ok {
                w::WebPMemoryWriterClear(&mut writer);
                return Err(format!("WebP: encoding failed ({code:?})"));
            }
            let bytes = std::slice::from_raw_parts(writer.mem, writer.size).to_vec();
            w::WebPMemoryWriterClear(&mut writer);
            bytes
        })
    })?;

    if s.discord {
        return super::timing::step("Add Discord frame and metadata", || {
            animated(&bitstream, &rgba, img, meta, s.discord_invert)
        });
    }
    let chunks: Vec<(&std::ffi::CStr, &[u8])> = [
        (c"ICCP", img.icc.as_deref()),
        (c"EXIF", meta.exif.as_deref()),
        (c"XMP ", meta.xmp.as_deref()),
    ]
    .into_iter()
    .filter_map(|(name, data)| data.map(|d| (name, d)))
    .collect();
    if chunks.is_empty() {
        Ok(bitstream)
    } else {
        super::timing::step("Add metadata", || with_chunks(&bitstream, &chunks))
    }
}

/// Wraps the image in the extended container to add a colour profile and metadata.
fn with_chunks(bitstream: &[u8], chunks: &[(&std::ffi::CStr, &[u8])]) -> Result<Vec<u8>, String> {
    unsafe {
        let mux = w::WebPMuxNew();
        if mux.is_null() {
            return Err("WebP: out of memory".into());
        }
        let image = w::WebPData {
            bytes: bitstream.as_ptr(),
            size: bitstream.len(),
        };
        let mut out = w::WebPData::default();
        let mut ok = w::WebPMuxSetImage(mux, &image, 1) == w::WebPMuxError::WEBP_MUX_OK;
        for (name, data) in chunks {
            let data = w::WebPData {
                bytes: data.as_ptr(),
                size: data.len(),
            };
            ok = ok
                && w::WebPMuxSetChunk(mux, name.as_ptr(), &data, 1) == w::WebPMuxError::WEBP_MUX_OK;
        }
        ok = ok && w::WebPMuxAssemble(mux, &mut out) == w::WebPMuxError::WEBP_MUX_OK;
        w::WebPMuxDelete(mux);
        if !ok {
            w::WebPDataClear(&mut out);
            return Err("WebP: could not add the colour profile or metadata".into());
        }
        let bytes = std::slice::from_raw_parts(out.bytes, out.size).to_vec();
        w::WebPDataClear(&mut out);
        Ok(bytes)
    }
}

/// An animated WebP of two frames that looks like the still image: frame 1 is the image,
/// frame 2 redraws one corner pixel with its own colour (a few dozen bytes). Apps that
/// only keep animations, like Discord's GIF picker, then accept it.
/// `invert`: the corner pixel first, shown briefly on an empty canvas, then the image,
/// played once so it stays on the image.
fn animated(
    still: &[u8],
    rgba: &[u8],
    img: &Image,
    meta: &super::meta::Metadata,
    invert: bool,
) -> Result<Vec<u8>, String> {
    // The image's own chunks (ALPH, VP8 or VP8L), without the outer container.
    let frame1 = image_chunks(still)?;
    // 1x1 lossless frame with the top-left pixel, drawn without blending: no visible change.
    let pixel = unsafe {
        let mut out = std::ptr::null_mut();
        let size = w::WebPEncodeLosslessRGBA(rgba.as_ptr(), 1, 1, 4, &mut out);
        if size == 0 || out.is_null() {
            return Err("WebP: could not make the second frame".into());
        }
        let bytes = std::slice::from_raw_parts(out, size).to_vec();
        w::WebPFree(out.cast());
        bytes
    };
    let frame2 = image_chunks(&pixel)?;

    let (width, height) = (img.width, img.height);
    let u24 = |v: u32| {
        [
            (v & 0xFF) as u8,
            (v >> 8 & 0xFF) as u8,
            (v >> 16 & 0xFF) as u8,
        ]
    };
    let mut body = Vec::new();
    let mut flags = 0x02u8; // animation
    if img.channels == 4 {
        flags |= 0x10;
    }
    if img.icc.is_some() {
        flags |= 0x20;
    }
    if meta.exif.is_some() {
        flags |= 0x08;
    }
    if meta.xmp.is_some() {
        flags |= 0x04;
    }
    let mut vp8x = vec![flags, 0, 0, 0];
    vp8x.extend(u24(width - 1));
    vp8x.extend(u24(height - 1));
    chunk(&mut body, b"VP8X", &vp8x);
    if let Some(icc) = &img.icc {
        chunk(&mut body, b"ICCP", icc);
    }
    // Transparent background; loop forever, or play once when inverted.
    let loops = if invert { 1u8 } else { 0 };
    chunk(&mut body, b"ANIM", &[0, 0, 0, 0, loops, 0]);
    let frame = |w: u32, h: u32, data: &[u8], ms: u32| {
        let mut f = Vec::new();
        f.extend(u24(0)); // x / 2
        f.extend(u24(0)); // y / 2
        f.extend(u24(w - 1));
        f.extend(u24(h - 1));
        f.extend(u24(ms));
        f.push(0x02); // no blending, keep the canvas
        f.extend_from_slice(data);
        f
    };
    if invert {
        // Many viewers raise shorter frames to 100 ms.
        chunk(&mut body, b"ANMF", &frame(1, 1, &frame2, 20));
        chunk(&mut body, b"ANMF", &frame(width, height, &frame1, 10_000));
    } else {
        chunk(&mut body, b"ANMF", &frame(width, height, &frame1, 10_000));
        chunk(&mut body, b"ANMF", &frame(1, 1, &frame2, 10_000));
    }
    if let Some(exif) = &meta.exif {
        chunk(&mut body, b"EXIF", exif);
    }
    if let Some(xmp) = &meta.xmp {
        chunk(&mut body, b"XMP ", xmp);
    }
    let mut out = b"RIFF".to_vec();
    out.extend(((body.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend(body);
    Ok(out)
}

/// Appends a RIFF chunk, padded to an even length.
fn chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(name);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

/// The ALPH, VP8 and VP8L chunks of a WebP file, with their headers, in order.
fn image_chunks(file: &[u8]) -> Result<Vec<u8>, String> {
    if file.len() < 12 || &file[..4] != b"RIFF" || &file[8..12] != b"WEBP" {
        return Err("WebP: unexpected file layout".into());
    }
    let mut at = 12;
    let mut out = Vec::new();
    while at + 8 <= file.len() {
        let name = &file[at..at + 4];
        let size = u32::from_le_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
        let end = (at + 8 + size + size % 2).min(file.len());
        if matches!(name, b"ALPH" | b"VP8 " | b"VP8L") {
            out.extend_from_slice(&file[at..end]);
        }
        at = end;
    }
    if out.is_empty() {
        return Err("WebP: no image data found".into());
    }
    Ok(out)
}
