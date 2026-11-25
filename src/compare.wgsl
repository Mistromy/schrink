struct Params {
    view: vec2<f32>,    // viewport size, points
    offset: vec2<f32>,  // image corner inside the viewport, points
    image: vec2<f32>,   // image size, pixels
    scale: f32,         // points per image pixel
    split: f32,         // split position, points
    mode: f32,          // 0 split, 1 original, 2 result, 3 difference
    gain: f32,
    ppp: f32,           // screen pixels per point
    unused: f32,
};

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var tex_a: texture_2d<f32>;
@group(0) @binding(2) var tex_b: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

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

// Texel-exact when enlarged, 4x4 averaged when shrunk.
fn fetch(t: texture_2d<f32>, px: vec2<f32>, shrink: f32) -> vec4<f32> {
    if (shrink <= 1.0) {
        return textureSampleLevel(t, samp, (floor(px) + 0.5) / p.image, 0.0);
    }
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < 4; y++) {
        for (var x = 0; x < 4; x++) {
            let o = (vec2<f32>(f32(x), f32(y)) - 1.5) * 0.25 * shrink;
            sum += textureSampleLevel(t, samp, (px + o) / p.image, 0.0);
        }
    }
    return sum / 16.0;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let pt = in.uv * p.view;
    let px = (pt - p.offset) / p.scale;
    if (any(px < vec2<f32>(0.0)) || any(px >= p.image)) {
        return vec4<f32>(0.08, 0.08, 0.08, 1.0);
    }
    let shrink = 1.0 / (p.scale * p.ppp);
    let a4 = fetch(tex_a, px, shrink);
    let b4 = fetch(tex_b, px, shrink);
    let cell = floor(pt / 8.0);
    let check = vec3<f32>(select(0.35, 0.5, (cell.x + cell.y) % 2.0 == 0.0));
    let a = mix(check, a4.rgb, a4.a);
    let b = mix(check, b4.rgb, b4.a);

    var c = b;
    if (p.mode < 0.5) {
        c = select(b, a, pt.x < p.split);
        if (abs(pt.x - p.split) < 1.0) {
            c = vec3<f32>(1.0);
        }
    } else if (p.mode < 1.5) {
        c = a;
    } else if (p.mode > 2.5) {
        c = clamp(abs(a - b) * p.gain, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    return vec4<f32>(c, 1.0);
}
