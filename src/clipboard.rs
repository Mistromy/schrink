//! Images on the Windows clipboard, read directly instead of through arboard: arboard only
//! looks for a PNG named "PNG" (PureRef and browsers call it "image/png"), and the image
//! decoder it uses fails on 32-bit bitmaps that keep their colour masks inside the header.
//!
//! The image comes back as file bytes to save as is: the PNG unchanged, or the bitmap with
//! a file header in front, which makes it an ordinary .bmp. Nothing is decoded or encoded
//! here, so pasting stays fast even for very large images.
use std::ffi::c_void;

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: isize) -> i32;
    fn CloseClipboard() -> i32;
    fn IsClipboardFormatAvailable(format: u32) -> i32;
    fn GetClipboardData(format: u32) -> isize;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalLock(handle: isize) -> *const c_void;
    fn GlobalUnlock(handle: isize) -> i32;
    fn GlobalSize(handle: isize) -> usize;
}

const CF_DIB: u32 = 8;
const CF_DIBV5: u32 = 17;


/// An image from the clipboard, as the bytes of a file and its extension.
pub struct Pasted {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
}

/// Which of the clipboard's formats a pasted image is read in.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum PasteAs {
    /// Uncompressed with transparency: fastest from PureRef (it compresses the others on
    /// request: a PNG of a large board takes seconds).
    #[default]
    Bitmap32,
    Bitmap24,
    Png,
    /// Lossy: compressing it again adds to its artefacts.
    Jpeg,
}

impl PasteAs {
    /// Each choice, its key in settings.txt and its name in Settings.
    pub const ALL: [(Self, &'static str, &'static str); 4] = [
        (Self::Bitmap32, "bitmap32", "32-bit bitmap"),
        (Self::Bitmap24, "bitmap24", "24-bit bitmap"),
        (Self::Png, "png", "PNG"),
        (Self::Jpeg, "jpeg", "JPEG"),
    ];

    pub fn key(self) -> &'static str {
        Self::ALL.iter().find(|a| a.0 == self).map_or("", |a| a.1)
    }

    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|a| a.0 == self).map_or("", |a| a.2)
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.iter().find(|a| a.1 == key).map(|a| a.0)
    }
}

/// The clipboard's image in the chosen format, or if it isn't there, the first of: the
/// 32-bit bitmap, the 24-bit one, a PNG. None when the clipboard holds no image; an error
/// when it stays busy.
pub fn image(prefer: PasteAs) -> Result<Option<Pasted>, String> {
    let clipboard = Open::new().ok_or(
        "the clipboard is busy: another program is still using it (a large copy can take a \
         moment). Try pasting again.",
    )?;
    let order = [prefer, PasteAs::Bitmap32, PasteAs::Bitmap24, PasteAs::Png];
    Ok(order.into_iter().find_map(|f| clipboard.image(f)))
}

/// The id of a format known by name, such as "image/png".
fn named(name: &str) -> u32 {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: a null-terminated name; registering an existing name returns its id.
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}

/// The clipboard, open until dropped.
struct Open;

impl Open {
    fn new() -> Option<Self> {
        // Another program may hold it for a while: copying a large image from PureRef, for
        // example. Up to 2 seconds.
        for _ in 0..100 {
            // SAFETY: opens the clipboard for this thread; closed in Drop.
            if unsafe { OpenClipboard(0) } != 0 {
                return Some(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        None
    }

    /// The image in one format, as file bytes, if the clipboard has it.
    fn image(&self, format: PasteAs) -> Option<Pasted> {
        let file = |names: &[&str], signature: &[u8], ext| {
            names
                .iter()
                .map(|n| named(n))
                .filter(|&id| id != 0)
                .find_map(|id| self.read(id).filter(|b| b.starts_with(signature)))
                .map(|bytes| Pasted { bytes, ext })
        };
        let bitmap = |id| {
            self.read(id)
                .and_then(|dib| bmp_file(&dib))
                .map(|bytes| Pasted { bytes, ext: "bmp" })
        };
        match format {
            PasteAs::Bitmap32 => bitmap(CF_DIBV5),
            PasteAs::Bitmap24 => bitmap(CF_DIB),
            PasteAs::Png => file(&["PNG", "image/png"], b"\x89PNG", "png"),
            PasteAs::Jpeg => file(&["JFIF", "image/jpeg", "image/jpg"], b"\xFF\xD8", "jpg"),
        }
    }

    /// A copy of the data in `format`, if the clipboard has it.
    fn read(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open; the handle stays valid while it is, and the memory
        // is read only between lock and unlock, within its reported size.
        unsafe {
            if IsClipboardFormatAvailable(format) == 0 {
                return None;
            }
            let handle = GetClipboardData(format);
            if handle == 0 {
                return None;
            }
            let data = GlobalLock(handle);
            if data.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), GlobalSize(handle)).to_vec();
            GlobalUnlock(handle);
            Some(bytes)
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: closes the clipboard this thread opened.
        unsafe { CloseClipboard() };
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A clipboard bitmap (a header followed by the pixels) turned into a .bmp file by putting
/// a file header in front, which says exactly where the pixels start.
pub fn bmp_file(dib: &[u8]) -> Option<Vec<u8>> {
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;
    const BI_ALPHABITFIELDS: u32 = 6;
    let header = u32_at(dib, 0)? as usize;
    if header < 40 || dib.len() <= header {
        return None;
    }
    let bits = u16_at(dib, 14)?;
    let compression = u32_at(dib, 16)?;
    let used = u32_at(dib, 32)? as usize;
    // With the small header, the colour masks follow it instead of being part of it.
    let masks = match (header, compression) {
        (40, BI_BITFIELDS) => 12,
        (40, BI_ALPHABITFIELDS) => 16,
        _ => 0,
    };
    let palette = match (used, bits) {
        (0, 1 | 4 | 8) => (1usize << bits) * 4,
        (n, _) => n * 4,
    };
    let pixels_at = 14 + header + masks + palette;
    let mut dib = dib.to_vec();
    // Chromium, Electron and others send 32-bit bitmaps marked "no alpha" that do have
    // alpha, with the alpha mask set in a V4/V5 header. Mark them as having masks, so the
    // transparency is kept (what arboard does too).
    if header >= 108
        && bits == 32
        && compression == BI_RGB
        && u32_at(&dib, 52) == Some(0xFF00_0000)
    {
        dib[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
        if u32_at(&dib, 40) == Some(0) && u32_at(&dib, 44) == Some(0) && u32_at(&dib, 48) == Some(0)
        {
            dib[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes());
            dib[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes());
            dib[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes());
        }
    }
    // Some programs leave the alpha at zero everywhere, which would paste an invisible
    // image: then it has no transparency.
    let compression = u32_at(&dib, 16)?;
    if header >= 108
        && bits == 32
        && compression == BI_BITFIELDS
        && let Some(alpha) = u32_at(&dib, 52).filter(|&m| m != 0)
    {
        let pixels = dib.get(header + palette..)?;
        let none = pixels
            .chunks_exact(4)
            .all(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]) & alpha == 0);
        if none {
            dib[52..56].copy_from_slice(&0u32.to_le_bytes());
        }
    }
    let total = 14 + dib.len();
    let mut file = Vec::with_capacity(total);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&u32::try_from(total).ok()?.to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&u32::try_from(pixels_at).ok()?.to_le_bytes());
    file.extend_from_slice(&dib);
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::bmp_file;

    /// Reads whatever image is on the real clipboard and opens it as Schrink would, printing
    /// each step. Run by hand: cargo test --release clipboard_now -- --ignored --nocapture
    #[test]
    #[ignore]
    fn clipboard_now() {
        use std::time::Instant;
        // What egui does on its own on Ctrl+V when the clipboard has no text.
        let t = Instant::now();
        let mut board = arboard::Clipboard::new().unwrap();
        let text = board.get_text().is_ok();
        let img = board.get_image().map(|i| (i.width, i.height));
        drop(board);
        println!("egui's own read: text {text}, image {img:?} in {:?}", t.elapsed());
        let t = Instant::now();
        let Some(p) = super::image(super::PasteAs::default()).unwrap() else {
            panic!("no image found on the clipboard ({:?})", t.elapsed());
        };
        println!("read: .{} {} bytes in {:?}", p.ext, p.bytes.len(), t.elapsed());
        let path = std::env::temp_dir().join(format!("schrink-clipboard-test.{}", p.ext));
        let t = Instant::now();
        std::fs::write(&path, &p.bytes).unwrap();
        println!("written to the temp folder in {:?}", t.elapsed());
        let t = Instant::now();
        let cancel = crate::codec::jxl::Cancel::default();
        match crate::pixels::open(&path, 16384, &cancel) {
            Ok(src) => println!(
                "opened: {} x {}, {} in {:?}",
                src.image.width, src.image.height, src.kind, t.elapsed()
            ),
            Err(e) => println!("open FAILED after {:?}: {e}", t.elapsed()),
        }
    }

    /// Times reading each image format from the real clipboard, in the order given by
    /// CLIP_ORDER (default dib,png,dibv5,jpeg), plus decoding it. Run right after a fresh copy:
    /// the source program may only make a format when first asked.
    /// cargo test --release clipboard_formats -- --ignored --nocapture
    #[test]
    #[ignore]
    fn clipboard_formats() {
        use std::time::Instant;
        let order = std::env::var("CLIP_ORDER").unwrap_or("dib,png,dibv5,jpeg".into());
        let named = |name: &str| {
            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
            unsafe { super::RegisterClipboardFormatW(wide.as_ptr()) }
        };
        for f in order.split(',') {
            let id = match f {
                "dib" => super::CF_DIB,
                "dibv5" => super::CF_DIBV5,
                "png" => named("image/png"),
                "jpeg" => named("image/jpeg"),
                _ => continue,
            };
            let t = Instant::now();
            let clipboard = super::Open::new().expect("clipboard busy");
            let opened = t.elapsed();
            let bytes = clipboard.read(id);
            drop(clipboard);
            let read = t.elapsed();
            let Some(bytes) = bytes else {
                println!("{f:6} not on the clipboard");
                continue;
            };
            let t = Instant::now();
            let file = if f.starts_with("dib") { bmp_file(&bytes).unwrap() } else { bytes.clone() };
            let img = image::load_from_memory(&file);
            let elapsed = t.elapsed();
            if let Ok(i) = &img
                && i.color().has_alpha()
            {
                let a = i.to_rgba8();
                let (mut clear, mut part) = (0u64, 0u64);
                for p in a.pixels() {
                    match p.0[3] {
                        0 => clear += 1,
                        255 => {}
                        _ => part += 1,
                    }
                }
                println!("       alpha: {clear} transparent, {part} partly, of {}", a.len() / 4);
            }
            let decoded = img.map(|i| (i.width(), i.height()));
            let t = std::time::Instant::now() - elapsed;
            println!(
                "{f:6} {:>11} bytes  open {opened:>9.1?}  read {read:>9.1?}  decode {:>9.1?}  {decoded:?}",
                bytes.len(),
                t.elapsed()
            );
        }
    }

    /// A 2 x 2 bitmap as a clipboard would hold it: `header` bytes of header, then pixels.
    fn dib(header: u32, bits: u16, compression: u32, masks_in_header: bool) -> Vec<u8> {
        let mut d = vec![0u8; header as usize];
        d[0..4].copy_from_slice(&header.to_le_bytes());
        d[4..8].copy_from_slice(&2i32.to_le_bytes());
        d[8..12].copy_from_slice(&2i32.to_le_bytes()); // positive: bottom row first
        d[12..14].copy_from_slice(&1u16.to_le_bytes());
        d[14..16].copy_from_slice(&bits.to_le_bytes());
        d[16..20].copy_from_slice(&compression.to_le_bytes());
        if masks_in_header {
            for (at, m) in [(40, 0xFF0000u32), (44, 0xFF00), (48, 0xFF), (52, 0xFF000000)] {
                d[at..at + 4].copy_from_slice(&m.to_le_bytes());
            }
        }
        d
    }

    fn decode(file: &[u8]) -> image::RgbaImage {
        image::load_from_memory_with_format(file, image::ImageFormat::Bmp)
            .expect("decodes")
            .to_rgba8()
    }

    /// PureRef's kind: 32-bit, masks inside the 124-byte header. The image decoder fails on
    /// this without a file header.
    #[test]
    fn bitmap_v5_with_masks_in_header() {
        let mut d = dib(124, 32, 3, true);
        // BGRA, bottom row first: bottom = red, half-transparent green; top = blue, white.
        d.extend_from_slice(&[0, 0, 255, 255, 0, 255, 0, 128, 255, 0, 0, 255, 255, 255, 255, 255]);
        let img = decode(&bmp_file(&d).unwrap());
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 255, 255, 255]);
        assert_eq!(img.get_pixel(0, 1).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [0, 255, 0, 128]);
    }

    /// Chromium's kind: 32-bit marked "no alpha", but with an alpha mask and real alpha.
    #[test]
    fn bitmap_v5_rgb_with_alpha() {
        let mut d = dib(124, 32, 0, false);
        d[52..56].copy_from_slice(&0xFF000000u32.to_le_bytes());
        d.extend_from_slice(&[0, 0, 255, 64, 0, 0, 255, 64, 0, 0, 255, 64, 0, 0, 255, 64]);
        let img = decode(&bmp_file(&d).unwrap());
        assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 64]);
    }

    /// A 32-bit bitmap whose alpha is zero everywhere pastes opaque, not invisible.
    #[test]
    fn bitmap_zero_alpha_is_opaque() {
        for compression in [3, 0] {
            let mut d = dib(124, 32, compression, true);
            d.extend_from_slice(&[0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0]);
            let img = decode(&bmp_file(&d).unwrap());
            assert_eq!(img.get_pixel(0, 0).0, [255, 0, 0, 255], "compression {compression}");
        }
    }

    /// The plain 24-bit bitmap every program offers; rows padded to 4 bytes.
    #[test]
    fn bitmap_24_bit() {
        let mut d = dib(40, 24, 0, false);
        d.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0]);
        let img = decode(&bmp_file(&d).unwrap());
        assert_eq!(img.get_pixel(0, 1).0, [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(1, 1).0, [0, 255, 0, 255]);
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(img.get_pixel(1, 0).0, [255, 255, 255, 255]);
    }

    /// 32-bit with the small header and the masks after it.
    #[test]
    fn bitmap_with_masks_after_header() {
        let mut d = dib(40, 32, 3, false);
        for m in [0xFF0000u32, 0xFF00, 0xFF] {
            d.extend_from_slice(&m.to_le_bytes());
        }
        d.extend_from_slice(&[10, 20, 30, 0, 10, 20, 30, 0, 10, 20, 30, 0, 10, 20, 30, 0]);
        let img = decode(&bmp_file(&d).unwrap());
        assert_eq!(&img.get_pixel(0, 0).0[..3], &[30, 20, 10]);
    }
}
