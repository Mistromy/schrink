//! Hand-written subset of the libjxl 0.13.0 C API.
#![allow(non_snake_case)]
use std::ffi::{c_int, c_void};

pub type Status = c_int;
pub type RunInit = unsafe extern "C" fn(*mut c_void, usize) -> c_int;
pub type RunFunc = unsafe extern "C" fn(*mut c_void, u32, usize);

pub const ENC_SUCCESS: Status = 0;
pub const ENC_NEED_MORE_OUTPUT: Status = 2;

pub const DEC_SUCCESS: Status = 0;
pub const DEC_NEED_IMAGE_OUT_BUFFER: Status = 5;
pub const DEC_JPEG_NEED_MORE_OUTPUT: Status = 6;
pub const DEC_BOX_NEED_MORE_OUTPUT: Status = 7;
pub const DEC_BASIC_INFO: Status = 0x40;
pub const DEC_COLOR_ENCODING: Status = 0x100;
pub const DEC_FULL_IMAGE: Status = 0x1000;
pub const DEC_JPEG_RECONSTRUCTION: Status = 0x2000;
pub const DEC_BOX: Status = 0x4000;
pub const DEC_BOX_COMPLETE: Status = 0x8000;

pub const TYPE_UINT8: c_int = 2;
pub const TYPE_UINT16: c_int = 3;
pub const PROFILE_TARGET_DATA: c_int = 1;

// JxlEncoderFrameSettingId
pub const EFFORT: c_int = 0;
pub const DECODING_SPEED: c_int = 1;
pub const PHOTON_NOISE: c_int = 5;
pub const PATCHES: c_int = 8;
pub const EPF: c_int = 9;
pub const GABORISH: c_int = 10;
pub const MODULAR: c_int = 11;
pub const RESPONSIVE: c_int = 16;
pub const QPROGRESSIVE_AC: c_int = 18;
pub const PROGRESSIVE_DC: c_int = 19;
pub const BROTLI_EFFORT: c_int = 32;
pub const JPEG_RECON_LFS: c_int = 42;

#[repr(C)]
pub struct PixelFormat {
    pub num_channels: u32,
    pub data_type: c_int,
    pub endianness: c_int,
    pub align: usize,
}

#[repr(C)]
pub struct BasicInfo {
    pub have_container: c_int,
    pub xsize: u32,
    pub ysize: u32,
    pub bits_per_sample: u32,
    pub exponent_bits_per_sample: u32,
    pub intensity_target: f32,
    pub min_nits: f32,
    pub relative_to_max_display: c_int,
    pub linear_below: f32,
    pub uses_original_profile: c_int,
    pub have_preview: c_int,
    pub have_animation: c_int,
    pub orientation: c_int,
    pub num_color_channels: u32,
    pub num_extra_channels: u32,
    pub alpha_bits: u32,
    pub alpha_exponent_bits: u32,
    pub alpha_premultiplied: c_int,
    pub preview: [u32; 2],
    pub animation: [u32; 4],
    pub intrinsic_xsize: u32,
    pub intrinsic_ysize: u32,
    pub padding: [u8; 100],
}

#[repr(C)]
pub struct ColorEncoding {
    pub color_space: c_int,
    pub white_point: c_int,
    pub white_point_xy: [f64; 2],
    pub primaries: c_int,
    pub primaries_red_xy: [f64; 2],
    pub primaries_green_xy: [f64; 2],
    pub primaries_blue_xy: [f64; 2],
    pub transfer_function: c_int,
    pub gamma: f64,
    pub rendering_intent: c_int,
}

/// JxlCmsInterface: eight pointers, only ever copied from JxlGetDefaultCms.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CmsInterface(pub [*const c_void; 8]);

unsafe extern "C" {
    pub fn JxlGetDefaultCms() -> *const CmsInterface;

    pub fn JxlThreadParallelRunner(
        runner: *mut c_void,
        jxl: *mut c_void,
        init: RunInit,
        func: RunFunc,
        start: u32,
        end: u32,
    ) -> c_int;
    pub fn JxlThreadParallelRunnerCreate(mm: *const c_void, threads: usize) -> *mut c_void;
    pub fn JxlThreadParallelRunnerDestroy(runner: *mut c_void);

    pub fn JxlEncoderCreate(mm: *const c_void) -> *mut c_void;
    pub fn JxlEncoderDestroy(enc: *mut c_void);
    pub fn JxlEncoderGetError(enc: *mut c_void) -> c_int;
    pub fn JxlEncoderSetParallelRunner(
        enc: *mut c_void,
        run: *const c_void,
        opaque: *mut c_void,
    ) -> Status;
    pub fn JxlEncoderInitBasicInfo(info: *mut BasicInfo);
    pub fn JxlEncoderSetBasicInfo(enc: *mut c_void, info: *const BasicInfo) -> Status;
    pub fn JxlColorEncodingSetToSRGB(c: *mut ColorEncoding, gray: c_int);
    pub fn JxlEncoderSetColorEncoding(enc: *mut c_void, c: *const ColorEncoding) -> Status;
    pub fn JxlEncoderSetICCProfile(enc: *mut c_void, icc: *const u8, size: usize) -> Status;
    pub fn JxlEncoderFrameSettingsCreate(enc: *mut c_void, src: *const c_void) -> *mut c_void;
    pub fn JxlEncoderFrameSettingsSetOption(fs: *mut c_void, id: c_int, v: i64) -> Status;
    pub fn JxlEncoderFrameSettingsSetFloatOption(fs: *mut c_void, id: c_int, v: f32) -> Status;
    pub fn JxlEncoderSetFrameLossless(fs: *mut c_void, on: c_int) -> Status;
    pub fn JxlEncoderSetFrameDistance(fs: *mut c_void, distance: f32) -> Status;
    pub fn JxlEncoderDistanceFromQuality(quality: f32) -> f32;
    pub fn JxlEncoderStoreJPEGMetadata(enc: *mut c_void, on: c_int) -> Status;
    pub fn JxlEncoderAddJPEGFrame(fs: *const c_void, buf: *const u8, size: usize) -> Status;
    pub fn JxlEncoderAddImageFrame(
        fs: *const c_void,
        fmt: *const PixelFormat,
        buf: *const c_void,
        size: usize,
    ) -> Status;
    pub fn JxlEncoderCloseInput(enc: *mut c_void);
    pub fn JxlEncoderUseContainer(enc: *mut c_void, on: c_int) -> Status;
    pub fn JxlEncoderUseBoxes(enc: *mut c_void) -> Status;
    pub fn JxlEncoderAddBox(
        enc: *mut c_void,
        kind: *const u8,
        contents: *const u8,
        size: usize,
        compress: c_int,
    ) -> Status;
    pub fn JxlEncoderCloseBoxes(enc: *mut c_void);
    pub fn JxlEncoderSetExtraChannelDistance(
        fs: *mut c_void,
        index: usize,
        distance: f32,
    ) -> Status;
    pub fn JxlEncoderProcessOutput(
        enc: *mut c_void,
        next: *mut *mut u8,
        avail: *mut usize,
    ) -> Status;

    pub fn JxlDecoderCreate(mm: *const c_void) -> *mut c_void;
    pub fn JxlDecoderDestroy(dec: *mut c_void);
    pub fn JxlDecoderSetParallelRunner(
        dec: *mut c_void,
        run: *const c_void,
        opaque: *mut c_void,
    ) -> Status;
    pub fn JxlDecoderSubscribeEvents(dec: *mut c_void, events: c_int) -> Status;
    pub fn JxlDecoderSetUnpremultiplyAlpha(dec: *mut c_void, on: c_int) -> Status;
    pub fn JxlDecoderSetCms(dec: *mut c_void, cms: CmsInterface) -> Status;
    pub fn JxlDecoderSetOutputColorProfile(
        dec: *mut c_void,
        enc: *const ColorEncoding,
        icc: *const u8,
        size: usize,
    ) -> Status;
    pub fn JxlDecoderSetInput(dec: *mut c_void, data: *const u8, size: usize) -> Status;
    pub fn JxlDecoderCloseInput(dec: *mut c_void);
    pub fn JxlDecoderProcessInput(dec: *mut c_void) -> Status;
    pub fn JxlDecoderGetBasicInfo(dec: *const c_void, info: *mut BasicInfo) -> Status;
    pub fn JxlDecoderGetICCProfileSize(dec: *const c_void, t: c_int, size: *mut usize) -> Status;
    pub fn JxlDecoderGetColorAsICCProfile(
        dec: *const c_void,
        t: c_int,
        icc: *mut u8,
        size: usize,
    ) -> Status;
    pub fn JxlDecoderImageOutBufferSize(
        dec: *const c_void,
        fmt: *const PixelFormat,
        size: *mut usize,
    ) -> Status;
    pub fn JxlDecoderSetImageOutBuffer(
        dec: *mut c_void,
        fmt: *const PixelFormat,
        buf: *mut c_void,
        size: usize,
    ) -> Status;
    pub fn JxlDecoderSetJPEGBuffer(dec: *mut c_void, data: *mut u8, size: usize) -> Status;
    pub fn JxlDecoderReleaseJPEGBuffer(dec: *mut c_void) -> usize;
    pub fn JxlDecoderSetDecompressBoxes(dec: *mut c_void, on: c_int) -> Status;
    pub fn JxlDecoderGetBoxType(
        dec: *mut c_void,
        kind: *mut [u8; 4],
        decompressed: c_int,
    ) -> Status;
    pub fn JxlDecoderSetBoxBuffer(dec: *mut c_void, data: *mut u8, size: usize) -> Status;
    pub fn JxlDecoderReleaseBoxBuffer(dec: *mut c_void) -> usize;
}
