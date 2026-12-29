// The launcher's own interface, drawn in the game: the triangles egui makes, shaded exactly as
// the launcher's renderer (egui-wgpu 0.29, `fs_main_gamma_framebuffer`, dithering on) shades them
// into its gamma-space window, so the VR options look the same in both.
//
// Positions are in egui points, placed on the canvas at a scale and an offset (one layout is
// drawn on the window and on the headset's screen); colours are premultiplied sRGB bytes;
// pictures are sampled
// through an sRGB view (so filtering happens in linear light, as egui-wgpu's does) and turned
// back to gamma before the vertex colour multiplies them. Blending is premultiplied alpha.

struct View {
    // The canvas's size in pixels.
    size: vec2<f32>,
    // Where the layout's top left corner is on the canvas, in pixels.
    origin: vec2<f32>,
    // Pixels per egui point on the canvas.
    scale: f32,
}

var<immediate> view: View;

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var smp: sampler;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    // Gamma 0 to 1, premultiplied.
    @location(1) color: vec4<f32>,
}

@vertex
fn vs_egui(
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> Varyings {
    var out: Varyings;
    // Vulkan clip space: y points down, as egui's does.
    let pixel = pos * view.scale + view.origin;
    out.position = vec4<f32>(pixel / view.size * 2.0 - 1.0, 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    return out;
}

// 0-1 sRGB gamma from 0-1 linear.
fn gamma_from_linear_rgb(rgb: vec3<f32>) -> vec3<f32> {
    let cutoff = rgb < vec3<f32>(0.0031308);
    let lower = rgb * vec3<f32>(12.92);
    let higher = vec3<f32>(1.055) * pow(rgb, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(higher, lower, cutoff);
}

// Jimenez 2014's interleaved gradient noise, as egui-wgpu dithers with it.
fn interleaved_gradient_noise(n: vec2<f32>) -> f32 {
    let f = 0.06711056 * n.x + 0.00583715 * n.y;
    return fract(52.9829189 * fract(f));
}

fn dither_interleaved(rgb: vec3<f32>, levels: f32, frag_coord: vec4<f32>) -> vec3<f32> {
    var noise = interleaved_gradient_noise(frag_coord.xy);
    // Scaled down a little so that flat colours are not dithered.
    noise = (noise - 0.5) * 0.95;
    return rgb + noise / (levels - 1.0);
}

@fragment
fn fs_egui(in: Varyings) -> @location(0) vec4<f32> {
    let tex_linear = textureSample(picture, smp, in.uv);
    let tex_gamma = vec4<f32>(gamma_from_linear_rgb(tex_linear.rgb), tex_linear.a);
    let out_gamma = in.color * tex_gamma;
    return vec4<f32>(dither_interleaved(out_gamma.rgb, 256.0, in.position), out_gamma.a);
}
