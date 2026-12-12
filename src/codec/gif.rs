//! GIF: a single still image with up to 256 colours, chosen by libimagequant.
//! Pixels are either fully transparent or fully opaque.
use super::quant::{self, Palette};
use crate::pixels::Image;

#[derive(Clone, PartialEq, Default)]
pub struct Settings {
    pub palette: Palette,
}

pub fn encode(img: &Image, s: &Settings) -> Result<Vec<u8>, String> {
    let (w, h) = (img.width, img.height);
    if w > u16::MAX as u32 || h > u16::MAX as u32 {
        return Err("GIF: at most 65535 pixels wide and high".into());
    }
    // GIF has no partial transparency: under half becomes clear, the rest solid.
    let rgba = super::timing::step("Convert pixels", || {
        let mut rgba = img.to_rgba8();
        for p in rgba.chunks_exact_mut(4) {
            if p[3] < 128 {
                p.copy_from_slice(&[0, 0, 0, 0]);
            } else {
                p[3] = 255;
            }
        }
        rgba
    });
    let (palette, indices) = quant::quantize(&rgba, w, h, &s.palette)?;
    let transparent = palette.iter().position(|c| c[3] == 0).map(|i| i as u8);
    let colours: Vec<u8> = palette.iter().flat_map(|c| [c[0], c[1], c[2]]).collect();

    let err = |e: gif::EncodingError| format!("GIF: {e}");
    super::timing::step("Write GIF", || {
        let mut out = Vec::new();
        {
            let mut encoder =
                gif::Encoder::new(&mut out, w as u16, h as u16, &colours).map_err(err)?;
            let frame = gif::Frame::from_indexed_pixels(w as u16, h as u16, indices, transparent);
            encoder.write_frame(&frame).map_err(err)?;
        }
        Ok(out)
    })
}
