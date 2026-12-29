// The performance overlay: rectangles cut from one atlas of the game's own pictures.
//
// Each instance is a rectangle in window pixels with a part of the atlas to show in it and two
// colours. As in the game's own materials, the texture's brightness runs between them: dark
// texels take `black`, bright ones take `white`, and `white`'s alpha is the opacity. A flat
// colour is the game's white fill texel with both colours the same.

struct View {
    // The window's size in pixels.
    size: vec2<f32>,
}

var<immediate> view: View;

@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) white: vec4<f32>,
    @location(2) black: vec4<f32>,
}

@vertex
fn vs_overlay(
    @builtin(vertex_index) i: u32,
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) white: vec4<f32>,
    @location(3) black: vec4<f32>,
) -> Varyings {
    // Two triangles: corners 0, 1, 2 and 2, 1, 3 of a rectangle.
    let c = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let corner = c[i];
    let p = mix(rect.xy, rect.zw, corner);
    var out: Varyings;
    // Vulkan clip space: y points down.
    out.position = vec4<f32>(p / view.size * 2.0 - 1.0, 0.0, 1.0);
    out.uv = mix(uv.xy, uv.zw, corner);
    out.white = white;
    out.black = black;
    return out;
}

@fragment
fn fs_overlay(in: Varyings) -> @location(0) vec4<f32> {
    let t = textureSample(atlas, smp, in.uv);
    return vec4<f32>(mix(in.black.rgb, in.white.rgb, t.rgb), t.a * in.white.a);
}
