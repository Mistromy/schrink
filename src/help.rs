//! Help that opens beside the settings panel after resting on a setting's name, so it never
//! covers the settings. While it is open, the mouse wheel scrolls it from where you are.
use eframe::egui::{
    self, Align2, Area, Frame, Id, Order, Pos2, Rect, Response, ScrollArea, TextStyle,
    TextWrapMode, WidgetText, pos2,
    scroll_area::{ScrollBarVisibility, ScrollSource},
    style::ScrollStyle,
};

/// Width of the help text.
const WIDTH: f32 = 300.0;

/// Set from the Settings window.
#[derive(Clone, Copy)]
pub struct Config {
    pub enabled: bool,
    pub delay: f32,
    /// Width of the settings panels, to place the help just outside them.
    pub panel_width: f32,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: true,
            delay: 1.0,
            panel_width: 310.0,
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
    /// The setting is in the right-hand panel, so the help opens to its left.
    right: bool,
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
            right: true,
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
        let screen = ctx.content_rect();
        state.right = resp.rect.center().x > screen.center().x;
        let x = if state.right {
            screen.right() - config.panel_width - 8.0
        } else {
            screen.left() + config.panel_width + 8.0
        };
        state.at = pos2(x, resp.rect.top() - 8.0);
    }

    // Taken before the settings panel would use it to scroll itself.
    let wheel = ctx.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
    state.scroll = (state.scroll - wheel).clamp(0.0, state.max_scroll);

    // Window height less margins and the popup's frame.
    let max_height = ctx.content_rect().height() - 60.0;
    let pivot = if state.right {
        Align2::RIGHT_TOP
    } else {
        Align2::LEFT_TOP
    };
    let area = Area::new(Id::unique("help_popup"))
        .order(Order::Tooltip)
        .pivot(pivot)
        .fixed_pos(state.at)
        .constrain(true)
        .interactable(false)
        .show(ctx, |ui| {
            Frame::popup(ui.style())
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    // The whole text when it fits in the window, otherwise as much as fits
                    // with a solid scroll bar. Sized here, as the popup's own space is
                    // only as tall as it was the frame before.
                    let layout = |width: f32| {
                        WidgetText::from(text).into_galley(
                            ui,
                            Some(TextWrapMode::Wrap),
                            width,
                            TextStyle::Body,
                        )
                    };
                    let mut galley = layout(WIDTH);
                    let more = galley.size().y > max_height;
                    if more {
                        // Room for the scroll bar.
                        galley = layout(WIDTH - 14.0);
                    }
                    let height = galley.size().y.min(max_height);
                    ui.spacing_mut().scroll = ScrollStyle::solid();
                    let bar = if more {
                        ScrollBarVisibility::AlwaysVisible
                    } else {
                        ScrollBarVisibility::AlwaysHidden
                    };
                    let out = ScrollArea::vertical()
                        .min_scrolled_height(height)
                        .max_height(height)
                        .scroll_bar_visibility(bar)
                        .vertical_scroll_offset(state.scroll)
                        .scroll_source(ScrollSource::NONE)
                        .show(ui, |ui| ui.label(galley));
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
the JPEG's artifacts and still be larger than the JPEG.";

pub const QUALITY: &str = "\
How much detail to keep. Higher gives a larger file. The scale is meant to feel like JPEG quality.

Internally libjxl converts it into a \"distance\", a measure of visible difference: quality 90 is \
distance 1.0 and quality 80 is 1.9. Distance 1.0 is aimed at the point where a careful viewer \
starts to notice differences when flipping between original and result.

Rough guide: 90+ for archiving, 75-85 for the web, below 60 for thumbnails.

For exact pixels, choose Lossless in the menu instead. Quality hardly changes encoding time; effort does.";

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
Original: the same format as the opened file, for example to only resize it. PNG and other \
lossless sources stay lossless; JPEG, WebP, AVIF and GIF are encoded again with the settings \
below. Formats this app cannot write (BMP, TIFF and others) become PNG.

JPEG XL: the most capable format. Best for photos at high quality, lossless, and repacking \
existing JPEGs. Browser support is still incomplete.

AVIF: very efficient at low and medium quality, widely supported in browsers. Slow to encode at \
low speed settings. Encoded with SVT-AV1 or libaom.

WebP: supported everywhere on the web. Better than JPEG, behind AVIF and JPEG XL. Limited to \
8-bit and 16383 pixels per side.

JPEG: works everywhere. Encoded with MozJPEG, or in its libjpeg-turbo mode for speed.

PNG: lossless, works everywhere. Best for screenshots and graphics, large for photos.

GIF: up to 256 colours, works everywhere. For simple graphics and places that only take \
GIF; photos lose a lot. Still images only.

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

pub const AVIF_TUNE: &str = "What the encoder optimises for.

IQ: tuned against modern perceptual metrics for still images. Usually the best looking.
SSIM: structural similarity.
PSNR: plain pixel error; tends to look blurrier.
MS-SSIM and Visual quality: SVT-AV1 only.
Default: the encoder's own choice.";

pub const AVIF_SHARPNESS: &str = "0-7. Higher keeps more edge detail and filters block edges less, in both SVT-AV1 and libaom. Can help with text and fine lines; may leave more artifacts.";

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

pub const AVIF_GRAIN: &str = "\
Film grain synthesis, 0-50. The encoder measures the image's noise, removes it before encoding, \
and stores a small description of it. The decoder then adds similar grain back on top.

Grainy photos compress far better this way, because real noise is very expensive to store. \
The grain is not the original grain, so Difference mode will show it.

SVT-AV1: its film-grain level. libaom: its denoise-noise-level. Higher means stronger denoising \
and grain.";

pub const AVIF_GRAIN_DENOISE: &str = "\
On: the source is denoised before encoding, and the synthesised grain replaces its noise. \
The usual choice.

Off: the source keeps its own noise and the synthetic grain is added on top. Rarely useful.";

pub const AVIF_QM: &str = "\
Quantisation matrices: reduce fine high-frequency detail more than coarse detail, roughly matching \
what the eye notices. Often a free gain at medium and high quality.

Min and max (0-15) set the range of matrices the encoder may use. Lower values weight frequencies \
more strongly; 15 is flat, the same as matrices off.";

pub const AVIF_VARIANCE_BOOST: &str = "\
SVT-AV1 only. Gives extra quality to flat, low-contrast areas, such as skies and skin, which \
otherwise tend to get blocky or smeared.

Strength 1-4: how much extra quality. Octile 1-8: how much of a block has to be flat to count; \
lower values boost more areas.";

pub const AVIF_CHROMA_DELTAQ: &str = "\
libaom only. Lets the encoder give the colour channels a different quality from brightness. Can \
improve colour accuracy, especially with 4:4:4.";

pub const AVIF_AQ: &str = "\
libaom only. Adaptive quantisation: varies quality across the image.

Off: the same everywhere. Variance: more quality for flat areas. Complexity: based on how hard a \
block is to code. Cyclic refresh: meant for video. Default lets libavif and libaom decide.";

pub const AVIF_EXTRA: &str = "\
Any further option of the encoder in use, one key=value per line. They are passed on unchanged, \
so they also override the settings above.

SVT-AV1: its parameter names, such as enable-cdef=0, enable-restoration=0, luminance-qp-bias=20, \
ac-bias=1.0.
libaom: aomenc option names without the dashes in front, such as deltaq-mode=3, \
enable-cdef=0, tune-content=screen.

An unknown option makes encoding fail with a message, so mistakes are not silent.";

pub const WEBP_LOW_MEMORY: &str = "\
Uses less memory while encoding, at the cost of speed. Only useful for very large images.";

pub const WEBP_HINT: &str = "\
Tells the encoder what kind of image it is, which adjusts some internal choices.

Photo: outdoor photographs, natural light.
Picture: indoor photographs, portraits.
Graphic: drawings, charts, screenshots.";

pub const WEBP_PREPROCESSING: &str = "\
Changes applied before encoding.

Segment smoothing: smooths areas within each segment, which can help noisy images.
Dithering: adds a little random noise, which can hide banding in smooth gradients.";

pub const WEBP_QRANGE: &str = "\
Limits the range of quality the encoder may use internally, 0-100. Mainly useful together with a \
target size or PSNR, to stop it from going too low or too high.";

pub const WEBP_EMULATE_JPEG: &str = "\
Remaps the quality scale so that a given quality gives roughly the file size JPEG would give at \
that quality, usually with less visible loss. Useful when replacing JPEGs at a familiar setting.";

pub const JPEG_CHROMA_QUALITY: &str = "\
Gives the colour channels their own quality, separate from brightness. The eye notices colour \
loss less than brightness loss, so a lower chroma quality saves space with little visible cost. \
Squoosh offers the same.";

pub const JPEG_BASELINE: &str = "\
Keeps the quantisation tables within 8 bits. At low quality, roughly below 25, tables otherwise \
need 16-bit values, which some old or strict decoders refuse. Slightly limits how low quality \
can go.";

pub const JPEG_ENCODER: &str = "\
MozJPEG: libjpeg-turbo plus extra searches (trellis quantisation, tuned tables, scan \
optimisation). Smaller files, slower. What Squoosh uses.

jpegli: Google's JPEG encoder from the JPEG XL team. It brings JPEG XL ideas such as adaptive \
quantisation to plain JPEG, and is typically smaller than MozJPEG at the same visual quality, \
especially at high quality. Fast. Needs fetch_jpegli.py.

libjpeg-turbo: the standard behaviour. Fastest, largest files.

All three write ordinary JPEG files that open everywhere: they are encoders, not formats.";

pub const JPEGLI_XYB: &str = "\
Stores the image in XYB, the colour space JPEG XL uses, with an ICC profile describing it. Often \
noticeably smaller at the same quality.

But programs that ignore colour profiles show it with wrong, washed-out colours. Only use it where \
you know the viewer is colour managed, such as current browsers.";

pub const JPEGLI_ADAPTIVE: &str = "\
Varies quantisation across the image: more precision where the eye would notice errors, less in \
busy texture. jpegli's main advantage; leave on unless comparing.";

pub const JPEGLI_TABLES: &str = "\
Uses the standard JPEG tables (Annex K) instead of jpegli's own. Mainly for comparison; jpegli's \
tables are tuned to its quality scale.";

pub const JPEGLI_PROGRESSIVE: &str = "\
1: a simple progressive layout. 2: more scans, usually slightly smaller and smoother while \
loading. jpegli's default is 2.";

pub const TARGET: &str = "Quality: you set the quality yourself.
Size: the highest quality whose file fits in this many kB. For upload limits and page budgets.
Score: the smallest file whose SSIMULACRA2 score reaches this value. For the same visual quality across different images.

The targets only move the quality setting; everything else stays as you set it. The quality they settle on shows under the slider, and switching back to Quality keeps it.

A target encodes several times, adjusting the quality from the previous results, and usually settles in 3 to 6 encodes, so it takes that many times longer than one encode. Cancel works as usual.";

pub const METADATA: &str = "What both sides copy from the original besides the pixels.

All: everything, including GPS position. The default.
All except location: camera, lens, date, exposure, copyright, edit history and the like; GPS position is removed, so photos can be shared without revealing where they were taken.
Colour profile only: no EXIF or XMP at all, the smallest files. The colour profile always stays, since colours would change without it.

The rotation tag is set to upright whenever the pixels were already turned upright, so viewers do not turn the image twice. GIF stores no metadata.";

pub const PASTE_AS: &str = "Which of the clipboard's copies of an image Ctrl+V reads. Programs usually offer several; if the chosen one isn't there, Schrink takes the 32-bit bitmap, then the 24-bit one, then a PNG.

32-bit bitmap: uncompressed, keeps transparency. The default, and the fastest: from PureRef a large board arrives in about a tenth of a second.
24-bit bitmap: the same without transparency.
PNG: keeps transparency, but programs like PureRef compress it when asked, which takes seconds for a large board.
JPEG: small and quick, but lossy: no transparency, and compressing it again adds to its artefacts.";

pub const JPEG_REPACK: &str = "\
Lossless: repacks the JPEG without decoding it, like jpegtran. Every pixel stays exactly the \
same; only how the data is stored changes: optimised Huffman tables, and progressive scans if \
Progressive is on (MozJPEG then searches for the smallest scan layout).

Typically 2 to 15% smaller, more for files from cameras and phones. Metadata follows the \
Metadata setting; the rotation tag stays, since the pixels are not turned.

Only for a JPEG source that is not resized. For about 20% more, JPEG XL can repack a JPEG \
losslessly too, but needs a JPEG XL viewer.";

pub const PALETTE_COLORS: &str = "\
The most colours the image may use, 2 to 256. Fewer colours make a smaller file; flat \
graphics often look the same with 16 to 64, photos need dithering below about 128.";

pub const PALETTE_QUALITY: &str = "\
Target quality (0-100): stops adding colours once this is reached, which can give a smaller \
file than always using the full count.

Minimum quality: if even the full count of colours cannot reach it, the encode fails with a \
message instead of producing a poor image. 0 accepts anything.";

pub const PALETTE_SPEED: &str = "\
1 is slowest and finds the best palette; 10 is fastest. The default 4 is a good balance.";

pub const PALETTE_POSTERIZE: &str = "\
Drops this many of the lowest bits of each colour channel before choosing the palette: \
fewer, flatter shades. For pixel art, flat graphics, or screens with few colours. 0 keeps \
full precision.";

pub const PALETTE_PINNED: &str = "\
Colours that must be in the palette, exactly. The remaining colours are chosen \
automatically. Use it to keep a logo, brand or background colour exact, or to steer the \
result when using very few colours.

Click the swatch for a colour picker, or type a hex value (#rrggbb, or #rrggbbaa with \
transparency). Pin as many colours as the count allows to use your own palette entirely.";

pub const AVIF_RANGE: &str = "\
Limited range stores brightness as 16-235 instead of 0-255, like video. Some video tools \
expect it; for still images full range keeps more shades and is the better choice.";

pub const WEBP_DISCORD: &str = "Makes the file a two-frame animation that looks exactly like the still image: the second frame repaints one corner pixel with its own colour, adding a few dozen bytes.

Discord only lets animated images be added to the GIF picker, so this lets a still WebP be saved there. Other apps show it as the normal image.";

pub const WEBP_DISCORD_INVERT: &str = "Puts the frames the other way round: first the single corner pixel on an empty canvas, for a moment, then the full image, played once.

For viewers that stop on the last frame or show only part of the animation: they then stay on the full image. Off (the default) shows the full image first, which suits most apps.";

pub const WEBP_PARTITION_LIMIT: &str = "\
0-100. Allows the encoder to drop some detail in places where the image's first data \
section would otherwise overflow, which can happen with very large, very detailed images at \
high quality. 0 never drops anything.";

pub const JPEG_RESTART: &str = "\
Adds a restart marker every this many rows of 8x8 blocks. A damaged or cut-off file then \
loses only the rows after the damage up to the next marker, instead of everything after it. \
Costs a little size. 0 adds none.";

pub const JPEG_EXPERT: &str = "\
MozJPEG fine-tuning; the defaults are tuned already, so change these only to experiment.

Optimise scans: searches for the progressive scan layout that gives the smallest file.
DC scans: how the first (brightness average) scan is split up.
Lambda weighting and trellis lambdas: how trellis quantisation weighs size against error.
Trellis split: the frequency where trellis treats detail differently.";

pub const PNG_FILTERS: &str = "\
How each row is prepared before compression. Auto tries the set that suits the effort level. \
A single filter (None, Sub, Up, Average, Paeth) is fastest; MinSum, Entropy, Bigrams and \
BigEnt pick one per row by a rule; Brute tries them all per row and is slow but often \
smallest.";

pub const PNG_ALPHA: &str = "\
Fully transparent pixels still store a colour that is never shown. This gives them whatever \
colour compresses best. The image looks exactly the same; only tools that read those hidden \
colours would notice.";

pub const PNG_REDUCTIONS: &str = "\
Lossless changes oxipng tries when they make the file smaller: fewer bits per channel when \
the values allow it, RGB to greyscale when every pixel is grey, dropping an unused alpha \
channel, or a smaller palette. On by default; turn one off to keep that property of the \
file.";

pub const PNG_SCALE16: &str = "\
Lossy: images with 16 bits per channel are reduced to 8. Halves the data; the difference is \
invisible on normal screens but matters for further editing.";

pub const JXL_EXPERT: &str = "\
libjxl's fine-tuning. Defaults (Auto, -1) let the encoder decide, which is usually best.";

pub const JXL_ALPHA: &str = "\
A separate quality for transparency. Edges of cut-outs often need less precision than the \
colours, so a lower value saves space; logos with soft shadows may need more.";

pub const JXL_RESAMPLING: &str = "\
Stores the image at a fraction of its size and scales it up when decoding. Much smaller for \
very low quality, blurry otherwise. Auto uses it only at very low quality.";

pub const JXL_INVISIBLE: &str = "\
Keeps the colour of fully transparent pixels. Off lets the encoder change them for a smaller \
file; they are not visible either way.";

pub const JXL_ORDER: &str = "\
The order in which a progressive image loads: top to bottom, or from the centre outwards so \
the middle sharpens first.";

pub const JXL_TRANSFORM: &str = "\
The colour space used internally. XYB, the default for lossy, matches human vision. None \
stores RGB directly; YCbCr is for data that is already YCbCr.";

pub const JXL_PERCEPTUAL: &str = "\
Turns off the encoder's tuning for human vision, so the error is spread evenly. For images \
that will be analysed by software rather than looked at.";

pub const JXL_BUFFERING: &str = "\
Encodes the image in parts to use less memory, at some cost in size and speed. For very \
large images on PCs with little memory.";

pub const JXL_PREDICTOR: &str = "\
How Modular mode (used for lossless) guesses each pixel from its neighbours; only the \
difference is stored. Gradient suits photos, Weighted many images, All tries everything \
(slowest).";

pub const JXL_TREE: &str = "\
How many pixels (in %) are used to learn how to group them for compression. More is slower \
and usually smaller. 0 is fastest to encode and decode.";

pub const JXL_PALETTE: &str = "\
Palette options for Modular mode. Images with few colours compress better as a palette: \
palette colours sets the limit for the whole image (0 turns it off), the channel palette \
percentages decide when single channels get one. Lossy palette allows a slightly lossy \
palette for near-lossless results.";
