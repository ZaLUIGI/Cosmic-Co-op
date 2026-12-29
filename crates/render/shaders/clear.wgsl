// A clear of the render target's colour, or of its alpha, alone: the game's copy clears with
// either kept (its colour and alpha update bits), which a plain clear cannot do. One triangle
// over the whole picture, cut to the cleared rectangle by the scissor, in one colour; the
// pipeline's write mask keeps the rest.

struct Clear {
    color: vec4<f32>,
}

var<immediate> clear: Clear;

@vertex
fn vs_clear(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_clear() -> @location(0) vec4<f32> {
    return clear.color;
}
