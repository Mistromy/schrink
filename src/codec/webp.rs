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
        }
    }
}

pub fn encode(img: &Image, s: &Settings) -> Result<Vec<u8>, String> {
    // libwebp takes 8-bit input only.
    let rgba = img.to_rgba8();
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

    let bitstream = unsafe {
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
    };

    match img.icc.as_deref() {
        Some(icc) => with_icc(&bitstream, icc),
        None => Ok(bitstream),
    }
}

/// Wraps the image in the extended container to add a colour profile.
fn with_icc(bitstream: &[u8], icc: &[u8]) -> Result<Vec<u8>, String> {
    unsafe {
        let mux = w::WebPMuxNew();
        if mux.is_null() {
            return Err("WebP: out of memory".into());
        }
        let image = w::WebPData {
            bytes: bitstream.as_ptr(),
            size: bitstream.len(),
        };
        let profile = w::WebPData {
            bytes: icc.as_ptr(),
            size: icc.len(),
        };
        let mut out = w::WebPData::default();
        let ok = w::WebPMuxSetImage(mux, &image, 1) == w::WebPMuxError::WEBP_MUX_OK
            && w::WebPMuxSetChunk(mux, c"ICCP".as_ptr(), &profile, 1)
                == w::WebPMuxError::WEBP_MUX_OK
            && w::WebPMuxAssemble(mux, &mut out) == w::WebPMuxError::WEBP_MUX_OK;
        w::WebPMuxDelete(mux);
        if !ok {
            w::WebPDataClear(&mut out);
            return Err("WebP: could not add the colour profile".into());
        }
        let bytes = std::slice::from_raw_parts(out.bytes, out.size).to_vec();
        w::WebPDataClear(&mut out);
        Ok(bytes)
    }
}
