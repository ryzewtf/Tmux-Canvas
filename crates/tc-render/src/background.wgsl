// One fullscreen pass, wireframe D of 18-audio-visualizer.html over the grid of
// 11-live-background.html: a screen-locked pixel grid of square cells on a fixed pitch.
// Everything lights these same cells, each in one solid colour: the sound lights single-cell
// stars, beats drop falling stars that cross down-left, and the cursor's trail lights the cells
// near its path (dithered towards its edge and tail). Silence is the plain grid. Colours are
// mixed in sRGB like the wireframe's canvas, then converted to linear for the sRGB target.

struct Globals {
    target_px: vec2f,
    viewport: vec2f,
    cam_center: vec2f,
    zoom: f32,
    scale: f32,
    time: f32,
    trail_n: f32,   // points used in `trail`
    falling_n: u32, // stars used in `falling`
    bass: f32,      // 0..1
    void_c: vec4f,
    grid: vec4f,
    trail_box: vec4f, // physical px x0, y0, x1, y1 around the whole trail
    trail: array<vec4f, 64>, // oldest first: x, y, life, width (negative = starts a stroke)
    // Falling stars, 3 each (renderer.rs `pack_falling`): head.xy, dir.xy | tail length, alpha,
    // 1 = rainbow, _ | colour. Logical px.
    falling: array<vec4f, 48>,
    bars: array<vec4f, 10>, // sound levels 0..1, lowest pitch first
}
@group(0) @binding(0) var<uniform> g: Globals;

const TRAIL_MAX: i32 = 64;
const STAR_MAX: u32 = 16u;
const BARS: u32 = 40u;
// Logical px: the grid pitch and the cell inside it (a 1 px gap).
const PITCH: f32 = 6.0;
const CELL: f32 = 5.0;
// Share of cells that are stars.
const STAR_ODDS: f32 = 0.026;
// The trail's strength (the wireframe's `trail` prop).
const TRAIL_K: f32 = 0.75;

fn lin(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

fn pcg(v: u32) -> u32 {
    let s = v * 747796405u + 2891336453u;
    let w = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (w >> 22u) ^ w;
}

fn unit(v: u32) -> f32 {
    return f32(v) / 4294967295.0;
}

// CSS hsl(), hue in degrees, s and l 0..1.
fn hsl(h: f32, s: f32, l: f32) -> vec3f {
    let hh = fract(h / 360.0) * 12.0;
    let k = (vec3f(0.0, 8.0, 4.0) + vec3f(hh)) % vec3f(12.0);
    let a = s * min(l, 1.0 - l);
    return vec3f(l) - a * clamp(min(k - 3.0, 9.0 - k), vec3f(-1.0), vec3f(1.0));
}

fn star_color(h: u32) -> vec3f {
    switch h % 6u {
        case 0u: { return vec3f(0.992, 0.659, 0.659); } // #FDA8A8
        case 1u: { return vec3f(0.655, 0.980, 0.655); } // #A7FAA7
        case 2u: { return vec3f(0.608, 0.914, 0.914); } // #9BE9E9
        case 3u: { return vec3f(0.902, 0.902, 0.604); } // #E6E69A
        case 4u: { return vec3f(0.659, 0.659, 0.992); } // #A8A8FD
        default: { return vec3f(0.816, 0.816, 0.816); } // #D0D0D0
    }
}

// The trail at `p` (physical px, a cell centre): x = weight 0..1 of the nearest stroke
// segment, y = its index along the trail. The band's half-width narrows to 35 % as it ages;
// the weight falls off linearly to the rim, times `life`.
fn trail_at(p: vec2f) -> vec2f {
    let n = min(i32(g.trail_n), TRAIL_MAX);
    if n < 2 || any(p < g.trail_box.xy) || any(p > g.trail_box.zw) {
        return vec2f(0.0);
    }
    var best = 0.0;
    var u = 0.0;
    for (var i = 1; i < n; i++) {
        let b = g.trail[i];
        if b.w < 0.0 {
            continue; // starts a new stroke: no segment from the point before
        }
        let a = g.trail[i - 1];
        let ab = b.xy - a.xy;
        let t = clamp(dot(p - a.xy, ab) / max(dot(ab, ab), 1e-4), 0.0, 1.0);
        let d = length(p - (a.xy + ab * t));
        let life = mix(a.z, b.z, t);
        let half = 0.5 * mix(abs(a.w), b.w, t) * (1.0 - 0.65 * (1.0 - life));
        if d >= half {
            continue;
        }
        let w = (1.0 - d / half) * life;
        if w > best {
            best = w;
            u = f32(i - 1) + t;
        }
    }
    return vec2f(best, u);
}

// The falling star colour and alpha on cell `cell` (logical px grid): a point every half pitch
// from the head along the tail, the first one inside the cell picks its step of
// [1, 0.6, 0.35, 0.15]. A rainbow star is a plus of 5 white cells that trails 6 wavy stripes.
fn falling_stars(cell: vec2f) -> vec4f {
    let lo = cell * PITCH;
    let hi = lo + vec2f(PITCH);
    var out = vec4f(0.0);
    var stripes = array<vec3f, 6>(
        vec3f(1.0, 0.25, 0.3), vec3f(1.0, 0.6, 0.2), vec3f(1.0, 0.95, 0.35),
        vec3f(0.35, 0.95, 0.4), vec3f(0.3, 0.65, 1.0), vec3f(0.65, 0.4, 1.0),
    );
    for (var i = 0u; i < min(g.falling_n, STAR_MAX); i++) {
        let a = g.falling[3u * i];
        let b = g.falling[3u * i + 1u];
        let head = a.xy;
        let back = -a.zw; // from the head along the tail
        let tl = b.x;
        if b.z > 0.5 {
            let r = lo + 0.5 * PITCH - head;
            let along = dot(r, back);
            let wave = select(-0.25, 0.25, fract(along / 48.0 + g.time * 1.5) < 0.5) * PITCH;
            let stripe = floor((dot(r, vec2f(-back.y, back.x)) + wave) / PITCH + 3.0);
            let from_head = abs(cell - floor(head / PITCH));
            if from_head.x + from_head.y <= 1.0 {
                out = vec4f(1.0, 1.0, 1.0, b.y);
            } else if along >= 0.0 && along < tl && stripe >= 0.0 && stripe < 6.0 {
                let al = b.y * min(1.0, 2.0 * (1.0 - along / tl));
                if al > out.a {
                    out = vec4f(stripes[u32(stripe)], al);
                }
            }
            continue;
        }
        // Where the tail's line runs through this cell (slab test), as a distance range.
        let inv = 1.0 / select(back, vec2f(1e-6), abs(back) < vec2f(1e-6));
        let t1 = (lo - head) * inv;
        let t2 = (hi - head) * inv;
        let d0 = max(max(min(t1.x, t2.x), min(t1.y, t2.y)), 0.0);
        let d1 = min(max(t1.x, t2.x), max(t1.y, t2.y));
        let dstep = PITCH * 0.5;
        let d = ceil(d0 / dstep) * dstep;
        if d >= d1 || d >= tl {
            continue;
        }
        let q = d / tl;
        var steps = array<f32, 4>(1.0, 0.6, 0.35, 0.15);
        let al = b.y * steps[min(3, i32(floor(q * 4.0)))];
        if al <= out.a {
            continue;
        }
        out = vec4f(g.falling[3u * i + 2u].rgb, al);
    }
    return out;
}

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4f(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) frag: vec4f) -> @location(0) vec4f {
    let p = frag.xy / g.scale; // logical px
    let f = fract(p / PITCH) * PITCH;
    if f.x >= CELL || f.y >= CELL {
        return vec4f(lin(g.void_c.rgb), 1.0); // the gap between cells
    }
    let cell = floor(p / PITCH);
    let ci = vec2i(cell);
    let h = pcg(bitcast<u32>(ci.x) ^ pcg(bitcast<u32>(ci.y) + 0xC2B2AE35u));
    var col = g.grid.rgb;

    // A star follows one bar and lights once that passes its own threshold.
    if unit(h) < STAR_ODDS {
        let h1 = pcg(h);
        let bar = h1 % BARS;
        let a = (g.bars[bar / 4u][bar % 4u] - 0.7 * unit(pcg(h1))) * 2.2;
        col = mix(col, star_color(h), clamp(a * (0.6 + 0.6 * g.bass), 0.0, 1.0));
    }

    // Every pixel of a cell samples its centre, so the cell is one solid colour.
    let centre = (cell + 0.5) * PITCH;
    let tr = trail_at(centre * g.scale);
    // Dithered: each cell lights at its own fixed threshold, so the band dissolves cell by
    // cell towards its edge and tail instead of dimming.
    if tr.x >= unit(pcg(h ^ 0x51ED270Bu)) * 0.8 + 0.05 {
        let hue = g.time * 60.0 + tr.y * 6.0 + 30.0 * sin(cell.y * 0.15 + g.time * 0.6);
        col = mix(col, hsl(hue, 0.85, 0.65), TRAIL_K * min(1.0, 0.35 + tr.x));
    }

    let st = falling_stars(cell);
    col = mix(col, st.rgb, st.a);
    return vec4f(lin(col), 1.0);
}
