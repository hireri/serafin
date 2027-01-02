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
// constants are precomputed per element on CPU and passed via `u_m0..u_m5`.
const GLASS_FRAG: &str = r#"
precision highp float;
out vec4 o;
uniform vec2 u_px;
uniform vec2 u_origin;
uniform vec2 u_pad;
uniform vec2 u_cmin;
uniform vec4 u_reg_uv;
uniform vec2 u_tpx;
uniform vec2 u_inv_tpx;
uniform float u_a;
uniform float u_ppp;
uniform vec2 u_light;
uniform float u_bright;
uniform sampler2D u_tex;
uniform float u_pow;
uniform float u_dark;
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
// A circle fused to the body (center, radius, how hard the two pull), and the body's width; no radius, no circle.
uniform vec4 u_drop;
uniform float u_body;
uniform float u_pass;
// Precomputed material parameters:
// u_m0: (g_inner_amount, g_inner_height, g_outer_amount, g_outer_height)
// u_m1: (g_pinch, g_pinch_width, g_sideways, corner_disp)
// u_m2: (dispersion, blur0, face_lo, face_hi)
// u_m3: (saturation, rim, rim_width, dark_edge)
// u_m4: (light_spill, inner_glow, inner_shadow, rim_base)
// u_m5: (shadow_a, shadow_radius, shadow_y, shadow_tint)
uniform vec4 u_m0;
uniform vec4 u_m1;
uniform vec4 u_m2;
uniform vec4 u_m3;
uniform vec4 u_m4;
uniform vec4 u_m5;

mediump float luma(mediump vec3 c) { return dot(c, vec3(0.299, 0.587, 0.114)); }
mediump vec3 vibrance(mediump vec3 c, mediump float s) { return max(mix(vec3(luma(c)), c, s), vec3(0.0)); }

// Signed distance and outward normal of a squircle (common.wgsl `sd_squircle`).
vec3 squircle(vec2 p, vec2 h, vec2 r_in, float n) {
    vec2 r = max(min(r_in, h), vec2(0.001));
    vec2 s = step(vec2(0.0), p) * 2.0 - 1.0;
    vec2 q = abs(p) - (h - r);
    if (q.x > 0.0 && q.y > 0.0) {
        vec2 u = q / r;
        if (abs(n - 2.0) < 1e-4) {
            float l = length(u);
            vec2 g = u / (max(l, 1e-5) * r);
            float glen = max(length(g), 1e-5);
            return vec3((l - 1.0) / glen, s * g / glen);
        }
        vec2 up = pow(u, vec2(n - 1.0));
        float sn = dot(up, u);
        float l = pow(sn, 1.0 / n);
        vec2 g = up * (l / max(sn, 1e-10)) / r;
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

// Displacement along the outward normal at `depth` pixels below the outline.
float lens(float depth, float side, float w) {
    float wide = clamp(1.0 + 1.5 * w, 0.4, 3.0);
    float d = u_m0.z * bevel(depth / max(u_m0.w, 0.5))
        - u_m0.x * mix(1.0, side, u_m1.z) * bevel(depth / max(u_m0.y * wide, 0.5));
    if (u_m1.x > 0.0) {
        float h = sin(3.14159265 * clamp(depth / max(u_m1.y, 1.0), 0.0, 1.0));
        d += u_m1.x * (1.0 + 0.3 * w) * mix(1.0, 1.0 - side, u_m1.z) * h * h;
    }
    return d;
}

vec2 bg_uv(vec2 lp) {
    lp += u_pad;
    vec2 half_px = 0.5 * u_inv_tpx;
    return clamp((lp - u_cmin) * u_inv_tpx, u_reg_uv.xy + half_px, u_reg_uv.zw - half_px);
}

vec3 bicubic(vec2 uv, float lod) {
    float scale = exp2(-lod);
    vec2 dim = u_tpx * scale;
    vec2 inv_dim = u_inv_tpx * exp2(lod);
    vec2 uv_lo = u_reg_uv.xy + 0.5 * inv_dim;
    vec2 uv_hi = max(u_reg_uv.zw - 0.5 * inv_dim, uv_lo);
    vec2 x = uv * dim - 0.5;
    vec2 f = fract(x);
    vec2 i = floor(x);
    vec2 w0 = (1.0 - f) * (1.0 - f) * (1.0 - f) / 6.0;
    vec2 w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    vec2 w3 = f * f * f / 6.0;
    vec2 w2 = 1.0 - w0 - w1 - w3;
    vec2 g0 = w0 + w1;
    vec2 g1 = w2 + w3;
    vec2 h0 = clamp((i - 0.5 + w1 / g0) * inv_dim, uv_lo, uv_hi);
    vec2 h1 = clamp((i + 1.5 + w3 / g1) * inv_dim, uv_lo, uv_hi);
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
    vec2 radius = u_rad;
    float power = u_pow;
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
    float op = presence;
    float D = u_dark;

    float g_inner_height = u_m0.y;
    float g_pinch_width = u_m1.y;
    float corner_disp = u_m1.w;
    float dispersion = u_m2.x;
    float blur0 = u_m2.y;
    float face_lo = u_m2.z;
    float face_hi = u_m2.w;
    float saturation = u_m3.x;
    float rim = u_m3.y;
    float rim_width = u_m3.z;
    float dark_edge = u_m3.w;
    float light_spill = u_m4.x;
    float inner_glow = u_m4.y;
    float inner_shadow = u_m4.z;
    float rim_base = u_m4.w;
    float shadow_a = u_m5.x;
    float shadow_radius = u_m5.y;
    float shadow_y = u_m5.z;
    float shadow_tint = u_m5.w;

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
    float facing = dot(n, u_light);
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
const UNIFORMS_GLASS: [&str; 34] = [
    "u_px", "u_origin", "u_pad", "u_cmin", "u_reg_uv", "u_tpx", "u_inv_tpx", "u_a", "u_ppp", "u_light", "u_bright", "u_tex",
    "u_pow", "u_dark", "u_rad", "u_glow_pos", "u_glow", "u_glow_radius",
    "u_mask_center", "u_mask_half", "u_mask_rad", "u_mask_pow", "u_mask_feather",
    "u_tint", "u_tint_follow", "u_drop", "u_body", "u_pass",
    "u_m0", "u_m1", "u_m2", "u_m3", "u_m4", "u_m5",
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

// Compute-shader backdrop probe for Android with GLES 3.1+: writes packed RGBA8 directly into an SSBO to avoid `glReadPixels`.
#[cfg(not(target_os = "ios"))]
const STAT_COMP: &str = r#"
precision highp float;
layout(local_size_x = 1, local_size_y = 1, local_size_z = 1) in;
layout(std430, binding = 0) writeonly buffer StatOut { uint out_rgba[]; };
uniform sampler2D u_tex;
uniform vec4 u_rect;
uniform float u_lod;
uniform uint u_idx;
void main() {
    float sum = 0.0;
    float sum2 = 0.0;
    for (int iy = 0; iy < 8; iy++) {
        float ty = (float(iy) + 0.5) / 8.0;
        float v = mix(u_rect.y, u_rect.w, ty);
        for (int ix = 0; ix < 8; ix++) {
            float tx = (float(ix) + 0.5) / 8.0;
            float u = mix(u_rect.x, u_rect.z, tx);
            vec3 c = textureLod(u_tex, vec2(u, v), u_lod).rgb;
            float l = dot(c, vec3(0.299, 0.587, 0.114));
            sum += l;
            sum2 += l * l;
        }
    }
    float mean = sum / 64.0;
    float dev = sqrt(max(sum2 / 64.0 - mean * mean, 0.0));
    out_rgba[u_idx] = packUnorm4x8(vec4(mean, min(dev * 2.0, 1.0), 0.0, 1.0));
}
"#;
#[cfg(not(target_os = "ios"))]
const UNIFORMS_STAT_COMP: [&str; 4] = ["u_tex", "u_rect", "u_lod", "u_idx"];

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

struct Want {
    pass: u64,
    epoch: u32,
    rect: Rect,
    stat_key: Option<u64>,
    layer: egui::LayerId,
    idx: usize,
}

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
    #[cfg(not(target_os = "ios"))]
    stat_comp: Option<Result<(glow::Program, [Option<glow::UniformLocation>; 4]), ()>>,
    #[cfg(not(target_os = "ios"))]
    stat_ssbo: [Option<glow::Buffer>; 2],
    #[cfg(not(target_os = "ios"))]
    stat_ssbo_slot: usize,
    #[cfg(not(target_os = "ios"))]
    stat_comp_fence: Option<Fence>,
    /// Surfaces probed in the current pass, in `stat_tex` / SSBO order.
    stat_keys: Vec<u64>,
    stat_buf: Option<glow::Buffer>,
    /// Fence covering the batched `STAT_FRAG` draws for the current pass so `collect_stats` never stalls.
    stat_draw_fence: Option<Fence>,
    /// Probe results on their way back from the GPU, picked up once the fence has passed so that no frame waits for them.
    stat_wait: Option<(Fence, Vec<u64>)>,
    /// Whether this pass takes probes, and when the last one that did was drawn.
    probing: bool,
    probed: Option<std::time::Instant>,
    /// Rects each layer of a pass will draw, noted while the UI is built, so a capture covers only those.
    want: Vec<Want>,
    build_pass: u64,
    build_epoch: u32,
    build_layer: Option<egui::LayerId>,
    build_first_idx: usize,
    build_glass_idxs: Vec<usize>,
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

#[cfg(target_os = "ios")]
unsafe fn current_fbo(_gl: &glow::Context) -> Option<glow::Framebuffer> {
    crate::ios::current_fbo()
}

#[cfg(not(target_os = "ios"))]
unsafe fn current_fbo(gl: &glow::Context) -> Option<glow::Framebuffer> {
    std::num::NonZeroU32::new(gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32).map(glow::NativeFramebuffer)
}

#[cfg(not(target_os = "ios"))]
unsafe fn build_stat_comp(gl: &glow::Context) -> Result<(glow::Program, [Option<glow::UniformLocation>; 4]), String> {
    // For the phones' tiled GPUs. On a desktop GPU the probes' frames took twice as long this way as with `STAT_FRAG`.
    let ver = gl.version();
    if !cfg!(target_os = "android") || !ver.is_embedded || (ver.major, ver.minor) < (3, 1) {
        return Err("not used here".into());
    }
    let head = "#version 310 es\n";
    let cs = gl.create_shader(glow::COMPUTE_SHADER)?;
    gl.shader_source(cs, &format!("{head}{STAT_COMP}"));
    gl.compile_shader(cs);
    if !gl.get_shader_compile_status(cs) {
        let log = gl.get_shader_info_log(cs);
        gl.delete_shader(cs);
        return Err(log);
    }
    let prog = match gl.create_program() {
        Ok(p) => p,
        Err(e) => {
            gl.delete_shader(cs);
            return Err(e);
        }
    };
    gl.attach_shader(prog, cs);
    gl.link_program(prog);
    let linked = gl.get_program_link_status(prog);
    gl.detach_shader(prog, cs);
    gl.delete_shader(cs);
    if !linked {
        let log = gl.get_program_info_log(prog);
        gl.delete_program(prog);
        return Err(log);
    }
    let locs = UNIFORMS_STAT_COMP.map(|n| gl.get_uniform_location(prog, n));
    Ok((prog, locs))
}

impl Gl {
    /// Hands finished probes to `last_stats` and starts the readback of the ones drawn in an earlier pass
    /// without stalling on either the `STAT_COMP` SSBO, `STAT_FRAG` draws, or PBO readback.
    unsafe fn collect_stats(&mut self, gl: &glow::Context) {
        #[cfg(not(target_os = "ios"))]
        if let Some(fence) = self.stat_comp_fence.take() {
            if gl.get_sync_status(fence.0) != glow::SIGNALED {
                self.stat_comp_fence = Some(fence);
                return;
            }
            gl.delete_sync(fence.0);
            let keys = std::mem::take(&mut self.stat_keys);
            if !keys.is_empty() {
                let slot = self.stat_ssbo_slot;
                if let Some(ssbo) = self.stat_ssbo[slot] {
                    let mut buf = [0u8; 64 * 4];
                    let n = keys.len().min(64) * 4;
                    let dst = &mut buf[..n];
                    gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(ssbo));
                    let p = gl.map_buffer_range(glow::SHADER_STORAGE_BUFFER, 0, n as i32, glow::MAP_READ_BIT);
                    if !p.is_null() {
                        std::ptr::copy_nonoverlapping(p, dst.as_mut_ptr(), n);
                        gl.unmap_buffer(glow::SHADER_STORAGE_BUFFER);
                        if let Ok(mut map) = last_stats().lock() {
                            for (key, c) in keys.iter().zip(dst.chunks_exact(4)) {
                                map.insert(*key, (c[0] as f32 / 255.0, c[1] as f32 / 255.0 * 0.5));
                            }
                        }
                    }
                    gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
                    self.stat_ssbo_slot ^= 1;
                }
            }
            return;
        }
        if let Some((fence, keys)) = self.stat_wait.take() {
            if gl.get_sync_status(fence.0) != glow::SIGNALED {
                self.stat_wait = Some((fence, keys));
                return;
            }
            gl.delete_sync(fence.0);
            let mut buf = [0u8; 64 * 4];
            let n = keys.len().min(64) * 4;
            let dst = &mut buf[..n];
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, self.stat_buf);
            let p = gl.map_buffer_range(glow::PIXEL_PACK_BUFFER, 0, n as i32, glow::MAP_READ_BIT);
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(p, dst.as_mut_ptr(), n);
                gl.unmap_buffer(glow::PIXEL_PACK_BUFFER);
                if let Ok(mut map) = last_stats().lock() {
                    for (key, c) in keys.iter().zip(dst.chunks_exact(4)) {
                        map.insert(*key, (c[0] as f32 / 255.0, c[1] as f32 / 255.0 * 0.5));
                    }
                }
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
        }
        if self.stat_wait.is_some() {
            return;
        }
        if let Some(df) = self.stat_draw_fence.take() {
            if gl.get_sync_status(df.0) != glow::SIGNALED {
                self.stat_draw_fence = Some(df);
                return;
            }
            gl.delete_sync(df.0);
        }
        if self.stat_keys.is_empty() {
            return;
        }
        let keys = std::mem::take(&mut self.stat_keys);
        let (Some(fbo), Some(_)) = (self.stat_fbo, self.stat_tex) else { return };
        if self.stat_buf.is_none() {
            self.stat_buf = gl.create_buffer().ok();
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, self.stat_buf);
            gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, 64 * 4, glow::STREAM_READ);
        }
        let prev = current_fbo(gl);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        gl.bind_buffer(glow::PIXEL_PACK_BUFFER, self.stat_buf);
        gl.read_pixels(0, 0, keys.len() as i32, 1, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::BufferOffset(0));
        gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
        gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
        self.stat_wait = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok().map(|f| (Fence(f), keys));
    }
}

#[inline]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Returns `(shadow_a, shadow_radius_pt, shadow_y_pt)` matching the `GLASS_FRAG` preset table.
#[inline]
fn shadow_params(s: Spec) -> (f32, f32, f32) {
    let p = s.presence;
    let (sa, sr, sy) = match s.kind {
        0 | 4 => (mix(0.16 * p, 0.26 * p, s.thick), mix(16.0, 34.0, s.thick), mix(6.0, 14.0, s.thick)),
        1 => (0.13 * p, 11.0, 5.0),
        2 => (0.0, 11.0, 5.0),
        3 => (0.16 * p, 16.0, 6.0),
        _ => (0.17 * p, 9.0, 5.0),
    };
    (sa * s.shadow_mul, sr, sy)
}

/// Precomputes all per-element material uniforms `u_m0..u_m5`, `(rad_x, rad_y, power)`, and rotated `light`.
fn precompute_glass(
    s: Spec,
    look: [f32; 6],
    ppp: f32,
    el_w: f32,
    el_h: f32,
) -> ([[f32; 4]; 6], [f32; 3], [f32; 2]) {
    let [frost, clear, solid_in, contrast, blur_mul, bend_mul] = look;
    let presence = s.presence;
    let d = s.dark;
    let veil = DEFAULT_GLASS_TINT * 0.75;
    let u_thick = s.thick;
    let refract_mul = s.refract_mul * bend_mul;
    let sqrt_p = presence.sqrt();
    let dark_rim = mix(1.0, 0.72, d);
    let dark_glow = mix(1.0, 0.6, d);
    let ppp_rim = ppp.max(1.0);

    let (
        mat_refraction, mat_depth, mat_outer_refraction, mat_outer_depth,
        mat_pinch, mat_pinch_width, corner_disp, dispersion, mut blur0,
        mut face_lo, mut face_hi, saturation, mut rim, rim_width, dark_edge,
        light_spill, inner_glow, inner_shadow, rim_base,
        mut shadow_a, shadow_radius, shadow_y, shadow_tint, g_sideways,
    ) = match s.kind {
        0 | 4 => (
            mix(12.0, 34.0, u_thick),
            mix(11.0, 26.0, u_thick),
            mix(2.0, 4.0, u_thick),
            mix(3.5, 5.0, u_thick),
            0.0,
            20.0,
            0.0,
            mix(0.06, 0.10, u_thick),
            mix(2.4 * ppp * sqrt_p, 11.0 * ppp * sqrt_p, u_thick),
            mix(mix(0.62, 0.06, d), mix(0.68, 0.09, d), u_thick),
            mix(mix(1.0, 0.52, d), mix(1.0, 0.44, d), u_thick),
            mix(1.45, 1.6, u_thick),
            0.75 * dark_rim,
            0.8 * ppp_rim,
            0.22,
            mix(0.18 * presence, 0.26 * presence, u_thick),
            mix(0.16 * dark_glow, 0.10 * dark_glow, u_thick),
            0.05,
            0.34,
            mix(0.16 * presence, 0.26 * presence, u_thick),
            mix(16.0 * ppp, 34.0 * ppp, u_thick),
            mix(6.0 * ppp, 14.0 * ppp, u_thick),
            0.35,
            0.0,
        ),
        1 => (
            16.0 * (1.0 - 0.55 * veil),
            7.0,
            0.0,
            2.0,
            3.5 * (1.0 - 0.6 * veil),
            22.0,
            0.08,
            0.22 * (1.0 - 0.7 * veil),
            0.0,
            0.0,
            1.0,
            1.05,
            0.55 * dark_rim,
            0.6 * ppp_rim,
            0.0,
            0.0,
            (0.05 + 0.10 * veil) * dark_glow,
            0.0,
            0.12,
            0.13 * presence,
            11.0 * ppp,
            5.0 * ppp,
            0.2,
            0.0,
        ),
        2 => (
            14.0 * (1.0 - 0.55 * veil),
            14.0,
            0.0,
            2.0,
            0.0,
            22.0,
            0.0,
            0.10 * (1.0 - 0.7 * veil),
            0.0,
            0.0,
            1.0,
            1.0,
            0.55 * dark_rim,
            0.6 * ppp_rim,
            0.0,
            0.0,
            0.0,
            0.0,
            0.12,
            0.0,
            11.0 * ppp,
            5.0 * ppp,
            0.2,
            0.5,
        ),
        3 => (
            24.0,
            18.0,
            4.0,
            4.0,
            0.0,
            20.0,
            0.0,
            0.20,
            0.5 * ppp * sqrt_p,
            mix(0.10, 0.04, d),
            mix(1.0, 0.92, d),
            1.25,
            0.85 * dark_rim,
            0.8 * ppp_rim,
            0.22,
            0.18 * presence,
            0.12 * dark_glow,
            0.07,
            0.34,
            0.16 * presence,
            16.0 * ppp,
            6.0 * ppp,
            0.35,
            0.0,
        ),
        _ => (
            20.0,
            9.4,
            6.0,
            1.6,
            0.0,
            20.0,
            0.0,
            0.17,
            0.0,
            mix(0.15, 0.06, d),
            1.0,
            1.06,
            1.0 * dark_rim,
            0.75 * ppp_rim,
            0.92,
            0.0,
            0.20 * dark_glow,
            0.09,
            0.06,
            0.17 * presence,
            9.0 * ppp,
            5.0 * ppp,
            0.95,
            0.0,
        ),
    };

    if s.kind == 0 || s.kind == 3 || s.kind == 4 {
        let solid = (solid_in * 0.9).max(frost * 0.72);
        face_lo *= 1.0 - 0.05 * clear;
        face_hi = mix(face_hi, 1.0, 0.25 * clear);
        face_lo = mix(face_lo, mix(0.97, 0.13, d), solid);
        face_hi = mix(face_hi, mix(1.0, 0.18, d), solid);
        blur0 = blur0 * blur_mul * (1.0 + 1.5 * frost) * (1.0 - 0.62 * clear) + 12.0 * ppp * solid_in;
        rim = mix(rim, 1.0, 0.5 * contrast);
    }
    shadow_a *= s.shadow_mul;

    let min_half = el_w.min(el_h) * 0.5 / ppp;
    let kf = (min_half * 0.98 / mat_depth.max(0.1)).min(1.0);
    let g_inner_amount = mat_refraction * kf.max(0.35) * presence * ppp * refract_mul;
    let g_inner_height = mat_depth * kf * ppp;
    let g_outer_amount = mat_outer_refraction * kf * presence * ppp * refract_mul;
    let g_outer_height = mat_outer_depth * kf * ppp;
    let g_pinch = mat_pinch * kf * presence * ppp;
    let g_pinch_width = mat_pinch_width * kf * ppp;

    let min_wh = el_w.min(el_h);
    let mn = min_wh * 0.5;
    let k = ((el_w.max(el_h) / min_wh.max(1.0) - 1.0) / 0.3).clamp(0.0, 1.0);
    let u_rad_x = s.corner.0 .0 * ppp;
    let u_rad_y = s.corner.0 .1 * ppp;
    let (rad_x, rad_y) = if u_rad_x > 0.0 {
        (u_rad_x, u_rad_y)
    } else {
        (mix(mn, (mn * 1.16).min(el_w * 0.5), k), mix(mn, (mn * 1.16).min(el_h * 0.5), k))
    };
    let power = if s.corner.1 > 0.0 { s.corner.1 } else { mix(2.0, 2.18, k) };

    // Negated for Y-up OpenGL so highlight tilt matches Y-down WGSL.
    let ub = -s.bend;
    let light = [-ub.sin(), ub.cos()];

    (
        [
            [g_inner_amount, g_inner_height, g_outer_amount, g_outer_height],
            [g_pinch, g_pinch_width, g_sideways, corner_disp],
            [dispersion, blur0, face_lo, face_hi],
            [saturation, rim, rim_width, dark_edge],
            [light_spill, inner_glow, inner_shadow, rim_base],
            [shadow_a, shadow_radius, shadow_y, shadow_tint],
        ],
        [rad_x, rad_y, power],
        light,
    )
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

/// Copies each box `[x, y, w, h]` of what is drawn so far to its place in `tex`, which is bound. `fbo` is one of the caller's.
pub(crate) unsafe fn copy_boxes(gl: &glow::Context, fbo: Option<glow::Framebuffer>, tex: glow::Texture, boxes: &[([i32; 4], [i32; 2])]) {
    #[cfg(target_os = "ios")]
    blit_screen(gl, fbo, tex, boxes);
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (fbo, tex);
        for &([x, y, w, h], [tx, ty]) in boxes {
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, tx, ty, x, y, w, h);
        }
    }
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
    let prev = current_fbo(gl);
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

/// Draws batched 1x1 `STAT_FRAG` probes into `stat_tex`.
/// Must be called while already off FBO 0 with blend disabled and `tex` bound on `TEXTURE0` with full mip range restored.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_stat_probes(
    st: &mut Gl,
    gl: &glow::Context,
    tex: glow::Texture,
    tw: i32,
    th: i32,
    cw: i32,
    ch: i32,
    screen_h: i32,
    ppp: f32,
    probes: &[(u64, Rect)],
) {
    if st.stat_keys.len() >= 64 || !probes.iter().any(|(k, _)| !st.stat_keys.contains(k)) {
        return;
    }
    let px = |v: f32| (v * ppp).round() as i32;
    let cw_max = (cw as f32 - 0.5).max(0.5);
    let ch_max = (ch as f32 - 0.5).max(0.5);
    let inv_tw = 1.0 / tw as f32;
    let inv_th = 1.0 / th as f32;

    #[cfg(not(target_os = "ios"))]
    if st.stat_comp.is_none() {
        st.stat_comp = Some(match build_stat_comp(gl) {
            Ok(p) => Ok(p),
            Err(e) => {
                if cfg!(target_os = "android") {
                    eprintln!("glass stat compute shader unavailable, using frag+PBO: {e}");
                }
                Err(())
            }
        });
    }
    #[cfg(not(target_os = "ios"))]
    if let Some(Ok((cprog, cu))) = st.stat_comp.clone() {
        let slot = st.stat_ssbo_slot;
        if st.stat_ssbo[slot].is_none() {
            if let Ok(b) = gl.create_buffer() {
                gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, Some(b));
                gl.buffer_data_size(glow::SHADER_STORAGE_BUFFER, 64 * 4, glow::STREAM_READ);
                gl.bind_buffer(glow::SHADER_STORAGE_BUFFER, None);
                st.stat_ssbo[slot] = Some(b);
            }
        }
        if let Some(ssbo) = st.stat_ssbo[slot] {
            gl.use_program(Some(cprog));
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(cu[0].as_ref(), 0);
            gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 0, Some(ssbo));

            let mut drew_any = false;
            for &(key, rect) in probes {
                if st.stat_keys.len() >= 64 {
                    break;
                }
                if st.stat_keys.contains(&key) {
                    continue;
                }
                let idx = st.stat_keys.len() as u32;
                let el_l = px(rect.min.x) as f32;
                let el_b = (screen_h - px(rect.max.y)) as f32;
                let el_w = (px(rect.max.x) - px(rect.min.x)).max(1) as f32;
                let el_h = (px(rect.max.y) - px(rect.min.y)).max(1) as f32;
                let x0 = el_l.clamp(0.5, cw_max) * inv_tw;
                let y0 = el_b.clamp(0.5, ch_max) * inv_th;
                let x1 = (el_l + el_w).clamp(0.5, cw_max) * inv_tw;
                let y1 = (el_b + el_h).clamp(0.5, ch_max) * inv_th;
                let lod = (el_w.max(el_h) / 8.0).log2().clamp(0.0, MIPS as f32);
                gl.uniform_4_f32(cu[1].as_ref(), x0, y0, x1, y1);
                gl.uniform_1_f32(cu[2].as_ref(), lod);
                gl.uniform_1_u32(cu[3].as_ref(), idx);
                gl.dispatch_compute(1, 1, 1);
                st.stat_keys.push(key);
                drew_any = true;
            }
            if drew_any {
                gl.bind_buffer_base(glow::SHADER_STORAGE_BUFFER, 0, None);
                gl.memory_barrier(glow::BUFFER_UPDATE_BARRIER_BIT | glow::SHADER_STORAGE_BARRIER_BIT);
                if let Some(old) = st.stat_comp_fence.take() {
                    gl.delete_sync(old.0);
                }
                st.stat_comp_fence = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok().map(Fence);
            }
            return;
        }
    }

    if st.stat_prog.is_none() {
        match build(gl, STAT_FRAG, &UNIFORMS_STAT) {
            Ok(p) => st.stat_prog = Some(p),
            Err(e) => eprintln!("glass stat shader: {e}"),
        }
    }
    if st.stat_fbo.is_none() || st.stat_tex.is_none() {
        let sfbo = match st.stat_fbo {
            Some(f) => Some(f),
            None => gl.create_framebuffer().ok(),
        };
        st.stat_fbo = sfbo;
        if let (Some(sfbo), None) = (sfbo, st.stat_tex) {
            if let Ok(t) = gl.create_texture() {
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, 64, 1, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                for (k, v) in [
                    (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                    (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                    (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                    (glow::TEXTURE_BASE_LEVEL, 0),
                    (glow::TEXTURE_MAX_LEVEL, 0),
                ] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
                }
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                // `stat_fbo` is dedicated exclusively to `stat_tex`, so attach once at creation.
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(sfbo));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t), 0);
                st.stat_tex = Some(t);
            }
        }
    }
    let (Some((sprog, svao, su)), Some(sfbo), Some(_)) = (st.stat_prog.clone(), st.stat_fbo, st.stat_tex) else {
        return;
    };

    gl.disable(glow::SCISSOR_TEST);
    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(sfbo));
    gl.use_program(Some(sprog));
    gl.bind_vertex_array(Some(svao));
    gl.active_texture(glow::TEXTURE0);
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.uniform_1_i32(su[0].as_ref(), 0);

    let mut drew_any = false;
    for &(key, rect) in probes {
        if st.stat_keys.len() >= 64 {
            break;
        }
        if st.stat_keys.contains(&key) {
            continue;
        }
        let idx = st.stat_keys.len() as i32;
        gl.viewport(idx, 0, 1, 1);
        let el_l = px(rect.min.x) as f32;
        let el_b = (screen_h - px(rect.max.y)) as f32;
        let el_w = (px(rect.max.x) - px(rect.min.x)).max(1) as f32;
        let el_h = (px(rect.max.y) - px(rect.min.y)).max(1) as f32;
        let x0 = el_l.clamp(0.5, cw_max) * inv_tw;
        let y0 = el_b.clamp(0.5, ch_max) * inv_th;
        let x1 = (el_l + el_w).clamp(0.5, cw_max) * inv_tw;
        let y1 = (el_b + el_h).clamp(0.5, ch_max) * inv_th;
        let lod = (el_w.max(el_h) / 8.0).log2().clamp(0.0, MIPS as f32);
        gl.uniform_4_f32(su[1].as_ref(), x0, y0, x1, y1);
        gl.uniform_1_f32(su[2].as_ref(), lod);
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        st.stat_keys.push(key);
        drew_any = true;
    }
    gl.bind_vertex_array(None);

    if drew_any {
        if let Some(old) = st.stat_draw_fence.take() {
            gl.delete_sync(old.0);
        }
        st.stat_draw_fence = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok().map(Fence);
    }
}

/// Fills mip levels `1..=max_mip` of the bound backdrop texture within `rect` (`[x0, y0, x1, y1]`) using a scissored
/// tent-filter downsample chain, optionally runs batched `STAT_FRAG` probes while off FBO 0, and restores
/// framebuffer binding, scissor box, and texture levels.
#[allow(clippy::too_many_arguments)]
unsafe fn blur_chain(
    st: &mut Gl,
    gl: &glow::Context,
    tex: glow::Texture,
    tw: i32,
    th: i32,
    cw: i32,
    ch: i32,
    screen_h: i32,
    ppp: f32,
    rect: [i32; 4],
    full_screen: bool,
    invalidate: bool,
    max_mip: i32,
    prev_scissor: [i32; 4],
    probes: &[(u64, Rect)],
) {
    #[cfg(not(target_os = "android"))]
    let _ = invalidate;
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
    let prev = current_fbo(gl);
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
        #[cfg(target_os = "android")]
        if invalidate {
            // Tell TBDR GPUs (Adreno/Mali) to skip loading old mip contents from RAM into tile memory.
            gl.invalidate_framebuffer(glow::FRAMEBUFFER, &[glow::COLOR_ATTACHMENT0]);
        }
        #[cfg(target_os = "ios")]
        if full_screen {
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
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_BASE_LEVEL, 0);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, MIPS);
    if !probes.is_empty() {
        draw_stat_probes(st, gl, tex, tw, th, cw, ch, screen_h, ppp, probes);
    }
    gl.bind_framebuffer(glow::FRAMEBUFFER, prev);
    gl.scissor(prev_scissor[0], prev_scissor[1], prev_scissor[2], prev_scissor[3]);
    gl.enable(glow::SCISSOR_TEST);
}

fn get_prog(st: &mut Gl, gl: &glow::Context, glass: bool) -> Option<Prog> {
    let slot = if glass { &mut st.glass } else { &mut st.prog };
    if slot.is_none() {
        let (frag, names) = if glass {
            (GLASS_FRAG, &UNIFORMS_GLASS[..])
        } else {
            (FRAG, &UNIFORMS_FROST[..])
        };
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

/// Transforms recorded backdrop capture rects for glass elements in `range` on `layer` during the current pass.
pub fn transform_want(ctx: &egui::Context, layer: egui::LayerId, range: std::ops::Range<usize>, tf: egui::emath::TSTransform) {
    if range.is_empty() {
        return;
    }
    let pass = ctx.cumulative_pass_nr();
    let sh = shared(ctx);
    let mut st = sh.lock().unwrap();
    for w in &mut st.want {
        if w.pass == pass && w.layer == layer && range.contains(&w.idx) {
            w.rect = tf * w.rect;
        }
    }
}

/// Writes a squircle mask for `rect` into the stencil buffer and enables stencil testing for subsequent draws
/// (`inside == false` passes outside the squircle, `inside == true` passes inside).
pub fn mask_begin(painter: &egui::Painter, rect: Rect, corner: ((f32, f32), f32), inside: bool) {
    if !rect.is_positive() {
        return;
    }
    let orig_w = rect.width();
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
        let rect = info.viewport;
        let scale = if orig_w > 0.0 { (rect.width() / orig_w).max(0.01) } else { 1.0 };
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
            gl.uniform_2_f32(u[2].as_ref(), corner.0 .0 * scale * ppp, corner.0 .1 * scale * ppp);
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
    let layer = painter.layer_id();
    let cur_idx = ctx.graphics(|g| g.get(layer).map_or(0, |l| l.next_idx().0));
    let mut epoch = current_epoch(ctx);
    let sh = shared(ctx);
    let slot = (frame & 1) as usize;
    let (cross_layer, scan) = {
        let mut st = sh.lock().unwrap();
        // Kept for this pass and the one before it, which may not have been painted yet.
        st.want.retain(|w| w.pass + 1 >= pass);
        if st.build_pass != pass || st.build_epoch != epoch {
            st.build_pass = pass;
            st.build_epoch = epoch;
            st.build_layer = None;
            st.build_first_idx = 0;
            st.build_glass_idxs.clear();
        }
        if st.build_layer.is_some_and(|l| l != layer) {
            (true, None)
        } else if st.build_layer == Some(layer) && cur_idx > st.build_first_idx + 1 {
            let expanded = rect.expand(2.0);
            let overlaps_glass = st.want.iter().any(|w| w.pass == pass && w.epoch == epoch && w.rect.intersects(expanded));
            if overlaps_glass {
                (false, None)
            } else {
                (false, Some((st.build_first_idx, st.build_glass_idxs.clone())))
            }
        } else {
            (false, None)
        }
    };
    let mut need_bump = cross_layer;
    if let Some((first, glass_idxs)) = scan {
        let probe = rect.expand(4.0);
        need_bump = ctx.graphics(|g| {
            let Some(list) = g.get(layer) else { return false };
            for (i, s) in list.all_entries().enumerate().skip(first + 1) {
                if i >= cur_idx {
                    break;
                }
                if glass_idxs.contains(&i) || matches!(s.shape, egui::Shape::Noop) {
                    continue;
                }
                let br = match &s.shape {
                    egui::Shape::Callback(cb) => cb.rect,
                    other => other.visual_bounding_rect(),
                };
                if br.intersect(s.clip_rect).intersects(probe) {
                    return true;
                }
            }
            false
        });
    }
    if need_bump {
        new_layer(ctx);
        epoch = current_epoch(ctx);
    }
    // Glass draws its own shadow, so compute a tight asymmetric expansion matching GLASS_FRAG's falloff.
    let cb_rect = match spec {
        None => rect,
        Some(s) => {
            let grow = if s.thick > 0. {
                58.
            } else if s.kind == 0 || s.kind == 3 {
                30.
            } else if s.kind == 1 {
                22.
            } else if s.kind == 5 {
                19.
            } else {
                0.
            };
            let (shadow_a, shadow_radius_pt, shadow_y_pt) = shadow_params(s);
            if shadow_a <= 0.001 {
                rect.expand(2.0)
            } else {
                let margin = shadow_radius_pt * 0.38 * ((shadow_a / 0.0015) - 1.0).max(1.0).ln();
                let pad_top = (margin - shadow_y_pt).clamp(2.0, grow);
                let pad_x = margin.clamp(2.0, grow);
                let pad_bot = (margin + shadow_y_pt).clamp(2.0, grow);
                Rect::from_min_max(
                    egui::pos2(rect.min.x - pad_x, rect.min.y - pad_top),
                    egui::pos2(rect.max.x + pad_x, rect.max.y + pad_bot),
                )
            }
        }
    };
    let orig_rect = rect;
    let pad_l = orig_rect.min.x - cb_rect.min.x;
    let pad_t = orig_rect.min.y - cb_rect.min.y;
    let pad_r = cb_rect.max.x - orig_rect.max.x;
    let pad_b = cb_rect.max.y - orig_rect.max.y;
    let orig_cb_w = cb_rect.width();
    let sh_cb = sh.clone();
    let cb = egui_glow::CallbackFn::new(move |info, gp| {
        let mut st = sh_cb.lock().unwrap();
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
            #[cfg(not(target_os = "ios"))]
            let comp_idle = st.stat_comp_fence.is_none();
            #[cfg(target_os = "ios")]
            let comp_idle = true;
            st.probing = st.stat_wait.is_none()
                && st.stat_draw_fence.is_none()
                && comp_idle
                && st.stat_keys.is_empty()
                && st.probed.is_none_or(|t| t.elapsed() >= PROBE_EVERY);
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
        let scale = if orig_cb_w > 0.0 { (a.width() / orig_cb_w).max(0.01) } else { 1.0 };
        let rect = Rect::from_min_max(
            egui::pos2(a.min.x + pad_l * scale, a.min.y + pad_t * scale),
            egui::pos2(a.max.x - pad_r * scale, a.max.y - pad_b * scale),
        );
        let map_pt = |p: egui::Pos2| rect.min + (p - orig_rect.min) * scale;
        let radius = radius * scale;
        let spec = spec.map(|mut s| {
            if scale != 1.0 || rect.min != orig_rect.min {
                s.corner = ((s.corner.0 .0 * scale, s.corner.0 .1 * scale), s.corner.1);
                s.glow = s.glow.map(|(p, st)| (map_pt(p), st));
                s.mask = s.mask.map(|(mr, feather)| (Rect::from_min_max(map_pt(mr.min), map_pt(mr.max)), feather * scale));
                s.drop = s.drop.map(|(p, r, fuse, body)| (map_pt(p), r * scale, fuse * scale, body * scale));
            }
            s
        });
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
                let want = st.want.iter().filter(|w| w.pass == pass && w.epoch == epoch).map(|w| w.rect).chain(std::iter::once(rect));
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
            } else {
                let pad = if glass { (REACH * ppp) as i32 } else { 32 };
                let [bx0, by0, bx1, by1] = capture_box(std::iter::once(rect), ppp, pad, (cw, ch));
                let r = st.region;
                if bx1 > bx0 && by1 > by0 && (bx0 < r[0] || by0 < r[1] || bx1 > r[2] || by1 > r[3]) {
                    capture(&mut st, gl, tex, [bx0, by0, bx1, by1]);
                    st.captures += 1;
                    LAST_CAPTURES.store(st.captures, Ordering::Relaxed);
                    st.region = [r[0].min(bx0), r[1].min(by0), r[2].max(bx1), r[3].max(by1)];
                    st.blur_dirty = Some(match st.blur_dirty {
                        Some([dx0, dy0, dx1, dy1]) => [dx0.min(bx0), dy0.min(by0), dx1.max(bx1), dy1.max(by1)],
                        None => [bx0, by0, bx1, by1],
                    });
                }
            }
            st.drawn.push(rect);
            let region = st.region;
            let stat_key = spec.and_then(|s| s.stat_key).filter(|_| st.probing);
            let first_wants_stat = first && st.probing && st.want.iter().any(|w| w.pass == pass && w.epoch == epoch && w.stat_key.is_some());
            let a = crate::finish::alpha();
            // Window opacity reads the blurred alpha, so it needs the chain even where the colour does not.
            let need_blur = spec.is_none_or(|s| s.kind != 2) || stat_key.is_some() || first_wants_stat || a < 1.;
            if need_blur {
                if let Some(dirty) = st.blur_dirty.take() {
                    if glass {
                        let clip = info.clip_rect;
                        let cx0 = px(clip.min.x).clamp(0, screen_w);
                        let cy0 = (screen_h - px(clip.max.y)).clamp(0, screen_h);
                        let cx1 = px(clip.max.x).clamp(cx0, screen_w);
                        let cy1 = (screen_h - px(clip.min.y)).clamp(cy0, screen_h);
                        let full_screen = dirty == [0, 0, cw, ch];
                        let invalidate = full_screen || dirty == region;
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
                        let mut probes: Vec<(u64, Rect)> = Vec::new();
                        if st.probing {
                            if dirty == region {
                                let mut seen_rects: Vec<Rect> = Vec::new();
                                for w in &st.want {
                                    if w.pass != pass || w.epoch != epoch {
                                        continue;
                                    }
                                    let copy_w = w.rect.expand(2.0);
                                    if !seen_rects.iter().any(|sr| sr.intersects(copy_w)) {
                                        if let Some(key) = w.stat_key {
                                            probes.push((key, w.rect));
                                        }
                                    }
                                    seen_rects.push(w.rect);
                                }
                            } else if let Some(key) = stat_key {
                                if !st.stat_keys.contains(&key) {
                                    probes.push((key, rect));
                                }
                            }
                        }
                        blur_chain(
                            &mut st, gl, tex, tw, th, cw, ch, screen_h, ppp,
                            dirty, full_screen, invalidate, max_mip,
                            [cx0, cy0, cx1 - cx0, cy1 - cy0],
                            &probes,
                        );
                        st.blur_passes += max_mip as u32;
                        LAST_BLUR_PASSES.store(st.blur_passes, Ordering::Relaxed);
                    } else {
                        gl.generate_mipmap(glow::TEXTURE_2D);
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
                let look = *LOOK.lock().unwrap();
                let (m, [rad_x, rad_y, power], light) = precompute_glass(s, look, ppp, el_w as f32, el_h as f32);
                let (inv_tw, inv_th) = (1.0 / tw as f32, 1.0 / th as f32);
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
                gl.uniform_4_f32(
                    u[4].as_ref(),
                    region[0] as f32 * inv_tw,
                    region[1] as f32 * inv_th,
                    region[2] as f32 * inv_tw,
                    region[3] as f32 * inv_th,
                );
                gl.uniform_2_f32(u[5].as_ref(), tw as f32, th as f32);
                gl.uniform_2_f32(u[6].as_ref(), inv_tw, inv_th);
                gl.uniform_1_f32(u[7].as_ref(), s.presence);
                gl.uniform_1_f32(u[8].as_ref(), ppp);
                gl.uniform_2_f32(u[9].as_ref(), light[0], light[1]);
                gl.uniform_1_f32(u[10].as_ref(), s.bright);
                gl.uniform_1_i32(u[11].as_ref(), 0);
                gl.uniform_1_f32(u[12].as_ref(), power);
                gl.uniform_1_f32(u[13].as_ref(), s.dark);
                gl.uniform_2_f32(u[14].as_ref(), rad_x, rad_y);
                // `gp_pos` is already in physical pixels, relative to the element's bottom left.
                gl.uniform_2_f32(u[15].as_ref(), gp_pos.0, gp_pos.1);
                gl.uniform_1_f32(u[16].as_ref(), gp_s);
                gl.uniform_1_f32(u[17].as_ref(), glow_r * ppp);
                if let Some((mr, feather)) = s.mask {
                    let (mc, mpow) = capsule((mr.width(), mr.height()));
                    let mcx = (mr.center().x - rect.min.x) * ppp;
                    let mcy = (rect.max.y - mr.center().y) * ppp;
                    gl.uniform_2_f32(u[18].as_ref(), mcx, mcy);
                    gl.uniform_2_f32(u[19].as_ref(), mr.width() * 0.5 * ppp, mr.height() * 0.5 * ppp);
                    gl.uniform_2_f32(u[20].as_ref(), mc.0 * ppp, mc.1 * ppp);
                    gl.uniform_1_f32(u[21].as_ref(), mpow);
                    gl.uniform_1_f32(u[22].as_ref(), feather * ppp);
                } else {
                    gl.uniform_1_f32(u[22].as_ref(), 0.0);
                }
                let (tint_rgba, tint_follow) = match s.tint {
                    Some((c, follow)) => {
                        let [r, g, b, a] = c.to_srgba_unmultiplied();
                        ([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a as f32 / 255.0], follow)
                    }
                    None => ([0.0, 0.0, 0.0, 0.0], 0.0),
                };
                gl.uniform_4_f32(u[23].as_ref(), tint_rgba[0], tint_rgba[1], tint_rgba[2], tint_rgba[3]);
                gl.uniform_1_f32(u[24].as_ref(), tint_follow);
                let (at, r, fuse, body) = s.drop.map_or((egui::Pos2::ZERO, 0., 0., 0.), |d| (d.0, d.1, d.2, d.3));
                gl.uniform_4_f32(u[25].as_ref(), (at.x - rect.min.x) * ppp, (rect.max.y - at.y) * ppp, r * ppp, fuse * ppp);
                gl.uniform_1_f32(u[26].as_ref(), body * ppp);
                for (idx, v) in m.iter().enumerate() {
                    gl.uniform_4_f32(u[28 + idx].as_ref(), v[0], v[1], v[2], v[3]);
                }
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
            let pass_loc = u[if glass { 27 } else { 8 }].as_ref();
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
    let shape_idx = painter.add(egui::PaintCallback { rect: cb_rect, callback: Arc::new(cb) }).0;
    {
        let mut st = sh.lock().unwrap();
        st.want.push(Want {
            pass,
            epoch,
            rect,
            stat_key: spec.and_then(|s| s.stat_key),
            layer,
            idx: shape_idx,
        });
        if st.build_pass != pass || st.build_epoch != epoch {
            st.build_pass = pass;
            st.build_epoch = epoch;
            st.build_layer = Some(layer);
            st.build_first_idx = shape_idx;
            st.build_glass_idxs.clear();
            st.build_glass_idxs.push(shape_idx);
        } else {
            if st.build_layer.is_none() {
                st.build_layer = Some(layer);
                st.build_first_idx = shape_idx;
            }
            st.build_glass_idxs.push(shape_idx);
        }
    }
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