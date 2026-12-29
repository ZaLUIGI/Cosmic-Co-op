// With DLSS Ray Reconstruction: its albedo guide where the path tracer hit nothing, the sky and
// what is drawn over it with no depth, made the colour drawn there.
//
// Ray Reconstruction takes the picture over its albedo for the light, which it denoises: given the
// sky as white (all of its colour light, as the tracer leaves it), it took the stars, bright dots
// a pixel or two across, for noise in that light, and smoothed them away as the camera turned
// (about four in five of those plain DLSS keeps, in Flip-Swap's sky). Given the colour as the
// albedo, the light there is even, and the stars are the surface's own detail, which it keeps.

struct SkyAlbedo {
    // Where the region drawn starts, in the guides and in the colour picture (which may be a copy
    // of the region alone), and its size.
    at: vec2<i32>,
    color_at: vec2<i32>,
    size: vec2<u32>,
    // What the colour is multiplied by to read the signal (an HDR target holds it divided down).
    scale: f32,
    unused: f32,
}

var<immediate> sky: SkyAlbedo;

@group(0) @binding(0) var color: texture_2d<f32>;
// The tracer's specular albedo: no alpha where it hit nothing (see `cs_direct`).
@group(0) @binding(1) var specular_albedo: texture_2d<f32>;
@group(0) @binding(2) var albedo: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn cs_sky_albedo(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= sky.size.x || id.y >= sky.size.y) {
        return;
    }
    let at = vec2<i32>(id.xy) + sky.at;
    if (textureLoad(specular_albedo, at, 0).a != 0.0) {
        return;
    }
    let drawn = textureLoad(color, vec2<i32>(id.xy) + sky.color_at, 0).rgb * sky.scale;
    textureStore(albedo, at, vec4<f32>(clamp(drawn, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}
