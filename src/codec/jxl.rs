//! Safe JPEG XL encode, decode and lossless JPEG recompression.
use super::jxl_sys::*;
use crate::pixels::Image;
use std::{
    ffi::{c_int, c_void},
    mem, ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub recompress_jpeg: bool,
    pub lossless: bool,
    pub quality: f32,
    pub effort: u8,
    /// 0 = automatic
    pub threads: usize,
    pub progressive: bool,
    pub photon_noise: u32,
    pub decode_speed: u8,
    // -1 = let the encoder decide
    pub modular: i8,
    pub gaborish: i8,
    pub patches: i8,
    pub epf: i8,
    pub lf_smoothing: i8,
    pub brotli: i8,
}

impl Settings {
    /// libjxl defines quality 100 as lossless.
    pub fn is_lossless(&self) -> bool {
        self.lossless || self.quality >= 100.0
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            recompress_jpeg: true,
            lossless: false,
            quality: 80.0,
            effort: 5,
            threads: 0,
            progressive: false,
            photon_noise: 0,
            decode_speed: 0,
            modular: -1,
            gaborish: -1,
            patches: -1,
            epf: -1,
            lf_smoothing: -1,
            brotli: -1,
        }
    }
}

impl Settings {
    /// Quality as libjxl's distance.
    pub fn distance(&self) -> f32 {
        unsafe { JxlEncoderDistanceFromQuality(self.quality) }
    }

    /// With Auto replaced by what libjxl would choose, where that is known.
    /// `jpeg_444` is Some when the source is a JPEG that can be recompressed.
    pub fn effective(&self, jpeg_444: Option<bool>) -> Settings {
        let mut e = self.clone();
        let recompress = jpeg_444.is_some() && self.recompress_jpeg;
        if recompress || self.is_lossless() {
            // The rules below are for lossy encoding only.
            if let Some(on) = jpeg_444.filter(|_| recompress && e.lf_smoothing < 0) {
                e.lf_smoothing = i8::from(on);
            }
            return e;
        }
        if e.modular < 0 {
            e.modular = 0;
        }
        if e.gaborish < 0 {
            e.gaborish = i8::from(self.auto_gaborish());
        }
        if e.epf < 0 {
            e.epf = self.auto_epf() as i8;
        }
        e
    }

    /// Gaborish on Auto: from effort 5, VarDCT, decoding speed below 4, distance above 0.5.
    pub fn auto_gaborish(&self) -> bool {
        self.effort >= 5 && self.modular != 1 && self.decode_speed < 4 && self.distance() > 0.5
    }

    /// Edge filter strength on Auto: grows with distance, limited by decoding speed.
    pub fn auto_epf(&self) -> u8 {
        if self.modular == 1 || self.decode_speed >= 3 {
            return 0;
        }
        let d = self.distance();
        let skip = usize::from(self.decode_speed == 2);
        [0.7, 1.5, 4.0]
            .iter()
            .skip(skip)
            .filter(|&&t| d >= t)
            .count() as u8
    }
}

pub fn max_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// Automatic leaves one thread for the UI.
pub fn resolve_threads(n: usize) -> usize {
    if n == 0 {
        max_threads().saturating_sub(1).max(1)
    } else {
        n
    }
}

/// Set to true to stop a running encode or decode at its next step.
pub type Cancel = Arc<AtomicBool>;

// Owned handles. A Runner must be declared before the Enc/Dec that uses it,
// so that it is dropped after it.
struct Runner(Box<RunnerState>);

struct RunnerState {
    threads: *mut c_void,
    cancel: Cancel,
}

impl Runner {
    fn new(threads: usize, cancel: &Cancel) -> Result<Self> {
        let p = unsafe { JxlThreadParallelRunnerCreate(ptr::null(), threads) };
        if p.is_null() {
            return Err("could not start JXL threads".into());
        }
        Ok(Self(Box::new(RunnerState {
            threads: p,
            cancel: cancel.clone(),
        })))
    }

    fn func() -> *const c_void {
        run_cancellable as *const c_void
    }

    fn opaque(&self) -> *mut c_void {
        ptr::from_ref::<RunnerState>(&self.0).cast_mut().cast()
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        unsafe { JxlThreadParallelRunnerDestroy(self.0.threads) }
    }
}

/// One libjxl parallel section.
struct Section<'a> {
    jxl: *mut c_void,
    init: RunInit,
    func: RunFunc,
    cancel: &'a AtomicBool,
}

unsafe extern "C" {
    fn JxlEncoderVersion() -> u32;
}

/// Loads libjxl and its helpers, which are otherwise loaded on first use.
pub fn warm_up() {
    // SAFETY: these take no arguments and only return or create values.
    unsafe {
        JxlEncoderVersion();
        JxlGetDefaultCms();
        let runner = JxlThreadParallelRunnerCreate(ptr::null(), 1);
        if !runner.is_null() {
            JxlThreadParallelRunnerDestroy(runner);
        }
    }
}

/// libjxl's own runner, except that it skips the remaining work and reports an error
/// once cancelled. libjxl then unwinds normally and returns that error.
unsafe extern "C" fn run_cancellable(
    runner: *mut c_void,
    jxl: *mut c_void,
    init: RunInit,
    func: RunFunc,
    start: u32,
    end: u32,
) -> c_int {
    let state = unsafe { &*runner.cast::<RunnerState>() };
    let cancel: &AtomicBool = &state.cancel;
    if cancel.load(Ordering::Relaxed) {
        return -1;
    }
    let mut section = Section {
        jxl,
        init,
        func,
        cancel,
    };
    let opaque = ptr::from_mut(&mut section).cast();
    let r = unsafe {
        JxlThreadParallelRunner(
            state.threads,
            opaque,
            section_init,
            section_func,
            start,
            end,
        )
    };
    if cancel.load(Ordering::Relaxed) {
        -1
    } else {
        r
    }
}

unsafe extern "C" fn section_init(opaque: *mut c_void, threads: usize) -> c_int {
    let s = unsafe { &*opaque.cast::<Section>() };
    unsafe { (s.init)(s.jxl, threads) }
}

unsafe extern "C" fn section_func(opaque: *mut c_void, value: u32, thread: usize) {
    let s = unsafe { &*opaque.cast::<Section>() };
    if !s.cancel.load(Ordering::Relaxed) {
        unsafe { (s.func)(s.jxl, value, thread) }
    }
}

struct Enc(*mut c_void);

impl Enc {
    fn new(runner: &Runner) -> Result<Self> {
        let p = unsafe { JxlEncoderCreate(ptr::null()) };
        if p.is_null() {
            return Err("could not create JXL encoder".into());
        }
        let e = Self(p);
        let s = unsafe { JxlEncoderSetParallelRunner(p, Runner::func(), runner.opaque()) };
        e.ok(s, "threads")?;
        Ok(e)
    }

    fn ok(&self, s: Status, what: &str) -> Result<()> {
        if s == ENC_SUCCESS {
            return Ok(());
        }
        let why = match unsafe { JxlEncoderGetError(self.0) } {
            2 => "out of memory",
            3 => "this JPEG cannot be reconstructed exactly",
            4 => "bad input",
            0x80 => "not supported",
            0x81 => "invalid option",
            _ => "unknown error",
        };
        Err(format!("JXL encoder ({what}): {why}"))
    }

    fn frame_settings(&self) -> Result<*mut c_void> {
        let fs = unsafe { JxlEncoderFrameSettingsCreate(self.0, ptr::null()) };
        if fs.is_null() {
            return Err("JXL encoder: could not create settings".into());
        }
        Ok(fs)
    }

    fn option(&self, fs: *mut c_void, id: c_int, v: i64) -> Result<()> {
        let s = unsafe { JxlEncoderFrameSettingsSetOption(fs, id, v) };
        self.ok(s, &format!("option {id}"))
    }

    fn finish(&self) -> Result<Vec<u8>> {
        let mut out = vec![0u8; 256 * 1024];
        let mut pos = 0;
        unsafe { JxlEncoderCloseInput(self.0) };
        loop {
            let mut next = out[pos..].as_mut_ptr();
            let mut avail = out.len() - pos;
            let s = unsafe { JxlEncoderProcessOutput(self.0, &mut next, &mut avail) };
            pos = out.len() - avail;
            if s == ENC_NEED_MORE_OUTPUT {
                let len = out.len() * 2;
                out.resize(len, 0);
                continue;
            }
            self.ok(s, "output")?;
            out.truncate(pos);
            return Ok(out);
        }
    }
}

impl Drop for Enc {
    fn drop(&mut self) {
        unsafe { JxlEncoderDestroy(self.0) }
    }
}

struct Dec(*mut c_void);

impl Dec {
    /// `data` must outlive the returned decoder.
    fn new(runner: &Runner, events: c_int, data: &[u8]) -> Result<Self> {
        let p = unsafe { JxlDecoderCreate(ptr::null()) };
        if p.is_null() {
            return Err("could not create JXL decoder".into());
        }
        let d = Self(p);
        unsafe {
            dec_ok(
                JxlDecoderSetParallelRunner(p, Runner::func(), runner.opaque()),
                "threads",
            )?;
            dec_ok(JxlDecoderSubscribeEvents(p, events), "events")?;
            dec_ok(JxlDecoderSetUnpremultiplyAlpha(p, 1), "alpha")?;
            dec_ok(
                JxlDecoderSetCms(p, *JxlGetDefaultCms()),
                "colour management",
            )?;
            dec_ok(JxlDecoderSetInput(p, data.as_ptr(), data.len()), "input")?;
            JxlDecoderCloseInput(p);
        }
        Ok(d)
    }
}

impl Drop for Dec {
    fn drop(&mut self) {
        unsafe { JxlDecoderDestroy(self.0) }
    }
}

fn dec_ok(s: Status, what: &str) -> Result<()> {
    if s == DEC_SUCCESS {
        Ok(())
    } else {
        Err(format!("JXL decoder: {what} failed"))
    }
}

fn pixel_format(channels: u8, bits: u8) -> PixelFormat {
    PixelFormat {
        num_channels: channels as u32,
        data_type: if bits == 16 { TYPE_UINT16 } else { TYPE_UINT8 },
        endianness: 0, // native
        align: 0,
    }
}

pub fn encode(img: &Image, s: &Settings, cancel: &Cancel) -> Result<Vec<u8>> {
    let lossless = s.is_lossless();
    let runner = Runner::new(resolve_threads(s.threads), cancel)?;
    let enc = Enc::new(&runner)?;
    unsafe {
        let mut info: BasicInfo = mem::zeroed();
        JxlEncoderInitBasicInfo(&mut info);
        info.xsize = img.width;
        info.ysize = img.height;
        info.bits_per_sample = img.bits as u32;
        info.num_color_channels = 3;
        if img.channels == 4 {
            info.num_extra_channels = 1;
            info.alpha_bits = img.bits as u32;
        }
        info.uses_original_profile = lossless as c_int;
        enc.ok(JxlEncoderSetBasicInfo(enc.0, &info), "image info")?;

        match &img.icc {
            Some(icc) => {
                let r = JxlEncoderSetICCProfile(enc.0, icc.as_ptr(), icc.len());
                enc.ok(r, "colour profile")?;
            }
            None => {
                let mut c: ColorEncoding = mem::zeroed();
                JxlColorEncodingSetToSRGB(&mut c, 0);
                enc.ok(JxlEncoderSetColorEncoding(enc.0, &c), "colour")?;
            }
        }

        let fs = enc.frame_settings()?;
        enc.option(fs, EFFORT, s.effort as i64)?;
        enc.option(fs, DECODING_SPEED, s.decode_speed as i64)?;
        enc.option(fs, PATCHES, s.patches as i64)?;
        if lossless {
            enc.ok(JxlEncoderSetFrameLossless(fs, 1), "lossless")?;
        } else {
            let distance = JxlEncoderDistanceFromQuality(s.quality);
            enc.ok(JxlEncoderSetFrameDistance(fs, distance), "quality")?;
            enc.option(fs, MODULAR, s.modular as i64)?;
            enc.option(fs, GABORISH, s.gaborish as i64)?;
            enc.option(fs, EPF, s.epf as i64)?;
            let r = JxlEncoderFrameSettingsSetFloatOption(fs, PHOTON_NOISE, s.photon_noise as f32);
            enc.ok(r, "photon noise")?;
        }
        if s.progressive {
            enc.option(fs, RESPONSIVE, 1)?;
            if !lossless {
                enc.option(fs, QPROGRESSIVE_AC, 1)?;
                enc.option(fs, PROGRESSIVE_DC, 1)?;
            }
        }

        let fmt = pixel_format(img.channels, img.bits);
        let r = JxlEncoderAddImageFrame(fs, &fmt, img.data.as_ptr().cast(), img.data.len());
        enc.ok(r, "image")?;
    }
    enc.finish()
}

/// Repacks the JPEG without decoding it to pixels. Fully reversible.
pub fn recompress_jpeg(jpeg: &[u8], s: &Settings, cancel: &Cancel) -> Result<Vec<u8>> {
    let runner = Runner::new(resolve_threads(s.threads), cancel)?;
    let enc = Enc::new(&runner)?;
    let r = unsafe { JxlEncoderStoreJPEGMetadata(enc.0, 1) };
    enc.ok(r, "JPEG metadata")?;
    let fs = enc.frame_settings()?;
    enc.option(fs, EFFORT, s.effort as i64)?;
    enc.option(fs, BROTLI_EFFORT, s.brotli as i64)?;
    enc.option(fs, JPEG_RECON_LFS, s.lf_smoothing as i64)?;
    let r = unsafe { JxlEncoderAddJPEGFrame(fs, jpeg.as_ptr(), jpeg.len()) };
    enc.ok(r, "JPEG")?;
    enc.finish()
}

/// Rebuilds the original JPEG file from a recompressed JXL.
pub fn reconstruct_jpeg(jxl: &[u8], threads: usize, cancel: &Cancel) -> Result<Vec<u8>> {
    let runner = Runner::new(resolve_threads(threads), cancel)?;
    // Declared before the decoder, which may still point at it when dropped.
    let mut out: Vec<u8> = Vec::new();
    let mut written = 0;
    let dec = Dec::new(&runner, DEC_JPEG_RECONSTRUCTION | DEC_FULL_IMAGE, jxl)?;
    loop {
        match unsafe { JxlDecoderProcessInput(dec.0) } {
            s @ (DEC_JPEG_RECONSTRUCTION | DEC_JPEG_NEED_MORE_OUTPUT) => {
                if s == DEC_JPEG_NEED_MORE_OUTPUT {
                    written = out.len() - unsafe { JxlDecoderReleaseJPEGBuffer(dec.0) };
                }
                // Growing is safe here: the decoder holds no pointer now.
                let len = (out.len() * 2).max(jxl.len() * 2).max(64 * 1024);
                out.resize(len, 0);
                let rest = &mut out[written..];
                let r = unsafe { JxlDecoderSetJPEGBuffer(dec.0, rest.as_mut_ptr(), rest.len()) };
                dec_ok(r, "JPEG buffer")?;
            }
            DEC_FULL_IMAGE | DEC_SUCCESS => {
                if out.is_empty() {
                    return Err("this JXL holds no JPEG data".into());
                }
                let unused = unsafe { JxlDecoderReleaseJPEGBuffer(dec.0) };
                out.truncate(out.len() - unused);
                return Ok(out);
            }
            s => return Err(format!("JPEG reconstruction failed (status {s})")),
        }
    }
}

/// `target_icc` converts lossy images back to the source profile, so that
/// comparing pixels against the source is fair.
pub fn decode(
    jxl: &[u8],
    target_icc: Option<&[u8]>,
    threads: usize,
    cancel: &Cancel,
) -> Result<Image> {
    let runner = Runner::new(resolve_threads(threads), cancel)?;
    let mut img = Image {
        width: 0,
        height: 0,
        channels: 3,
        bits: 8,
        data: Vec::new(),
        icc: None,
    };
    let mut keeps_profile = false;
    let events = DEC_BASIC_INFO | DEC_COLOR_ENCODING | DEC_FULL_IMAGE;
    let dec = Dec::new(&runner, events, jxl)?;
    loop {
        match unsafe { JxlDecoderProcessInput(dec.0) } {
            DEC_BASIC_INFO => unsafe {
                // libjxl already applies orientation to the sizes and pixels.
                let mut info: BasicInfo = mem::zeroed();
                dec_ok(JxlDecoderGetBasicInfo(dec.0, &mut info), "image info")?;
                img.width = info.xsize;
                img.height = info.ysize;
                img.channels = if info.alpha_bits > 0 { 4 } else { 3 };
                img.bits = if info.bits_per_sample > 8 { 16 } else { 8 };
                keeps_profile = info.uses_original_profile != 0;
            },
            DEC_COLOR_ENCODING => unsafe {
                if let Some(icc) = target_icc.filter(|_| !keeps_profile) {
                    let (data, size) = (icc.as_ptr(), icc.len());
                    let r = JxlDecoderSetOutputColorProfile(dec.0, ptr::null(), data, size);
                    dec_ok(r, "colour conversion")?;
                }
                let t = PROFILE_TARGET_DATA;
                let mut size = 0;
                let r = JxlDecoderGetICCProfileSize(dec.0, t, &mut size);
                if r == DEC_SUCCESS && size > 0 {
                    let mut icc = vec![0u8; size];
                    let r = JxlDecoderGetColorAsICCProfile(dec.0, t, icc.as_mut_ptr(), size);
                    if r == DEC_SUCCESS {
                        img.icc = Some(icc);
                    }
                }
            },
            DEC_NEED_IMAGE_OUT_BUFFER => unsafe {
                let fmt = pixel_format(img.channels, img.bits);
                let mut size = 0;
                let r = JxlDecoderImageOutBufferSize(dec.0, &fmt, &mut size);
                dec_ok(r, "buffer size")?;
                img.data = vec![0u8; size];
                let buf = img.data.as_mut_ptr().cast();
                let r = JxlDecoderSetImageOutBuffer(dec.0, &fmt, buf, size);
                dec_ok(r, "image buffer")?;
            },
            // The first frame is enough; animations are not supported.
            DEC_FULL_IMAGE | DEC_SUCCESS => break,
            s => return Err(format!("JXL decoding failed (status {s})")),
        }
    }
    drop(dec);

    let bytes = img.channels as usize * (img.bits as usize / 8);
    let want = img.width as usize * img.height as usize * bytes;
    if want == 0 || img.data.len() != want {
        return Err("JXL decoder: unexpected image size".into());
    }
    Ok(img)
}
