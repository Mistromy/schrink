//! JPEG through MozJPEG (shim/jpeg.c). "Fast" uses its libjpeg-turbo compatible defaults.
use crate::pixels::Image;
// Only the C shim calls MozJPEG, so name the crate here or Rust leaves it out of the link.
use mozjpeg_sys as _;
use std::ffi::{c_char, c_int, c_uint, c_ulong};

#[derive(Clone, Copy, PartialEq)]
pub enum ColorSpace {
    YCbCr = 3,
    Grey = 1,
    Rgb = 2,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Subsampling {
    Auto = 0,
    S444 = 1,
    S422 = 2,
    S420 = 3,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Encoder {
    MozJpeg,
    /// MozJPEG in its libjpeg-turbo compatible mode: much faster, larger files.
    Turbo,
    Jpegli,
}

/// Whether jpegli was compiled in (it needs fetch_jpegli.py).
pub const HAS_JPEGLI: bool = cfg!(has_jpegli);

#[derive(Clone, PartialEq)]
pub struct Settings {
    /// For a JPEG source: repack it without decoding (every pixel stays the same).
    pub lossless: bool,
    /// A restart marker every n rows of 8x8 blocks (0 none): a damaged file loses less.
    pub restart_rows: u16,
    // MozJPEG expert, -1 / None = MozJPEG's default.
    pub optimize_scans: i8,
    pub dc_scan_mode: i8,
    pub lambda1: Option<f32>,
    pub lambda2: Option<f32>,
    pub freq_split: i8,
    pub lambda_weights: i8,
    pub quality: u8,
    pub encoder: Encoder,
    /// jpegli: code in the XYB colour space. Smaller, but needs colour management to show right.
    pub xyb: bool,
    /// jpegli: vary quantisation across the image.
    pub adaptive: bool,
    /// jpegli: 0 sequential, 1 or 2 progressive.
    pub progressive_level: u8,
    /// jpegli: standard Annex K tables instead of its own.
    pub standard_tables: bool,
    pub progressive: bool,
    pub optimize_coding: bool,
    pub arithmetic: bool,
    pub smoothing: u8,
    pub color_space: ColorSpace,
    pub quant_table: u8,
    pub trellis: bool,
    pub trellis_dc: bool,
    pub trellis_multipass: bool,
    pub trellis_opt_zero: bool,
    pub trellis_opt_table: bool,
    pub trellis_loops: u8,
    pub deringing: bool,
    pub subsampling: Subsampling,
    /// None: same as quality.
    pub chroma_quality: Option<u8>,
    /// Keep quantisation tables 8-bit, for old or strict decoders.
    pub force_baseline: bool,
}

impl Default for Settings {
    /// Squoosh's defaults.
    fn default() -> Self {
        Self {
            lossless: false,
            restart_rows: 0,
            optimize_scans: -1,
            dc_scan_mode: -1,
            lambda1: None,
            lambda2: None,
            freq_split: -1,
            lambda_weights: -1,
            quality: 75,
            encoder: if HAS_JPEGLI {
                Encoder::Jpegli
            } else {
                Encoder::MozJpeg
            },
            xyb: false,
            adaptive: true,
            progressive_level: 2,
            standard_tables: false,
            progressive: true,
            optimize_coding: true,
            arithmetic: false,
            smoothing: 0,
            color_space: ColorSpace::YCbCr,
            quant_table: 3,
            trellis: true,
            trellis_dc: true,
            trellis_multipass: false,
            trellis_opt_zero: false,
            trellis_opt_table: false,
            trellis_loops: 1,
            deringing: true,
            subsampling: Subsampling::Auto,
            chroma_quality: None,
            force_baseline: false,
        }
    }
}

#[repr(C)]
struct Options {
    quality: c_int,
    fastest: c_int,
    progressive: c_int,
    optimize_coding: c_int,
    arithmetic: c_int,
    smoothing: c_int,
    color_space: c_int,
    quant_table: c_int,
    trellis: c_int,
    trellis_dc: c_int,
    trellis_multipass: c_int,
    trellis_opt_zero: c_int,
    trellis_opt_table: c_int,
    trellis_loops: c_int,
    deringing: c_int,
    subsampling: c_int,
    chroma_quality: c_int,
    force_baseline: c_int,
    restart_rows: c_int,
    optimize_scans: c_int,
    dc_scan_mode: c_int,
    lambda1: f32,
    lambda2: f32,
    freq_split: c_int,
    lambda_weights: c_int,
}

unsafe extern "C" {
    fn shim_jpeg_encode(
        pixels: *const u8,
        width: c_int,
        height: c_int,
        options: *const Options,
        icc: *const u8,
        icc_len: c_uint,
        out: *mut *mut u8,
        out_len: *mut c_ulong,
        message: *mut c_char,
        message_len: c_int,
    ) -> c_int;
    fn shim_jpeg_free(buffer: *mut u8);
    fn shim_jpeg_repack(
        input: *const u8,
        input_len: c_ulong,
        progressive: c_int,
        arithmetic: c_int,
        out: *mut *mut u8,
        out_len: *mut c_ulong,
        message: *mut c_char,
        message_len: c_int,
    ) -> c_int;
}

/// Repacks a JPEG losslessly (every pixel stays the same): optimised Huffman tables and,
/// if chosen, progressive scans. Its metadata is kept as `keep` says; the EXIF orientation
/// stays, since the pixels are not turned.
pub fn repack(jpeg: &[u8], s: &Settings, keep: super::meta::Keep) -> Result<Vec<u8>, String> {
    let bytes = super::timing::step("Repack JPEG (MozJPEG)", || repack_data(jpeg, s))?;
    Ok(super::timing::step("Add metadata", || {
        let kept = super::meta::filter_jpeg(jpeg, keep);
        super::meta::with_segments(&bytes, &super::meta::jpeg_segments(&kept))
    }))
}

/// The repacked image data, without metadata.
fn repack_data(jpeg: &[u8], s: &Settings) -> Result<Vec<u8>, String> {
    let mut out = std::ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let mut message = [0 as c_char; 200];
    let r = unsafe {
        shim_jpeg_repack(
            jpeg.as_ptr(),
            jpeg.len() as c_ulong,
            s.progressive as c_int,
            s.arithmetic as c_int,
            &mut out,
            &mut out_len,
            message.as_mut_ptr(),
            message.len() as c_int,
        )
    };
    if r != 0 || out.is_null() {
        return Err(format!("JPEG repack: {}", super::c_message(&message)));
    }
    let bytes = unsafe { std::slice::from_raw_parts(out, out_len as usize) }.to_vec();
    unsafe { shim_jpeg_free(out) };
    Ok(bytes)
}

#[repr(C)]
struct JpegliOptions {
    quality: c_int,
    xyb: c_int,
    adaptive: c_int,
    progressive_level: c_int,
    standard_tables: c_int,
    subsampling: c_int,
    force_baseline: c_int,
}

#[cfg(has_jpegli)]
unsafe extern "C" {
    fn shim_jpegli_encode(
        pixels: *const u8,
        width: c_int,
        height: c_int,
        options: *const JpegliOptions,
        icc: *const u8,
        icc_len: c_uint,
        out: *mut *mut u8,
        out_len: *mut c_ulong,
        message: *mut c_char,
        message_len: c_int,
    ) -> c_int;
}

fn encode_jpegli(img: &Image, rgb: &[u8], s: &Settings) -> Result<Vec<u8>, String> {
    let o = JpegliOptions {
        quality: s.quality as c_int,
        xyb: s.xyb as c_int,
        adaptive: s.adaptive as c_int,
        progressive_level: if s.progressive {
            s.progressive_level as c_int
        } else {
            0
        },
        standard_tables: s.standard_tables as c_int,
        subsampling: s.subsampling as c_int,
        force_baseline: s.force_baseline as c_int,
    };
    #[cfg(has_jpegli)]
    {
        let icc = img.icc.as_deref().unwrap_or(&[]);
        let mut out = std::ptr::null_mut();
        let mut out_len: c_ulong = 0;
        let mut message = [0 as c_char; 200];
        let r = unsafe {
            shim_jpegli_encode(
                rgb.as_ptr(),
                img.width as c_int,
                img.height as c_int,
                &o,
                icc.as_ptr(),
                icc.len() as c_uint,
                &mut out,
                &mut out_len,
                message.as_mut_ptr(),
                message.len() as c_int,
            )
        };
        if r != 0 || out.is_null() {
            return Err(format!("jpegli: {}", super::c_message(&message)));
        }
        let bytes = unsafe { std::slice::from_raw_parts(out, out_len as usize) }.to_vec();
        unsafe { shim_jpeg_free(out) };
        Ok(bytes)
    }
    #[cfg(not(has_jpegli))]
    {
        let _ = (img, rgb, o);
        Err("jpegli is not built in; run fetch_jpegli.py and rebuild".into())
    }
}

pub fn encode(img: &Image, s: &Settings, meta: &super::meta::Metadata) -> Result<Vec<u8>, String> {
    use super::timing::step;
    // JPEG has no alpha: transparent areas become white.
    let rgb = step("Convert pixels", || img.to_rgb8_on_white());
    let name = match s.encoder {
        Encoder::MozJpeg => "Encode (MozJPEG)",
        Encoder::Turbo => "Encode (MozJPEG, fast mode)",
        Encoder::Jpegli => "Encode (jpegli)",
    };
    let bytes = step(name, || encode_pixels(img, &rgb, s))?;
    if meta.is_empty() {
        return Ok(bytes);
    }
    Ok(step("Add metadata", || {
        super::meta::into_jpeg(&bytes, meta)
    }))
}

fn encode_pixels(img: &Image, rgb: &[u8], s: &Settings) -> Result<Vec<u8>, String> {
    if s.encoder == Encoder::Jpegli {
        return encode_jpegli(img, rgb, s);
    }
    let o = Options {
        quality: s.quality as c_int,
        fastest: (s.encoder == Encoder::Turbo) as c_int,
        progressive: s.progressive as c_int,
        optimize_coding: s.optimize_coding as c_int,
        arithmetic: s.arithmetic as c_int,
        smoothing: s.smoothing as c_int,
        color_space: s.color_space as c_int,
        quant_table: s.quant_table as c_int,
        trellis: s.trellis as c_int,
        trellis_dc: s.trellis_dc as c_int,
        trellis_multipass: s.trellis_multipass as c_int,
        trellis_opt_zero: s.trellis_opt_zero as c_int,
        trellis_opt_table: s.trellis_opt_table as c_int,
        trellis_loops: s.trellis_loops as c_int,
        deringing: s.deringing as c_int,
        subsampling: s.subsampling as c_int,
        chroma_quality: s.chroma_quality.map_or(-1, c_int::from),
        force_baseline: s.force_baseline as c_int,
        restart_rows: s.restart_rows as c_int,
        optimize_scans: s.optimize_scans as c_int,
        dc_scan_mode: s.dc_scan_mode as c_int,
        lambda1: s.lambda1.unwrap_or(-1.0),
        lambda2: s.lambda2.unwrap_or(-1.0),
        freq_split: s.freq_split as c_int,
        lambda_weights: s.lambda_weights as c_int,
    };
    let icc = img.icc.as_deref().unwrap_or(&[]);
    let mut out = std::ptr::null_mut();
    let mut out_len: c_ulong = 0;
    let mut message = [0 as c_char; 200];
    let r = unsafe {
        shim_jpeg_encode(
            rgb.as_ptr(),
            img.width as c_int,
            img.height as c_int,
            &o,
            icc.as_ptr(),
            icc.len() as c_uint,
            &mut out,
            &mut out_len,
            message.as_mut_ptr(),
            message.len() as c_int,
        )
    };
    if r != 0 || out.is_null() {
        return Err(format!("JPEG: {}", super::c_message(&message)));
    }
    let bytes = unsafe { std::slice::from_raw_parts(out, out_len as usize) }.to_vec();
    unsafe { shim_jpeg_free(out) };
    Ok(bytes)
}
