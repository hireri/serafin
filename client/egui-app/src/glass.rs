//! Backdrop glass for the phone's floating bars. `glass.wgsl` from rust-glass `Material::REGULAR` / `Material::BLOB` /
//! `Material::BLOB_LABELS` is ported here: a squircle SDF, a quarter-circle bevel lens with an outer ring and a pinch,
//! dispersion sampled per channel (supersampled where it spreads), range compression, light spill, inner shadow/glow,
//! a dark line and the specular rim. The backdrop is copied from the framebuffer, padded so the outward bends and the
//! blur have data.
//!
//! `FRAG` is the plain frost pass (the mini player); `GLASS_FRAG` is the ported material. `SERAFIN_GLASS=frost` draws
//! the bars with the frost pass too.

use eframe::egui::{self, Rect};
use egui_glow::{self, glow, glow::HasContext};
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

const VERT: &str = r#"
void main() {
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
"#;

const FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform vec2 u_px;
uniform vec2 u_origin;
uniform vec2 u_cpx;
uniform vec2 u_tpx;
uniform float u_r;
uniform float u_a;
uniform float u_ppp;
uniform float u_pass;
uniform sampler2D u_tex;
void main() {
    vec2 p = gl_FragCoord.xy - u_origin;
    vec2 q = abs(p - u_px * 0.5) - u_px * 0.5 + u_r;
    float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - u_r;
    float cov = clamp(0.5 - d, 0.0, 1.0);
    vec2 base = gl_FragCoord.xy;
    vec2 hi = u_cpx - min(vec2(8.0), u_cpx * 0.5);
    // Window opacity's alpha passes: coverage, then coverage times the blurred alpha behind.
    if (u_pass > 0.5) {
        float seen = 1.0;
        if (u_pass > 1.5) {
            seen = 0.0;
            for (int i = 0; i < 4; i++) {
                vec2 off = vec2(float(i & 1) * 2.0 - 1.0, float(i >> 1) * 2.0 - 1.0) * 6.0 * u_ppp;
                seen += 0.25 * textureLod(u_tex, clamp(base + off, vec2(0.5), hi) / u_tpx, log2(8.0 * u_ppp)).a;
            }
        }
        o = vec4(0.0, 0.0, 0.0, cov * u_a * seen);
        return;
    }
    float R = max(7.0 * u_ppp, 12.0);
    vec3 c = vec3(0.0);
    float wsum = 0.0;
    for (int i = 0; i < 40; i++) {
        float f = (float(i) + 0.5) / 40.0;
        float r = sqrt(f) * R;
        float a = float(i) * 2.399963;
        float w = exp(-2.0 * f);
        c += textureLod(u_tex, clamp(base + vec2(cos(a), sin(a)) * r, vec2(0.5), hi) / u_tpx, 2.5).rgb * w;
        wsum += w;
    }
    c /= wsum;
    float l = dot(c, vec3(0.299, 0.587, 0.114));
    c = mix(vec3(l), c, 1.25);
    o = vec4(c * cov * u_a, cov * u_a);
}
"#;

// Ported from rust-glass `gpu/glass.wgsl` (`shade`, `field` for one shape, `lens`, `bevel`, `sample_bg`). Material
// constants are baked per `u_kind` (0 REGULAR, 1 BLOB, 2 BLOB_LABELS, 3 CLEAR, 4 THICK, 5 LENS) from `material.rs`.
const GLASS_FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform vec2 u_px;
uniform vec2 u_origin;
uniform vec2 u_pad;
uniform vec2 u_cmin;
uniform vec4 u_reg;
uniform vec2 u_tpx;
uniform float u_a;
uniform float u_ppp;
uniform float u_kind;
uniform vec2 u_light;
uniform float u_bend;
uniform float u_bright;
uniform sampler2D u_tex;
uniform float u_pow;
uniform float u_dark;
uniform float u_veil;
uniform vec2 u_rad;
uniform vec2 u_glow_pos;
uniform float u_glow;
uniform float u_glow_radius;
uniform vec2 u_mask_center;
uniform vec2 u_mask_half;
uniform vec2 u_mask_rad;
uniform float u_mask_pow;
uniform float u_mask_feather;
uniform vec4 u_tint;
uniform float u_tint_follow;
uniform float u_refract_mul;
uniform float u_shadow_mul;
uniform float u_thick;
// Frost and clear (how far the tint setting is past the middle), solid (reduce transparency), increase contrast.
uniform vec4 u_look;
uniform float u_blur;
// A circle fused to the body (center, radius, how hard the two pull), and the body's width; no radius, no circle.
uniform vec4 u_drop;
uniform float u_body;
uniform float u_pass;

mediump float luma(mediump vec3 c) { return dot(c, vec3(0.299, 0.587, 0.114)); }
mediump vec3 vibrance(mediump vec3 c, mediump float s) { return max(mix(vec3(luma(c)), c, s), vec3(0.0)); }

// Signed distance and outward normal of a squircle (common.wgsl `sd_squircle`).
vec3 squircle(vec2 p, vec2 h, vec2 r_in, float n) {
    vec2 r = max(min(r_in, h), vec2(0.001));
    vec2 s = step(vec2(0.0), p) * 2.0 - 1.0;
    vec2 q = abs(p) - (h - r);
    if (q.x > 0.0 && q.y > 0.0) {
        vec2 u = q / r;
        float l = pow(pow(u.x, n) + pow(u.y, n), 1.0 / n);
        float k = pow(l, 1.0 - n);
        vec2 g = vec2(pow(u.x, n - 1.0), pow(u.y, n - 1.0)) * k / r;
        float glen = max(length(g), 1e-5);
        return vec3((l - 1.0) / glen, s * g / glen);
    }
    vec2 e = q - r;
    if (e.x > e.y) return vec3(e.x, s.x, 0.0);
    return vec3(e.y, 0.0, s.y);
}

// The element's outline: a squircle filling it, or a shorter one and a circle that part and merge like drops.
vec3 shape(vec2 p, vec2 h, vec2 r, float n) {
    if (u_drop.z <= 0.0) return squircle(p - h, h, r, n);
    vec2 b = vec2(u_body * 0.5, h.y);
    vec3 a = squircle(p - b, b, r, n);
    vec2 q = p - u_drop.xy;
    float l = length(q);
    vec3 c = vec3(l - u_drop.z, q / max(l, 1e-4));
    float k = max(u_drop.w, 0.001);
    float t = clamp(0.5 + 0.5 * (c.x - a.x) / k, 0.0, 1.0);
    vec2 nn = mix(c.yz, a.yz, t);
    return vec3(mix(c.x, a.x, t) - k * t * (1.0 - t), nn / max(length(nn), 1e-4));
}

float bevel(float t) {
    float u = 1.0 - clamp(t, 0.0, 1.0);
    return 1.0 - sqrt(max(1.0 - u * u, 0.0));
}

float g_inner_amount, g_inner_height, g_outer_amount, g_outer_height, g_pinch, g_pinch_width, g_sideways;

// Displacement along the outward normal at `depth` pixels below the outline.
float lens(float depth, float side, float w) {
    float wide = clamp(1.0 + 1.5 * w, 0.4, 3.0);
    float d = g_outer_amount * bevel(depth / max(g_outer_height, 0.5))
        - g_inner_amount * mix(1.0, side, g_sideways) * bevel(depth / max(g_inner_height * wide, 0.5));
    if (g_pinch > 0.0) {
        float h = sin(3.14159265 * clamp(depth / max(g_pinch_width, 1.0), 0.0, 1.0));
        d += g_pinch * (1.0 + 0.3 * w) * mix(1.0, 1.0 - side, g_sideways) * h * h;
    }
    return d;
}

vec2 bg_uv(vec2 lp) {
    lp += u_pad;
    return clamp(lp - u_cmin, u_reg.xy + 0.5, u_reg.zw - 0.5) / u_tpx;
}

vec3 bicubic(vec2 uv, float lod) {
    vec2 dim = vec2(textureSize(u_tex, int(lod)));
    vec2 uv_lo = u_reg.xy / u_tpx + vec2(0.5) / dim;
    vec2 uv_hi = max(u_reg.zw / u_tpx - vec2(0.5) / dim, uv_lo);
    vec2 x = uv * dim - 0.5;
    vec2 f = fract(x);
    vec2 i = floor(x);
    vec2 w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    vec2 w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    vec2 w3 = f * f * f / 6.0;
    vec2 w2 = 1.0 - w0 - w1 - w3;
    vec2 g0 = w0 + w1;
    vec2 g1 = w2 + w3;
    vec2 h0 = clamp((i - 0.5 + w1 / g0) / dim, uv_lo, uv_hi);
    vec2 h1 = clamp((i + 1.5 + w3 / g1) / dim, uv_lo, uv_hi);
    vec3 a = textureLod(u_tex, vec2(h0.x, h0.y), lod).rgb;
    vec3 b = textureLod(u_tex, vec2(h1.x, h0.y), lod).rgb;
    vec3 c = textureLod(u_tex, vec2(h0.x, h1.y), lod).rgb;
    vec3 d = textureLod(u_tex, vec2(h1.x, h1.y), lod).rgb;
    return mix(mix(d, c, g0.x), mix(b, a, g0.x), g0.y);
}

// Backdrop at `lp`, blurred by about `r` pixels: bicubic B-spline reads of the tent-filtered blur chain (glass.wgsl `sample_bg`).
vec3 sample_bg(vec2 lp, float r) {
    vec2 uv = bg_uv(lp);
    if (r < 0.35) return textureLod(u_tex, uv, 0.0).rgb;
    float lod = clamp(log2(1.0 + r * 0.75), 0.0, 5.0);
    float l0 = floor(lod);
    vec3 first = l0 < 0.5 ? textureLod(u_tex, uv, 0.0).rgb : bicubic(uv, l0);
    if (lod - l0 < 0.02) return first;
    return mix(first, bicubic(uv, min(l0 + 1.0, 5.0)), lod - l0);
}

vec3 sample_wide(vec2 lp, float r) {
    vec2 uv = bg_uv(lp);
    float lod = clamp(round(log2(1.0 + r * 0.75)), 0.0, 5.0);
    return bicubic(uv, lod);
}

void main() {
    vec2 p = gl_FragCoord.xy - u_origin - u_pad;
    vec2 h = u_px * 0.5;
    float mn = min(u_px.x, u_px.y) * 0.5;
    float k = clamp((max(u_px.x, u_px.y) / max(min(u_px.x, u_px.y), 1.0) - 1.0) / 0.3, 0.0, 1.0);
    vec2 radius = mix(vec2(mn), min(vec2(mn * 1.16), h), k);
    float power = u_pow > 0.0 ? u_pow : mix(2.0, 2.18, k);
    if (u_rad.x > 0.0) radius = u_rad;
    vec3 sd = shape(p, h, radius, power);
    float d = sd.x;
    vec2 n = sd.yz;
    float cov = 1.0 - smoothstep(-0.72, 0.72, d);

    float mcov = 1.0;
    if (u_mask_feather > 0.0) {
        float md = squircle(p - u_mask_center, u_mask_half, u_mask_rad, u_mask_pow).x;
        mcov = 1.0 - smoothstep(-u_mask_feather, 0.0, md);
        if (mcov <= 0.0) {
            o = vec4(0.0);
            return;
        }
    }

    float presence = u_a;
    float D = u_dark;
    int kind = int(u_kind + 0.5);
    float veil = u_veil;

    // Material presets from rust-glass `material.rs` (0 REGULAR, 1 BLOB, 2 BLOB_LABELS, 3 CLEAR, 4 THICK, 5 LENS).
    float mat_refraction, mat_depth, mat_outer_refraction, mat_outer_depth;
    float mat_pinch, mat_pinch_width, corner_disp, dispersion, blur0;
    float face_lo, face_hi, saturation, rim, rim_width, dark_edge;
    float light_spill, inner_glow, inner_shadow, rim_base;
    float shadow_a, shadow_radius, shadow_y, shadow_tint;
    g_sideways = 0.0;
    if (kind == 0 || kind == 4) {
        // THICK is REGULAR at the other end of `u_thick`, so a surface can grow from one into the other.
        mat_refraction = mix(12.0, 34.0, u_thick);
        mat_depth = mix(11.0, 26.0, u_thick);
        mat_outer_refraction = mix(2.0, 4.0, u_thick);
        mat_outer_depth = mix(3.5, 5.0, u_thick);
        mat_pinch = 0.0;
        mat_pinch_width = 20.0;
        corner_disp = 0.0;
        dispersion = mix(0.06, 0.10, u_thick);
        blur0 = mix(2.4 * u_ppp * sqrt(presence), 11.0 * u_ppp * sqrt(presence), u_thick);
        face_lo = mix(mix(0.62, 0.06, D), mix(0.68, 0.09, D), u_thick);
        face_hi = mix(mix(1.0, 0.52, D), mix(1.0, 0.44, D), u_thick);
        saturation = mix(1.45, 1.6, u_thick);
        rim = 0.75 * mix(1.0, 0.72, D);
        rim_width = 0.8 * max(u_ppp, 1.0);
        dark_edge = 0.22;
        light_spill = mix(0.18 * presence, 0.26 * presence, u_thick);
        inner_glow = mix(0.16 * mix(1.0, 0.6, D), 0.10 * mix(1.0, 0.6, D), u_thick);
        inner_shadow = 0.05;
        rim_base = 0.34;
        shadow_a = mix(0.16 * presence, 0.26 * presence, u_thick);
        shadow_radius = mix(16.0 * u_ppp, 34.0 * u_ppp, u_thick);
        shadow_y = mix(6.0 * u_ppp, 14.0 * u_ppp, u_thick);
        shadow_tint = 0.35;
    } else if (kind == 1) {
        mat_refraction = 16.0 * (1.0 - 0.55 * veil);
        mat_depth = 7.0;
        mat_outer_refraction = 0.0;
        mat_outer_depth = 2.0;
        mat_pinch = 3.5 * (1.0 - 0.6 * veil);
        mat_pinch_width = 22.0;
        corner_disp = 0.08;
        dispersion = 0.22 * (1.0 - 0.7 * veil);
        blur0 = 0.0;
        face_lo = 0.0;
        face_hi = 1.0;
        saturation = 1.05;
        rim = 0.55 * mix(1.0, 0.72, D);
        rim_width = 0.6 * max(u_ppp, 1.0);
        dark_edge = 0.0;
        light_spill = 0.0;
        inner_glow = (0.05 + 0.10 * veil) * mix(1.0, 0.6, D);
        inner_shadow = 0.0;
        rim_base = 0.12;
        shadow_a = 0.13 * presence;
        shadow_radius = 11.0 * u_ppp;
        shadow_y = 5.0 * u_ppp;
        shadow_tint = 0.2;
    } else if (kind == 2) {
        mat_refraction = 14.0 * (1.0 - 0.55 * veil);
        mat_depth = 14.0;
        mat_outer_refraction = 0.0;
        mat_outer_depth = 2.0;
        mat_pinch = 0.0;
        mat_pinch_width = 22.0;
        corner_disp = 0.0;
        dispersion = 0.10 * (1.0 - 0.7 * veil);
        blur0 = 0.0;
        face_lo = 0.0;
        face_hi = 1.0;
        saturation = 1.0;
        rim = 0.55 * mix(1.0, 0.72, D);
        rim_width = 0.6 * max(u_ppp, 1.0);
        dark_edge = 0.0;
        light_spill = 0.0;
        inner_glow = 0.0;
        inner_shadow = 0.0;
        rim_base = 0.12;
        shadow_a = 0.0;
        shadow_radius = 11.0 * u_ppp;
        shadow_y = 5.0 * u_ppp;
        shadow_tint = 0.2;
        g_sideways = 0.5;
    } else if (kind == 3) {
        mat_refraction = 24.0;
        mat_depth = 18.0;
        mat_outer_refraction = 4.0;
        mat_outer_depth = 4.0;
        mat_pinch = 0.0;
        mat_pinch_width = 20.0;
        corner_disp = 0.0;
        dispersion = 0.20;
        blur0 = 0.5 * u_ppp * sqrt(presence);
        face_lo = mix(0.10, 0.04, D);
        face_hi = mix(1.0, 0.92, D);
        saturation = 1.25;
        rim = 0.85 * mix(1.0, 0.72, D);
        rim_width = 0.8 * max(u_ppp, 1.0);
        dark_edge = 0.22;
        light_spill = 0.18 * presence;
        inner_glow = 0.12 * mix(1.0, 0.6, D);
        inner_shadow = 0.07;
        rim_base = 0.34;
        shadow_a = 0.16 * presence;
        shadow_radius = 16.0 * u_ppp;
        shadow_y = 6.0 * u_ppp;
        shadow_tint = 0.35;
    } else {
        mat_refraction = 20.0;
        mat_depth = 9.4;
        mat_outer_refraction = 6.0;
        mat_outer_depth = 1.6;
        mat_pinch = 0.0;
        mat_pinch_width = 20.0;
        corner_disp = 0.0;
        dispersion = 0.17;
        blur0 = 0.0;
        face_lo = mix(0.15, 0.06, D);
        face_hi = 1.0;
        saturation = 1.06;
        rim = 1.0 * mix(1.0, 0.72, D);
        rim_width = 0.75 * max(u_ppp, 1.0);
        dark_edge = 0.92;
        light_spill = 0.0;
        inner_glow = 0.20 * mix(1.0, 0.6, D);
        inner_shadow = 0.09;
        rim_base = 0.06;
        shadow_a = 0.17 * presence;
        shadow_radius = 9.0 * u_ppp;
        shadow_y = 5.0 * u_ppp;
        shadow_tint = 0.95;
    }
    // The user's settings, on the surfaces only (paint.rs `glass`). At their defaults this changes nothing.
    if (kind == 0 || kind == 3 || kind == 4) {
        float solid = max(u_look.z * 0.9, u_look.x * 0.72);
        face_lo *= 1.0 - 0.05 * u_look.y;
        face_hi = mix(face_hi, 1.0, 0.25 * u_look.y);
        face_lo = mix(face_lo, mix(0.97, 0.13, D), solid);
        face_hi = mix(face_hi, mix(1.0, 0.18, D), solid);
        blur0 = blur0 * u_blur * (1.0 + 1.5 * u_look.x) * (1.0 - 0.62 * u_look.y) + 12.0 * u_ppp * u_look.z;
        rim = mix(rim, 1.0, 0.5 * u_look.w);
    }
    float op = presence;
    shadow_a *= u_shadow_mul;

    // paint.rs glass(): the curved part cannot be wider than the element, and the bend scales with it.
    float min_half = min(u_px.x, u_px.y) * 0.5 / u_ppp;
    float kf = min(min_half * 0.98 / max(mat_depth, 0.1), 1.0);
    g_inner_amount = mat_refraction * max(kf, 0.35) * presence * u_ppp * u_refract_mul;
    g_inner_height = mat_depth * kf * u_ppp;
    g_outer_amount = mat_outer_refraction * kf * presence * u_ppp * u_refract_mul;
    g_outer_height = mat_outer_depth * kf * u_ppp;
    g_pinch = mat_pinch * kf * presence * u_ppp;
    g_pinch_width = mat_pinch_width * kf * u_ppp;

    // Shadow under the glass, tinted by the light that crossed the body (glass.wgsl `shade`). y is up here.
    mediump vec4 under = vec4(0.0);
    if (cov < 1.0 && shadow_a > 0.001) {
        float ds = shape(p + vec2(0.0, shadow_y), h, radius, power).x;
        mediump float soft = 1.0 / (1.0 + exp(ds / (shadow_radius * 0.38)));
        mediump float contact = exp(-max(d, 0.0) / (1.2 * u_ppp)) * min(dark_edge, 0.3) * 0.30;
        mediump float sa = clamp(shadow_a * soft + contact * presence, 0.0, 1.0);
        mediump vec3 srgb = vec3(0.0);
        if (sa > 0.015 && u_pass < 0.5) {
            float half_ = min(h.x, h.y);
            vec2 q = p - n * (max(d, 0.0) + half_ * 0.95);
            float spread = max(half_ * 1.6, 10.0 * u_ppp);
            mediump vec3 bg = vibrance(sample_wide(mix(q, h, 0.55), spread), 2.4);
            srgb = min(bg * bg * 1.05, vec3(1.0)) * shadow_tint;
        }
        under = vec4(srgb * sa, sa);
    }
    // Window opacity's alpha passes: coverage (the `o.a` below), then coverage times the blurred alpha behind, so a pane
    // is as see-through as what it covers.
    if (u_pass > 0.5) {
        float body_a = cov * smoothstep(0.0, 0.25, presence);
        float al = (body_a + under.a * (1.0 - body_a)) * mcov;
        if (u_pass > 1.5) {
            float seen = 0.0;
            for (int i = 0; i < 4; i++) {
                vec2 off = vec2(float(i & 1) * 2.0 - 1.0, float(i >> 1) * 2.0 - 1.0) * 6.0 * u_ppp;
                seen += 0.25 * textureLod(u_tex, bg_uv(p + off), log2(8.0 * u_ppp)).a;
            }
            al *= seen;
        }
        o = vec4(0.0, 0.0, 0.0, al);
        return;
    }
    if (cov <= 0.0) {
        o = under * mcov;
        return;
    }
    float depth = max(-d, 0.0);
    vec2 light = u_light;
    float cb = cos(u_bend);
    float sb = sin(u_bend);
    light = vec2(light.x * cb - light.y * sb, light.x * sb + light.y * cb);
    float facing = dot(n, light);
    float near_ = max(facing, 0.0);
    float far_ = max(-facing, 0.0);
    float fhalf = min(h.x, h.y);

    float even = mix(1.0, -0.55, smoothstep(0.0, 0.5, far_));
    float disp = dispersion * even * (1.0 - corner_disp);
    float corner = dispersion * 2.0 * n.x * n.y * corner_disp;
    vec2 origin = h;
    vec2 base = origin + (p - origin);
    float side = n.x * n.x * n.x * n.x;
    float shift = lens(depth, side, 0.0);
    float foot = abs(1.0 - lens(depth + 0.5, side, 0.0) + lens(max(depth - 0.5, 0.0), side, 0.0));
    float blur = blur0 * mix(0.45, 1.0, smoothstep(0.0, max(g_inner_height, 1.0), depth));

    mediump vec3 c;
    float spread = abs(shift * disp) + abs(corner) * 4.0 * step(depth, max(g_pinch_width, g_inner_height));
    if (blur < 3.0 && (spread > 0.35 || foot > 1.3)) {
        mediump vec3 sum = vec3(0.0);
        mediump vec3 wsum = vec3(0.0);
        float rr = max(blur < 1.2 ? 0.0 : blur, min(foot * 0.09, 2.0));
        int steps = abs(corner) > 0.1 ? 8 : 4;
        for (int i = 0; i < 8; i++) {
            if (i >= steps) break;
            float t = (float(i) + 0.5) / float(steps);
            float sub = (float((i * 5 + 2) % steps) + 0.5) / float(steps) - 0.5;
            mediump vec3 wv = max(vec3(1.0) - abs(vec3(t) - vec3(0.0, 0.5, 1.0)) * 1.9, vec3(0.0));
            float hue = 1.0 - 2.0 * t;
            float kk = lens(max(depth + sub, 0.0), side, corner * hue) * (1.0 + disp * hue) - sub;
            sum += sample_bg(base + n * kk, rr) * wv;
            wsum += wv;
        }
        c = sum / wsum;
    } else {
        blur = max(blur, min((foot - 1.0) * 0.4, 6.0));
        if (spread > 0.35) {
            c.r = sample_bg(base + n * shift * (1.0 + disp), blur).r;
            c.g = sample_bg(base + n * shift, blur).g;
            c.b = sample_bg(base + n * shift * (1.0 - disp), blur).b;
        } else {
            c = sample_bg(base + n * shift, blur);
        }
    }

    if (light_spill > 0.0) {
        mediump float e = light_spill * (1.0 - 0.5 * D) * exp(-depth / max(g_inner_height * 0.8, 1.0));
        if (e > 0.008) {
            vec2 q2 = p + n * (g_inner_height * 0.8 + 6.0 * u_ppp);
            c = mix(c, vibrance(sample_wide(q2, 14.0 * u_ppp), 1.5), e);
        }
    }

    c = vibrance(c, mix(1.0, saturation, op));
    mediump float lum = luma(c);
    mediump float lo = mix(0.0, face_lo, op);
    mediump float hi = mix(1.0, face_hi, op);
    c = vec3(lo) + c * (hi - lo);

    mediump float ta = u_tint.a * op;
    if (ta > 0.0) {
        mediump vec3 toned = u_tint.rgb * (0.86 + 0.26 * lum) + vec3(0.05 * lum);
        c = mix(c, mix(u_tint.rgb, toned, u_tint_follow), ta);
    }

    float body = max(min(fhalf, 34.0 * u_ppp), 1.0);
    mediump float ee = 1.0 - smoothstep(0.0, body, depth);
    c *= 1.0 - inner_shadow * ee * ee * near_ * op;
    c = mix(c, vec3(1.0), inner_glow * ee * ee * far_ * op);

    float sdz = -d;
    mediump float edge = exp(-pow(max(sdz - 0.18 * u_ppp, 0.0) / max(0.40 * u_ppp, 0.7), 2.0));
    if (edge > 0.01 && dark_edge > 0.0) {
        vec2 q3 = mix(p - n * fhalf, origin, 0.8);
        mediump vec3 body_c = vibrance(sample_wide(q3, max(fhalf * 0.85, 6.0 * u_ppp)), 10.0);
        mediump float kd = dark_edge * edge * op * (1.0 - 0.92 * smoothstep(0.1, 0.8, far_));
        c = mix(c, body_c * 0.5, kd);
    }
    float band_w = max(min(g_inner_height * 0.55, fhalf * 0.5), 2.0 * u_ppp);
    mediump float band = 1.0 - smoothstep(0.0, band_w, depth);
    mediump vec3 toward = mix(vec3(0.0), vec3(1.0), D);
    c = mix(c, toward, band * band * mix(0.05, 0.0, D) * op);

    float rw = max(rim_width, 0.9);
    mediump float line = exp(-pow((sdz - rw * 0.55) / (rw * 0.68), 2.0));
    mediump float soft = exp(-max(sdz, 0.0) / (rw * 3.2));
    mediump float profile = 0.55 * line + 0.45 * soft * (1.0 - 0.5 * D);
    mediump float halo = exp(-depth / max(2.0 * u_ppp, 0.8)) * min(inner_glow * 2.4, 0.6) * smoothstep(0.0, 0.5, far_);
    mediump float dir = (1.0 - 0.9 * dark_edge) * pow(near_, 1.6) + pow(far_, 1.2);
    mediump float key = rim_base + (1.0 - rim_base) * min(dir, 1.0);
    mediump vec3 rim_rgb = mix(vec3(1.0), min(vibrance(c, 1.4) * 1.5 + 0.15, vec3(1.0)), 0.25);
    mediump float rim_a = clamp(rim * (key * profile + dir * halo), 0.0, 1.0) * op;
    c = mix(c, rim_rgb, rim_a);
    c = mix(c, vec3(1.0), u_bright * op);

    // Press light: spreads from the touch through the body and catches the rim nearby (glass.wgsl).
    if (u_glow > 0.001) {
        vec2 q = (p - u_glow_pos) / max(u_glow_radius, 1.0);
        mediump float w = u_glow * exp(-dot(q, q) * 1.6);
        c = mix(c, vec3(1.0), clamp(w * mix(0.42, 0.30, D) + w * profile * 0.6, 0.0, 1.0) * op);
    }

    mediump float fade = smoothstep(0.0, 0.25, op);
    mediump float a = cov * fade;
    o = (vec4(clamp(c, vec3(0.0), vec3(1.0)) * a, a) + under * (1.0 - a)) * mcov;
}
"#;

// Squircle stencil writer for masking tab labels to the lifted blob shape.
const MASK_FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform vec2 u_px;
uniform vec2 u_origin;
uniform vec2 u_rad;
uniform float u_pow;

float squircle_d(vec2 p, vec2 h, vec2 r_in, float n) {
    vec2 r = max(min(r_in, h), vec2(0.001));
    vec2 q = abs(p) - (h - r);
    if (q.x > 0.0 && q.y > 0.0) {
        vec2 u = q / r;
        float l = pow(pow(u.x, n) + pow(u.y, n), 1.0 / n);
        float k = pow(l, 1.0 - n);
        vec2 g = vec2(pow(u.x, n - 1.0), pow(u.y, n - 1.0)) * k / r;
        return (l - 1.0) / max(length(g), 1e-5);
    }
    vec2 e = q - r;
    return max(e.x, e.y);
}

void main() {
    vec2 p = gl_FragCoord.xy - u_origin;
    vec2 h = u_px * 0.5;
    if (squircle_d(p - h, h, u_rad, u_pow) > 0.0) discard;
    o = vec4(1.0);
}
"#;

// Downsample step of the backdrop blur chain (rust-glass `blur.wgsl`, tent filter). Reads level i-1, writes level i.
const BLUR_FRAG: &str = r#"
precision highp float;
out mediump vec4 o;
uniform sampler2D u_tex;
uniform vec2 u_dst;
uniform vec2 u_lo;
uniform vec2 u_hi;
void main() {
    vec2 uv = gl_FragCoord.xy / u_dst;
    vec2 px = 1.0 / vec2(textureSize(u_tex, 0));
    vec2 lo = u_lo + 0.5 * px;
    vec2 hi = max(u_hi - 0.5 * px, lo);
    mediump vec4 c = textureLod(u_tex, clamp(uv, lo, hi), 0.0) * 4.0;
    c += textureLod(u_tex, clamp(uv + px * vec2(-1.0, -1.0), lo, hi), 0.0);
    c += textureLod(u_tex, clamp(uv + px * vec2(1.0, -1.0), lo, hi), 0.0);
    c += textureLod(u_tex, clamp(uv + px * vec2(-1.0, 1.0), lo, hi), 0.0);
    c += textureLod(u_tex, clamp(uv + px * vec2(1.0, 1.0), lo, hi), 0.0);
    o = c / 8.0;
}
"#;

const UNIFORMS_FROST: [&str; 9] = ["u_px", "u_origin", "u_cpx", "u_tpx", "u_r", "u_a", "u_ppp", "u_tex", "u_pass"];
const UNIFORMS_GLASS: [&str; 35] = [
    "u_px", "u_origin", "u_pad", "u_cmin", "u_reg", "u_tpx", "u_a", "u_ppp", "u_kind", "u_light", "u_bend", "u_bright", "u_tex",
    "u_pow", "u_dark", "u_veil", "u_rad", "u_glow_pos", "u_glow", "u_glow_radius",
    "u_mask_center", "u_mask_half", "u_mask_rad", "u_mask_pow", "u_mask_feather",
    "u_tint", "u_tint_follow", "u_refract_mul", "u_shadow_mul", "u_pass", "u_thick",
    "u_look", "u_blur", "u_drop", "u_body",
];
const UNIFORMS_MASK: [&str; 4] = ["u_px", "u_origin", "u_rad", "u_pow"];

// Backdrop probe: measures mean luminance and contrast over an 8x8 grid in the element's rect (rust-glass `stats.wgsl`).
const STAT_FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform sampler2D u_tex;
uniform vec4 u_rect;
uniform float u_lod;
void main() {
    float sum = 0.0;
    float sum_sq = 0.0;
    for (int y = 0; y < 8; y++) {
        for (int x = 0; x < 8; x++) {
            vec2 t = (vec2(float(x), float(y)) + 0.5) / 8.0;
            vec2 uv = mix(u_rect.xy, u_rect.zw, t);
            vec3 c = textureLod(u_tex, uv, u_lod).rgb;
            float l = dot(c, vec3(0.299, 0.587, 0.114));
            sum += l;
            sum_sq += l * l;
        }
    }
    float mean = sum / 64.0;
    float var = max(sum_sq / 64.0 - mean * mean, 0.0);
    float dev = sqrt(var);
    o = vec4(clamp(mean, 0.0, 1.0), clamp(dev * 2.0, 0.0, 1.0), 1.0, 1.0);
}
"#;
const UNIFORMS_STAT: [&str; 3] = ["u_tex", "u_rect", "u_lod"];

/// `Theme::DEFAULT_GLASS_TINT` (rust-glass theme.rs). The lifted tab bar selection's veil is `glass_tint * 0.75`.
pub const DEFAULT_GLASS_TINT: f32 = 0.0;

/// `Corner::Capsule.resolve(size)` (rust-glass material.rs): corner radii and the exponent of the corner curve.
pub fn capsule(size: (f32, f32)) -> ((f32, f32), f32) {
    let (w, h) = size;
    let half = w.min(h) * 0.5;
    let r = (half * 1.16).min(w * 0.5);
    let r2 = (half * 1.16).min(h * 0.5);
    let k = ((w.max(h) / w.min(h).max(0.1)) - 1.0).clamp(0.0, 0.3) / 0.3;
    ((half + (r - half) * k, half + (r2 - half) * k), 2.0 + (2.18 - 2.0) * k)
}

/// `Corner::Stretched { base, power }.resolve(size)` (rust-glass material.rs).
pub fn stretched(base: (f32, f32), size: (f32, f32), power: f32) -> ((f32, f32), f32) {
    let (r, _) = capsule(base);
    ((r.0 * size.0 / base.0.max(0.1), r.1 * size.1 / base.1.max(0.1)), power)
}

/// `Corner::Radius(r).resolve(size)` (rust-glass material.rs): Apple continuous rounded corners.
pub fn rounded(size: (f32, f32), r: f32) -> ((f32, f32), f32) {
    let half = size.0.min(size.1) * 0.5;
    let want = r * 1.35;
    let k = ((half - r).max(0.0) / (want - r).max(0.01)).clamp(0.0, 1.0);
    let rad = (r.min(half) + (want - r.min(half)) * k).max(0.01);
    ((rad, rad), 2.0 + (2.83 - 2.0) * k)
}

/// One glass element: the fields of rust-glass's `GlassInst` that its shader reads.
#[derive(Clone, Copy)]
pub struct Spec {
    /// 0 = `REGULAR`, 1 = `BLOB`, 2 = `BLOB_LABELS`, 3 = `CLEAR`, 4 = `THICK`, 5 = `LENS`.
    pub kind: u8,
    /// How far `REGULAR` has turned into `THICK`, 0..1.
    pub thick: f32,
    /// Corner radii in points and the exponent of the corner curve. `(0, 0)` lets the shader resolve a capsule.
    pub corner: ((f32, f32), f32),
    /// How formed the element is, 0..1. Scales the optics and fades the element in.
    pub presence: f32,
    /// 0 uses the light range of the material, 1 the dark range (measured backdrop darkness).
    pub dark: f32,
    /// Extra rotation of the highlights, radians.
    pub bend: f32,
    /// Even brightening, press feedback.
    pub bright: f32,
    /// Light under the pointer, in points, and its strength 0..1.
    pub glow: Option<(egui::Pos2, f32)>,
    /// Optional feathered capsule mask `(rect, feather_pt)` (used by `BLOB_LABELS`).
    pub mask: Option<(Rect, f32)>,
    /// Optional colored glass tint and how closely it follows backdrop brightness (`0` = flat, `1` = follows luma).
    pub tint: Option<(egui::Color32, f32)>,
    /// Multiplier for inner and outer refraction amounts.
    pub refract_mul: f32,
    /// Multiplier for drop shadow opacity.
    pub shadow_mul: f32,
    /// Optional adaptive backdrop probe key.
    pub stat_key: Option<u64>,
    /// A circle fused to the right of the body: center, radius, pull, and the body's width, in points.
    pub drop: Option<(egui::Pos2, f32, f32, f32)>,
}

/// Converts an `egui::Id` to a `u64` key for [`Spec::stat_key`] and [`stat`].
pub fn id_key(id: egui::Id) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&id, &mut h);
    std::hash::Hasher::finish(&h)
}

impl Spec {
    pub fn regular(presence: f32) -> Self {
        Spec {
            kind: 0,
            thick: 0.,
            corner: ((0., 0.), 0.),
            presence,
            dark: 1.,
            bend: 0.,
            bright: 0.,
            glow: None,
            mask: None,
            tint: None,
            refract_mul: 1.,
            shadow_mul: 1.,
            stat_key: None,
            drop: None,
        }
    }
    pub fn blob(presence: f32) -> Self {
        Spec { kind: 1, ..Spec::regular(presence) }
    }
    pub fn blob_labels(presence: f32) -> Self {
        Spec { kind: 2, ..Spec::regular(presence) }
    }
    pub fn clear(presence: f32) -> Self {
        Spec { kind: 3, ..Spec::regular(presence) }
    }
    pub fn thick(presence: f32) -> Self {
        Spec { kind: 4, thick: 1., ..Spec::regular(presence) }
    }
    pub fn lens(presence: f32) -> Self {
        Spec { kind: 5, ..Spec::regular(presence) }
    }
    pub fn corner(mut self, c: ((f32, f32), f32)) -> Self {
        self.corner = c;
        self
    }
    pub fn dark(mut self, d: f32) -> Self {
        self.dark = d;
        self
    }
    pub fn bend(mut self, b: f32) -> Self {
        self.bend = b;
        self
    }
    pub fn bright(mut self, b: f32) -> Self {
        self.bright = b;
        self
    }
    pub fn glow(mut self, at: egui::Pos2, strength: f32) -> Self {
        self.glow = (strength > 0.001).then_some((at, strength.min(1.0)));
        self
    }
    pub fn mask(mut self, rect: Rect, feather: f32) -> Self {
        self.mask = (feather > 0.0 && rect.is_positive()).then_some((rect, feather));
        self
    }
    pub fn tint(mut self, color: egui::Color32, follow: f32) -> Self {
        self.tint = Some((color, follow));
        self
    }
    pub fn refract_mul(mut self, mul: f32) -> Self {
        self.refract_mul = mul;
        self
    }
    pub fn shadow_mul(mut self, mul: f32) -> Self {
        self.shadow_mul = mul;
        self
    }
    pub fn stat_key(mut self, key: u64) -> Self {
        self.stat_key = Some(key);
        self
    }
}

pub(crate) type Prog = (glow::Program, glow::VertexArray, Vec<Option<glow::UniformLocation>>);

/// Only ever touched inside paint callbacks, on the thread that owns the GL context.
struct Fence(glow::Fence);
unsafe impl Send for Fence {}

#[derive(Default)]
struct Gl {
    blur: Option<Prog>,
    fbo: Option<glow::Framebuffer>,
    prog: Option<Prog>,
    glass: Option<Prog>,
    mask: Option<Prog>,
    stat_prog: Option<Prog>,
    stat_fbo: Option<glow::Framebuffer>,
    stat_tex: Option<glow::Texture>,
    /// Surfaces probed in the current pass, in `stat_tex` order.
    stat_keys: Vec<u64>,
    stat_buf: Option<glow::Buffer>,
    /// Probe results on their way back from the GPU, picked up once the fence has passed so that no frame waits for them.
    stat_wait: Option<(Fence, Vec<u64>)>,
    /// Whether this pass takes probes, and when the last one that did was drawn.
    probing: bool,
    probed: Option<std::time::Instant>,
    /// Rects each layer of a pass will draw, noted while the UI is built, so a capture covers only those.
    want: Vec<(u64, u32, Rect)>,
    /// Captured pixel region of the current layer.
    region: [i32; 4],
    /// Double-buffered shared screen-sized backdrop textures (`frame & 1`).
    tex: [Option<(glow::Texture, [i32; 2])>; 2],
    pass: u64,
    last_epoch: u32,
    drawn: Vec<Rect>,
    /// Unblurred pixel region `[x0, y0, x1, y1]` waiting for `blur_chain` / `generate_mipmap`.
    blur_dirty: Option<[i32; 4]>,
    captures: u32,
    blur_passes: u32,
    failed: bool,
}

static LAST_STATS: std::sync::OnceLock<Mutex<std::collections::HashMap<u64, (f32, f32)>>> = std::sync::OnceLock::new();

fn last_stats() -> &'static Mutex<std::collections::HashMap<u64, (f32, f32)>> {
    LAST_STATS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

/// Returns the most recently measured `(mean_luminance, contrast_std_dev)` behind `key`, if available.
pub fn stat(key: u64) -> Option<(f32, f32)> {
    last_stats().lock().ok()?.get(&key).copied()
}

static LAST_CAPTURES: AtomicU32 = AtomicU32::new(0);
static LAST_BLUR_PASSES: AtomicU32 = AtomicU32::new(0);
/// Number of `copy_tex_sub_image_2d` captures executed in the last rendered pass.
pub fn last_captures() -> u32 {
    LAST_CAPTURES.load(Ordering::Relaxed)
}

/// Number of `blur_chain` downsample passes executed in the last rendered pass.
pub fn last_blur_passes() -> u32 {
    LAST_BLUR_PASSES.load(Ordering::Relaxed)
}

type Shared = Arc<Mutex<Gl>>;

/// 0 = unknown, 1 = no stencil buffer, 2 = stencil buffer available.
static STENCIL: AtomicU8 = AtomicU8::new(0);

/// Returns `true` once the GL context is confirmed to have a stencil buffer.
pub fn has_stencil() -> bool {
    STENCIL.load(Ordering::Relaxed) == 2
}

pub(crate) fn build(gl: &glow::Context, frag: &str, names: &[&str]) -> Result<Prog, String> {
    build_with(gl, VERT, frag, names)
}

pub(crate) fn build_with(gl: &glow::Context, vert: &str, frag: &str, names: &[&str]) -> Result<Prog, String> {
    let v = egui_glow::ShaderVersion::get(gl);
    if !v.is_new_shader_interface() {
        return Err("GLSL too old".into());
    }
    let head = format!("{}\n", v.version_declaration());
    unsafe {
        let compile = |kind, src: &str| -> Result<glow::Shader, String> {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, &format!("{head}{src}"));
            gl.compile_shader(s);
            if gl.get_shader_compile_status(s) {
                Ok(s)
            } else {
                Err(gl.get_shader_info_log(s))
            }
        };
        let (vs, fs) = (compile(glow::VERTEX_SHADER, vert)?, compile(glow::FRAGMENT_SHADER, frag)?);
        let prog = gl.create_program()?;
        gl.attach_shader(prog, vs);
        gl.attach_shader(prog, fs);
        gl.link_program(prog);
        let ok = gl.get_program_link_status(prog);
        gl.detach_shader(prog, vs);
        gl.detach_shader(prog, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !ok {
            return Err(gl.get_program_info_log(prog));
        }
        let locs = names.iter().map(|n| gl.get_uniform_location(prog, n)).collect();
        Ok((prog, gl.create_vertex_array()?, locs))
    }
}

/// Which pass the bars use: 0 not chosen yet, 1 glass, 2 frost. Chosen from `SERAFIN_GLASS` once, then toggled live.
static STYLE: AtomicU8 = AtomicU8::new(0);

pub fn liquid_on() -> bool {
    match STYLE.load(Ordering::Relaxed) {
        0 => {
            let v = !matches!(std::env::var("SERAFIN_GLASS").as_deref(), Ok("frost"));
            STYLE.store(if v { 1 } else { 2 }, Ordering::Relaxed);
            v
        }
        1 => true,
        _ => false,
    }
}

pub fn set_liquid(on: bool) {
    STYLE.store(if on { 1 } else { 2 }, Ordering::Relaxed);
}

pub fn toggle_liquid() -> bool {
    let on = !liquid_on();
    set_liquid(on);
    on
}

const MIPS: i32 = 5;
/// How often the brightness behind the glass is measured. Each probe interrupts the frame's render pass, which is costly on phones.
const PROBE_EVERY: std::time::Duration = std::time::Duration::from_millis(100);
/// How far past an element its glass reads the backdrop: the bend, the blur and the shadow's light.
const REACH: f32 = 40.;

impl Gl {
    /// Hands finished probes to `last_stats` and starts the readback of the ones drawn in the previous pass.
    unsafe fn collect_stats(&mut self, gl: &glow::Context) {
        if let Some((fence, keys)) = self.stat_wait.take() {
            if gl.get_sync_status(fence.0) != glow::SIGNALED {
                self.stat_wait = Some((fence, keys));
            } else {
                gl.delete_sync(fence.0);
                let mut buf = vec![0u8; keys.len() * 4];
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, self.stat_buf);
                let p = gl.map_buffer_range(glow::PIXEL_PACK_BUFFER, 0, buf.len() as i32, glow::MAP_READ_BIT);
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(p, buf.as_mut_ptr(), buf.len());
                    gl.unmap_buffer(glow::PIXEL_PACK_BUFFER);
                    if let Ok(mut map) = last_stats().lock() {
                        for (key, c) in keys.iter().zip(buf.chunks_exact(4)) {
                            map.insert(*key, (c[0] as f32 / 255.0, c[1] as f32 / 255.0 * 0.5));
                        }
                    }
                }
                gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            }
        }
        if self.stat_wait.is_some() || self.stat_keys.is_empty() {
            return;
        }
        let keys = std::mem::take(&mut self.stat_keys);
        let (Some(fbo), Some(tex)) = (self.stat_fbo, self.stat_tex) else { return };
        if self.stat_buf.is_none() {
            self.stat_buf = gl.create_buffer().ok();
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, self.stat_buf);
            gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, 64 * 4, glow::STREAM_READ);
        }
        let prev = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
        gl.bind_buffer(glow::PIXEL_PACK_BUFFER, self.stat_buf);
        gl.read_pixels(0, 0, keys.len() as i32, 1, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::BufferOffset(0));
        gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
        gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
        self.stat_wait = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok().map(|f| (Fence(f), keys));
    }
}

/// The pixel box `[x0, y0, x1, y1]` (y up) around `rects` with `pad` pixels to spare, on a 32 px grid so every blur level lines up.
fn capture_box(rects: impl Iterator<Item = Rect>, ppp: f32, pad: i32, (w, h): (i32, i32)) -> [i32; 4] {
    let r = rects.fold(Rect::NOTHING, |a, r| a.union(r));
    let px = |v: f32| (v * ppp).round() as i32;
    let x0 = ((px(r.min.x) - pad).max(0) & !31).min(w);
    let y0 = ((h - px(r.max.y) - pad).max(0) & !31).min(h);
    [x0, y0, ((px(r.max.x) + pad + 31) & !31).clamp(x0, w), ((h - px(r.min.y) + pad + 31) & !31).clamp(y0, h)]
}

/// Copies the box `[x0, y0, x1, y1]` of what is drawn so far into the bound backdrop texture `tex`.
#[cfg(not(target_os = "ios"))]
unsafe fn capture(_: &mut Gl, gl: &glow::Context, _: glow::Texture, [x0, y0, x1, y1]: [i32; 4]) {
    gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, x0, y0, x0, y0, x1 - x0, y1 - y0);
}

/// The same pixels by a blit: `glCopyTexSubImage2D` held the CPU for some 6 ms each time on an A13.
#[cfg(target_os = "ios")]
unsafe fn capture(st: &mut Gl, gl: &glow::Context, tex: glow::Texture, [x0, y0, x1, y1]: [i32; 4]) {
    if st.fbo.is_none() {
        st.fbo = gl.create_framebuffer().ok();
    }
    blit_screen(gl, st.fbo, tex, &[([x0, y0, x1 - x0, y1 - y0], [x0, y0])]);
}

/// Copies each box `[x, y, w, h]` of what is drawn so far to its place in `tex`, through `fbo`.
#[cfg(target_os = "ios")]
pub(crate) unsafe fn blit_screen(gl: &glow::Context, fbo: Option<glow::Framebuffer>, tex: glow::Texture, boxes: &[([i32; 4], [i32; 2])]) {
    let prev = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, fbo);
    gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
    // Unlike a texture copy, a blit is cut by the scissor.
    gl.disable(glow::SCISSOR_TEST);
    for &([x, y, w, h], [tx, ty]) in boxes {
        gl.blit_framebuffer(x, y, x + w, y + h, tx, ty, tx + w, ty + h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
    }
    gl.enable(glow::SCISSOR_TEST);
    gl.framebuffer_texture_2d(glow::DRAW_FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
    gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
}

/// Fills mip levels `1..=max_mip` of the bound backdrop texture within `rect` (`[x0, y0, x1, y1]`) using a scissored
/// tent-filter downsample chain, restoring framebuffer binding, scissor box, and texture levels.
unsafe fn blur_chain(
    st: &mut Gl,
    gl: &glow::Context,
    tex: glow::Texture,
    tw: i32,
    th: i32,
    rect: [i32; 4],
    full_screen: bool,
    max_mip: i32,
    prev_scissor: [i32; 4],
) {
    if st.blur.is_none() {
        match build(gl, BLUR_FRAG, &["u_tex", "u_dst", "u_lo", "u_hi"]) {
            Ok(p) => st.blur = Some(p),
            Err(e) => {
                eprintln!("glass blur shader: {e}");
                st.failed = true;
                return;
            }
        }
    }
    let Some((prog, vao, u)) = st.blur.clone() else { return };
    if st.fbo.is_none() {
        st.fbo = gl.create_framebuffer().ok();
    }
    let prev = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
    gl.disable(glow::BLEND);
    if full_screen {
        gl.disable(glow::SCISSOR_TEST);
    } else {
        gl.enable(glow::SCISSOR_TEST);
    }
    gl.use_program(Some(prog));
    gl.bind_vertex_array(Some(vao));
    gl.active_texture(glow::TEXTURE0);
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.uniform_1_i32(u[0].as_ref(), 0);
    gl.uniform_2_f32(u[2].as_ref(), rect[0] as f32 / tw as f32, rect[1] as f32 / th as f32);
    gl.uniform_2_f32(u[3].as_ref(), rect[2] as f32 / tw as f32, rect[3] as f32 / th as f32);
    gl.bind_framebuffer(glow::FRAMEBUFFER, st.fbo);
    for i in 1..=max_mip {
        let (w, h) = ((tw >> i).max(1), (th >> i).max(1));
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_BASE_LEVEL, i - 1);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, i - 1);
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), i);
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if full_screen {
            // Tell TBDR GPUs (Adreno/Mali) to skip loading old mip contents from RAM into tile memory.
            gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::COLOR_ATTACHMENT0]);
        }
        gl.viewport(0, 0, w, h);
        if !full_screen {
            let sx0 = (rect[0] >> i).clamp(0, w - 1);
            let sy0 = (rect[1] >> i).clamp(0, h - 1);
            let sx1 = ((rect[2] + (1 << i) - 1) >> i).clamp(sx0 + 1, w);
            let sy1 = ((rect[3] + (1 << i) - 1) >> i).clamp(sy0 + 1, h);
            gl.scissor(sx0, sy0, sx1 - sx0, sy1 - sy0);
        }
        gl.uniform_2_f32(u[1].as_ref(), w as f32, h as f32);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
    }
    gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
    gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_BASE_LEVEL, 0);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, MIPS);
    gl.scissor(prev_scissor[0], prev_scissor[1], prev_scissor[2], prev_scissor[3]);
    gl.enable(glow::SCISSOR_TEST);
}

fn get_prog(st: &mut Gl, gl: &glow::Context, glass: bool) -> Option<Prog> {
    let slot = if glass { &mut st.glass } else { &mut st.prog };
    if slot.is_none() {
        let (frag, names) = if glass { (GLASS_FRAG, &UNIFORMS_GLASS[..]) } else { (FRAG, &UNIFORMS_FROST[..]) };
        match build(gl, frag, names) {
            Ok(p) => *slot = Some(p),
            Err(e) => {
                eprintln!("glass shader: {e}");
                st.failed = true;
                return None;
            }
        }
    }
    slot.clone()
}

fn shared(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_insert_with::<Shared>(egui::Id::NULL.with("glass-gl"), Default::default).clone())
}

/// Advances the glass capture epoch for the current pass so the next glass element takes a fresh backdrop capture.
pub fn new_layer(ctx: &egui::Context) {
    let pass = ctx.cumulative_pass_nr();
    let key = egui::Id::NULL.with("glass_epoch");
    ctx.data_mut(|d| {
        let (p, mut e) = d.get_temp::<(u64, u32)>(key).unwrap_or((pass, 0));
        if p != pass {
            e = 0;
        }
        d.insert_temp(key, (pass, e + 1));
    });
}

fn current_epoch(ctx: &egui::Context) -> u32 {
    let pass = ctx.cumulative_pass_nr();
    let key = egui::Id::NULL.with("glass_epoch");
    ctx.data(|d| match d.get_temp::<(u64, u32)>(key) {
        Some((p, e)) if p == pass => e,
        _ => 0,
    })
}

/// Writes a squircle mask for `rect` into the stencil buffer and enables stencil testing for subsequent draws
/// (`inside == false` passes outside the squircle, `inside == true` passes inside).
pub fn mask_begin(painter: &egui::Painter, rect: Rect, corner: ((f32, f32), f32), inside: bool) {
    if !rect.is_positive() {
        return;
    }
    let sh = shared(painter.ctx());
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        if STENCIL.load(Ordering::Relaxed) != 2 {
            return;
        }
        let mut st = sh.lock().unwrap();
        if st.failed {
            return;
        }
        let gl = gp.gl();
        if st.mask.is_none() {
            match build(gl, MASK_FRAG, &UNIFORMS_MASK) {
                Ok(p) => st.mask = Some(p),
                Err(e) => {
                    eprintln!("glass mask shader: {e}");
                    return;
                }
            }
        }
        let Some((prog, vao, u)) = st.mask.clone() else { return };
        let ppp = info.pixels_per_point;
        let px = |v: f32| (v * ppp).round() as i32;
        let screen_h = info.screen_size_px[1] as i32;
        let (left, bottom) = (px(rect.min.x), screen_h - px(rect.max.y));
        let (w, h) = (px(rect.max.x) - left, px(rect.max.y) - px(rect.min.y));
        if w <= 0 || h <= 0 {
            return;
        }
        unsafe {
            gl.enable(glow::STENCIL_TEST);
            gl.disable(glow::SCISSOR_TEST);
            gl.stencil_mask(0xFF);
            gl.clear_stencil(0);
            gl.clear(glow::STENCIL_BUFFER_BIT);
            gl.color_mask(false, false, false, false);
            gl.stencil_func(glow::ALWAYS, 1, 0xFF);
            gl.stencil_op(glow::KEEP, glow::KEEP, glow::REPLACE);
            gl.viewport(left, bottom, w, h);
            gl.use_program(Some(prog));
            gl.bind_vertex_array(Some(vao));
            gl.uniform_2_f32(u[0].as_ref(), w as f32, h as f32);
            gl.uniform_2_f32(u[1].as_ref(), left as f32, bottom as f32);
            gl.uniform_2_f32(u[2].as_ref(), corner.0 .0 * ppp, corner.0 .1 * ppp);
            gl.uniform_1_f32(u[3].as_ref(), corner.1);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            gl.color_mask(true, true, true, true);
            gl.stencil_mask(0x00);
            gl.stencil_func(if inside { glow::EQUAL } else { glow::NOTEQUAL }, 1, 0xFF);
            gl.stencil_op(glow::KEEP, glow::KEEP, glow::KEEP);
            gl.enable(glow::SCISSOR_TEST);
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}

/// Re-enables stencil testing against the mask written by [`mask_begin`].
pub fn mask_resume(painter: &egui::Painter, rect: Rect, inside: bool) {
    let cb = egui_glow::CallbackFn::new(move |_info, gp| {
        if STENCIL.load(Ordering::Relaxed) != 2 {
            return;
        }
        let gl = gp.gl();
        unsafe {
            gl.enable(glow::STENCIL_TEST);
            gl.stencil_mask(0x00);
            gl.stencil_func(if inside { glow::EQUAL } else { glow::NOTEQUAL }, 1, 0xFF);
            gl.stencil_op(glow::KEEP, glow::KEEP, glow::KEEP);
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}

/// Disables stencil testing (leaving the stencil buffer intact for [`mask_resume`]).
pub fn mask_end(painter: &egui::Painter, rect: Rect) {
    let cb = egui_glow::CallbackFn::new(move |_info, gp| {
        if STENCIL.load(Ordering::Relaxed) != 2 {
            return;
        }
        let gl = gp.gl();
        unsafe {
            gl.disable(glow::STENCIL_TEST);
            gl.stencil_mask(0xFF);
        }
    });
    painter.add(egui::PaintCallback { rect, callback: Arc::new(cb) });
}

fn emit(painter: &egui::Painter, rect: Rect, radius: f32, opacity: f32, spec: Option<Spec>) {
    if !rect.is_positive() || opacity <= 0.01 {
        return;
    }
    let ctx = painter.ctx();
    let (pass, frame) = (ctx.cumulative_pass_nr(), ctx.cumulative_frame_nr());
    let epoch = current_epoch(ctx);
    let sh = shared(ctx);
    let slot = (frame & 1) as usize;
    {
        let mut st = sh.lock().unwrap();
        // Kept for this pass and the one before it, which may not have been painted yet.
        st.want.retain(|w| w.0 + 1 >= pass);
        st.want.push((pass, epoch, rect));
    }
    // Glass draws its own shadow, so the quad expands past the element (tightened where shadow alpha < 0.015).
    let grow = match spec {
        Some(s) if s.thick > 0. => 58.,
        Some(s) if s.kind == 0 || s.kind == 3 => 30.,
        Some(s) if s.kind == 1 => 22.,
        Some(s) if s.kind == 5 => 19.,
        _ => 0.,
    };
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let mut st = sh.lock().unwrap();
        if st.failed {
            return;
        }
        let gl = gp.gl();
        if STENCIL.load(Ordering::Relaxed) == 0 {
            let bits = unsafe { gl.get_parameter_i32(glow::STENCIL_BITS) };
            STENCIL.store(if bits > 0 { 2 } else { 1 }, Ordering::Relaxed);
        }
        if st.pass != pass {
            unsafe { st.collect_stats(gl) };
            st.pass = pass;
            st.probing = st.stat_wait.is_none() && st.probed.is_none_or(|t| t.elapsed() >= PROBE_EVERY);
            if st.probing {
                st.probed = Some(std::time::Instant::now());
            }
            st.last_epoch = epoch;
            st.drawn.clear();
            st.blur_dirty = None;
            st.captures = 0;
            st.blur_passes = 0;
            LAST_CAPTURES.store(0, Ordering::Relaxed);
            LAST_BLUR_PASSES.store(0, Ordering::Relaxed);
        } else if st.last_epoch != epoch {
            st.last_epoch = epoch;
            st.drawn.clear();
            st.blur_dirty = None;
        }
        let glass = spec.is_some();
        let Some((prog, vao, u)) = get_prog(&mut st, gl, glass) else { return };
        let ppp = info.pixels_per_point;
        let px = |v: f32| (v * ppp).round() as i32;
        let (a, screen_w, screen_h) = (info.viewport, info.screen_size_px[0] as i32, info.screen_size_px[1] as i32);
        if !a.intersects(info.clip_rect) || screen_w <= 0 || screen_h <= 0 {
            return;
        }
        let (left, bottom) = (px(a.min.x), screen_h - px(a.max.y));
        let (w, h) = (px(a.max.x) - left, px(a.max.y) - px(a.min.y));
        if w <= 0 || h <= 0 {
            return;
        }
        // Full-screen shared backdrop capture `[0..cw, 0..ch]` in texture allocated as multiples of 64px `[tw, th]`.
        let (cw, ch) = (screen_w, screen_h);
        let cmin = (-left as f32, -bottom as f32);
        let copy = if glass { rect.expand(2.0) } else { rect };
        unsafe {
            let fits = st.tex[slot].is_some_and(|(_, [tw, th])| tw >= cw && th >= ch);
            if !fits {
                if let Some((t, _)) = st.tex[slot].take() {
                    gl.delete_texture(t);
                }
                let (aw, ah) = ((cw + 63) & !63, (ch + 63) & !63);
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, aw, ah, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR_MIPMAP_LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE), (glow::TEXTURE_BASE_LEVEL, 0), (glow::TEXTURE_MAX_LEVEL, MIPS as u32)] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
                for i in 1..=MIPS {
                    gl.tex_image_2d(glow::TEXTURE_2D, i, glow::RGBA8 as i32, (aw >> i).max(1), (ah >> i).max(1), 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                }
                st.tex[slot] = Some((t, [aw, ah]));
                st.drawn.clear();
                st.blur_dirty = None;
            }
            let (tex, [tw, th]) = st.tex[slot].unwrap();
            let first = st.drawn.is_empty();
            let overlap = !first && st.drawn.iter().any(|r| r.intersects(copy));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            if first {
                let pad = if glass { (REACH * ppp) as i32 } else { 32 };
                let want = st.want.iter().filter(|w| w.0 == pass && w.1 == epoch).map(|w| w.2);
                st.region = capture_box(want, ppp, pad, (cw, ch));
                let [x0, y0, x1, y1] = st.region;
                if x1 <= x0 || y1 <= y0 {
                    return;
                }
                capture(&mut st, gl, tex, [x0, y0, x1, y1]);
                st.captures += 1;
                LAST_CAPTURES.store(st.captures, Ordering::Relaxed);
                st.blur_dirty = Some(st.region);
            } else if overlap {
                // Only re-copy and re-blur this element's padded read region (32px pad aligned outward to 32px).
                let [x0, y0, x1, y1] = capture_box(std::iter::once(copy), ppp, 32, (cw, ch));
                if x1 > x0 && y1 > y0 {
                    capture(&mut st, gl, tex, [x0, y0, x1, y1]);
                    st.captures += 1;
                    LAST_CAPTURES.store(st.captures, Ordering::Relaxed);
                    st.blur_dirty = Some(match st.blur_dirty {
                        Some([dx0, dy0, dx1, dy1]) => [dx0.min(x0), dy0.min(y0), dx1.max(x1), dy1.max(y1)],
                        None => [x0, y0, x1, y1],
                    });
                    let sub_pt = Rect::from_min_max(
                        egui::pos2(x0 as f32 / ppp, (screen_h - y1) as f32 / ppp),
                        egui::pos2(x1 as f32 / ppp, (screen_h - y0) as f32 / ppp),
                    );
                    st.drawn.retain(|r| !sub_pt.contains_rect(*r));
                }
            }
            st.drawn.push(rect);
            let region = st.region;
            let stat_key = spec.and_then(|s| s.stat_key).filter(|_| st.probing);
            let a = crate::finish::alpha();
            // Window opacity reads the blurred alpha, so it needs the chain even where the colour does not.
            let need_blur = spec.is_none_or(|s| s.kind != 2) || stat_key.is_some() || a < 1.;
            if need_blur {
                if let Some(dirty) = st.blur_dirty.take() {
                    if glass {
                        let clip = info.clip_rect;
                        let cx0 = px(clip.min.x).clamp(0, screen_w);
                        let cy0 = (screen_h - px(clip.max.y)).clamp(0, screen_h);
                        let cx1 = px(clip.max.x).clamp(cx0, screen_w);
                        let cy1 = (screen_h - px(clip.min.y)).clamp(cy0, screen_h);
                        let full_screen = dirty == [0, 0, cw, ch];
                        let mut max_mip = if dirty == region {
                            MIPS
                        } else {
                            let half_px = rect.width().min(rect.height()) * 0.5 * ppp;
                            let max_r = (half_px * 1.6).max(14.0 * ppp);
                            ((1.0 + max_r * 0.75).log2().ceil() as i32).clamp(1, MIPS)
                        };
                        if stat_key.is_some() {
                            let el_w = (px(rect.max.x) - px(rect.min.x)).max(1) as f32;
                            let el_h = (px(rect.max.y) - px(rect.min.y)).max(1) as f32;
                            let stat_mip = (el_w.max(el_h) / 8.0).log2().clamp(0.0, MIPS as f32).ceil() as i32;
                            max_mip = max_mip.max(stat_mip).clamp(1, MIPS);
                        }
                        blur_chain(&mut st, gl, tex, tw, th, dirty, full_screen, max_mip, [cx0, cy0, cx1 - cx0, cy1 - cy0]);
                        st.blur_passes += max_mip as u32;
                        LAST_BLUR_PASSES.store(st.blur_passes, Ordering::Relaxed);
                    } else {
                        gl.generate_mipmap(glow::TEXTURE_2D);
                    }
                }
            }
            if let Some(key) = stat_key {
                if st.stat_keys.len() < 64 && !st.stat_keys.contains(&key) {
                    if st.stat_prog.is_none() {
                        match build(gl, STAT_FRAG, &UNIFORMS_STAT) {
                            Ok(p) => st.stat_prog = Some(p),
                            Err(e) => eprintln!("glass stat shader: {e}"),
                        }
                    }
                    if st.stat_fbo.is_none() {
                        st.stat_fbo = gl.create_framebuffer().ok();
                    }
                    if st.stat_tex.is_none() {
                        if let Ok(t) = gl.create_texture() {
                            gl.bind_texture(glow::TEXTURE_2D, Some(t));
                            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 64, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                            for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::NEAREST), (glow::TEXTURE_MAG_FILTER, glow::NEAREST), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE), (glow::TEXTURE_BASE_LEVEL, 0), (glow::TEXTURE_MAX_LEVEL, 0)] {
                                gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                            }
                            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                            st.stat_tex = Some(t);
                        }
                    }
                    if let (Some((sprog, svao, su)), Some(sfbo), Some(stex)) = (st.stat_prog.clone(), st.stat_fbo, st.stat_tex) {
                        let prev_fbo = std::num::NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer);
                        let prev_scissor_on = gl.is_enabled(glow::SCISSOR_TEST);
                        let mut prev_scissor_box = [0i32; 4];
                        gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut prev_scissor_box);
                        let prev_blend = gl.is_enabled(glow::BLEND);
                        let mut prev_viewport = [0i32; 4];
                        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_viewport);

                        gl.disable(glow::BLEND);
                        gl.disable(glow::SCISSOR_TEST);
                        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(sfbo));
                        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(stex), 0);
                        let idx = st.stat_keys.len() as i32;
                        gl.viewport(idx, 0, 1, 1);
                        gl.use_program(Some(sprog));
                        gl.bind_vertex_array(Some(svao));
                        gl.active_texture(glow::TEXTURE0);
                        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                        gl.uniform_1_i32(su[0].as_ref(), 0);

                        let el_l = px(rect.min.x) as f32;
                        let el_b = (screen_h - px(rect.max.y)) as f32;
                        let el_w = (px(rect.max.x) - px(rect.min.x)).max(1) as f32;
                        let el_h = (px(rect.max.y) - px(rect.min.y)).max(1) as f32;
                        let x0 = el_l.clamp(0.5, (cw as f32 - 0.5).max(0.5)) / tw as f32;
                        let y0 = el_b.clamp(0.5, (ch as f32 - 0.5).max(0.5)) / th as f32;
                        let x1 = (el_l + el_w).clamp(0.5, (cw as f32 - 0.5).max(0.5)) / tw as f32;
                        let y1 = (el_b + el_h).clamp(0.5, (ch as f32 - 0.5).max(0.5)) / th as f32;
                        let lod = (el_w.max(el_h) / 8.0).log2().clamp(0.0, MIPS as f32);
                        gl.uniform_4_f32(su[1].as_ref(), x0, y0, x1, y1);
                        gl.uniform_1_f32(su[2].as_ref(), lod);
                        gl.draw_arrays(glow::TRIANGLES, 0, 3);
                        gl.bind_vertex_array(None);

                        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, None, 0);
                        gl.bind_framebuffer(glow::FRAMEBUFFER, prev_fbo);
                        gl.viewport(prev_viewport[0], prev_viewport[1], prev_viewport[2], prev_viewport[3]);
                        gl.scissor(prev_scissor_box[0], prev_scissor_box[1], prev_scissor_box[2], prev_scissor_box[3]);
                        if prev_scissor_on {
                            gl.enable(glow::SCISSOR_TEST);
                        } else {
                            gl.disable(glow::SCISSOR_TEST);
                        }
                        if prev_blend {
                            gl.enable(glow::BLEND);
                        } else {
                            gl.disable(glow::BLEND);
                        }
                        st.stat_keys.push(key);
                    }
                }
            }
            gl.viewport(left, bottom, w, h);
            gl.use_program(Some(prog));
            gl.bind_vertex_array(Some(vao));
            gl.enable(glow::BLEND);
            gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            if glass {
                let s = spec.unwrap();
                let (el_l, el_b) = (px(rect.min.x), screen_h - px(rect.max.y));
                let (el_w, el_h) = (px(rect.max.x) - px(rect.min.x), px(rect.max.y) - px(rect.min.y));
                // The press light stays inside the element and fades where it was let go (paint.rs glass()).
                let glow_r = (rect.width().max(rect.height()) * 0.5).clamp(22.0, 70.0);
                let (gp_pos, gp_s) = match s.glow {
                    Some((at, strength)) => (((at.x - rect.min.x) * ppp, (rect.max.y - at.y) * ppp), strength),
                    None => ((0., 0.), 0.),
                };
                gl.uniform_2_f32(u[0].as_ref(), el_w as f32, el_h as f32);
                gl.uniform_2_f32(u[1].as_ref(), left as f32, bottom as f32);
                gl.uniform_2_f32(u[2].as_ref(), (el_l - left) as f32, (el_b - bottom) as f32);
                gl.uniform_2_f32(u[3].as_ref(), cmin.0, cmin.1);
                gl.uniform_4_f32(u[4].as_ref(), region[0] as f32, region[1] as f32, region[2] as f32, region[3] as f32);
                gl.uniform_2_f32(u[5].as_ref(), tw as f32, th as f32);
                gl.uniform_1_f32(u[6].as_ref(), s.presence);
                gl.uniform_1_f32(u[7].as_ref(), ppp);
                gl.uniform_1_f32(u[8].as_ref(), s.kind as f32);
                gl.uniform_1_f32(u[30].as_ref(), s.thick);
                gl.uniform_2_f32(u[9].as_ref(), 0.0, 1.0);
                // Negated for Y-up OpenGL so highlight tilt matches Y-down WGSL.
                gl.uniform_1_f32(u[10].as_ref(), -s.bend);
                gl.uniform_1_f32(u[11].as_ref(), s.bright);
                gl.uniform_1_i32(u[12].as_ref(), 0);
                gl.uniform_1_f32(u[13].as_ref(), s.corner.1);
                gl.uniform_1_f32(u[14].as_ref(), s.dark);
                gl.uniform_1_f32(u[15].as_ref(), DEFAULT_GLASS_TINT * 0.75);
                gl.uniform_2_f32(u[16].as_ref(), s.corner.0 .0 * ppp, s.corner.0 .1 * ppp);
                // `gp_pos` is already in physical pixels, relative to the element's bottom left.
                gl.uniform_2_f32(u[17].as_ref(), gp_pos.0, gp_pos.1);
                gl.uniform_1_f32(u[18].as_ref(), gp_s);
                gl.uniform_1_f32(u[19].as_ref(), glow_r * ppp);
                if let Some((mr, feather)) = s.mask {
                    let (mc, mpow) = capsule((mr.width(), mr.height()));
                    let mcx = (mr.center().x - rect.min.x) * ppp;
                    let mcy = (rect.max.y - mr.center().y) * ppp;
                    gl.uniform_2_f32(u[20].as_ref(), mcx, mcy);
                    gl.uniform_2_f32(u[21].as_ref(), mr.width() * 0.5 * ppp, mr.height() * 0.5 * ppp);
                    gl.uniform_2_f32(u[22].as_ref(), mc.0 * ppp, mc.1 * ppp);
                    gl.uniform_1_f32(u[23].as_ref(), mpow);
                    gl.uniform_1_f32(u[24].as_ref(), feather * ppp);
                } else {
                    gl.uniform_1_f32(u[24].as_ref(), 0.0);
                }
                let (tint_rgba, tint_follow) = match s.tint {
                    Some((c, follow)) => {
                        let [r, g, b, a] = c.to_srgba_unmultiplied();
                        ([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0], follow)
                    }
                    None => ([0.0, 0.0, 0.0, 0.0], 0.0),
                };
                gl.uniform_4_f32(u[25].as_ref(), tint_rgba[0], tint_rgba[1], tint_rgba[2], tint_rgba[3]);
                gl.uniform_1_f32(u[26].as_ref(), tint_follow);
                let [frost, clear, solid, contrast, blur, bend] = *LOOK.lock().unwrap();
                gl.uniform_4_f32(u[31].as_ref(), frost, clear, solid, contrast);
                gl.uniform_1_f32(u[32].as_ref(), blur);
                let (at, r, fuse, body) = s.drop.map_or((egui::Pos2::ZERO, 0., 0., 0.), |d| (d.0, d.1, d.2, d.3));
                gl.uniform_4_f32(u[33].as_ref(), (at.x - rect.min.x) * ppp, (rect.max.y - at.y) * ppp, r * ppp, fuse * ppp);
                gl.uniform_1_f32(u[34].as_ref(), body * ppp);
                gl.uniform_1_f32(u[27].as_ref(), s.refract_mul * bend);
                gl.uniform_1_f32(u[28].as_ref(), s.shadow_mul);
            } else {
                gl.uniform_2_f32(u[0].as_ref(), w as f32, h as f32);
                gl.uniform_2_f32(u[1].as_ref(), left as f32, bottom as f32);
                gl.uniform_2_f32(u[2].as_ref(), cw as f32, ch as f32);
                gl.uniform_2_f32(u[3].as_ref(), tw as f32, th as f32);
                gl.uniform_1_f32(u[4].as_ref(), radius * ppp);
                gl.uniform_1_f32(u[5].as_ref(), opacity);
                gl.uniform_1_f32(u[6].as_ref(), ppp);
                gl.uniform_1_i32(u[7].as_ref(), 0);
            }
            let pass_loc = u[if glass { 29 } else { 8 }].as_ref();
            gl.uniform_1_f32(pass_loc, 0.);
            if a < 1. {
                // Colour, then alpha in two draws: keep `1 - coverage` of it and add coverage times the alpha behind.
                gl.color_mask(true, true, true, false);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.color_mask(false, false, false, true);
                // Popups (thick) take the window's opacity as it is, also over the solid player.
                gl.blend_color(0., 0., 0., a);
                let thick = spec.is_some_and(|s| s.kind == 4);
                let add = if thick { (1., glow::CONSTANT_ALPHA, glow::ONE) } else { (2., glow::ONE, glow::ONE) };
                for (k, src, dst) in [(1., glow::ZERO, glow::ONE_MINUS_SRC_ALPHA), add] {
                    gl.uniform_1_f32(pass_loc, k);
                    gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, src, dst);
                    gl.draw_arrays(glow::TRIANGLES, 0, 3);
                }
                gl.color_mask(true, true, true, true);
                gl.blend_func_separate(glow::ONE, glow::ONE_MINUS_SRC_ALPHA, glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            } else {
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
            gl.bind_vertex_array(None);
        }
    });
    painter.add(egui::PaintCallback { rect: rect.expand(grow), callback: Arc::new(cb) });
}

/// Draws one glass element: rust-glass `Painter::glass` when liquid glass is on, else a solid filled shape with `tint`
/// and `edge` (no blur).
static LOOK: std::sync::Mutex<[f32; 6]> = std::sync::Mutex::new([0., 0., 0., 0., 1., 1.]);

/// How the surfaces look: `tint` 0 (clear) to 1 (tinted) with 0.5 as designed, `blur` and `bend` as multipliers, and the
/// system's reduce transparency and increase contrast.
pub fn set_look(tint: f32, blur: f32, bend: f32, solid: bool, contrast: bool) {
    let t = tint.clamp(0., 1.) * 2. - 1.;
    *LOOK.lock().unwrap() = [t.max(0.), (-t).max(0.), solid as u8 as f32, contrast as u8 as f32, blur, bend];
}

pub fn glass(painter: &egui::Painter, rect: Rect, radius: f32, tint: egui::Color32, edge: egui::Color32, spec: Spec) {
    if liquid_on() {
        emit(painter, rect, radius, spec.presence, Some(spec));
    } else {
        let rd = crate::gfx::rad(radius);
        painter.rect_filled(rect, rd, tint.gamma_multiply(spec.presence));
        painter.rect_stroke(rect, rd, egui::Stroke::new(1., edge.gamma_multiply(spec.presence)), egui::StrokeKind::Inside);
    }
}