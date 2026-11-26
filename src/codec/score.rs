//! SSIMULACRA2: a perceptual score, 100 = identical, about 90 = very hard to tell apart,
//! about 70 = differences visible on close inspection, below 50 = clearly degraded.
use crate::pixels::Image;
use fast_ssim2::{PixelDescriptor, PixelSlice, compute_ssimulacra2};

/// Both images must have the same size. Transparency is blended onto white first.
pub fn ssimulacra2(reference: &Image, distorted: &Image) -> Result<f64, String> {
    if (reference.width, reference.height) != (distorted.width, distorted.height) {
        return Err("score: image sizes differ".into());
    }
    let (w, h) = (reference.width, reference.height);
    let a = reference.to_rgb8_on_white();
    let b = distorted.to_rgb8_on_white();
    let stride = w as usize * 3;
    let err = |e: &dyn std::fmt::Display| format!("score: {e}");
    let a = PixelSlice::new(&a, w, h, stride, PixelDescriptor::RGB8_SRGB).map_err(|e| err(&e))?;
    let b = PixelSlice::new(&b, w, h, stride, PixelDescriptor::RGB8_SRGB).map_err(|e| err(&e))?;
    let score: f64 = compute_ssimulacra2(&a, &b).map_err(|e| err(&e))?.into();
    Ok(score)
}
