// AMD FidelityFX Super Resolution 3.1's temporal upscaler, written again as WGSL compute passes
// for this renderer (see `crates/render/src/fsr3.rs`, which runs them).
//
// It follows the passes of AMD's FidelityFX SDK 1.1.4 (sdk/include/FidelityFX/gpu/fsr3upscaler:
// prepare inputs, shading change, reactivity, luma instability, accumulate, and RCAS from FSR 1),
// which is under the MIT licence:
//
//   Copyright (C) 2024 Advanced Micro Devices, Inc.
//
//   Permission is hereby granted, free of charge, to any person obtaining a copy of this software
//   and associated documentation files (the "Software"), to deal in the Software without
//   restriction, including without limitation the rights to use, copy, modify, merge, publish,
//   distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
//   Software is furnished to do so, subject to the following conditions:
//
//   The above copyright notice and this permission notice shall be included in all copies or
//   substantial portions of the Software.
//
//   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
//   BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//   NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//   DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//   OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
//
// What differs from AMD's code, and why:
// - Every pass is one entry point of this module, and each reads and writes only what it binds
//   (the passes' own descriptor sets, made in `fsr3.rs`).
// - The luminance pyramid is not made. Its work was the auto exposure (this renderer gives an
//   exposure of 1, as AMD's kit is given one here) and the half-size farthest depth, which is
//   its own pass (`far_mip1`). The single-pass downsampler's atomic counter is not needed: the
//   shading change pyramid takes its three levels in one workgroup (`shading_pyramid`).
// - The previous nearest depth is kept in a storage buffer, where atomic minimums on words are
//   everywhere, not in an image with atomics.
// - The locks written by the reactivity pass are cleared once a picture by the renderer, not by
//   the accumulate pass after it reads them.
// - The colour comes in as the game's picture shows it (gamma encoded) and is made linear on
//   load and encoded again on output when `flags` bit 0 says so.
// - Motion vectors are at the render size, with no jitter in them; depth is 0 near to 1 far.
//   No HDR tone mapping inside: the picture is the signal, 0 to 1.

struct Params {
    render: vec2<i32>,
    prev_render: vec2<i32>,
    upscale: vec2<i32>,
    prev_upscale: vec2<i32>,
    jitter: vec2<f32>,
    prev_jitter: vec2<f32>,
    // Device depth to view-space depth: z = depth_b / (depth - depth_a).
    depth_a: f32,
    depth_b: f32,
    jitter_phases: f32,
    frame_index: f32,
    exposure: f32,
    // What the game's units are in metres.
    view_to_meters: f32,
    // RCAS's lobe (2 to the power of minus its stops of less sharpness).
    sharp: f32,
    flags: u32,
}

var<immediate> p: Params;

const FP16_MIN: f32 = 6.10e-05;
const FP16_MAX: f32 = 65504.0;
const EPS: f32 = 6.10e-05;
const FP32_MIN: f32 = 1.175494351e-38;
const FP32_MAX: f32 = 3.402823466e+38;

const RECON_WEIGHT_MIN: f32 = 6.10e-04;
const LANCZOS_WEIGHT_SCALE: f32 = 0.0625;
const AVERAGE_LANCZOS_WEIGHT: f32 = 0.04625;
const LOCK_THRESHOLD: f32 = 1.0;
const LOCK_MAX: f32 = 2.0;
const ACCUMULATION_ADDED: f32 = 0.33333334;
const MIN_DISOCCLUSION_ACCUMULATION: f32 = -0.33333334;

const FLAG_ENCODED: u32 = 1u;

@group(0) @binding(0) var in_color: texture_2d<f32>;
@group(0) @binding(1) var in_depth: texture_depth_2d;
@group(0) @binding(2) var in_motion: texture_2d<f32>;
@group(0) @binding(3) var in_reactive: texture_2d<f32>;
@group(0) @binding(4) var smp: sampler;
@group(0) @binding(5) var t_dil_motion: texture_2d<f32>;
@group(0) @binding(6) var t_dil_depth: texture_2d<f32>;
@group(0) @binding(7) var<storage, read_write> recon: array<atomic<u32>>;
@group(0) @binding(8) var t_cur_luma: texture_2d<f32>;
@group(0) @binding(9) var t_prev_luma: texture_2d<f32>;
@group(0) @binding(10) var t_far_mip1: texture_2d<f32>;
@group(0) @binding(11) var t_spd: texture_2d<f32>;
@group(0) @binding(12) var t_shading: texture_2d<f32>;
@group(0) @binding(13) var t_dil_react: texture_2d<f32>;
@group(0) @binding(14) var t_accum_prev: texture_2d<f32>;
@group(0) @binding(15) var t_instab: texture_2d<f32>;
@group(0) @binding(16) var t_luma_hist_prev: texture_2d<f32>;
@group(0) @binding(17) var t_hist_prev: texture_2d<f32>;
@group(0) @binding(18) var t_new_locks: texture_2d<f32>;
@group(0) @binding(19) var t_far: texture_2d<f32>;
@group(0) @binding(20) var t_hist_now: texture_2d<f32>;
// The picture drawn, as `prepared_color` has it (linear, exposed, YCoCg): made once a pixel by
// `luma_instability`, read nine times an output pixel by `accumulate`.
@group(0) @binding(21) var t_prepared: texture_2d<f32>;

@group(0) @binding(24) var w_dil_motion: texture_storage_2d<rg16float, write>;
@group(0) @binding(25) var w_dil_depth: texture_storage_2d<r32float, write>;
@group(0) @binding(26) var w_cur_luma: texture_storage_2d<r16float, write>;
@group(0) @binding(40) var w_prepared: texture_storage_2d<rgba16float, write>;
@group(0) @binding(27) var w_far: texture_storage_2d<r16float, write>;
@group(0) @binding(28) var w_far_mip1: texture_storage_2d<r16float, write>;
@group(0) @binding(29) var w_spd0: texture_storage_2d<rg16float, write>;
@group(0) @binding(30) var w_spd1: texture_storage_2d<rg16float, write>;
@group(0) @binding(31) var w_spd2: texture_storage_2d<rg16float, write>;
@group(0) @binding(32) var w_shading: texture_storage_2d<r8unorm, write>;
@group(0) @binding(33) var w_dil_react: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(34) var w_accum: texture_storage_2d<r8unorm, write>;
@group(0) @binding(35) var w_new_locks: texture_storage_2d<r8unorm, write>;
@group(0) @binding(36) var w_instab: texture_storage_2d<r16float, write>;
@group(0) @binding(37) var w_luma_hist: texture_storage_2d<rgba16float, write>;
@group(0) @binding(38) var w_hist: texture_storage_2d<rgba16float, write>;
//#if OUT16
@group(0) @binding(39) var w_out: texture_storage_2d<rgba16float, write>;
//#else
@group(0) @binding(39) var w_out: texture_storage_2d<rgba8unorm, write>;
//#endif

// ---- Helpers (ffx_fsr3upscaler_common.h) ----

fn saturate1(x: f32) -> f32 {
    return clamp(x, 0.0, 1.0);
}

fn min_div_max(a: f32, b: f32) -> f32 {
    let m = max(a, b);
    return select(0.0, min(a, b) / m, m != 0.0);
}

fn min_div_max_or(a: f32, b: f32, on_zero: f32) -> f32 {
    let m = max(a, b);
    return select(on_zero, min(a, b) / m, m != 0.0);
}

fn ycocg_to_rgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(c.x + c.y - c.z, c.x + c.z, c.x - c.y - c.z);
}

fn rgb_to_ycocg(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(0.25 * c.r + 0.5 * c.g + 0.25 * c.b, 0.5 * c.r - 0.5 * c.b, -0.25 * c.r + 0.5 * c.g - 0.25 * c.b);
}

fn rgb_to_luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(hi, lo, c <= vec3<f32>(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

fn is_uv_inside(uv: vec2<f32>) -> bool {
    return uv.x >= 0.0 && uv.x <= 1.0 && uv.y >= 0.0 && uv.y <= 1.0;
}

fn clamp_load(pos: vec2<i32>, off: vec2<i32>, size: vec2<i32>) -> vec2<i32> {
    return clamp(pos + off, vec2<i32>(0), size - vec2<i32>(1));
}

fn clamp_uv(uv: vec2<f32>, size: vec2<i32>, whole: vec2<i32>) -> vec2<f32> {
    let at = uv * vec2<f32>(size);
    let clamped = max(vec2<f32>(0.5), min(at, vec2<f32>(size) - vec2<f32>(0.5)));
    return clamped / vec2<f32>(whole);
}

fn on_screen(pos: vec2<i32>, size: vec2<i32>) -> bool {
    return all(vec2<u32>(pos) < vec2<u32>(size));
}

fn velocity_4k(mv: vec2<f32>) -> f32 {
    return length(mv * vec2<f32>(3840.0, 2160.0));
}

// How far a motion vector counts as motion for reconstructing the previous depth, by how far off
// the nearest thing is (metres).
fn recon_mv_threshold(nearest_m: f32) -> f32 {
    return mix(0.25, 0.75, saturate1(nearest_m / 100.0));
}

fn view_depth(d: f32) -> f32 {
    return p.depth_b / (d - p.depth_a);
}

fn view_depth_m(d: f32) -> f32 {
    return view_depth(d) * p.view_to_meters;
}

// The previous picture's jittered position of the sample at render pixel `lr`, as a pixel of
// the shown picture.
fn hr_pos_from_lr(lr: vec2<i32>) -> vec2<i32> {
    let jittered = vec2<f32>(lr) + 0.5 - p.jitter;
    let in_hr = jittered / vec2<f32>(p.render) * vec2<f32>(p.upscale);
    return vec2<i32>(floor(in_hr));
}

struct Bilinear {
    base: vec2<i32>,
    w: vec4<f32>,
}

fn bilinear_data(uv: vec2<f32>, size: vec2<i32>) -> Bilinear {
    let px = uv * vec2<f32>(size) - vec2<f32>(0.5);
    let frac = fract(px);
    return Bilinear(
        vec2<i32>(floor(px)),
        vec4<f32>((1.0 - frac.x) * (1.0 - frac.y), frac.x * (1.0 - frac.y), (1.0 - frac.x) * frac.y, frac.x * frac.y),
    );
}

const BILINEAR_OFFSETS = array<vec2<i32>, 4>(vec2<i32>(0, 0), vec2<i32>(1, 0), vec2<i32>(0, 1), vec2<i32>(1, 1));

// The colour the game drew at a render pixel, made linear where it comes encoded.
fn load_color(pos: vec2<i32>) -> vec3<f32> {
    let c = max(vec3<f32>(0.0), textureLoad(in_color, pos, 0).rgb);
    if (p.flags & FLAG_ENCODED) != 0u {
        return srgb_to_linear(c);
    }
    return c;
}

fn load_motion_dilated(pos: vec2<i32>) -> vec2<f32> {
    return textureLoad(t_dil_motion, pos, 0).xy;
}

// ---- Prepare inputs: dilated depth and motion, the previous nearest depth, farthest depth, luma ----

fn recon_index(pos: vec2<i32>) -> u32 {
    return u32(pos.y * p.render.x + pos.x);
}

@compute @workgroup_size(8, 8)
fn prepare_inputs(@builtin(global_invocation_id) id: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    if !on_screen(pos, p.render) {
        return;
    }
    // The nearest of the nine depths round the pixel, and the farthest of those nearer than the
    // centre.
    var nearest = textureLoad(in_depth, pos, 0);
    var farthest = nearest;
    var nearest_at = pos;
    for (var n = 1; n < 9; n++) {
        let o = vec2<i32>(NEIGHBOURS[n]);
        let q = pos + o;
        if on_screen(q, p.render) {
            let d = textureLoad(in_depth, q, 0);
            if d < nearest {
                farthest = max(farthest, d);
                nearest_at = q;
                nearest = d;
            }
        }
    }
    // (FSR's motion vectors are at the render size here: the nearest pixel's own.)
    let mv = textureLoad(in_motion, nearest_at, 0).xy / vec2<f32>(p.render);
    // The previous picture's nearest depth, pushed to the pixels round where this one was.
    let nearest_m = min(view_depth_m(nearest), FP16_MAX);
    var moved = mv;
    if velocity_4k(mv) <= recon_mv_threshold(nearest_m) {
        moved = vec2<f32>(0.0);
    }
    let uv = (vec2<f32>(pos) + 0.5) / vec2<f32>(p.render);
    let b = bilinear_data(uv + moved, p.render);
    for (var i = 0; i < 4; i++) {
        if b.w[i] > RECON_WEIGHT_MIN {
            let store = b.base + BILINEAR_OFFSETS[i];
            if on_screen(store, p.render) {
                atomicMin(&recon[recon_index(store)], bitcast<u32>(nearest));
            }
        }
    }
    textureStore(w_dil_motion, pos, vec4<f32>(mv, 0.0, 0.0));
    textureStore(w_dil_depth, pos, vec4<f32>(nearest, 0.0, 0.0, 0.0));
    textureStore(w_far, pos, vec4<f32>(min(view_depth_m(farthest), FP16_MAX), 0.0, 0.0, 0.0));
    textureStore(w_cur_luma, pos, vec4<f32>(rgb_to_luma(load_color(pos)), 0.0, 0.0, 0.0));
}

const NEIGHBOURS = array<vec2<i32>, 9>(
    vec2<i32>(0, 0),
    vec2<i32>(1, 0),
    vec2<i32>(0, 1),
    vec2<i32>(0, -1),
    vec2<i32>(-1, 0),
    vec2<i32>(-1, 1),
    vec2<i32>(1, 1),
    vec2<i32>(-1, -1),
    vec2<i32>(1, -1),
);

// ---- Farthest depth at half the size (what the luminance pyramid's first level gave) ----

@compute @workgroup_size(8, 8)
fn far_mip1(@builtin(global_invocation_id) id: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    let half_size = p.render / 2;
    if !on_screen(pos, half_size) {
        return;
    }
    var sum = 0.0;
    for (var n = 0; n < 4; n++) {
        let q = clamp_load(pos * 2, BILINEAR_OFFSETS[n], p.render);
        sum += textureLoad(t_far, q, 0).x;
    }
    textureStore(w_far_mip1, pos, vec4<f32>(sum * 0.25, 0.0, 0.0, 0.0));
}

// ---- Shading change ----

const SET_SIZE: i32 = 5;
const SET_OFFSETS = array<vec2<i32>, 5>(vec2<i32>(0, 0), vec2<i32>(-1, 0), vec2<i32>(1, 0), vec2<i32>(0, -1), vec2<i32>(0, 1));

struct Set {
    v: array<f32, 5>,
}

fn compare_swap(s: ptr<function, Set>, i: u32, j: u32) {
    let lo = min((*s).v[i], (*s).v[j]);
    (*s).v[j] = max((*s).v[i], (*s).v[j]);
    (*s).v[i] = lo;
}

fn sort_set(s: ptr<function, Set>) {
    compare_swap(s, 0u, 3u);
    compare_swap(s, 1u, 4u);
    compare_swap(s, 0u, 2u);
    compare_swap(s, 1u, 3u);
    compare_swap(s, 0u, 1u);
    compare_swap(s, 2u, 4u);
    compare_swap(s, 1u, 2u);
    compare_swap(s, 3u, 4u);
    compare_swap(s, 2u, 3u);
}

fn minimum_difference(a_set: Set, b_set: Set) -> f32 {
    var s0 = a_set;
    var s1 = b_set;
    sort_set(&s0);
    sort_set(&s1);
    var min_diff = FP16_MAX - 1.0;
    var a = 0u;
    var b = 0u;
    let top = min(s0.v[4], s1.v[4]);
    if top > FP32_MIN {
        for (var i = 0; i < SET_SIZE && min_diff < FP16_MAX; i++) {
            var diff = s0.v[a] - s1.v[b];
            if abs(diff) > FP16_MIN {
                diff = sign(diff) * (1.0 - min_div_max(s0.v[a], s1.v[b]));
                if abs(diff) < abs(min_diff) {
                    min_diff = diff;
                }
                a += u32(s0.v[a] < s1.v[b]);
                // (AMD's code reads the advanced `a` here.)
                a = min(a, 4u);
                b += u32(s0.v[a] >= s1.v[b]);
                b = min(b, 4u);
            } else {
                min_diff = FP16_MAX;
            }
        }
    }
    return min_diff * f32(min_diff < (FP16_MAX - 1.0));
}

fn current_luma_set(uv: vec2<f32>) -> Set {
    let jittered = uv + p.jitter / vec2<f32>(p.render);
    let base = vec2<i32>(floor(jittered * vec2<f32>(p.render)));
    var s: Set;
    for (var i = 0; i < SET_SIZE; i++) {
        let q = clamp_load(base, SET_OFFSETS[i], p.render);
        s.v[i] = max(textureLoad(t_cur_luma, q, 0).x * p.exposure, EPS);
    }
    return s;
}

// How far the luma changed between the last picture and this one, by the samples round where
// this pixel was: signed, the smallest difference of two sorted sets.
fn luma_diff(uv: vec2<f32>, mv: vec2<f32>) -> f32 {
    let cur = current_luma_set(uv);
    let jittered = uv + p.prev_jitter / vec2<f32>(p.prev_render);
    let reprojected = jittered + mv;
    if !is_uv_inside(reprojected) {
        return 0.0;
    }
    let base = vec2<i32>(floor(reprojected * vec2<f32>(p.prev_render)));
    var prev: Set;
    for (var i = 0; i < SET_SIZE; i++) {
        let q = clamp_load(base, SET_OFFSETS[i], p.prev_render);
        prev.v[i] = max(textureLoad(t_prev_luma, q, 0).x * p.exposure, EPS);
    }
    return minimum_difference(cur, prev);
}

fn spd_source(pos: vec2<i32>) -> vec2<f32> {
    let q = clamp_load(pos, vec2<i32>(0), p.render);
    let mv = load_motion_dilated(q);
    let uv = (vec2<f32>(q) + 0.5) / vec2<f32>(p.render);
    let d = luma_diff(uv, mv);
    return vec2<f32>(d, select(0.0, sign(d), d != 0.0));
}

var<workgroup> spd_shared: array<vec2<f32>, 64>;

// The signed luma differences and the sum of their signs, at half the size, and averaged to a
// quarter and an eighth: the levels the shading change pass reads.
@compute @workgroup_size(8, 8)
fn shading_pyramid(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>, @builtin(workgroup_id) wid: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    let at = pos * 2;
    let value = (spd_source(at) + spd_source(at + vec2<i32>(1, 0)) + spd_source(at + vec2<i32>(0, 1)) + spd_source(at + vec2<i32>(1, 1))) * 0.25;
    let half_size = p.render / 2;
    if on_screen(pos, half_size) {
        textureStore(w_spd0, pos, vec4<f32>(value, 0.0, 0.0));
    }
    let me = lid.y * 8u + lid.x;
    spd_shared[me] = value;
    workgroupBarrier();
    var level1 = vec2<f32>(0.0);
    if lid.x < 4u && lid.y < 4u {
        let q = lid.y * 2u * 8u + lid.x * 2u;
        level1 = (spd_shared[q] + spd_shared[q + 1u] + spd_shared[q + 8u] + spd_shared[q + 9u]) * 0.25;
        let at1 = vec2<i32>(wid.xy * 4u + lid.xy);
        if on_screen(at1, half_size / 2) {
            textureStore(w_spd1, at1, vec4<f32>(level1, 0.0, 0.0));
        }
    }
    workgroupBarrier();
    if lid.x < 4u && lid.y < 4u {
        spd_shared[lid.y * 4u + lid.x] = level1;
    }
    workgroupBarrier();
    if lid.x < 2u && lid.y < 2u {
        let q = lid.y * 2u * 4u + lid.x * 2u;
        let level2 = (spd_shared[q] + spd_shared[q + 1u] + spd_shared[q + 4u] + spd_shared[q + 5u]) * 0.25;
        let at2 = vec2<i32>(wid.xy * 2u + lid.xy);
        if on_screen(at2, half_size / 4) {
            textureStore(w_spd2, at2, vec4<f32>(level2, 0.0, 0.0));
        }
    }
}

// Where a lot of the picture changed at once (light, not motion), at half the size.
@compute @workgroup_size(8, 8)
fn shading_change(@builtin(global_invocation_id) id: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    let size = p.render / 2;
    if !on_screen(pos, size) {
        return;
    }
    let uv = (vec2<f32>(pos) + 0.5) / vec2<f32>(size);
    let jittered = uv + p.jitter / vec2<f32>(p.render);
    let mip_uv = clamp_uv(jittered, size, size);
    var change = 0.0;
    for (var mip = 0; mip < 3; mip++) {
        let s = textureSampleLevel(t_spd, smp, mip_uv, f32(mip)).xy;
        let v = abs(s.x * s.y);
        if v > 0.0 {
            change = max(change, v);
        }
    }
    textureStore(w_shading, pos, vec4<f32>(saturate1(change), 0.0, 0.0, 0.0));
}

// ---- Reactivity: disocclusion, motion divergence, accumulation, locks ----

fn load_recon_depth(pos: vec2<i32>) -> f32 {
    return bitcast<f32>(atomicLoad(&recon[recon_index(pos)]));
}

fn compute_disocclusion(uv: vec2<f32>, mv_in: vec2<f32>, depth_view: f32) -> f32 {
    let nearest_m = min(depth_view * p.view_to_meters, FP16_MAX);
    var mv = mv_in;
    if velocity_4k(mv) <= recon_mv_threshold(nearest_m) {
        mv = vec2<f32>(0.0);
    }
    let b = bilinear_data(uv + mv, p.render);
    var disocclusion = 0.0;
    var weight_sum = 0.0;
    var potential = true;
    for (var i = 0; i < 4 && potential; i++) {
        let q = clamp_load(b.base, BILINEAR_OFFSETS[i], p.render);
        if on_screen(q, p.render) && b.w[i] > RECON_WEIGHT_MIN {
            let prev_depth = view_depth(load_recon_depth(q));
            let difference = depth_view - prev_depth;
            potential = potential && (difference > FP32_MIN);
            if potential {
                let half_width = length(vec2<f32>(p.render) * 0.5);
                let threshold = max(depth_view, prev_depth);
                let separation = 1.37e-05 * half_width * threshold;
                disocclusion += saturate1(separation / difference) * b.w[i];
                weight_sum += b.w[i];
            }
        }
    }
    if potential && weight_sum > 0.0 {
        return saturate1(1.0 - disocclusion / weight_sum);
    }
    return 0.0;
}

fn compute_motion_divergence(uv: vec2<f32>, mv: vec2<f32>, depth: f32) -> f32 {
    let at = vec2<i32>((uv + mv) * vec2<f32>(p.render));
    var reprojected_depth = 0.0;
    var reprojected_mv = vec2<f32>(0.0);
    // (Off the picture there is nothing: the reads are zero, as an image read outside gives.)
    if on_screen(at, p.render) {
        reprojected_depth = textureLoad(t_dil_depth, at, 0).x;
        reprojected_mv = textureLoad(t_dil_motion, at, 0).xy;
    }
    let reprojected_velocity = velocity_4k(reprojected_mv);
    let velocity = velocity_4k(mv);
    let nucleus_m = view_depth_m(reprojected_depth);
    let current_m = view_depth_m(depth);
    let distance_factor = min_div_max(nucleus_m, current_m);
    let velocity_factor = saturate1(velocity / 10.0);
    if velocity <= 0.0 {
        return 0.0;
    }
    return (1.0 - saturate1(reprojected_velocity / velocity)) * distance_factor * velocity_factor;
}

fn dilate_reactive(pos: vec2<i32>) -> f32 {
    var m = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            m = max(m, textureLoad(in_reactive, clamp_load(pos, vec2<i32>(x, y), p.render), 0).x);
        }
    }
    return m;
}

// Whether the pixel is a thin bright or dark line (a rope, a fence's wire), and how strongly:
// those are locked, as the detail the jitter reveals is not to be lost again.
fn thin_feature(pos: vec2<i32>) -> f32 {
    var s: array<f32, 9>;
    var luma_min = FP32_MAX;
    var luma_max = FP32_MIN;
    for (var n = 0; n < 9; n++) {
        let q = clamp_load(pos, THIN_OFFSETS[n], p.render);
        s[n] = textureLoad(t_cur_luma, q, 0).x * p.exposure;
        luma_min = min(luma_min, s[n]);
        luma_max = max(luma_max, s[n]);
    }
    if luma_max - luma_min <= 0.0 {
        return 0.0;
    }
    var dissimilar_min = FP32_MAX;
    var dissimilar_max = 0.0;
    var pattern = 1u;
    for (var n = 1; n < 9; n++) {
        let difference = abs(s[n] - s[0]) / (luma_max - luma_min);
        if difference < 0.9 {
            pattern |= 1u << u32(n);
        } else {
            dissimilar_min = min(dissimilar_min, s[n]);
            dissimilar_max = max(dissimilar_max, s[n]);
        }
    }
    let ridge = s[0] > dissimilar_max || s[0] < dissimilar_min;
    if !ridge {
        return 0.0;
    }
    let rejections = array<u32, 4>(
        (1u << 1u) | (1u << 2u) | (1u << 4u) | 1u,
        (1u << 2u) | (1u << 3u) | (1u << 5u) | 1u,
        (1u << 4u) | (1u << 6u) | (1u << 7u) | 1u,
        (1u << 5u) | (1u << 7u) | (1u << 8u) | 1u,
    );
    for (var i = 0; i < 4; i++) {
        if (pattern & rejections[i]) == rejections[i] {
            return 0.0;
        }
    }
    return 1.0 - luma_min / luma_max;
}

const THIN_OFFSETS = array<vec2<i32>, 9>(
    vec2<i32>(0, 0),
    vec2<i32>(-1, -1),
    vec2<i32>(0, -1),
    vec2<i32>(1, -1),
    vec2<i32>(-1, 0),
    vec2<i32>(1, 0),
    vec2<i32>(-1, 1),
    vec2<i32>(0, 1),
    vec2<i32>(1, 1),
);

@compute @workgroup_size(8, 8)
fn prepare_reactivity(@builtin(global_invocation_id) id: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    if !on_screen(pos, p.render) {
        return;
    }
    let uv = (vec2<f32>(pos) + 0.5) / vec2<f32>(p.render);
    let mv = load_motion_dilated(pos);
    let depth = textureLoad(t_dil_depth, pos, 0).x;
    let disocclusion = compute_disocclusion(uv, mv, view_depth(depth));
    // The jitter put back on, as the accumulate pass takes it off again.
    let shading_uv = clamp_uv(uv - p.jitter / vec2<f32>(p.render), p.render / 2, p.render / 2);
    let shading_sampled = saturate1(textureSampleLevel(t_shading, smp, shading_uv, 0.0).x);
    let shading = max(dilate_reactive(pos), shading_sampled);
    let reactive = compute_motion_divergence(uv, mv, depth);

    // The count of pictures this pixel has been followed for.
    let reprojected = uv + mv;
    var accumulation = 0.0;
    if is_uv_inside(reprojected) {
        let at = clamp_uv(reprojected, p.prev_render, p.prev_render);
        accumulation = saturate1(textureSampleLevel(t_accum_prev, smp, at, 0.0).x);
    }
    accumulation = mix(accumulation, 0.0, shading);
    accumulation = mix(accumulation, min(MIN_DISOCCLUSION_ACCUMULATION, accumulation), disocclusion);
    accumulation *= f32(round(accumulation * 100.0) > 1.0);
    textureStore(w_accum, pos, vec4<f32>(saturate1(accumulation + ACCUMULATION_ADDED), 0.0, 0.0, 0.0));
    textureStore(w_dil_react, pos, vec4<f32>(reactive, disocclusion, shading, accumulation));

    let strength = thin_feature(pos);
    if strength > 0.01 {
        let hr = hr_pos_from_lr(pos);
        if on_screen(hr, p.upscale) {
            textureStore(w_new_locks, hr, vec4<f32>(strength, 0.0, 0.0, 0.0));
        }
    }
}

// ---- Luma instability: pixels whose luma flickers from picture to picture ----

@compute @workgroup_size(8, 8)
fn luma_instability(@builtin(global_invocation_id) id: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    if !on_screen(pos, p.render) {
        return;
    }
    // (Here, a pass over the pixels drawn with room for one more image to write.)
    textureStore(w_prepared, pos, vec4<f32>(rgb_to_ycocg(load_color(pos) * p.exposure), 0.0));
    var history = vec4<f32>(0.0);
    var factor = 0.0;
    let mv = load_motion_dilated(pos);
    let uv = (vec2<f32>(pos) + 0.5) / vec2<f32>(p.render);
    let uv_cur = uv + p.jitter / vec2<f32>(p.render);
    let uv_prev = uv + p.prev_jitter / vec2<f32>(p.prev_render);
    let reprojected = uv_prev + mv;
    if is_uv_inside(reprojected) {
        let masks = textureSampleLevel(t_dil_react, smp, clamp_uv(uv_cur, p.render, p.render), 0.0);
        let reactive = saturate1(masks.x);
        let disocclusion = saturate1(masks.y);
        let shading = saturate1(masks.z);
        let accumulation = saturate1(masks.w);
        if accumulation > 0.9 {
            let luma = textureSampleLevel(t_cur_luma, smp, clamp_uv(uv_cur, p.render, p.render), 0.0).x * p.exposure;
            history = textureSampleLevel(t_luma_hist_prev, smp, clamp_uv(reprojected, p.prev_render, p.prev_render), 0.0) * p.exposure;

            // Whether the luma went to a value it had a few pictures ago: it goes back and forth.
            var instability = 0.0;
            let diff0 = luma - history[0];
            let similarity0 = min_div_max_or(luma, history[0], 1.0);
            var best = similarity0;
            if similarity0 < 1.0 {
                for (var i = 1; i < 4; i++) {
                    let diff1 = luma - history[i];
                    let similarity1 = min_div_max(luma, history[i]);
                    if sign(diff0) == sign(diff1) {
                        best = max(best, similarity1);
                    }
                }
                instability = f32(best > similarity0);
            }
            history = vec4<f32>(luma, history[0], history[1], history[2]) / p.exposure;
            factor = instability * f32(history[3] != 0.0);
            let velocity_weight = 1.0 - saturate1(velocity_4k(mv) / 20.0);
            factor *= velocity_weight * (1.0 - disocclusion) * (1.0 - reactive) * (1.0 - shading);
        }
    }
    textureStore(w_luma_hist, pos, history);
    textureStore(w_instab, pos, vec4<f32>(factor, 0.0, 0.0, 0.0));
}

// ---- Accumulate ----

fn lanczos2_approx_sq(x2_in: f32) -> f32 {
    let x2 = min(x2_in, 4.0);
    let a = (2.0 / 5.0) * x2 - 1.0;
    let b = (1.0 / 4.0) * x2 - 1.0;
    return ((25.0 / 16.0) * a * a - (25.0 / 16.0 - 1.0)) * (b * b);
}

fn history_load(pos: vec2<i32>, off: vec2<i32>, size: vec2<i32>) -> vec4<f32> {
    let q = clamp(pos + off, vec2<i32>(1), size - vec2<i32>(2));
    return textureLoad(t_hist_prev, q, 0);
}

// AMD's Lanczos 2 at the four taps -1-t, -t, 1-t and 2-t (t from 0 to 1), normalised:
// sin(πx) sin(πx/2) / (π²x²/2), with 1 where x is 0. At whole steps from t, sin(πx) is ±sin(πt)
// and sin(πx/2) is ±sin(πt/2) or ±cos(πt/2), so one sine and one cosine give all four, where each
// tap's own two sines were sixteen a pixel: a fifth of the accumulate pass on a Radeon 890M at its
// lower clock. (The same weights within float rounding: pictures within a level of 255.)
fn lanczos_weights(t: f32) -> vec4<f32> {
    let pi = 3.141592653589793;
    let s = sin(0.5 * pi * t);
    let c = cos(0.5 * pi * t);
    let s1 = 2.0 * s * c;
    let x = vec4<f32>(-1.0 - t, -t, 1.0 - t, 2.0 - t);
    let sines = vec4<f32>(-s1 * c, s1 * s, s1 * c, -s1 * s);
    let w = select(sines / (0.5 * pi * pi * x * x), vec4<f32>(1.0), abs(x) < vec4<f32>(EPS));
    return w / (w.x + w.y + w.z + w.w);
}

// The history at `uv`, read with a Lanczos filter over 4 by 4 pixels and kept within what the
// four nearest hold; its fourth channel is the lock.
fn history_sample(uv: vec2<f32>, size: vec2<i32>) -> vec4<f32> {
    var px = uv * vec2<f32>(size) - vec2<f32>(0.5);
    let frac = fract(px);
    px = clamp(px, vec2<f32>(0.0), vec2<f32>(size) - vec2<f32>(1.0));
    let base = vec2<i32>(floor(px));
    let wx = lanczos_weights(frac.x);
    let wy = lanczos_weights(frac.y);
    var rows: array<vec4<f32>, 4>;
    var lo = vec4<f32>(FP32_MAX);
    var hi = vec4<f32>(-FP32_MAX);
    for (var j = 0; j < 4; j++) {
        var row = vec4<f32>(0.0);
        for (var i = 0; i < 4; i++) {
            let c = history_load(base, vec2<i32>(i - 1, j - 1), size);
            row += wx[i] * c;
            if i >= 1 && i <= 2 && j >= 1 && j <= 2 {
                lo = min(lo, c);
                hi = max(hi, c);
            }
        }
        rows[j] = row;
    }
    let out = rows[0] * wy.x + rows[1] * wy.y + rows[2] * wy.z + rows[3] * wy.w;
    return clamp(out, lo, hi);
}

// (Decoded once a pixel drawn, not once for each of the nine output pixels' reads of it: decoding
// the signal's gamma on each read cost 6 ms a picture at 3024x1896 on an Apple M5 Pro, of the 9
// that the pass took.)
fn prepared_color(pos: vec2<i32>) -> vec3<f32> {
    return textureLoad(t_prepared, pos, 0).xyz;
}

struct Box {
    center: vec3<f32>,
    vec: vec3<f32>,
    lo: vec3<f32>,
    hi: vec3<f32>,
    weight: f32,
}

@compute @workgroup_size(8, 8)
fn accumulate(@builtin(global_invocation_id) id: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    if !on_screen(pos, p.upscale) {
        return;
    }
    let up = vec2<f32>(p.upscale);
    let rs = vec2<f32>(p.render);
    let hr_uv = (vec2<f32>(pos) + 0.5) / up;
    let lr_uv_jittered = hr_uv + p.jitter / rs;
    let lr_uv_hw = clamp_uv(lr_uv_jittered, p.render, p.render);
    let mv_at = clamp(vec2<i32>(hr_uv * rs), vec2<i32>(0), p.render - vec2<i32>(1));
    let mv = load_motion_dilated(mv_at);
    let velocity = velocity_4k(mv);
    let reprojected_uv = hr_uv + mv;
    let existing = is_uv_inside(reprojected_uv);

    let instability = textureSampleLevel(t_instab, smp, clamp_uv(hr_uv, p.render, p.render), 0.0).x;
    let far_uv = clamp_uv(lr_uv_jittered, p.render / 2, p.render / 2);
    let farthest_m = textureSampleLevel(t_far_mip1, smp, far_uv, 0.0).x;
    let is_new = !existing || p.frame_index == 0.0;
    let masks = textureSampleLevel(t_dil_react, smp, lr_uv_hw, 0.0);
    let reactive = saturate1(masks.x);
    let disocclusion = saturate1(masks.y);
    let shading = saturate1(masks.z);
    var accumulation = saturate1(masks.w);
    accumulation *= f32(round(accumulation * 100.0) > 1.0);

    var history_color = vec3<f32>(0.0);
    var lock = 0.0;
    if existing && !is_new {
        let h = history_sample(reprojected_uv, p.prev_upscale);
        history_color = rgb_to_ycocg(h.rgb * p.exposure);
        lock = h.w;
    }

    // Locks: thin detail found is kept for as long as it stays where it is.
    lock *= f32(!is_new);
    let decrease_factor = max(saturate1(shading), max(reactive, disocclusion));
    lock = max(0.0, lock - decrease_factor * LOCK_MAX);
    let lock_contribution = saturate1(saturate1(lock - LOCK_THRESHOLD) * (LOCK_MAX - LOCK_THRESHOLD));
    let new_lock = textureLoad(t_new_locks, pos, 0).x * (1.0 - reactive);
    lock = max(0.0, min(lock + new_lock, LOCK_MAX));
    lock = max(0.0, lock - (0.1 / p.jitter_phases) * (1.0 - decrease_factor));
    lock *= f32(is_uv_inside(hr_uv - mv));

    // How much of the history to keep.
    var history_weight = min(accumulation, mix(accumulation, 0.15, saturate1(max(0.0, velocity / 0.5))));

    // Upsample: the nine nearest pixels drawn, each by a Lanczos weight of how far it is from
    // the output pixel's centre, and the box of colours they span.
    let dst = vec2<f32>(pos) + 0.5;
    let src_out = dst * (rs / up);
    let src_in = vec2<i32>(floor(src_out));
    let unjittered = vec2<f32>(src_in) + 0.5 - p.jitter;
    let base_offset = unjittered - src_out;
    let flip_col = unjittered.x > src_out.x;
    let flip_row = unjittered.y > src_out.y;
    let offset_tl = vec2<i32>(select(-1, -2, flip_col), select(-1, -2, flip_row));
    let initial = accumulation == 0.0;

    var samples: array<vec3<f32>, 9>;
    for (var row = 0; row < 3; row++) {
        for (var col = 0; col < 3; col++) {
            let cr = vec2<i32>(select(col, 3 - col, flip_col), select(row, 3 - row, flip_row));
            let q = clamp_load(src_in + offset_tl + cr, vec2<i32>(0), p.render);
            samples[row * 3 + col] = prepared_color(q);
        }
    }
    let kernel_max = min(1.99, 1.0 + (1.0 / (rs.x / up.x) - 1.0));
    let kernel_min = max(1.0, (1.0 + kernel_max) * 0.3);
    let kernel_weight = min(1.0 - disocclusion * 0.5, min(1.0 - shading, saturate1(history_weight * 5.0)));
    let kernel = mix(kernel_min, kernel_max, kernel_weight);

    var up_color = vec3<f32>(0.0);
    var up_weight = 0.0;
    var box: Box;
    for (var row = 0; row < 3; row++) {
        for (var col = 0; col < 3; col++) {
            let cr = vec2<i32>(select(col, 3 - col, flip_col), select(row, 3 - row, flip_row));
            let off = vec2<f32>(offset_tl + cr);
            let sample_offset = base_offset + off;
            let q = src_in + offset_tl + cr;
            let on = f32(on_screen(q, p.render));
            let s = samples[row * 3 + col];
            if !initial {
                let biased = sample_offset * kernel;
                let w = on * lanczos2_approx_sq(dot(biased, biased));
                up_color += s * w;
                up_weight += w;
            }
            let bw = exp(-2.3 * dot(sample_offset, sample_offset)) * on;
            let ws = s * bw;
            if row == 0 && col == 0 {
                box.lo = s;
                box.hi = s;
                box.center = ws;
                box.vec = s * ws;
                box.weight = bw;
            } else {
                box.lo = min(box.lo, s);
                box.hi = max(box.hi, s);
                box.center += ws;
                box.vec += s * ws;
                box.weight += bw;
            }
        }
    }
    box.weight = select(1.0, box.weight, abs(box.weight) > FP32_MIN);
    box.center /= box.weight;
    box.vec /= box.weight;
    box.vec = sqrt(abs(box.vec - box.center * box.center));

    up_weight *= f32(up_weight > EPS);
    if up_weight > EPS {
        up_color /= up_weight;
        up_weight *= AVERAGE_LANCZOS_WEIGHT;
        up_color = clamp(up_color, box.lo, box.hi);
    }
    if initial {
        up_color = box.center;
        up_weight = 1.0;
        history_weight = 0.0;
    }

    // Keep the history within the box of the colours drawn, the less the more it is trusted.
    let velocity_factor = saturate1(velocity / 20.0);
    let distance_factor = saturate1(0.75 - farthest_m / 20.0);
    let accumulation_factor = 1.0 - accumulation;
    let reactive_factor = pow(reactive, 0.5);
    let box_scale_t = max(velocity_factor, max(distance_factor, max(accumulation_factor, max(reactive_factor, shading))));
    let box_scale = mix(3.0, 1.0, box_scale_t);
    let scaled = box.vec * vec3<f32>(1.7, 1.0, 1.0) * box_scale;
    let clamped = max(scaled, vec3<f32>(1.193e-7));
    let transformed = (history_color - box.center) / clamped;
    if length(transformed) > 1.0 {
        let on_box = normalize(transformed) * scaled + box.center;
        let contribution = max(instability, lock_contribution) * accumulation * (1.0 - disocclusion);
        history_color = mix(on_box, history_color, saturate1(contribution));
    }

    // Blend this picture in.
    history_weight *= f32(history_weight > FP16_MIN);
    history_weight = max(EPS, history_weight + up_weight);
    let alpha = saturate1(up_weight / history_weight);
    history_color = mix(history_color, up_color, alpha);
    var color = ycocg_to_rgb(history_color) / p.exposure;
    color = max(color, vec3<f32>(0.0));
    textureStore(w_hist, pos, vec4<f32>(color, lock));
    var shown = color;
    if (p.flags & FLAG_ENCODED) != 0u {
        shown = linear_to_srgb(color);
    }
    textureStore(w_out, pos, vec4<f32>(shown, 1.0));
}

// ---- RCAS (FSR 1's robust contrast adaptive sharpening), over the history ----

fn rcas_load(pos: vec2<i32>) -> vec3<f32> {
    return textureLoad(t_hist_now, clamp_load(pos, vec2<i32>(0), p.upscale), 0).rgb * p.exposure;
}

@compute @workgroup_size(8, 8)
fn rcas(@builtin(global_invocation_id) id: vec3<u32>) {
    let pos = vec2<i32>(id.xy);
    if !on_screen(pos, p.upscale) {
        return;
    }
    let b = rcas_load(pos + vec2<i32>(0, -1));
    let d = rcas_load(pos + vec2<i32>(-1, 0));
    let e = rcas_load(pos);
    let f = rcas_load(pos + vec2<i32>(1, 0));
    let h = rcas_load(pos + vec2<i32>(0, 1));
    let bl = b.b * 0.5 + (b.r * 0.5 + b.g);
    let dl = d.b * 0.5 + (d.r * 0.5 + d.g);
    let el = e.b * 0.5 + (e.r * 0.5 + e.g);
    let fl = f.b * 0.5 + (f.r * 0.5 + f.g);
    let hl = h.b * 0.5 + (h.r * 0.5 + h.g);
    // Noise detection: how little the four round it agree with the centre.
    var nz = 0.25 * bl + 0.25 * dl + 0.25 * fl + 0.25 * hl - el;
    let range = max(max(max(bl, dl), max(el, fl)), hl) - min(min(min(bl, dl), min(el, fl)), hl);
    nz = saturate1(abs(nz) * (1.0 / max(range, 1e-20)));
    nz = -0.5 * nz + 1.0;
    let mn4 = min(min(min(b, d), f), h);
    let mx4 = max(max(max(b, d), f), h);
    let hit_min = mn4 / max(4.0 * mx4, vec3<f32>(1e-20));
    let hit_max = (vec3<f32>(1.0) - mx4) / min(4.0 * mn4 - vec3<f32>(4.0), vec3<f32>(-1e-20));
    let lobe_rgb = max(-hit_min, hit_max);
    let limit = 0.25 - (1.0 / 16.0);
    var lobe = max(-limit, min(max(lobe_rgb.r, max(lobe_rgb.g, lobe_rgb.b)), 0.0)) * p.sharp;
    lobe *= nz;
    let rcp = 1.0 / (4.0 * lobe + 1.0);
    var color = (lobe * b + lobe * d + lobe * h + lobe * f + e) * rcp;
    color = max(color / p.exposure, vec3<f32>(0.0));
    if (p.flags & FLAG_ENCODED) != 0u {
        color = linear_to_srgb(color);
    }
    textureStore(w_out, pos, vec4<f32>(color, 1.0));
}
