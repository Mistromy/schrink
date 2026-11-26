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

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub quality: u8,
    /// libjpeg-turbo behaviour: much faster, larger files.
    pub fast: bool,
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
}

impl Default for Settings {
    /// Squoosh's defaults.
    fn default() -> Self {
        Self {
            quality: 75,
            fast: false,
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
}

pub fn encode(img: &Image, s: &Settings) -> Result<Vec<u8>, String> {
    // JPEG has no alpha: transparent areas become white.
    let rgb = img.to_rgb8_on_white();
    let o = Options {
        quality: s.quality as c_int,
        fastest: s.fast as c_int,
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
