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
    Default = 0,
    Psnr = 1,
    Ssim = 2,
    Iq = 3,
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
    pub sharp_yuv: bool,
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
            sharp_yuv: false,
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
    tune: c_int,
    sharpness: c_int,
    auto_tiling: c_int,
    sharp_yuv: c_int,
    threads: c_int,
}

unsafe extern "C" {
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
        message: *mut c_char,
        message_len: c_int,
    ) -> c_int;
    fn shim_avif_free(buffer: *mut u8);
}

pub fn encode(img: &Image, s: &Settings, threads: usize) -> Result<Vec<u8>, String> {
    let o = Options {
        quality: s.quality as c_int,
        quality_alpha: s.quality_alpha.map_or(-1, |q| q as c_int),
        lossless: s.lossless as c_int,
        speed: s.speed as c_int,
        subsampling: s.subsampling as c_int,
        depth: s.depth as c_int,
        encoder: s.resolved_encoder() as c_int,
        tune: s.tune as c_int,
        sharpness: s.sharpness as c_int,
        auto_tiling: s.auto_tiling as c_int,
        sharp_yuv: s.sharp_yuv as c_int,
        threads: threads as c_int,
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
    Ok(Image {
        width: width as u32,
        height: height as u32,
        channels: 4,
        bits: bits as u8,
        data,
        icc,
    })
}
