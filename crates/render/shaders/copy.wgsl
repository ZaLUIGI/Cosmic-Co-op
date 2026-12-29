// Framebuffer copies to textures.
//
// On the Wii a copy writes a framebuffer region to RAM in a texture format, and the game draws
// with it later as a texture. Here the copy stays on the GPU: one pass per copy turns the
// region into the RGBA texture the game will read back, through the copy format's precision and
// layout (as the texture format it is stored in decodes it).

struct Copy {
    // Source region in normalized framebuffer coordinates: left, top, right, bottom.
    source: vec4<f32>,
    // Copy format, 0–12.
    format: u32,
    // Bit 0: intensity formats take luma (the Y of YUV) rather than red.
    // Bit 1: the framebuffer has no alpha channel, so alpha reads as opaque.
    // Bits 2 and 3: the copy filter takes the first line for the line above it, and the last
    // for the line below it, instead of what the framebuffer holds there.
    // Bits 4 and 5: a display copy's gamma (0: 1.0, 1: 1.7, 2 and 3: 2.2).
    // Bit 6: a display copy whose lines are not mixed: the weights of the lines above and
    // below go to the line itself, so the picture is as bright as the filter makes it and as
    // sharp as it was drawn.
    // Bits 8-11 and 12-15: where not 0, each texel is the average of this many places across
    // and down, spread evenly over it.
    flags: u32,
    // The copy filter: how much of the line above (bits 0-7), of the line itself (8-15) and of
    // the line below (16-23) goes into each line, in 64ths.
    weights: u32,
    // One framebuffer line, in the units of `source`'s y.
    line: f32,
    // The first and last line the filter may read (their middles, in the same units), where
    // it is kept to the copy.
    rows: vec2<f32>,
    // With an HDR render target, whose colour channels hold the signal divided down to leave
    // room above white: what the source's colour is multiplied by to read the signal (0: the
    // source is an ordinary picture), and what the copy's colour is multiplied by to store it.
    in_scale: f32,
    out_scale: f32,
    // How much of the source one texel covers, in the same units.
    texel: vec2<f32>,
    // VR's comfort vignette on a display copy: how strong (0: none), and the middle it darkens
    // away from, across and down the copied region (in 65535ths, packed 16 bits each).
    vignette: f32,
    vignette_middle: u32,
    // How much of a display copy's picture is shown: 1, all of it; less as VR's picture goes to
    // black and comes back (see `Fade` in `vr.rs`).
    fade: f32,
}

var<immediate> copy: Copy;

@group(0) @binding(0) var efb_color: texture_2d<f32>;
@group(0) @binding(1) var efb_depth: texture_depth_2d;
@group(0) @binding(2) var smp: sampler;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// One triangle covering the target.
@vertex
fn vs_copy(@builtin(vertex_index) i: u32) -> Varyings {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: Varyings;
    out.position = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    out.uv = mix(copy.source.xy, copy.source.zw, p);
    return out;
}

fn expand3(v: u32) -> u32 {
    return (v << 5u) | (v << 2u) | (v >> 1u);
}

fn expand4(v: u32) -> u32 {
    return v * 17u;
}

fn expand5(v: u32) -> u32 {
    return (v << 3u) | (v >> 2u);
}

fn expand6(v: u32) -> u32 {
    return (v << 2u) | (v >> 4u);
}

// What reading the copy back gives for a source pixel `c` (0–255 per channel). For depth, c
// holds the 24-bit depth's high, middle and low bytes.
fn encode(c: vec4<u32>, depth: bool) -> vec4<f32> {
    var i = c.r;
    if (!depth && (copy.flags & 1u) != 0u) {
        i = u32(clamp(round(dot(vec3<f32>(c.rgb), vec3<f32>(0.257, 0.504, 0.098)) + 16.0), 0.0, 255.0));
    }
    var o: vec4<u32>;
    switch copy.format {
        // 4- and 8-bit intensity (depth: the top 4 or 8 bits).
        case 0u: { o = vec4<u32>(expand4(i >> 4u)); }
        case 1u: { o = vec4<u32>(i); }
        case 2u: {
            let l = expand4(i >> 4u);
            o = vec4<u32>(l, l, l, expand4(c.a >> 4u));
        }
        // Intensity and alpha, read as IA8. Depth: the high byte, with alpha 255 (16-bit depth
        // is format 11; this one is not, despite its old "Z16" name).
        case 3u: { o = vec4<u32>(i, i, i, c.a); }
        case 4u: { o = vec4<u32>(expand5(c.r >> 3u), expand6(c.g >> 2u), expand5(c.b >> 3u), 255u); }
        case 5u: {
            // RGB5A3: opaque pixels keep 5 bits a channel, others 4 and 3 bits of alpha.
            if (c.a >= 224u) {
                o = vec4<u32>(expand5(c.r >> 3u), expand5(c.g >> 3u), expand5(c.b >> 3u), 255u);
            } else {
                o = vec4<u32>(expand4(c.r >> 4u), expand4(c.g >> 4u), expand4(c.b >> 4u), expand3(c.a >> 5u));
            }
        }
        case 7u: { o = vec4<u32>(c.a); }
        case 8u: { o = vec4<u32>(c.r); }
        case 9u: { o = vec4<u32>(c.g); }
        case 10u: { o = vec4<u32>(c.b); }
        // Two channels, read as IA8: the first as intensity, the second as alpha. (In RAM the
        // second comes first, where IA8 keeps its alpha.) Depth: RG8 gives the high byte as
        // intensity and the middle byte as alpha, which effects combine into a 16-bit depth
        // with an indirect matrix; GB8 the middle and low bytes.
        case 11u: { o = vec4<u32>(c.r, c.r, c.r, c.g); }
        case 12u: { o = vec4<u32>(c.g, c.g, c.g, c.b); }
        default: { o = c; }
    }
    return vec4<f32>(o) / 255.0;
}

// The copy filter. Each line copied is a weighted sum of the line above it, itself and the
// line below it, the weights in 64ths, worked out in the hardware's integers: a channel is
// (above * a + itself * b + below * c) / 64, rounded down and held at 255. Colour and depth
// copies are both filtered, depth as its three bytes, and alpha is left as it is. The SDK's "no
// filter" is 0, 64, 0, which leaves a line as it is. (From Dolphin, which has the behaviour from
// hardware tests.)

fn filter_weights() -> vec3<u32> {
    return vec3<u32>(copy.weights & 255u, (copy.weights >> 8u) & 255u, (copy.weights >> 16u) & 255u);
}

fn filtered(above: vec3<u32>, at: vec3<u32>, below: vec3<u32>) -> vec3<u32> {
    let w = filter_weights();
    return min((above * w.x + at * w.y + below * w.z) >> vec3<u32>(6u), vec3<u32>(255u));
}

// Where the filter reads the line `lines` away from `y` (-1 or 1): that far up or down. When
// the copy says so, the line above its first line is the first line again and the line below
// its last the last: a place beyond the middle of that line is read at `y` or at that middle,
// whichever is nearer it, which at the console's resolution is that line itself, also for a
// half-size copy, whose `y` lies between two lines. Otherwise the framebuffer beyond the copy
// is read, and its own first and last line stand in for what lies beyond them (the hardware
// reads garbage there).
fn filter_row(y: f32, lines: f32) -> f32 {
    let to = y + lines * copy.line;
    if (lines < 0.0 && (copy.flags & 4u) != 0u && to < copy.rows.x) {
        return min(y, copy.rows.x);
    }
    if (lines > 0.0 && (copy.flags & 8u) != 0u && to > copy.rows.y) {
        return max(y, copy.rows.y);
    }
    return to;
}

// The framebuffer's signal at `uv`: its colour, which an HDR render target holds divided down.
fn sample_signal(uv: vec2<f32>) -> vec4<f32> {
    var c = textureSampleLevel(efb_color, smp, uv, 0.0);
    if (copy.in_scale != 0.0) {
        c = vec4<f32>(c.rgb * copy.in_scale, c.a);
    }
    return c;
}

fn sample_color(uv: vec2<f32>) -> vec4<u32> {
    return vec4<u32>(round(clamp(sample_signal(uv), vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
}

// HDR: how far over white the framebuffer is at `uv`, as the copy's format keeps it: a channel
// for the colour formats, the brightness for the intensity ones, the one channel for those that
// keep one, and not at all for alpha and the two-channel formats, which are read as data. The
// copy is made of the colour up to white, as the console makes it, and this is put back on it,
// so that a picture copied and drawn again keeps its highlights.
fn copy_gain(uv: vec2<f32>) -> vec3<f32> {
    let signal = sample_signal(uv).rgb;
    let one = vec3<f32>(1.0);
    var over = one;
    switch copy.format {
        case 0u, 1u, 2u, 3u: {
            if ((copy.flags & 1u) != 0u) {
                let luma = vec3<f32>(0.257, 0.504, 0.098);
                over = vec3<f32>(dot(signal, luma) / max(dot(min(signal, one), luma), 1.0 / 255.0));
            } else {
                over = vec3<f32>(signal.r);
            }
        }
        case 4u, 5u, 6u: { over = signal; }
        case 8u: { over = vec3<f32>(signal.r); }
        case 9u: { over = vec3<f32>(signal.g); }
        case 10u: { over = vec3<f32>(signal.b); }
        default: {}
    }
    return max(over, one);
}

// The framebuffer's colour at `uv` (0-255 a channel) through the copy filter.
fn filtered_color(uv: vec2<f32>) -> vec4<u32> {
    let c = sample_color(uv);
    if (copy.weights == 0x004000u) {
        return c;
    }
    if ((copy.flags & 64u) != 0u) {
        return vec4<u32>(filtered(c.rgb, c.rgb, c.rgb), c.a);
    }
    let above = sample_color(vec2<f32>(uv.x, filter_row(uv.y, -1.0)));
    let below = sample_color(vec2<f32>(uv.x, filter_row(uv.y, 1.0)));
    return vec4<u32>(filtered(above.rgb, c.rgb, below.rgb), c.a);
}

// The average of evenly spread places in the texel around `uv`.
fn averaged_color(uv: vec2<f32>) -> vec4<u32> {
    let across = (copy.flags >> 8u) & 15u;
    let down = (copy.flags >> 12u) & 15u;
    var sum = vec4<u32>(0u);
    for (var y = 0u; y < down; y++) {
        for (var x = 0u; x < across; x++) {
            let at = (vec2<f32>(f32(x), f32(y)) + 0.5) / vec2<f32>(f32(across), f32(down)) - 0.5;
            sum += filtered_color(uv + at * copy.texel);
        }
    }
    let n = across * down;
    return (sum + n / 2u) / n;
}

// HDR: how far over white the copy's texel at `uv` is (`copy_gain`), over the same places as its
// colour where that is an average of several.
fn texel_gain(uv: vec2<f32>) -> vec3<f32> {
    if ((copy.flags & 0xFF00u) == 0u) {
        return copy_gain(uv);
    }
    let across = (copy.flags >> 8u) & 15u;
    let down = (copy.flags >> 12u) & 15u;
    var sum = vec3<f32>(0.0);
    for (var y = 0u; y < down; y++) {
        for (var x = 0u; x < across; x++) {
            let at = (vec2<f32>(f32(x), f32(y)) + 0.5) / vec2<f32>(f32(across), f32(down)) - 0.5;
            sum += copy_gain(uv + at * copy.texel);
        }
    }
    return sum / f32(across * down);
}

// Colour. Half-size copies sample between four pixels, which averages them.
@fragment
fn fs_copy_color(in: Varyings) -> @location(0) vec4<f32> {
    var c: vec4<u32>;
    if ((copy.flags & 0xFF00u) != 0u) {
        c = averaged_color(in.uv);
    } else {
        c = filtered_color(in.uv);
    }
    if ((copy.flags & 2u) != 0u) {
        c.a = 255u;
    }
    let made = encode(c, false);
    if (copy.in_scale == 0.0) {
        return made;
    }
    return vec4<f32>(made.rgb * texel_gain(in.uv) * copy.out_scale, made.a);
}

// VR's comfort vignette: how much of the picture's colour is left at `uv`. Nothing goes within
// a ring round the middle that closes in as the vignette grows, and it fades to black past it.
fn vignette_at(uv: vec2<f32>) -> f32 {
    if (copy.vignette <= 0.0) {
        return 1.0;
    }
    let size = copy.source.zw - copy.source.xy;
    let at = (uv - copy.source.xy) / select(size, vec2<f32>(1.0), abs(size) < vec2<f32>(1e-6));
    let middle = vec2<f32>(f32(copy.vignette_middle & 0xFFFFu), f32(copy.vignette_middle >> 16u)) / 65535.0;
    let inner = mix(0.8, 0.2, clamp(copy.vignette, 0.0, 1.0));
    return 1.0 - smoothstep(inner, inner + 0.25, length(at - middle));
}

// A copy to the display: the picture through the copy filter, then brightened by the copy's
// gamma, each channel raised to the power 1 / gamma (1.7 or 2.2; 1.0 changes nothing).
@fragment
fn fs_show(in: Varyings) -> @location(0) vec4<f32> {
    let c = vec4<f32>(filtered_color(in.uv)) / 255.0;
    var gamma = 1.0;
    switch (copy.flags >> 4u) & 3u {
        case 0u: {}
        case 1u: { gamma = 1.7; }
        default: { gamma = 2.2; }
    }
    var shown = c;
    if (gamma != 1.0) {
        shown = vec4<f32>(pow(c.rgb, vec3<f32>(1.0 / gamma)), c.a);
    }
    shown = vec4<f32>(shown.rgb * vignette_at(in.uv) * copy.fade, shown.a);
    if (copy.in_scale == 0.0) {
        return shown;
    }
    // HDR: what the picture holds over white stays on it.
    return vec4<f32>(shown.rgb * max(sample_signal(in.uv).rgb, vec3<f32>(1.0)) * copy.out_scale, shown.a);
}

// Depth, from one pixel: for half-size copies the top-left of each 2×2 block. (The sample
// point sits on the block's centre, so it is nudged back a quarter pixel to pick one pixel
// every time.)
fn depth_bytes(uv: vec2<f32>) -> vec3<u32> {
    let size = vec2<f32>(textureDimensions(efb_depth));
    let at = vec2<i32>(clamp(uv * size - 0.25, vec2<f32>(0.0), size - 1.0));
    let z = u32(clamp(textureLoad(efb_depth, at, 0) * 16777216.0, 0.0, 16777215.0));
    return vec3<u32>(z >> 16u, (z >> 8u) & 255u, z & 255u);
}

@fragment
fn fs_copy_depth(in: Varyings) -> @location(0) vec4<f32> {
    var z = depth_bytes(in.uv);
    if (copy.weights != 0x004000u) {
        // The copy filter takes depth's three bytes for red, green and blue.
        let above = depth_bytes(vec2<f32>(in.uv.x, filter_row(in.uv.y, -1.0)));
        let below = depth_bytes(vec2<f32>(in.uv.x, filter_row(in.uv.y, 1.0)));
        z = filtered(above, z, below);
    }
    return encode(vec4<u32>(z, 255u), true);
}

// A copy handed back to the game's memory, at the console's size (`source.zw`, in texels): each
// texel is the average of the pixels the renderer keeps for it at the internal resolution, and
// the pixel itself where that is the console's. `efb_color` is the copy here.
@fragment
fn fs_read(in: Varyings) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(efb_color));
    let per = vec2<f32>(size) / copy.source.zw;
    let texel = floor(in.position.xy);
    let first = vec2<i32>(round(texel * per));
    let last = max(vec2<i32>(round((texel + 1.0) * per)), first + 1);
    var sum = vec4<f32>(0.0);
    for (var y = first.y; y < last.y; y++) {
        for (var x = first.x; x < last.x; x++) {
            sum += textureLoad(efb_color, min(vec2<i32>(x, y), size - 1), 0);
        }
    }
    let mean = sum / f32((last.x - first.x) * (last.y - first.y));
    if (copy.in_scale == 0.0) {
        return mean;
    }
    // A copy of an HDR render target goes back to the game's memory as the console's would:
    // the signal, which the 8-bit target cuts off at white.
    return vec4<f32>(mean.rgb * copy.in_scale, mean.a);
}
