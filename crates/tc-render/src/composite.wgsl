// Draws a cached terminal texture into a rect with alpha, linear filtering.

// Only the first field of renderer.rs `Globals`; the rest of the buffer is unused here.
struct Globals {
    target_px: vec2f,
}
@group(0) @binding(0) var<uniform> g: Globals;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) alpha: f32,
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, @location(0) rect: vec4f, @location(1) alpha: vec4f) -> VOut {
    let uv = vec2f(f32(vi & 1u), f32(vi >> 1u));
    let xy = rect.xy + uv * rect.zw;
    var o: VOut;
    o.pos = vec4f(xy.x / g.target_px.x * 2.0 - 1.0, 1.0 - xy.y / g.target_px.y * 2.0, 0.0, 1.0);
    o.uv = uv;
    o.alpha = alpha.x;
    return o;
}

@fragment
fn fs(v: VOut) -> @location(0) vec4f {
    return textureSample(tex, samp, v.uv) * v.alpha;
}
