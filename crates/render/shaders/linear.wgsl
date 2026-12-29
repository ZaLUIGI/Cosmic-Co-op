// With AMD FSR 4 on an HDR picture: the picture as the network is given it, and as the renderer
// has it again after.
//
// The renderer holds an HDR picture as the game's gamma-coded signal divided by eight, so that
// light added to light can pass white. Told that is sRGB, FSR 4 saw white as a seventieth of the
// brightness it is made for and the whole picture far down in its darkest shades. It is given
// linear light instead, white at 1 and the highlights over it (the kit is told it is HDR), and
// its picture is brought back to the signal divided by eight.

struct Linear {
    // Where the region starts in the picture read (the render dest's own image, or a copy of
    // the region at 0, 0), and its size.
    at: vec2<i32>,
    size: vec2<u32>,
    // The display gamma the signal is decoded with (`hdr::GAMMA`), and what it is divided by.
    gamma: f32,
    headroom: f32,
}

var<immediate> lin: Linear;

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var dest: texture_storage_2d<rgba16float, write>;

// 16-bit floats end at 65504; the signal's eight is 97 times white's light, far below.
const LIGHTEST: f32 = 60000.0;

@compute @workgroup_size(8, 8)
fn cs_to_linear(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= lin.size.x || id.y >= lin.size.y) {
        return;
    }
    let c = textureLoad(source, vec2<i32>(id.xy) + lin.at, 0);
    let signal = max(c.rgb * lin.headroom, vec3<f32>(0.0));
    textureStore(dest, vec2<i32>(id.xy), vec4<f32>(min(pow(signal, vec3<f32>(lin.gamma)), vec3<f32>(LIGHTEST)), c.a));
}

// In place: the kit's picture read and written where it is.
@compute @workgroup_size(8, 8)
fn cs_from_linear(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= lin.size.x || id.y >= lin.size.y) {
        return;
    }
    let c = textureLoad(source, vec2<i32>(id.xy), 0);
    let light = max(c.rgb, vec3<f32>(0.0));
    textureStore(dest, vec2<i32>(id.xy), vec4<f32>(pow(light, vec3<f32>(1.0 / lin.gamma)) / lin.headroom, c.a));
}
