// With AMD FSR 4: what stands still in the picture is kept from flickering.
//
// The network draws the finest detail (a ring of flowers, an inlay in stone, a far sea) sharper than
// FSR 3.1 does, and a little differently from each jittered picture to the next: standing still, six times
// as many pixels changed by more than 4 of 255 from picture to picture. Each picture is right, and so is
// their average. So where nothing moves, and a pixel is near what it was, most of what it was is
// kept; where it changed by more, or something moves there, or the mask says the pictures before
// are not to be trusted there (particles, glints on water), it is the network's as it is.

struct Steady {
    // The picture's size, the size it was drawn at, and where that starts in the motion and the mask.
    size: vec2<u32>,
    drawn: vec2<u32>,
    at: vec2<i32>,
    // What the picture is multiplied by to read the signal, 0-1 to white, times 255.
    scale: f32,
    // 1 where there is no picture before to keep anything of.
    anew: u32,
}

var<immediate> steady: Steady;

@group(0) @binding(0) var network: texture_2d<f32>;
@group(0) @binding(1) var before: texture_2d<f32>;
@group(0) @binding(2) var motion: texture_2d<f32>;
@group(0) @binding(3) var mask: texture_2d<f32>;
@group(0) @binding(4) var dest: texture_storage_2d<rgba16float, write>;

// The most of the picture before that is kept.
const KEPT: f32 = 0.85;
// Changes up to the first are the network's own, from the second on the picture's (of 255).
const SAME: f32 = 3.0;
const OTHER: f32 = 14.0;
// What moves by less than the first in a picture stands still, by more than the second it does not
// (pixels of the picture shown): the picture before is read where the pixel is, not moved, as
// reading between its pixels again and again would blur it.
const STILL: f32 = 0.05;
const MOVES: f32 = 0.35;

@compute @workgroup_size(8, 8)
fn cs_steady(@builtin(global_invocation_id) id: vec3<u32>) {
    if (any(id.xy >= steady.size)) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let now = textureLoad(network, p, 0);
    if (steady.anew != 0u) {
        textureStore(dest, p, now);
        return;
    }
    let ratio = vec2<f32>(steady.size) / vec2<f32>(steady.drawn);
    // The most that any of the four drawn pixels round this one moved, or is not to be trusted: at
    // the edge of what moves, the pixels beside it belong to it.
    let corner = vec2<i32>(floor((vec2<f32>(id.xy) + 0.5) / ratio - 0.5));
    var moved = 0.0;
    var doubt = 0.0;
    for (var k = 0; k < 4; k++) {
        let q = clamp(corner + vec2<i32>(k & 1, k >> 1), vec2<i32>(0), vec2<i32>(steady.drawn) - 1) + steady.at;
        moved = max(moved, length(textureLoad(motion, q, 0).xy * ratio));
        doubt = max(doubt, textureLoad(mask, q, 0).x);
    }
    let was = textureLoad(before, p, 0);
    let change = abs(now.rgb - was.rgb) * steady.scale;
    let most = max(change.r, max(change.g, change.b));
    let keep = KEPT * (1.0 - smoothstep(SAME, OTHER, most)) * (1.0 - smoothstep(STILL, MOVES, moved)) * (1.0 - clamp(doubt, 0.0, 1.0));
    textureStore(dest, p, mix(now, was, keep));
}
