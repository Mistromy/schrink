//! Help that opens next to the pointer after resting on a setting's name.
//! While it is open, the mouse wheel scrolls it, wherever the pointer is.
use eframe::egui::{
    self, Area, Frame, Id, Order, Pos2, Rect, Response, ScrollArea, scroll_area::ScrollSource, vec2,
};

/// Set from the Settings window.
#[derive(Clone, Copy)]
pub struct Config {
    pub enabled: bool,
    pub delay: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            delay: 1.0,
        }
    }
}

pub fn configure(ctx: &egui::Context, config: Config) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("help_config"), config));
}

#[derive(Clone, Copy)]
struct State {
    owner: Id,
    since: f64,
    /// Where the popup is, once open.
    popup: Option<Rect>,
    at: Pos2,
    scroll: f32,
    max_scroll: f32,
}

pub fn attach(resp: &Response, text: &str) {
    let ctx = &resp.ctx;
    let config: Config = ctx
        .data(|d| d.get_temp(Id::unique("help_config")))
        .unwrap_or_default();
    if !config.enabled {
        return;
    }
    let key = Id::unique("help_state");
    let (now, pointer, down) = ctx.input(|i| (i.time, i.pointer.hover_pos(), i.pointer.any_down()));
    // Also true for disabled settings, unlike `hovered`.
    let hovered = resp.contains_pointer();
    let current = ctx
        .data(|d| d.get_temp::<Option<State>>(key))
        .flatten()
        .filter(|s| s.owner == resp.id);

    let mut state = match current {
        Some(s) => s,
        // Taking over also closes the help of another setting.
        None if hovered && !down => State {
            owner: resp.id,
            since: now,
            popup: None,
            at: Pos2::ZERO,
            scroll: 0.0,
            max_scroll: 0.0,
        },
        None => return,
    };

    let keep = match state.popup {
        Some(r) => pointer.is_some_and(|p| resp.rect.union(r).expand(4.0).contains(p)),
        None => hovered && !down,
    };
    if !keep {
        ctx.data_mut(|d| d.insert_temp::<Option<State>>(key, None));
        return;
    }

    let wait = config.delay as f64 - (now - state.since);
    if state.popup.is_none() && wait > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        ctx.data_mut(|d| d.insert_temp(key, Some(state)));
        return;
    }
    if state.popup.is_none() {
        state.at = pointer.unwrap_or(resp.rect.left_bottom()) + vec2(14.0, 18.0);
    }

    // Taken before the settings panel would use it to scroll itself.
    let wheel = ctx.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
    state.scroll = (state.scroll - wheel).clamp(0.0, state.max_scroll);

    let max_height = ctx.content_rect().height() * 0.6;
    let area = Area::new(Id::unique("help_popup"))
        .order(Order::Tooltip)
        .fixed_pos(state.at)
        .constrain(true)
        .interactable(false)
        .show(ctx, |ui| {
            Frame::popup(ui.style())
                .show(ui, |ui| {
                    ui.set_width(340.0);
                    let out = ScrollArea::vertical()
                        .max_height(max_height)
                        .vertical_scroll_offset(state.scroll)
                        .scroll_source(ScrollSource::NONE)
                        .show(ui, |ui| ui.label(text));
                    (out.content_size.y - out.inner_rect.height()).max(0.0)
                })
                .inner
        });
    state.max_scroll = area.inner;
    state.popup = Some(area.response.rect);
    ctx.data_mut(|d| d.insert_temp(key, Some(state)));
    if wheel != 0.0 {
        ctx.request_repaint();
    }
}

pub const RECOMPRESS: &str = "\
Only for JPEG files.

Normally the JPEG is decoded to pixels and those pixels are compressed again, which adds a second \
round of loss. Recompression instead takes the JPEG's already-compressed data and stores it more \
efficiently. Typically about 20% smaller, with nothing lost.

The original JPEG can be rebuilt from the JXL byte for byte. This app does that after every \
recompression and compares it with your file; the status line shows a check mark when they match.

Quality, lossless and most advanced settings do not apply, so they are greyed out. CMYK and \
arithmetic-coded JPEGs cannot be recompressed.";

pub const LOSSLESS: &str = "\
Every pixel keeps its exact value. The file is decoded back to precisely what you put in.

Best for screenshots, drawings, pixel art and files you will edit again. For photos the result is \
typically several times larger than a high-quality lossy file.

For JPEG input, prefer \"Recompress JPEG losslessly\": lossless pixels would faithfully keep all \
the JPEG's artifacts and still be larger than the JPEG.

Same as setting quality to 100.";

pub const QUALITY: &str = "\
How much detail to keep. Higher gives a larger file. The scale is meant to feel like JPEG quality.

Internally libjxl converts it into a \"distance\", a measure of visible difference: quality 90 is \
distance 1.0 and quality 80 is 1.9. Distance 1.0 is aimed at the point where a careful viewer \
starts to notice differences when flipping between original and result.

Rough guide: 90+ for archiving, 75-85 for the web, below 60 for thumbnails.

100 means mathematically lossless. Quality hardly changes encoding time; effort does.";

pub const EFFORT: &str = "\
How long the encoder searches for a smaller file. It does not set the quality, though lossy \
results can change slightly between levels.

Measured on this PC:
- 1 to 7: fast. 7 is libjxl's default.
- 8: adds an expensive refinement loop; lossy was about 10 times slower than 7, for files about 9% \
smaller.
- 9 and 10: small extra gains for lossy. Lossless 10 is extreme: over 40 times slower than 9.

Any running encode can be stopped with Cancel or by changing a setting.";

pub const THREADS: &str = "\
How many CPU threads libjxl may use. 0 means automatic: all but one, so the window stays \
responsive.

More threads help most at low and medium effort. Higher efforts have long single-threaded parts: \
a lossy effort 8 encode took 4.0 s on one thread and 3.0 s on eleven.

Lower it to keep the PC free for other work while encoding.";

pub const LF_SMOOTHING: &str = "\
Only for JPEG recompression.

JPEG stores each 8x8 block's average colour separately, which can show as blocky steps in smooth \
gradients. JPEG XL viewers can smooth these block averages while displaying. This setting decides \
whether the JXL asks for that.

It does not touch the stored JPEG data: the original file can still be rebuilt exactly. Auto lets \
libjxl decide; version 0.13 enables it for 4:4:4 JPEGs.";

pub const BROTLI: &str = "\
Only for JPEG recompression.

Besides the image data, rebuilding the exact JPEG needs its headers, markers and metadata. These \
are compressed with Brotli. 0 is fastest, 11 is smallest, -1 picks a level from effort.

The effect on size is usually small, since this part is a small fraction of the file.";

pub const PROGRESSIVE: &str = "\
Changes the order of the data in the file, so a partly downloaded file can already be shown.

Without it, the image appears tile by tile from top to bottom at full sharpness. With it, a viewer \
can first show the whole image at 1/8 size, then progressively sharper versions, until it is \
complete.

Only useful for images shown while downloading, such as on websites, and only if the viewer \
supports progressive JPEG XL decoding.

Cost, measured here: -3% to +12% file size for lossy, about +8% for lossless.";

pub const DECODE_SPEED: &str = "\
Makes the file faster to open, by not using some of the slowest decoding features.

0: no restriction, smallest files.
1 to 4: increasingly faster decoding, with somewhat larger files or lower quality.

Only worth raising for very large images or slow devices.";

pub const PATCHES: &str = "\
Looks for small shapes that occur many times, such as the letters in a screenshot of text. Each \
shape is stored once and then placed wherever it repeats.

Can shrink screenshots and documents a lot. Does little for photos, and searching costs time. \
Auto lets the encoder decide based on effort.";

pub const MODULAR: &str = "\
Chooses which of JPEG XL's two compression methods is used for lossy images.

Off (VarDCT): splits the image into blocks of varying size and stores frequencies, like an \
advanced JPEG. Best for photos. This is what Auto uses.

On (Modular): the method behind lossless mode, made lossy. Can be better for drawings, logos and \
images with large flat areas, worse for photos.";

pub const GABORISH: &str = "\
A slight blur applied when the image is displayed, with matching sharpening during encoding. \
Together they hide the edges between compression blocks.

Off: can keep slightly crisper fine texture at high quality, but block edges may show at lower \
quality. Auto lets the encoder decide.";

pub const EDGE_FILTER: &str = "\
Edge-preserving filter (EPF), applied when the image is displayed. It smooths compression noise \
and ringing next to edges, while trying to leave real edges sharp.

-1: automatic, based on quality.
0: off.
1 to 3: increasingly strong.

Strong filtering looks cleaner at low quality but can also wipe out fine texture and grain.";

pub const NOISE: &str = "\
Adds artificial film grain when the image is displayed. The grain is described by a few numbers, \
so it costs almost no space.

Useful because compression removes the natural grain of photos, which can look plasticky. The \
number works like a camera's ISO: 100 is subtle, 3200 is heavy, 0 is off.

Difference mode will show the grain as a difference, since it is not the original grain.";

pub const RESIZE: &str = "\
Scales the image before encoding. This side's file gets the new size; the comparison view \
stretches it back so both sides line up.

Smaller images make smaller files much more effectively than lowering quality, so for the web \
it is usually best to resize first, then pick the quality.

JPEG recompression is not possible while resizing, because the JPEG data itself changes.";

pub const FILTER: &str = "\
How new pixels are calculated.

Lanczos3: sharpest, the usual choice for photos. Can add faint halos at hard edges.
Mitchell: a little softer, with almost no halos.
Catmull-Rom: between the two.
Hamming: fast and good when shrinking, poor when enlarging.
Bilinear: fast, soft.
Box: averages whole pixels; clean for exact halves and quarters.
Nearest: copies pixels without blending. For pixel art only.";

pub const FORMAT: &str = "\
JPEG XL: the most capable format. Best for photos at high quality, lossless, and repacking \
existing JPEGs. Browser support is still incomplete.

AVIF: very efficient at low and medium quality, widely supported in browsers. Slow to encode at \
low speed settings. Encoded with SVT-AV1 or libaom.

WebP: supported everywhere on the web. Better than JPEG, behind AVIF and JPEG XL. Limited to \
8-bit and 16383 pixels per side.

JPEG: works everywhere. Encoded with MozJPEG, or in its libjpeg-turbo mode for speed.

PNG: lossless, works everywhere. Best for screenshots and graphics, large for photos.

Every format remembers its own settings when you switch.";

pub const AVIF_LOSSLESS: &str = "\
Exact pixels: stored in full 4:4:4 colour without the usual colour conversion. Encoded with \
libaom, since SVT-AV1 cannot do lossless RGB.

Lossless AVIF is usually larger than lossless JPEG XL and often larger than an optimised PNG.";

pub const AVIF_QUALITY: &str = "\
0-100. Higher keeps more detail and gives a larger file. AVIF holds up well at low quality: \
around 50-65 is a typical web range, where it tends to look smoother rather than blocky.

The scale is not comparable with JPEG's or JPEG XL's.";

pub const AVIF_SPEED: &str = "\
0 is slowest and smallest, 10 fastest. The time difference is very large: speed 0 can take \
minutes on big images.

With SVT-AV1 the number is its preset. With libaom it is cpu-used, where 10 acts as 9.";

pub const AVIF_ENCODER: &str = "\
SVT-AV1: much faster at the same quality. Only does lossy 4:2:0 at 8 or 10 bits.
libaom: the reference encoder. Supports everything, including lossless, 4:4:4 and 12-bit, plus \
the tune and sharpness settings.

Auto picks SVT-AV1 when it can and libaom otherwise. Choosing SVT-AV1 for settings it cannot \
handle also falls back to libaom; the line below shows which one is used.";

pub const AVIF_CHROMA: &str = "\
How much colour detail is kept relative to brightness.

4:2:0: colour at half width and half height. Smallest, usually invisible in photos.
4:2:2: half width only.
4:4:4: full colour detail. Keeps coloured text, thin coloured lines and pixel art sharp. Larger.
4:0:0: greyscale only.";

pub const AVIF_DEPTH: &str = "\
Bits per channel inside the file. 10-bit avoids banding in smooth gradients and often compresses \
as well as or better than 8-bit. 12-bit requires libaom.

Higher depth does not add detail that is not in the source.";

pub const AVIF_ALPHA: &str = "\
Quality of the transparency channel. Normally the same as the image quality. Lower values make \
soft or noisy edges of transparent images cheaper; 100 keeps the alpha channel exact.";

pub const SHARP_YUV: &str = "\
A slower, more careful way of reducing colour resolution to 4:2:0. Keeps edges between strongly \
coloured areas, such as red text on blue, from turning muddy or dark.

Only affects 4:2:0. If the AVIF library was built without it, encoding reports an error.";

pub const AVIF_TUNE: &str = "\
What libaom optimises for.

IQ: tuned against modern perceptual metrics for still images. Usually the best looking.
SSIM: structural similarity.
PSNR: plain pixel error; tends to look blurrier.
Default: libaom's default.";

pub const AVIF_SHARPNESS: &str = "\
libaom loop filter sharpness, 0-7. Higher keeps more edge detail and filters block edges less. \
Can help with text and fine lines; may leave more artifacts.";

pub const AVIF_TILING: &str = "\
Splits large images into tiles that can be encoded and decoded in parallel. Slightly larger files \
in exchange for speed. Has no effect on small images.";

pub const WEBP_LOSSLESS: &str = "\
Exact pixels. WebP lossless is very good for graphics and screenshots, often smaller than an \
optimised PNG.

In lossless mode the quality slider becomes the compression effort.";

pub const WEBP_QUALITY: &str = "\
Lossy: 0-100, higher keeps more detail. 75-85 is a typical web range.
Lossless: how hard to compress, 100 is smallest and slowest. Does not change the pixels.";

pub const WEBP_METHOD: &str = "\
0 fastest - 6 smallest. Higher values try more options. 4 is libwebp's default; 6 is noticeably \
slower for a few percent.";

pub const WEBP_THREADS: &str = "\
Lets libwebp use an extra thread for some steps, such as analysis and the alpha channel. WebP \
encoding is otherwise single-threaded.";

pub const WEBP_NEAR_LOSSLESS: &str = "\
Only for lossless. Below 100, pixel values are slightly adjusted before lossless coding so they \
compress better. 100 is off and exact; 60 is a mild setting; 0 is strongest.";

pub const WEBP_EXACT: &str = "\
Keeps the colour values of fully transparent pixels. Normally they are changed to whatever \
compresses best, which is invisible unless the transparency is later removed.";

pub const WEBP_ALPHA: &str = "\
Quality of the transparency channel, 0-100. 100 keeps the alpha channel exact.";

pub const WEBP_SNS: &str = "\
Spatial noise shaping, 0-100. Moves bits from flat areas to detailed ones, where errors are less \
visible. Default 50.";

pub const WEBP_FILTER: &str = "\
The deblocking filter applied when the image is displayed.

Strength 0-100: how much block edges are smoothed. Default 60.
Sharpness 0-7: higher filters less.
Strong filter: a more aggressive filter type, the default.
Auto filter: let the encoder search for the best strength. Slower.";

pub const WEBP_SEGMENTS: &str = "\
1-4. The image is split into up to four groups of similar blocks, each with its own settings. \
4 is the default and usually best.";

pub const WEBP_PARTITIONS: &str = "\
0-3. Splits the coded data into 1, 2, 4 or 8 parts. Mainly helps very large images stay under an \
internal size limit; slightly larger files.";

pub const WEBP_PASSES: &str = "\
1-10. Number of analysis passes. Mainly matters together with a target size, to get closer to it.";

pub const WEBP_TARGET: &str = "\
Aim for this file size instead of using quality. The encoder adjusts quality to approach it. \
Raise passes for better accuracy. 0 is off.";

pub const JPEG_QUALITY: &str = "\
1-100, higher keeps more detail. 75-85 is a typical web range. Above 95 files grow quickly for \
little visible gain.";

pub const JPEG_FAST: &str = "\
Uses libjpeg-turbo's standard behaviour instead of MozJPEG's extra optimisations: standard tables, \
no trellis, no scan optimisation. Several times faster, with larger files at the same quality \
setting.

Greys out the MozJPEG-only settings.";

pub const JPEG_PROGRESSIVE: &str = "\
Stores the image in passes, so a blurry version can be shown first while loading. With MozJPEG it \
is also usually a few percent smaller, which is why it is on by default.";

pub const JPEG_CHANNELS: &str = "\
YCbCr: the normal choice; allows reducing colour resolution.
Greyscale: drops colour entirely.
RGB: stores red, green and blue directly. Avoids colour conversion but compresses worse; rarely \
useful.";

pub const JPEG_CHROMA: &str = "\
How much colour detail is kept relative to brightness.

4:2:0: colour at half width and half height. The default and smallest.
4:2:2: half width only.
4:4:4: full colour. Keeps red text and thin coloured lines crisp. Larger.";

pub const JPEG_HUFFMAN: &str = "\
Builds code tables for this specific image instead of using the standard ones. Typically 2-10% \
smaller, at no quality cost. Leave on.";

pub const JPEG_ARITHMETIC: &str = "\
A more efficient final coding step, typically 5-10% smaller. But web browsers and many programs \
cannot open such JPEGs. Only use it if you know where the file goes supports it.";

pub const JPEG_SMOOTHING: &str = "\
0-100. Blurs the input slightly before encoding. Meant for noisy or dithered images, such as \
scans of printed material. 0 is off.";

pub const JPEG_TABLE: &str = "\
The base quantisation table, which decides how strongly each frequency is reduced. Different \
tables suit different content. MozJPEG's default (ImageMagick's table by N. Robidoux) is a good \
all-round choice.";

pub const JPEG_TRELLIS: &str = "\
Trellis quantisation chooses, for each block, the rounding that gives the best balance of size \
and visible error. MozJPEG's main advantage over plain libjpeg-turbo.

On DC: also optimise each block's average colour.
Multipass: consider the progressive scans while optimising. Slightly smaller, slower.
Optimise zero blocks and Optimise table: extra searches, small gains.
Loops: repeat the optimisation. More is slower, with diminishing returns.";

pub const JPEG_DERINGING: &str = "\
Reduces ringing around dark-on-white edges, such as text and line art on white backgrounds, by \
letting pixels overshoot pure white before encoding. Has little effect on photos.";

pub const PNG_LEVEL: &str = "\
oxipng optimisation level, 0-6. Higher tries more filter combinations and stronger compression. \
The pixels are always identical; only the file size and encoding time change.

2 is the default. 5-6 can be many times slower for a few percent.";

pub const PNG_PALETTE: &str = "\
Reduces the image to at most this many colours, using libimagequant, the same as Squoosh's \
\"Reduce palette\". Often makes PNGs several times smaller. This is lossy: gradients and photos \
can show banding.

libimagequant is GPL-licensed: fine for personal use, but it matters if this app is ever \
distributed.";

pub const PNG_DITHER: &str = "\
0-1. Mixes palette colours in fine patterns to imitate missing ones. Hides banding in gradients \
but adds visible noise, and makes files larger. 0 is off.";

pub const PNG_INTERLACE: &str = "\
Adam7 interlacing: a coarse version shows first while loading. Usually makes the file noticeably \
larger and is rarely worth it today.";

pub const PNG_ZOPFLI: &str = "\
Uses the Zopfli compressor for the final step. Typically a few percent smaller than the normal \
compressor, but many times slower. Best combined with a high effort level, for final exports.";
