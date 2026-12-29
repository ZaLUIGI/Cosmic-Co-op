// The finished picture on its way to the window, when a plain copy will not do: with HDR on,
// or when it is to be sharpened.
//
// The picture is the game's display signal: gamma-encoded colours with white at 1. An HDR
// render target holds it divided down (`in_scale` brings it back) so that it can pass white
// where the game adds light to light. Here it is scaled to its place in the window, sharpened
// if asked, and with HDR turned into light in two ways: the world (the 3D scene) by the midpoint,
// with its brightest colours raised and everything eased into the screen's peak; the game's own
// interface (its HUD, menus, text, fades), which the renderer marks in a coverage buffer, as an
// SDR screen shows it with white at paper white. Then it is encoded as the swapchain wants it
// (HDR10: PQ in BT.2020 primaries; scRGB: linear, 1 for each 80 nits). The port's interface
// (the settings menu, the FPS counter) is drawn beforehand into a layer of its own, as the SDR
// picture it always was, and laid over the game here in the signal's own units, so it looks as
// it does without HDR and its white is paper white.
//
// `crates/render/src/hdr.rs` has the same arithmetic, for tests and for checking dumps.

struct Present {
    // The picture's region of the source, in texture coordinates: left, top, right, bottom.
    src: vec4<f32>,
    // Where it goes on the target, in pixels: left, top, right, bottom. Outside is black.
    dst: vec4<f32>,
    // What the source's colour is multiplied by to give the signal.
    in_scale: f32,
    // Bits 0-1: what is written (0: the signal as it is, cut off at white; 1: HDR10; 2: scRGB).
    // Bit 2: the port's interface layer is laid over the picture. Bit 3: the coverage buffer
    // says where the game's interface is. Bits 4-7: dither for a signal of this many bits a
    // channel (0: none). Bits 8 and 9: test patches 0 and 1 are shown; bits 10 and 11: a patch's
    // levels are signal values (1 = white) shown as the world is, not nits. Bit 12: the whole
    // picture is the game's interface (it drew no world). Bit 13 (`SB4_HDR_DEBUG=hud`): the
    // interface is tinted magenta, as much as it covers. Bit 14: patch 1's rectangle shows the
    // picture as without HDR instead. Bits 16-23: the shadows setting in hundredths, plus 64.
    mode: u32,
    // The settings, worked out (see `hdr::Tone`): the peak, paper white and the world's white in
    // nits, the highlights' strength, where the easing into the peak begins (nits), and the
    // added saturation (0 to 1).
    peak: f32,
    paper: f32,
    world: f32,
    strength: f32,
    knee: f32,
    saturation: f32,
    // Sharpening, 0 (none) to 1.
    sharpen: f32,
    // The coverage buffer (a word for each 2 by 2 pixels): words a row, and the picture's place in
    // the render target (x and y, then width and height, in pixels, 16 bits each).
    cover_stride: u32,
    cover_origin: u32,
    cover_size: u32,
    // Test patches for the HDR calibration: each a rectangle of the target in pixels (left and
    // top, then right and bottom, 16 bits each), inside which the interface layer's brightness
    // (0 to 1) picks a level between the patch's two.
    patch0: vec2<u32>,
    patch1: vec2<u32>,
    // Patch 0's level for black and for white, then patch 1's.
    levels: vec4<f32>,
    // The picture whose marks in the coverage buffer count (see `uber.wgsl`'s `hud_cover`).
    cover_tag: u32,
    // The peak as PQ says it.
    peak_code: f32,
    // How far around its own place in the render target (in pixels there) what a pixel shows was
    // read from (see `cover_reach` in `renderer.rs`).
    cover_reach: vec2<f32>,
}

var<immediate> present: Present;

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var interface_layer: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
// How much of each render-target pixel the game's interface covers: the picture it was marked
// for, and 0 to 255 (see `uber.wgsl`'s `hud_cover`).
@group(0) @binding(3) var<storage, read> cover: array<u32>;

struct Varyings {
    @builtin(position) position: vec4<f32>,
}

// One triangle covering the target.
@vertex
fn vs_present(@builtin(vertex_index) i: u32) -> Varyings {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: Varyings;
    out.position = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    return out;
}

const GAMMA: f32 = 2.2;
const HEADROOM: f32 = 8.0;
const LUMA: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);
const HIGHLIGHTS_FROM: f32 = 0.5;
const HIGHLIGHT_CHANNEL: f32 = 0.75;
const SHADOWS_TO: f32 = 0.1;

fn texel() -> vec2<f32> {
    return 1.0 / vec2<f32>(textureDimensions(picture));
}

// The signal at `uv`, kept inside the picture's region (the framebuffer holds other things
// beside the picture).
fn signal_at(uv: vec2<f32>) -> vec3<f32> {
    let half = 0.5 * texel();
    let at = clamp(uv, present.src.xy + half, present.src.zw - half);
    return textureSampleLevel(picture, smp, at, 0.0).rgb * present.in_scale;
}

// Contrast-adaptive sharpening (after AMD's FidelityFX CAS): the pixel against its four
// neighbours, less where the neighbourhood already has contrast, so edges do not ring and flat
// areas do not grain. Worked out on the signal up to white; what is over white is put back as
// it was.
fn sharpened(uv: vec2<f32>, step: vec2<f32>) -> vec3<f32> {
    let e = signal_at(uv);
    let b = signal_at(uv + vec2<f32>(0.0, -step.y));
    let d = signal_at(uv + vec2<f32>(-step.x, 0.0));
    let f = signal_at(uv + vec2<f32>(step.x, 0.0));
    let h = signal_at(uv + vec2<f32>(0.0, step.y));
    let one = vec3<f32>(1.0);
    let e1 = min(e, one);
    let b1 = min(b, one);
    let d1 = min(d, one);
    let f1 = min(f, one);
    let h1 = min(h, one);
    let lowest = min(min(min(b1, d1), min(f1, h1)), e1);
    let highest = max(max(max(b1, d1), max(f1, h1)), e1);
    let room = clamp(min(lowest, 2.0 - highest) / max(highest, vec3<f32>(1.0 / 1024.0)), vec3<f32>(0.0), one);
    // CAS's own range, from its least sharpening to its most; the first quarter of the setting
    // fades in from none, so that a little is a little.
    let w = sqrt(room) * (-1.0 / mix(8.0, 5.0, present.sharpen)) * min(present.sharpen * 4.0, 1.0);
    let sharp = clamp((b1 * w + d1 * w + f1 * w + h1 * w + e1) / (1.0 + 4.0 * w), vec3<f32>(0.0), one);
    return sharp + (e - e1);
}

// No light where the signal is not a number or below 0.
fn sane(v: vec3<f32>) -> vec3<f32> {
    return select(max(v, vec3<f32>(0.0)), vec3<f32>(0.0), v != v);
}

// The world's luminance (1 = white) with its highlights raised (`Tone::expand`).
fn expand(y: f32) -> f32 {
    let q = present.strength;
    if (y <= HIGHLIGHTS_FROM) {
        return y;
    }
    if (y <= 1.0) {
        let d = y - HIGHLIGHTS_FROM;
        return y + q * d * d;
    }
    return y + q * 0.25 + q * (y - 1.0);
}

// The brightest channel eased into the peak (`Tone::ease`).
fn ease(n: f32) -> f32 {
    let knee = present.knee;
    if (n <= knee) {
        return n;
    }
    let room = present.peak - knee;
    return min(knee + room * (1.0 - exp(-(n - knee) / room)), present.peak);
}

// The shadows setting, -0.5 to 0.5 (mode bits 16-23: hundredths, 64 for none).
fn shadows() -> f32 {
    return f32(i32((present.mode >> 16u) & 0xFFu) - 64) / 100.0;
}

// The world's luminance with the shadows setting (`Tone::toe`).
fn toe(y: f32, s: f32) -> f32 {
    let x = y / SHADOWS_TO;
    let w = (1.0 - x) * (1.0 - x);
    return y * (1.0 + w * (pow(x, -s) - 1.0));
}

// The world's light for a signal, in nits a channel (BT.709 primaries) (`Tone::world`).
fn world_nits(signal: vec3<f32>) -> vec3<f32> {
    var c = pow(min(sane(signal), vec3<f32>(HEADROOM)), vec3<f32>(GAMMA));
    if (present.saturation > 0.0) {
        let y = dot(c, LUMA);
        let least = min(c.r, min(c.g, c.b));
        var f = 1.0 + 0.5 * present.saturation;
        if (least < y) {
            f = min(f, y / (y - least));
        }
        c = max(vec3<f32>(y) + f * (c - vec3<f32>(y)), vec3<f32>(0.0));
    }
    let s = shadows();
    if (s != 0.0) {
        let y = dot(c, LUMA);
        if (y > 0.0 && y < SHADOWS_TO) {
            c = c * (toe(y, s) / y);
        }
    }
    // (`highlight_key`: deep colours are raised by their brightest channel.)
    let y = max(dot(c, LUMA), HIGHLIGHT_CHANNEL * max(c.r, max(c.g, c.b)));
    var gain = 1.0;
    if (y > 1e-6) {
        gain = expand(y) / y;
    }
    let n = c * (gain * present.world);
    let most = max(n.r, max(n.g, n.b));
    if (most > present.knee) {
        return min(n * (ease(most) / most), vec3<f32>(present.peak));
    }
    return n;
}

// The game's interface's light for a signal: white at paper white (`Tone::interface`).
fn interface_nits(signal: vec3<f32>) -> vec3<f32> {
    return pow(min(sane(signal), vec3<f32>(1.0)), vec3<f32>(GAMMA)) * present.paper;
}

// The interface's mark in one word of its coverage, 0 to 255: none if it is another picture's.
fn cover_word(at: vec2<i32>) -> u32 {
    let word = cover[min(u32(at.y) * present.cover_stride + u32(at.x), arrayLength(&cover) - 1u)];
    return select(0u, word & 0xFFu, word >> 8u == present.cover_tag);
}

// How much of the picture at target pixel `p` the game's interface covers, 0 to 1: the most of
// every render-target pixel what is shown there was read from, so that the interface's edges are
// never raised. That is one pixel, unless the picture is scaled, sharpened, mixed or upscaled.
fn cover_at(p: vec2<f32>) -> f32 {
    if ((present.mode & 0x1000u) != 0u) {
        return 1.0;
    }
    if ((present.mode & 8u) == 0u) {
        return 0.0;
    }
    let origin = vec2<i32>(i32(present.cover_origin & 0xFFFFu), i32(present.cover_origin >> 16u));
    let size = vec2<i32>(i32(present.cover_size & 0xFFFFu), i32(present.cover_size >> 16u));
    // Render-target pixels for each of the window's.
    let scale = vec2<f32>(size) / (present.dst.zw - present.dst.xy);
    let at = vec2<f32>(origin) + (p - present.dst.xy) * scale;
    let reach = present.cover_reach;
    let last = origin + max(size, vec2<i32>(1)) - 1;
    let from_word = clamp(vec2<i32>(floor(at - reach)), origin, last) >> vec2<u32>(1u);
    let to_word = clamp(vec2<i32>(floor(at + reach)), origin, last) >> vec2<u32>(1u);
    var most = 0u;
    for (var y = from_word.y; y <= to_word.y; y++) {
        for (var x = from_word.x; x <= to_word.x; x++) {
            most = max(most, cover_word(vec2<i32>(x, y)));
        }
    }
    return f32(most) / 255.0;
}

fn pq(nits: vec3<f32>) -> vec3<f32> {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let y = pow(clamp(nits / 10000.0, vec3<f32>(0.0), vec3<f32>(1.0)), vec3<f32>(m1));
    return pow((c1 + c2 * y) / (1.0 + c3 * y), vec3<f32>(m2));
}

fn bt2020(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        dot(rgb, vec3<f32>(0.627404, 0.329283, 0.043313)),
        dot(rgb, vec3<f32>(0.069097, 0.919540, 0.011362)),
        dot(rgb, vec3<f32>(0.016391, 0.088013, 0.895595)),
    );
}

// Jimenez's interleaved gradient noise, 0 to 1.
fn noise(at: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(0.06711056 * at.x + 0.00583715 * at.y));
}

fn inside(p: vec2<f32>, r: vec4<f32>) -> bool {
    return p.x >= r.x && p.y >= r.y && p.x < r.z && p.y < r.w;
}

fn rect(r: vec2<u32>) -> vec4<f32> {
    return vec4<f32>(f32(r.x & 0xFFFFu), f32(r.x >> 16u), f32(r.y & 0xFFFFu), f32(r.y >> 16u));
}

// A calibration patch's light for the interface layer's brightness `b` (0 to 1) between its
// levels `low` and `high`: nits, or signals shown as the world is.
fn patch_nits(low: f32, high: f32, b: f32, signal: bool) -> vec3<f32> {
    let level = mix(low, high, b);
    if (signal) {
        return world_nits(vec3<f32>(level));
    }
    return vec3<f32>(level);
}

@fragment
fn fs_present(in: Varyings) -> @location(0) vec4<f32> {
    let p = in.position.xy;
    let kind = present.mode & 3u;
    var signal = vec3<f32>(0.0);
    var shown = false;
    if (inside(p, present.dst)) {
        shown = true;
        let size = present.dst.zw - present.dst.xy;
        let span = present.src.zw - present.src.xy;
        let uv = present.src.xy + (p - present.dst.xy) / size * span;
        if (present.sharpen > 0.0) {
            // Neighbours a pixel of the window away, or a texel of the picture where that is more.
            signal = sharpened(uv, max(texel(), span / size));
        } else {
            signal = signal_at(uv);
        }
    }
    var out = vec3<f32>(0.0);
    var patched = false;
    if (kind == 0u) {
        out = clamp(signal, vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        var nits = vec3<f32>(0.0);
        if (shown) {
            // (Most of a picture is all world, or all interface: only what is shown is worked out.)
            var c = cover_at(p);
            // Bit 14: inside patch 1's rectangle the picture is shown as without HDR (all of it
            // as the interface is: white at paper white), to compare.
            if ((present.mode & 0x4000u) != 0u && inside(p, rect(present.patch1))) {
                c = 1.0;
            }
            if (c < 1.0) {
                nits = world_nits(signal);
            }
            if (c > 0.0) {
                nits = mix(nits, interface_nits(signal), c);
            }
            if ((present.mode & 0x2000u) != 0u) {
                nits = mix(nits, vec3<f32>(present.paper, 0.0, present.paper), 0.6 * c);
            }
        }
        if ((present.mode & 4u) != 0u) {
            // The port's interface, premultiplied, over the picture, both as signals (the light
            // under it can be brighter than paper white; the mix never passes the brighter of
            // the two).
            let ui = textureLoad(interface_layer, vec2<i32>(p), 0);
            if (ui.a > 0.0) {
                let under = pow(nits / present.paper, vec3<f32>(1.0 / GAMMA));
                let mixed = ui.rgb + under * (1.0 - ui.a);
                nits = pow(max(mixed, vec3<f32>(0.0)), vec3<f32>(GAMMA)) * present.paper;
            }
            // The calibration's test patches: the layer's brightness picks the level.
            let b = max(ui.r, max(ui.g, ui.b));
            if ((present.mode & 0x100u) != 0u && inside(p, rect(present.patch0))) {
                nits = patch_nits(present.levels.x, present.levels.y, b, (present.mode & 0x400u) != 0u);
                patched = true;
            }
            if ((present.mode & 0x200u) != 0u && inside(p, rect(present.patch1))) {
                nits = patch_nits(present.levels.z, present.levels.w, b, (present.mode & 0x800u) != 0u);
                patched = true;
            }
        }
        if (kind == 1u) {
            out = pq(bt2020(nits));
        } else if (patched) {
            out = nits / 80.0;
        } else {
            out = min(nits, vec3<f32>(present.peak)) / 80.0;
        }
    }
    // Dithered: noise of a step either way, less where a channel is nearer black than half a
    // step, so it never goes below black and so adds no light on average there (black, the bars
    // beside the picture among it, stays black).
    let bits = (present.mode >> 4u) & 15u;
    if (bits != 0u) {
        let lsb = 1.0 / f32((1u << bits) - 1u);
        out = out + (noise(p) - 0.5) * lsb * min(out * (2.0 / lsb), vec3<f32>(1.0));
    }
    // Nothing past the peak, not even by the dither (but a patch that is to be).
    if (kind == 1u && !patched) {
        out = min(out, vec3<f32>(present.peak_code));
    }
    return vec4<f32>(out, 1.0);
}
