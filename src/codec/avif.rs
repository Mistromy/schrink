//! AVIF through libavif (shim/avif.c): SVT-AV1 or libaom to encode, dav1d to decode.
use crate::pixels::Image;
use std::ffi::{c_char, c_int, c_uint};

#[derive(Clone, Copy, PartialEq)]
pub enum Subsampling {
    S444 = 0,
    S422 = 1,
    S420 = 2,
    S400 = 3,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Encoder {
    Auto = 0,
    Svt = 1,
    Aom = 2,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tune {
    Default,
    Iq,
    Ssim,
    Psnr,
    /// SVT-AV1 only.
    MsSsim,
    /// SVT-AV1 only.
    VisualQuality,
}

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub quality: u8,
    /// None: same as quality.
    pub quality_alpha: Option<u8>,
    pub lossless: bool,
    /// 0 slowest - 10 fastest.
    pub speed: u8,
    pub subsampling: Subsampling,
    pub depth: u8,
    pub encoder: Encoder,
    pub tune: Tune,
    pub sharpness: u8,
    pub auto_tiling: bool,
    pub tile_rows_log2: u8,
    pub tile_cols_log2: u8,
    pub sharp_yuv: bool,
    /// Film grain synthesis strength, 0 = off.
    pub grain: u8,
    /// Remove the source's own noise before encoding, when grain is on.
    pub grain_denoise: bool,
    pub quant_matrices: bool,
    pub qm_min: u8,
    pub qm_max: u8,
    /// SVT-AV1 only.
    pub variance_boost: bool,
    pub variance_strength: u8,
    pub variance_octile: u8,
    /// libaom only.
    pub chroma_deltaq: bool,
    /// libaom only, -1 = encoder default.
    pub aq_mode: i8,
    /// Extra "key=value" lines, one per line, for the encoder in use.
    pub extra: String,
    /// Limited ("TV") range YUV, which some video tools expect. Full range keeps more shades.
    pub limited_range: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quality: 60,
            quality_alpha: None,
            lossless: false,
            speed: 6,
            subsampling: Subsampling::S420,
            depth: 8,
            encoder: Encoder::Auto,
            tune: Tune::Default,
            sharpness: 0,
            auto_tiling: true,
            tile_rows_log2: 0,
            tile_cols_log2: 0,
            sharp_yuv: false,
            grain: 0,
            grain_denoise: true,
            quant_matrices: false,
            qm_min: 8,
            qm_max: 15,
            variance_boost: false,
            variance_strength: 2,
            variance_octile: 6,
            chroma_deltaq: false,
            aq_mode: -1,
            extra: String::new(),
            limited_range: false,
        }
    }
}

impl Settings {
    /// SVT-AV1 only encodes lossy 4:2:0 at 8 or 10 bits; libaom does everything.
    pub fn svt_possible(&self) -> bool {
        !self.lossless && self.subsampling == Subsampling::S420 && self.depth <= 10
    }

    pub fn resolved_encoder(&self) -> Encoder {
        match self.encoder {
            Encoder::Auto if self.svt_possible() => Encoder::Svt,
            Encoder::Auto => Encoder::Aom,
            Encoder::Svt if !self.svt_possible() => Encoder::Aom,
            e => e,
        }
    }

    /// The options sent to the encoder, one "key=value" per line.
    pub fn encoder_options(&self) -> String {
        let svt = self.resolved_encoder() == Encoder::Svt;
        let mut o: Vec<String> = Vec::new();
        let mut set = |k: &str, v: String| o.push(format!("{k}={v}"));
        let tune = match (self.tune, svt) {
            (Tune::Default, _) => None,
            (Tune::VisualQuality, true) => Some("0"),
            (Tune::Psnr, true) => Some("1"),
            (Tune::Ssim, true) => Some("2"),
            (Tune::Iq, true) => Some("3"),
            (Tune::MsSsim, true) => Some("4"),
            (Tune::Psnr, false) => Some("psnr"),
            (Tune::Ssim, false) => Some("ssim"),
            (Tune::Iq, false) => Some("iq"),
            (_, false) => None,
        };
        if let Some(t) = tune {
            set("tune", t.into());
        }
        if self.sharpness > 0 {
            set("sharpness", self.sharpness.to_string());
        }
        if self.grain > 0 && !self.lossless {
            if svt {
                set("film-grain", self.grain.to_string());
                set("film-grain-denoise", (self.grain_denoise as u8).to_string());
            } else {
                set("denoise-noise-level", self.grain.to_string());
                set(
                    "enable-dnl-denoising",
                    (self.grain_denoise as u8).to_string(),
                );
            }
        }
        if self.quant_matrices && !self.lossless {
            set("enable-qm", "1".into());
            set("qm-min", self.qm_min.min(self.qm_max).to_string());
            set("qm-max", self.qm_max.to_string());
        }
        if svt && self.variance_boost {
            set("enable-variance-boost", "1".into());
            set(
                "variance-boost-strength",
                self.variance_strength.to_string(),
            );
            set("variance-octile", self.variance_octile.to_string());
        }
        if !svt {
            if self.chroma_deltaq {
                set("enable-chroma-deltaq", "1".into());
            }
            if self.aq_mode >= 0 {
                set("aq-mode", self.aq_mode.to_string());
            }
        }
        for line in self.extra.lines() {
            let line = line.trim();
            if line.contains('=') {
                o.push(line.to_owned());
            }
        }
        o.join("\n")
    }
}

#[repr(C)]
struct Options {
    quality: c_int,
    quality_alpha: c_int,
    lossless: c_int,
    speed: c_int,
    subsampling: c_int,
    depth: c_int,
    encoder: c_int,
    auto_tiling: c_int,
    tile_rows_log2: c_int,
    tile_cols_log2: c_int,
    sharp_yuv: c_int,
    threads: c_int,
    extra: *const c_char,
    exif: *const u8,
    exif_len: usize,
    xmp: *const u8,
    xmp_len: usize,
    limited_range: c_int,
}

/// Loads libavif and the AV1 encoders and decoder, which are otherwise loaded on first use.
pub fn warm_up() {
    // SAFETY: takes nothing, returns a static string.
    unsafe {
        avifVersion();
    }
}

unsafe extern "C" {
    fn avifVersion() -> *const std::ffi::c_char;
    fn shim_avif_encode(
        pixels: *const u8,
        width: c_int,
        height: c_int,
        channels: c_int,
        bits: c_int,
        icc: *const u8,
        icc_len: c_uint,
        options: *const Options,
        out: *mut *mut u8,
        out_len: *mut usize,
        message: *mut c_char,
        message_len: c_int,
    ) -> c_int;
    fn shim_avif_decode(
        data: *const u8,
        len: usize,
        threads: c_int,
        pixels: *mut *mut u8,
        width: *mut c_int,
        height: *mut c_int,
        bits: *mut c_int,
        icc: *mut *mut u8,
        icc_len: *mut usize,
        exif: *mut *mut u8,
        exif_len: *mut usize,
        xmp: *mut *mut u8,
        xmp_len: *mut usize,
        message: *mut c_char,
        message_len: c_int,
    ) -> c_int;
    fn shim_avif_free(buffer: *mut u8);
}

pub fn encode(
    img: &Image,
    s: &Settings,
    threads: usize,
    meta: &super::meta::Metadata,
) -> Result<Vec<u8>, String> {
    let exif = meta.exif.as_deref().unwrap_or(&[]);
    let xmp = meta.xmp.as_deref().unwrap_or(&[]);
    let extra = std::ffi::CString::new(s.encoder_options())
        .map_err(|_| "AVIF: encoder options contain a null character")?;
    let o = Options {
        quality: s.quality as c_int,
        quality_alpha: s.quality_alpha.map_or(-1, |q| q as c_int),
        lossless: s.lossless as c_int,
        speed: s.speed as c_int,
        subsampling: s.subsampling as c_int,
        depth: s.depth as c_int,
        encoder: s.resolved_encoder() as c_int,
        auto_tiling: s.auto_tiling as c_int,
        tile_rows_log2: s.tile_rows_log2 as c_int,
        tile_cols_log2: s.tile_cols_log2 as c_int,
        sharp_yuv: s.sharp_yuv as c_int,
        threads: threads as c_int,
        extra: extra.as_ptr(),
        exif: exif.as_ptr(),
        exif_len: exif.len(),
        xmp: xmp.as_ptr(),
        xmp_len: xmp.len(),
        limited_range: s.limited_range as c_int,
    };
    let icc = img.icc.as_deref().unwrap_or(&[]);
    let mut out = std::ptr::null_mut();
    let mut out_len = 0usize;
    let mut message = [0 as c_char; 300];
    let r = unsafe {
        shim_avif_encode(
            img.data.as_ptr(),
            img.width as c_int,
            img.height as c_int,
            img.channels as c_int,
            img.bits as c_int,
            icc.as_ptr(),
            icc.len() as c_uint,
            &o,
            &mut out,
            &mut out_len,
            message.as_mut_ptr(),
            message.len() as c_int,
        )
    };
    if r != 0 || out.is_null() {
        return Err(format!("AVIF: {}", super::c_message(&message)));
    }
    let bytes = unsafe { std::slice::from_raw_parts(out, out_len) }.to_vec();
    unsafe { shim_avif_free(out) };
    Ok(bytes)
}

pub fn decode(data: &[u8], threads: usize) -> Result<Image, String> {
    decode_with_metadata(data, threads).map(|(img, _)| img)
}

/// Decodes a source file, with its EXIF and XMP.
pub fn decode_with_metadata(
    data: &[u8],
    threads: usize,
) -> Result<(Image, super::meta::Metadata), String> {
    let mut exif = std::ptr::null_mut();
    let mut exif_len = 0usize;
    let mut xmp = std::ptr::null_mut();
    let mut xmp_len = 0usize;
    let mut pixels = std::ptr::null_mut();
    let (mut width, mut height, mut bits) = (0, 0, 8);
    let mut icc = std::ptr::null_mut();
    let mut icc_len = 0usize;
    let mut message = [0 as c_char; 300];
    let r = unsafe {
        shim_avif_decode(
            data.as_ptr(),
            data.len(),
            threads as c_int,
            &mut pixels,
            &mut width,
            &mut height,
            &mut bits,
            &mut icc,
            &mut icc_len,
            &mut exif,
            &mut exif_len,
            &mut xmp,
            &mut xmp_len,
            message.as_mut_ptr(),
            message.len() as c_int,
        )
    };
    if r != 0 || pixels.is_null() {
        return Err(format!("AVIF: {}", super::c_message(&message)));
    }
    let size = width as usize * height as usize * 4 * (bits as usize / 8);
    let data = unsafe { std::slice::from_raw_parts(pixels, size) }.to_vec();
    unsafe { shim_avif_free(pixels) };
    let icc = (!icc.is_null()).then(|| {
        let v = unsafe { std::slice::from_raw_parts(icc, icc_len) }.to_vec();
        unsafe { shim_avif_free(icc) };
        v
    });
    // SAFETY: each is null or a malloc'd buffer of that length from the shim.
    let take = |p: *mut u8, len: usize| {
        (!p.is_null()).then(|| {
            let v = unsafe { std::slice::from_raw_parts(p, len) }.to_vec();
            unsafe { shim_avif_free(p) };
            v
        })
    };
    let meta = super::meta::Metadata::new(take(exif, exif_len), take(xmp, xmp_len));
    Ok((
        Image {
            width: width as u32,
            height: height as u32,
            channels: 4,
            bits: bits as u8,
            data,
            icc,
        },
        meta,
    ))
}
