//! Scrollable help shown after resting on a setting's name.
//! egui's own tooltips close as soon as you scroll, so this uses a plain area.
use eframe::egui::{self, Align2, Id, Order, Rect, Response, pos2};

const DELAY: f64 = 1.0;

#[derive(Clone, Copy)]
struct State {
    owner: Id,
    since: f64,
    /// Where the popup is, once open.
    popup: Option<Rect>,
}

/// `left_of`: the popup's right edge, so it does not cover the settings.
pub fn attach(resp: &Response, enabled: bool, left_of: f32, text: &str) {
    if !enabled {
        return;
    }
    let ctx = &resp.ctx;
    let key = Id::unique("help_state");
    let (now, pointer, down) = ctx.input(|i| (i.time, i.pointer.hover_pos(), i.pointer.any_down()));
    let state = ctx
        .data(|d| d.get_temp::<Option<State>>(key))
        .flatten()
        .filter(|s| s.owner == resp.id);
    let hovered = resp.hovered();

    let mut state = match state {
        Some(s) => s,
        // Taking over also closes the popup of another setting.
        None if hovered => State {
            owner: resp.id,
            since: now,
            popup: None,
        },
        None => return,
    };

    let keep = match state.popup {
        // The union bridges the gap between the name and the popup.
        Some(r) => pointer.is_some_and(|p| resp.rect.union(r).expand(6.0).contains(p)),
        None => hovered && !down,
    };
    if !keep {
        ctx.data_mut(|d| d.insert_temp::<Option<State>>(key, None));
        return;
    }

    let wait = DELAY - (now - state.since);
    if state.popup.is_none() && wait > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
    } else {
        let area = egui::Area::new(Id::unique("help_popup"))
            .order(Order::Tooltip)
            .pivot(Align2::RIGHT_TOP)
            .fixed_pos(pos2(left_of - 6.0, resp.rect.top()))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_width(330.0);
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| ui.label(text));
                });
            });
        state.popup = Some(area.response.rect);
    }
    ctx.data_mut(|d| d.insert_temp(key, Some(state)));
}

pub const RECOMPRESS: &str = "\
Repacks the existing JPEG data more efficiently instead of decoding it to pixels and compressing \
those again. Nothing is lost: the original JPEG file can be rebuilt byte for byte.

After every recompression this app rebuilds the JPEG and compares it with your file.

The quality setting does not apply, because no new loss is introduced. CMYK and arithmetic-coded \
JPEGs are not supported by libjxl.";

pub const LOSSLESS: &str = "\
Every pixel value is kept exactly.

Good for screenshots, drawings and masters you will edit again. For photos the file is usually far \
larger than a high-quality lossy one.

Turning a JPEG into lossless pixels also preserves its JPEG artifacts and is usually larger than \
the JPEG itself. Use JPEG recompression for that instead.";

pub const QUALITY: &str = "\
How much detail is kept, on a JPEG-like scale. Higher means a bigger file.

libjxl turns this into a perceptual distance: 90 is distance 1.0, 80 is 1.9. Distance 1 is intended \
to be about where a difference starts to become visible in a flicker test.

100 switches to true lossless. Quality has little effect on encoding time; effort does.";

pub const EFFORT: &str = "\
How hard the encoder searches for a smaller file. It is not a quality setting, although lossy \
results can shift a little between levels.

1-4: fastest.
5-7: good everyday range. 7 is libjxl's default.
8-10: slow. For lossy, 8 adds a much more expensive search, and was about ten times slower than 7 \
in a test on this PC. Lossless 10 was more than forty times slower than 9.

From effort 8 on, encoding only starts when you press Encode.";

pub const THREADS: &str = "\
How many worker threads libjxl uses. 0 means automatic: all but one, so the window stays responsive.

Higher is not always much faster. Some stages are sequential: in a test on this PC a lossy effort 8 \
encode took 4.0 s with one thread and 3.0 s with eleven.

Lower it to keep the PC free for other work.";

pub const LF_SMOOTHING: &str = "\
Only for JPEG recompression. Smooths the low-frequency part of the image when the JXL is displayed, \
to reduce blocky gradients.

It does not change the stored JPEG data, so the original can still be rebuilt exactly. Auto lets \
libjxl decide; version 0.13 enables it for 4:4:4 JPEGs.";

pub const BROTLI: &str = "\
Only for JPEG recompression. How hard the JPEG's metadata is compressed, from 0 (fastest) to 11 \
(smallest). -1 bases it on effort.

It concerns the data needed to rebuild the JPEG, such as headers and markers, so the effect on file \
size is normally small.";

pub const PROGRESSIVE: &str = "\
Stores the image so that a rough version can be shown before the whole file has arrived, if the \
viewer supports it.

Useful on slow connections. It can change the file size and make decoding slower.";

pub const DECODE_SPEED: &str = "\
Restricts the encoder to features that are quicker to decode.

0: best compression, slowest decoding.
4: fastest decoding, at some cost in quality or size.";

pub const PATCHES: &str = "\
Finds small repeated shapes, such as letters in a screenshot, and stores each shape once.

Can help a lot with text and little with photos. Searching for them costs time. Auto lets the \
encoder choose.";

pub const MODULAR: &str = "\
JPEG XL has two coding modes.

Off (VarDCT): transform coding, similar in idea to JPEG. Made for photos.
On (Modular): the mode used for lossless, here applied to lossy. Can suit drawings with flat colours.

Auto uses VarDCT for lossy images.";

pub const GABORISH: &str = "\
A light smoothing filter applied while decoding, with matching sharpening while encoding. It reduces \
visible block edges.

Turning it off may keep slightly more fine texture at high quality, at the risk of blockiness. Auto \
lets the encoder choose.";

pub const EDGE_FILTER: &str = "\
Edge-preserving filter, applied while decoding. It smooths ringing and noise but tries to leave real \
edges alone.

-1: automatic. 0: off. 1 to 3: increasingly strong.

Stronger looks cleaner at low quality but can wipe out texture and film grain.";

pub const NOISE: &str = "\
Adds synthetic photographic grain when the image is decoded. The grain itself takes almost no space, \
which makes it a cheap way to hide smoothing.

The number is like a camera's ISO: 100 is subtle, 3200 is strong, 0 is off.

Difference mode will show the grain as a difference.";
