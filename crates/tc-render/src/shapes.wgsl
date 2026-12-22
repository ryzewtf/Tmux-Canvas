// Instanced SDF shapes: rounded box, diamond, check stroke, plus the rainbow focus light.

struct Globals {
    target_px: vec2f,
    viewport: vec2f,
    cam_center: vec2f,
    zoom: f32,
    scale: f32,
    time: f32,
    trail_n: f32,
    void_c: vec4f,
    grid: vec4f,
    // (the background's trail data follows; unused here)
}
@group(0) @binding(0) var<uniform> g: Globals;

struct Inst {
    @location(0) rect: vec4f,        // physical px x, y, w, h
    @location(1) fill: vec4f,        // sRGB, straight alpha
    @location(2) border: vec4f,
    @location(3) light: vec4f,       // focus light: alpha = opacity (the colour is a rainbow)
    @location(4) params: vec4f,      // radius, border_w, light width, light phase
    @location(5) kind: vec4f,        // kind (0 box, 1 check, 2 diamond, 3 capsule, 4 sweep), progress, boxed, has light
}

struct VOut {
    @builtin(position) pos: vec4f,
    @location(0) p: vec2f,           // relative to the rect center
    @location(1) half: vec2f,
    @location(2) fill: vec4f,        // linear, premultiplied
    @location(3) border: vec4f,
    @location(4) light: vec4f,
    @location(5) params: vec4f,
    @location(6) kind: vec4f,
    @location(7) light_raw: vec4f,   // capsule endpoints (unconverted)
}

fn lin(c: vec4f) -> vec4f {
    let rgb = select(pow((c.rgb + 0.055) / 1.055, vec3f(2.4)), c.rgb / 12.92, c.rgb <= vec3f(0.04045));
    return vec4f(rgb * c.a, c.a);
}

@vertex
fn vs(@builtin(vertex_index) vi: u32, i: Inst) -> VOut {
    let corner = vec2f(f32(vi & 1u), f32(vi >> 1u));
    // one extra pixel around the rect for the antialiased edge
    let pmin = i.rect.xy - 1.0;
    let size = i.rect.zw + 2.0;
    let xy = pmin + corner * size;
    var o: VOut;
    o.pos = vec4f(xy.x / g.target_px.x * 2.0 - 1.0, 1.0 - xy.y / g.target_px.y * 2.0, 0.0, 1.0);
    o.half = i.rect.zw * 0.5;
    o.p = xy - (i.rect.xy + o.half);
    o.fill = lin(i.fill);
    o.border = lin(i.border);
    o.light = lin(i.light);
    o.light_raw = i.light;
    o.params = i.params;
    o.kind = i.kind;
    return o;
}

fn cov(d: f32) -> f32 {
    return clamp(0.5 - d, 0.0, 1.0);
}

fn sd_box(p: vec2f, b: vec2f, r: f32) -> f32 {
    let q = abs(p) - b + r;
    return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn sd_diamond(p: vec2f, b: vec2f) -> f32 {
    let k = b.x * b.y / length(b);
    return (abs(p.x) / b.x + abs(p.y) / b.y - 1.0) * k;
}

fn sd_seg(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
    return length(pa - ba * h);
}

// A full hue wheel, t in turns (sRGB).
fn rainbow(t: f32) -> vec3f {
    let h = fract(t) * 6.0;
    return clamp(vec3f(abs(h - 3.0) - 1.0, 2.0 - abs(h - 2.0), 2.0 - abs(h - 4.0)), vec3f(0.0), vec3f(1.0));
}

fn over(top: vec4f, under: vec4f) -> vec4f {
    return top + under * (1.0 - top.a);
}

@fragment
fn fs(v: VOut) -> @location(0) vec4f {
    let half = max(v.half, vec2f(1e-3));
    let radius = min(v.params.x, min(half.x, half.y));
    let bw = v.params.y;
    let kind = u32(v.kind.x + 0.5);

    if kind == 3u {
        // capsule: endpoints (rect-normalized) ride in `light`; half-width is the raw radius
        let size = half * 2.0;
        let a = (v.light_raw.xy - 0.5) * size;
        let b = (v.light_raw.zw - 0.5) * size;
        return v.fill * cov(sd_seg(v.p, a, b) - v.params.x);
    }

    var d: f32;
    if kind == 2u {
        d = sd_diamond(v.p, half);
    } else {
        d = sd_box(v.p, half, radius);
    }
    let outer = cov(d);
    let inner = cov(d + bw);
    if kind == 4u {
        // sweep: a band of the border moving away from side `kind.z`; u is 0 there, 1 opposite
        let side = u32(v.kind.z + 0.5);
        let q = (v.p + half) / (half * 2.0);
        var u = select(q.x, q.y, side >= 2u);
        if (side & 1u) == 1u {
            u = 1.0 - u;
        }
        let c = -0.2 + 1.4 * v.kind.y;
        return v.border * (outer - inner) * (1.0 - smoothstep(0.0, 0.12, abs(u - c)));
    }
    var col = v.fill * inner + v.border * (outer - inner);
    if kind == 1u && v.kind.z < 0.5 {
        col = vec4f(0.0);
    }

    if v.kind.w > 0.5 && kind < 3u {
        // The focus light (user: "a rainbow all around the tile, and translucent"): the hue
        // wheel runs once around the border and turns with the phase.
        let band = outer - cov(d + v.params.z);
        let a = atan2(v.p.y, v.p.x) / 6.2831853;
        let c = lin(vec4f(rainbow(a - v.params.w), v.light.a));
        col = over(c * band, col);
    }

    if kind == 1u && v.kind.y > 0.0 {
        // stroke in rect-normalized coordinates, drawn along the path up to `progress`
        let size = half * 2.0;
        let a = (vec2f(0.22, 0.55) - 0.5) * size;
        let b = (vec2f(0.42, 0.74) - 0.5) * size;
        let c = (vec2f(0.78, 0.30) - 0.5) * size;
        let l1 = length(b - a);
        let l2 = length(c - b);
        let s = clamp(v.kind.y, 0.0, 1.0) * (l1 + l2);
        var ds = sd_seg(v.p, a, a + (b - a) * min(s / l1, 1.0));
        if s > l1 {
            ds = min(ds, sd_seg(v.p, b, b + (c - b) * min((s - l1) / l2, 1.0)));
        }
        col = over(v.border * cov(ds - 0.06 * size.y), col);
    }
    return col;
}
