// Terminal cells into a per-tile texture: instanced quads that are solid (backgrounds,
// underlines, cursor), mask glyphs tinted by color, or color glyphs as they are.
// Output is linear, premultiplied; the target is Rgba8UnormSrgb.

struct Globals {
    target_px: vec2f,
    _pad: vec2f,
}
@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var atlas: texture_2d<f32>;

struct Inst {
    @location(0) rect: vec4f,   // target px x, y, w, h
    @location(1) uv: vec4f,     // atlas px x, y, w, h
    @location(2) color: vec4f,  // sRGB, straight alpha
    @location(3) kind: vec4f,   // x: 0 solid, 1 mask glyph, 2 color glyph
}

struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) color: vec4f,
    @location(2) kind: f32,
}

fn lin(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, i: Inst) -> VOut {
    let corner = vec2f(f32(vi & 1u), f32(vi >> 1u));
    let xy = i.rect.xy + corner * i.rect.zw;
    var o: VOut;
    o.pos = vec4f(xy.x / g.target_px.x * 2.0 - 1.0, 1.0 - xy.y / g.target_px.y * 2.0, 0.0, 1.0);
    o.uv = i.uv.xy + corner * i.uv.zw;
    o.color = vec4f(lin(i.color.rgb) * i.color.a, i.color.a);
    o.kind = i.kind.x;
    return o;
}

@fragment
fn fs(v: VOut) -> @location(0) vec4f {
    if v.kind < 0.5 {
        return v.color;
    }
    let t = textureLoad(atlas, vec2i(floor(v.uv)), 0);
    if v.kind < 1.5 {
        return v.color * t.a;
    }
    return vec4f(lin(t.rgb) * t.a, t.a) * v.color.a;
}
