// Built-in node effects (rndr_core::fx). One quad per slot; output is
// premultiplied and masked to the node's rounded rect, except a glow, whose
// quad grows by its margin so the halo can spread past the node.
struct U {
    // Slot rect in target pixels.
    rect: vec4<f32>,
    // Target width, height, pixels per point, time in seconds.
    size: vec4<f32>,
    // Wire data; see rndr_core::fx::Drawn.
    data: vec4<f32>,
    // Mode (0 glow, 1 shimmer, 2 grain, 3 mesh, 4 colour field, 5 aurora,
    // 6 sparkles), sRGB target, margin px.
    mode: vec4<f32>,
}
@group(0) @binding(0) var<uniform> u: U;

const TAU: f32 = 6.2831853;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let corner = vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
    let m = u.mode.z;
    let p = u.rect.xy - vec2<f32>(m) + corner * (u.rect.zw + vec2<f32>(2.0 * m));
    let ndc = p / u.size.xy * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}
// A 0xRRGGBB integer stored in a float, in the target's working space.
fn rgb(v: f32) -> vec3<f32> {
    // The packed value is an exact integer. Adding 0.5 would push 0xFFFFFF
    // (white) to 2^24 in f32, decoding as black; round instead.
    let n = u32(round(max(v, 0.0)));
    let c = vec3<f32>(f32((n >> 16u) & 255u), f32((n >> 8u) & 255u), f32(n & 255u)) / 255.0;
    return select(c, srgb_to_linear(c), u.mode.y > 0.5);
}
// Signed distance to the node's rounded rect, in pixels. `corner` packs the
// radius in 1/16 points and the smoothing in fifteenths (rndr_core::fx::Drawn);
// the continuous corner matches the quad shader's `corner_shape`.
fn node(p: vec2<f32>, corner: f32) -> f32 {
    let n = u32(max(corner, 0.0) + 0.5);
    let s = f32(n & 15u) / 15.0;
    let half = u.rect.zw * 0.5;
    let h = min(half.x, half.y);
    let radius = clamp(f32(n >> 4u) / 16.0 * u.size.z, 0.0, h);
    let fade = clamp((h - radius) / max(0.5 * radius, 1.0e-3), 0.0, 1.0);
    let r = min(radius * (1.0 + 0.5 * s), h);
    let e = 2.0 + 2.6 * s * fade;
    let q = abs(p - u.rect.xy - half) - half + vec2<f32>(r);
    let m = max(q, vec2<f32>(0.0));
    let outside = select(length(m), pow(pow(m.x, e) + pow(m.y, e), 1.0 / e), e >= 2.001);
    return outside + min(max(q.x, q.y), 0.0) - r;
}
fn coverage(p: vec2<f32>, corner: f32) -> f32 {
    return clamp(0.5 - node(p, corner), 0.0, 1.0);
}
// HSV (hue in degrees) to sRGB, then into the target's working space.
fn hsv(h: f32, s: f32, v: f32) -> vec3<f32> {
    let k = (vec3<f32>(5.0, 3.0, 1.0) + vec3<f32>(h / 60.0)) % vec3<f32>(6.0);
    let c = v - v * s * clamp(min(k, vec3<f32>(4.0) - k), vec3<f32>(0.0), vec3<f32>(1.0));
    return select(c, srgb_to_linear(c), u.mode.y > 0.5);
}
fn hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

@fragment fn fs(@builtin(position) pixel: vec4<f32>) -> @location(0) vec4<f32> {
    let p = pixel.xy;
    let t = u.size.w;
    let d = u.data;
    let mode = u32(u.mode.x + 0.5);
    if (mode == 0u) {
        // Glow: full under the node, a Gaussian falloff outside it.
        let sigma = max(d.y * u.size.z * 0.5, 0.5);
        var k = abs(d.w);
        if (d.w < 0.0) {
            k = k * (0.85 + 0.15 * sin(t * TAU / 1.8));
        }
        let out = max(node(p, d.z), 0.0);
        let a = k * exp(-0.5 * (out / sigma) * (out / sigma));
        if (a <= 0.002) { discard; }
        return vec4<f32>(rgb(d.x) * a, a);
    }
    if (mode == 1u) {
        // Shimmer: a soft diagonal band sweeping left to right.
        if (d.y <= 0.0) { discard; }
        let cov = coverage(p, d.z);
        let slant = 0.4;
        let x = (p.x - u.rect.x + (p.y - u.rect.y) * slant) / (u.rect.z + u.rect.w * slant);
        let centre = mix(-0.35, 1.35, fract(t / d.y));
        let band = exp(-pow((x - centre) / 0.14, 2.0));
        let a = d.w * band * cov;
        if (a <= 0.002) { discard; }
        return vec4<f32>(rgb(d.x) * a, a);
    }
    if (mode == 2u) {
        // Grain: one random tone per cell, lighter or darker.
        let cov = coverage(p, d.z);
        let cell = floor((p - u.rect.xy) / max(d.y * u.size.z, 1.0));
        let frame = select(0.0, floor(t * 24.0), d.w > 0.5);
        let v = hash(cell + vec2<f32>(frame * 17.0, frame * 31.0)) - 0.5;
        let a = d.x * abs(v) * 2.0 * cov;
        if (a <= 0.002) { discard; }
        let tone = select(vec3<f32>(0.0), vec3<f32>(1.0), v > 0.0);
        return vec4<f32>(tone * a, a);
    }
    if (mode == 4u) {
        // Colour field: exact HSV per pixel, so the picked colour is the one
        // under the pointer. Square: saturation across, value down.
        let cov = coverage(p, d.z);
        if (cov <= 0.0) { discard; }
        let uv = clamp((p - u.rect.xy) / max(u.rect.zw, vec2<f32>(1.0)), vec2<f32>(0.0), vec2<f32>(1.0));
        let c = select(hsv(d.x, uv.x, 1.0 - uv.y), hsv(uv.x * 360.0, 1.0, 1.0), d.y > 0.5);
        return vec4<f32>(c * cov, cov);
    }
    if (mode == 5u) {
        // Aurora: three rippling curtains with soft vertical rays, brightest
        // at their lower edge and fading upward, added over the fill.
        let still = d.w < 0.0;
        let corner = select(d.w, -d.w - 1.0, still);
        let cov = coverage(p, corner);
        if (cov <= 0.0) { discard; }
        let tt = select(t, 0.0, still);
        let uv = (p - u.rect.xy) / max(u.rect.zw, vec2<f32>(1.0));
        let cols = array<vec3<f32>, 3>(rgb(d.x), rgb(d.y), rgb(d.z));
        var col = vec3<f32>(0.0);
        for (var i = 0u; i < 3u; i = i + 1u) {
            let k = f32(i);
            let edge = 0.38 + 0.16 * k
                + 0.09 * sin(uv.x * TAU * (0.7 + 0.25 * k) + tt * (0.35 + 0.12 * k) + k * 2.1)
                + 0.035 * sin(uv.x * 17.0 + tt * 1.1 + k * 4.0);
            let dy = uv.y - edge;
            // Soft lower edge, a tail that fades as it rises.
            let curtain = select(exp(-dy * dy * 500.0), exp(dy * 7.0), dy < 0.0);
            // Irregular, gentle rays: incommensurate waves, slowly drifting.
            let x = uv.x * u.rect.z / max(u.size.z, 1.0e-3) / 40.0;
            let w1 = sin(x * 7.3 + tt * 0.40 + k * 1.7);
            let w2 = sin(x * 12.9 - tt * 0.27 + k * 3.1);
            let w3 = sin(x * 3.1 + tt * 0.15 + k);
            let rays = 0.72 + 0.28 * (w1 * 0.5 + w2 * 0.3 + w3 * 0.2);
            col = col + cols[i] * curtain * rays * 0.42;
        }
        let a = clamp(max(col.r, max(col.g, col.b)), 0.0, 1.0) * cov;
        if (a <= 0.002) { discard; }
        return vec4<f32>(min(col, vec3<f32>(1.0)) * cov, a);
    }
    if (mode == 6u) {
        // Sparkles: one four-point star in most cells of a jittered grid,
        // each twinkling on its own phase.
        let still = d.w < 0.0;
        let corner = select(d.w, -d.w - 1.0, still);
        let cov = coverage(p, corner);
        if (cov <= 0.0) { discard; }
        let scale = max(u.size.z, 1.0e-3);
        let q = (p - u.rect.xy) / scale;
        let cell = 100.0 / sqrt(max(d.y, 1.0));
        let id = floor(q / cell);
        let r1 = hash(id);
        if (r1 > 0.78) { discard; }
        let r2 = vec2<f32>(hash(id + vec2<f32>(17.3, 5.1)), hash(id + vec2<f32>(3.7, 29.9)));
        let r3 = hash(id + vec2<f32>(41.2, 11.8));
        let centre = (id + 0.2 + 0.6 * r2) * cell;
        let s = d.z * (0.45 + 0.55 * r3);
        let o = q - centre;
        let ax = abs(o.x);
        let ay = abs(o.y);
        let core = exp(-(ax * ax + ay * ay) / max(s * s * 0.04, 1.0e-3));
        let ray = max(
            exp(-ay / max(s * 0.06, 0.02)) * max(1.0 - ax / s, 0.0),
            exp(-ax / max(s * 0.06, 0.02)) * max(1.0 - ay / s, 0.0),
        );
        let twinkle = select(
            pow(0.5 + 0.5 * sin(t * (1.4 + 2.2 * r1) + r3 * TAU), 3.0),
            0.75,
            still,
        );
        let a = clamp((core + ray * 0.85) * twinkle, 0.0, 1.0) * cov;
        if (a <= 0.002) { discard; }
        return vec4<f32>(rgb(d.x) * a, a);
    }
    // Mesh gradient: three drifting colour points, blended by inverse
    // distance in linear light over a gently warped field.
    let still = d.w < 0.0;
    let corner = select(d.w, -d.w - 1.0, still);
    let cov = coverage(p, corner);
    if (cov <= 0.0) { discard; }
    let tt = select(t * 0.12, 0.0, still);
    let uv = (p - u.rect.xy) / max(u.rect.zw, vec2<f32>(1.0));
    let warp = uv + 0.06 * vec2<f32>(sin(uv.y * 4.0 + tt * 2.0), cos(uv.x * 3.5 + tt * 1.7));
    let aspect = vec2<f32>(u.rect.z / max(u.rect.w, 1.0), 1.0);
    let p0 = vec2<f32>(0.18 + 0.12 * sin(tt * 1.1), 0.22 + 0.10 * cos(tt * 0.9));
    let p1 = vec2<f32>(0.85 + 0.10 * cos(tt * 0.8), 0.30 + 0.14 * sin(tt * 1.3));
    let p2 = vec2<f32>(0.45 + 0.16 * sin(tt * 0.7 + 1.0), 0.90 + 0.08 * cos(tt * 1.2));
    let w0 = 1.0 / (pow(length((warp - p0) * aspect), 2.2) + 0.002);
    let w1 = 1.0 / (pow(length((warp - p1) * aspect), 2.2) + 0.002);
    let w2 = 1.0 / (pow(length((warp - p2) * aspect), 2.2) + 0.002);
    let colour = (rgb(d.x) * w0 + rgb(d.y) * w1 + rgb(d.z) * w2) / (w0 + w1 + w2);
    return vec4<f32>(colour * cov, cov);
}
