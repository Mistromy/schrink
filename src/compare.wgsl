struct Params {
    view: vec2<f32>,    // viewport size, points
    offset: vec2<f32>,  // image corner inside the viewport, points
    image: vec2<f32>,   // image size, pixels
    scale: f32,         // points per image pixel
    split: f32,         // split position along the split axis, points
    mode: f32,          // 0 split, 1 original, 2 result, 3 difference
    gain: f32,
    ppp: f32,           // screen pixels per point
    axis: f32,          // 0: left/right split, 1: top/bottom
    line: f32,          // half width of the split line, points; 0 hides it
    pad0: f32,
    pad1: f32,
    pad2: f32,
    region_a: vec4<f32>, // part of the image each texture covers, as fractions (x0, y0, x1, y1)
    region_b: vec4<f32>,
};

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var tex_a: texture_2d<f32>;
@group(0) @binding(2) var tex_b: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;
@group(0) @binding(4) var tex_o: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: VsOut;
    out.pos = vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    out.uv = uv;
    return out;
}

// Each texture is sampled on its own pixel grid, so a resized result shows its own
// pixels when enlarged instead of a blurry stretch. When shrunk, the GPU reads the
// halved copy (mip level) that matches, which is cheap even for huge images.
fn fetch(t: texture_2d<f32>, px: vec2<f32>, shrink: f32, region: vec4<f32>) -> vec4<f32> {
    let dims = vec2<f32>(textureDimensions(t));
    let origin = region.xy * p.image;
    let ratio = dims / ((region.zw - region.xy) * p.image);
    let tp = (px - origin) * ratio;
    let s = shrink * ratio.x;
    if (s <= 1.0) {
        return textureSampleLevel(t, samp, (floor(tp) + 0.5) / dims, 0.0);
    }
    return textureSampleLevel(t, samp, tp / dims, log2(s));
}

// A side whose texture covers only a region shows the original around it.
fn side(t: texture_2d<f32>, px: vec2<f32>, shrink: f32, region: vec4<f32>) -> vec4<f32> {
    if (any(px < region.xy * p.image) || any(px >= region.zw * p.image)) {
        return fetch(tex_o, px, shrink, vec4<f32>(0.0, 0.0, 1.0, 1.0));
    }
    return fetch(t, px, shrink, region);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let pt = in.uv * p.view;
    let px = (pt - p.offset) / p.scale;
    if (any(px < vec2<f32>(0.0)) || any(px >= p.image)) {
        return vec4<f32>(0.08, 0.08, 0.08, 1.0);
    }
    let shrink = 1.0 / (p.scale * p.ppp);
    let a4 = side(tex_a, px, shrink, p.region_a);
    let b4 = side(tex_b, px, shrink, p.region_b);
    let cell = floor(pt / 8.0);
    let check = vec3<f32>(select(0.35, 0.5, (cell.x + cell.y) % 2.0 == 0.0));
    let a = mix(check, a4.rgb, a4.a);
    let b = mix(check, b4.rgb, b4.a);

    var c = b;
    if (p.mode < 0.5) {
        let along = select(pt.x, pt.y, p.axis > 0.5);
        c = select(b, a, along < p.split);
        if (abs(along - p.split) < p.line) {
            c = vec3<f32>(1.0);
        }
    } else if (p.mode < 1.5) {
        c = a;
    } else if (p.mode > 2.5) {
        c = clamp(abs(a - b) * p.gain, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return vec4<f32>(c, 1.0);
}
