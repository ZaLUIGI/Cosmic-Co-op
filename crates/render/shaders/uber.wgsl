// Uber shaders for the Wii's fixed-function pipeline.
//
// Every draw carries its register state as raw words (see sb4-gx `frame::Blocks`), and these
// shaders decode the same bit fields the hardware does: transform and lighting from the XF
// registers, the TEV combiner stages (with indirect texturing), alpha test, Z textures and fog
// from the BP registers. One pipeline layout and two shader pairs cover every material (the
// second writes depth, for Z textures), so nothing is compiled while the game runs.

//#if !SINGLE_SOURCE
enable dual_source_blending;
//#endif
//#if PATHTRACE
enable wgpu_ray_query;
enable wgpu_binding_array;
//#endif

struct Blocks {
    matrices: u32,
    normals: u32,
    post: u32,
    lights: u32,
    xf: u32,
    bp: u32,
    extra: u32,
    // Render-target pixels per framebuffer pixel across (an f32's bits).
    x_scale: u32,
    // Texture units whose mip level is picked as at the console's resolution (a bit each: the low
    // eight for all channels, the next eight for alpha only), and render-target pixels per
    // console pixel across and down (f32 bits). Bit 16: the colour is cut to six bits a channel;
    // bits 17 and 18: it is blended by its alpha, and added or mixed (see `rounded_down`). The
    // top byte: the upscaler's texture LOD bias, in 32nds of a level (signed), which the samplers
    // add and the alpha-only units take back.
    native_lod: u32,
    native_x: u32,
    native_y: u32,
    // Samples a pixel of the render target (the low eight bits). Bit 8: what the alpha test cuts
    // out of this draw, which is mixed in by its alpha, is cut softly (see `soft_cut`). Bit 9: the
    // scene is a world map (see `TRACED_FADE`).
    samples: u32,
    // A console pixel's width in framebuffer pixels across (an f32's bits): 1, or less where the
    // picture is wider than the console's and the framebuffer is stretched over it.
    pixel_x: u32,
    // With an HDR render target, whose colour channels hold the signal divided down to leave
    // room above white: what the colour written is multiplied by (an f32's bits); 0 without
    // one. Then the texture units that hold framebuffer copies of such a target (a bit each,
    // the low eight), and what their colour is multiplied by to read the signal (an f32's bits).
    // Bit 8 of the units' word: this is the pass that follows a flat draw which adds its colour
    // to the picture, and holds the picture to white where that draw added (see `outputs`);
    // bit 9: that draw added its colour times its alpha.
    out_scale: u32,
    hdr_units: u32,
    copy_scale: u32,
    // Motion vectors, for the upscalers that work over time (0: none, and the words after it
    // mean nothing): bit 0, they are wanted; bits 1-3, what this draw writes of them (see
    // `motion_out`). Then where the draw's matrices and transform registers as they were in the
    // picture shown before start; where this picture's shift of a part of a pixel starts, across
    // and down, in render-target pixels; and half the viewport's width and height in them (f32
    // bits).
    motion: u32,
    prev_matrices: u32,
    prev_xf: u32,
    jitter: u32,
    view_x: u32,
    view_y: u32,
    // VR's immersive view (0: none): where the eye's words start in `consts` (the low 31 bits).
    // A 3x4 matrix by rows, from the game's view to the eye's, then the eye's lens as the first
    // four projection parameters, then the interface's panel: half its width and height and how
    // far in front it is, in the game's units (and more for the panel: `EYE_WORDS` in the
    // renderer). A draw in perspective is seen through them; with bit 31, a draw of the game's
    // interface is put on the panel.
    eye: u32,
}

//#if !PATHTRACE
var<immediate> pc: Blocks;
//#else
// The path tracer (pathtrace.wgsl) shades the draw a ray hit: its blocks are that draw's.
var<private> pc: Blocks;
//#endif

@group(0) @binding(0) var<storage, read> consts: array<u32>;
//#if !PATHTRACE
@group(0) @binding(1) var tex0: texture_2d<f32>;
@group(0) @binding(2) var tex1: texture_2d<f32>;
@group(0) @binding(3) var tex2: texture_2d<f32>;
@group(0) @binding(4) var tex3: texture_2d<f32>;
@group(0) @binding(5) var tex4: texture_2d<f32>;
@group(0) @binding(6) var tex5: texture_2d<f32>;
@group(0) @binding(7) var tex6: texture_2d<f32>;
@group(0) @binding(8) var tex7: texture_2d<f32>;
@group(0) @binding(9) var smp0: sampler;
@group(0) @binding(10) var smp1: sampler;
@group(0) @binding(11) var smp2: sampler;
@group(0) @binding(12) var smp3: sampler;
@group(0) @binding(13) var smp4: sampler;
@group(0) @binding(14) var smp5: sampler;
@group(0) @binding(15) var smp6: sampler;
@group(0) @binding(16) var smp7: sampler;
// HDR: how much of the render target the game's interface covers (see `fs_cover`), a word for
// each 2 by 2 pixels, a row of `pc.hdr_units >> 16` words at a time: the picture it was marked
// for in the upper 24 bits (`pc.prev_matrices` in that pass, which has no motion vectors), 0 to
// 255 in the lower 8. A mark of an earlier picture counts for nothing, so the buffer is emptied
// only when it is made, when the numbers run out, and before a scene kept for pictures alike
// (which marks by the number it was recorded with) is drawn again.
@group(0) @binding(17) var<storage, read_write> hud_cover: array<atomic<u32>>;
// Path tracing: the light a traced surface takes in, diffuse (its colour multiplies it) and
// specular (added), at each render-target pixel (see `traced_light`).
@group(0) @binding(18) var traced_diffuse: texture_2d<f32>;
@group(0) @binding(19) var traced_specular: texture_2d<f32>;
// And that of the nearest surface seen through, with its distance in front of the camera (a), and
// what it reflects (the right half, where the picture is twice as wide: see pathtrace.wgsl).
@group(0) @binding(20) var traced_see_through: texture_2d<f32>;
//#endif

fn word(i: u32) -> u32 {
    return consts[i];
}

fn float(i: u32) -> f32 {
    return bitcast<f32>(consts[i]);
}

// Transform register 0x1000 + r.
fn xr(r: u32) -> u32 {
    return consts[pc.xf + r];
}

fn xrf(r: u32) -> f32 {
    return bitcast<f32>(consts[pc.xf + r]);
}

// Pixel-side register r.
fn bpr(r: u32) -> u32 {
    return consts[pc.bp + r];
}

// ---------------------------------------------------------------------------------------------
// Specialisation words. The registers that decide the shape of the computation (which stages
// run, what they combine, which lights are on, how coordinates are made, ...) are read through
// the `sp_` functions. In the generic pipeline (`spec_generic` set) they read the registers, as
// every draw's pipeline did before. A pipeline made for one material has them as Vulkan
// specialisation constants instead, so the driver folds the loops and switches away. The
// variables below only mark the constants: tools/shaders turns each one into a specialisation
// constant (its number is the literal's low bits) and reads of it into uses of that constant.
// Their values, masked to the bits that are read, are worked out by the renderer (`specialize`).
// ---------------------------------------------------------------------------------------------

var<private> spec_generic: u32 = 0x5BEC0000u;
var<private> spec_genmode: u32 = 0x5BEC0001u;
var<private> spec_order0: u32 = 0x5BEC0002u;
var<private> spec_order1: u32 = 0x5BEC0003u;
var<private> spec_order2: u32 = 0x5BEC0004u;
var<private> spec_order3: u32 = 0x5BEC0005u;
var<private> spec_order4: u32 = 0x5BEC0006u;
var<private> spec_order5: u32 = 0x5BEC0007u;
var<private> spec_order6: u32 = 0x5BEC0008u;
var<private> spec_order7: u32 = 0x5BEC0009u;
var<private> spec_cenv0: u32 = 0x5BEC000Au;
var<private> spec_cenv1: u32 = 0x5BEC000Bu;
var<private> spec_cenv2: u32 = 0x5BEC000Cu;
var<private> spec_cenv3: u32 = 0x5BEC000Du;
var<private> spec_cenv4: u32 = 0x5BEC000Eu;
var<private> spec_cenv5: u32 = 0x5BEC000Fu;
var<private> spec_cenv6: u32 = 0x5BEC0010u;
var<private> spec_cenv7: u32 = 0x5BEC0011u;
var<private> spec_cenv8: u32 = 0x5BEC0012u;
var<private> spec_cenv9: u32 = 0x5BEC0013u;
var<private> spec_cenv10: u32 = 0x5BEC0014u;
var<private> spec_cenv11: u32 = 0x5BEC0015u;
var<private> spec_cenv12: u32 = 0x5BEC0016u;
var<private> spec_cenv13: u32 = 0x5BEC0017u;
var<private> spec_cenv14: u32 = 0x5BEC0018u;
var<private> spec_cenv15: u32 = 0x5BEC0019u;
var<private> spec_aenv0: u32 = 0x5BEC001Au;
var<private> spec_aenv1: u32 = 0x5BEC001Bu;
var<private> spec_aenv2: u32 = 0x5BEC001Cu;
var<private> spec_aenv3: u32 = 0x5BEC001Du;
var<private> spec_aenv4: u32 = 0x5BEC001Eu;
var<private> spec_aenv5: u32 = 0x5BEC001Fu;
var<private> spec_aenv6: u32 = 0x5BEC0020u;
var<private> spec_aenv7: u32 = 0x5BEC0021u;
var<private> spec_aenv8: u32 = 0x5BEC0022u;
var<private> spec_aenv9: u32 = 0x5BEC0023u;
var<private> spec_aenv10: u32 = 0x5BEC0024u;
var<private> spec_aenv11: u32 = 0x5BEC0025u;
var<private> spec_aenv12: u32 = 0x5BEC0026u;
var<private> spec_aenv13: u32 = 0x5BEC0027u;
var<private> spec_aenv14: u32 = 0x5BEC0028u;
var<private> spec_aenv15: u32 = 0x5BEC0029u;
var<private> spec_ksel0: u32 = 0x5BEC002Au;
var<private> spec_ksel1: u32 = 0x5BEC002Bu;
var<private> spec_ksel2: u32 = 0x5BEC002Cu;
var<private> spec_ksel3: u32 = 0x5BEC002Du;
var<private> spec_ksel4: u32 = 0x5BEC002Eu;
var<private> spec_ksel5: u32 = 0x5BEC002Fu;
var<private> spec_ksel6: u32 = 0x5BEC0030u;
var<private> spec_ksel7: u32 = 0x5BEC0031u;
var<private> spec_icmd0: u32 = 0x5BEC0032u;
var<private> spec_icmd1: u32 = 0x5BEC0033u;
var<private> spec_icmd2: u32 = 0x5BEC0034u;
var<private> spec_icmd3: u32 = 0x5BEC0035u;
var<private> spec_icmd4: u32 = 0x5BEC0036u;
var<private> spec_icmd5: u32 = 0x5BEC0037u;
var<private> spec_icmd6: u32 = 0x5BEC0038u;
var<private> spec_icmd7: u32 = 0x5BEC0039u;
var<private> spec_icmd8: u32 = 0x5BEC003Au;
var<private> spec_icmd9: u32 = 0x5BEC003Bu;
var<private> spec_icmd10: u32 = 0x5BEC003Cu;
var<private> spec_icmd11: u32 = 0x5BEC003Du;
var<private> spec_icmd12: u32 = 0x5BEC003Eu;
var<private> spec_icmd13: u32 = 0x5BEC003Fu;
var<private> spec_icmd14: u32 = 0x5BEC0040u;
var<private> spec_icmd15: u32 = 0x5BEC0041u;
var<private> spec_indorder: u32 = 0x5BEC0042u;
var<private> spec_atest: u32 = 0x5BEC0043u;
var<private> spec_ztex: u32 = 0x5BEC0044u;
var<private> spec_fog: u32 = 0x5BEC0045u;
var<private> spec_calpha: u32 = 0x5BEC0046u;
var<private> spec_chan0: u32 = 0x5BEC0047u;
var<private> spec_chan1: u32 = 0x5BEC0048u;
var<private> spec_chan2: u32 = 0x5BEC0049u;
var<private> spec_chan3: u32 = 0x5BEC004Au;
var<private> spec_tgcount: u32 = 0x5BEC004Bu;
var<private> spec_tginfo0: u32 = 0x5BEC004Cu;
var<private> spec_tginfo1: u32 = 0x5BEC004Du;
var<private> spec_tginfo2: u32 = 0x5BEC004Eu;
var<private> spec_tginfo3: u32 = 0x5BEC004Fu;
var<private> spec_tginfo4: u32 = 0x5BEC0050u;
var<private> spec_tginfo5: u32 = 0x5BEC0051u;
var<private> spec_tginfo6: u32 = 0x5BEC0052u;
var<private> spec_tginfo7: u32 = 0x5BEC0053u;
var<private> spec_xmisc: u32 = 0x5BEC0054u;

fn sp_genmode() -> u32 {
    if (spec_generic != 0u) {
        return bpr(0u);
    }
    return spec_genmode;
}

fn sp_order(k: u32) -> u32 {
    if (spec_generic != 0u) {
        return bpr(0x28u + k);
    }
    switch k {
        case 0u: { return spec_order0; }
        case 1u: { return spec_order1; }
        case 2u: { return spec_order2; }
        case 3u: { return spec_order3; }
        case 4u: { return spec_order4; }
        case 5u: { return spec_order5; }
        case 6u: { return spec_order6; }
        default: { return spec_order7; }
    }
}

fn sp_cenv(k: u32) -> u32 {
    if (spec_generic != 0u) {
        return bpr(0xC0u + 2u * k);
    }
    switch k {
        case 0u: { return spec_cenv0; }
        case 1u: { return spec_cenv1; }
        case 2u: { return spec_cenv2; }
        case 3u: { return spec_cenv3; }
        case 4u: { return spec_cenv4; }
        case 5u: { return spec_cenv5; }
        case 6u: { return spec_cenv6; }
        case 7u: { return spec_cenv7; }
        case 8u: { return spec_cenv8; }
        case 9u: { return spec_cenv9; }
        case 10u: { return spec_cenv10; }
        case 11u: { return spec_cenv11; }
        case 12u: { return spec_cenv12; }
        case 13u: { return spec_cenv13; }
        case 14u: { return spec_cenv14; }
        default: { return spec_cenv15; }
    }
}

fn sp_aenv(k: u32) -> u32 {
    if (spec_generic != 0u) {
        return bpr(0xC1u + 2u * k);
    }
    switch k {
        case 0u: { return spec_aenv0; }
        case 1u: { return spec_aenv1; }
        case 2u: { return spec_aenv2; }
        case 3u: { return spec_aenv3; }
        case 4u: { return spec_aenv4; }
        case 5u: { return spec_aenv5; }
        case 6u: { return spec_aenv6; }
        case 7u: { return spec_aenv7; }
        case 8u: { return spec_aenv8; }
        case 9u: { return spec_aenv9; }
        case 10u: { return spec_aenv10; }
        case 11u: { return spec_aenv11; }
        case 12u: { return spec_aenv12; }
        case 13u: { return spec_aenv13; }
        case 14u: { return spec_aenv14; }
        default: { return spec_aenv15; }
    }
}

fn sp_ksel(k: u32) -> u32 {
    if (spec_generic != 0u) {
        return bpr(0xF6u + k);
    }
    switch k {
        case 0u: { return spec_ksel0; }
        case 1u: { return spec_ksel1; }
        case 2u: { return spec_ksel2; }
        case 3u: { return spec_ksel3; }
        case 4u: { return spec_ksel4; }
        case 5u: { return spec_ksel5; }
        case 6u: { return spec_ksel6; }
        default: { return spec_ksel7; }
    }
}

fn sp_icmd(k: u32) -> u32 {
    if (spec_generic != 0u) {
        return bpr(0x10u + k);
    }
    switch k {
        case 0u: { return spec_icmd0; }
        case 1u: { return spec_icmd1; }
        case 2u: { return spec_icmd2; }
        case 3u: { return spec_icmd3; }
        case 4u: { return spec_icmd4; }
        case 5u: { return spec_icmd5; }
        case 6u: { return spec_icmd6; }
        case 7u: { return spec_icmd7; }
        case 8u: { return spec_icmd8; }
        case 9u: { return spec_icmd9; }
        case 10u: { return spec_icmd10; }
        case 11u: { return spec_icmd11; }
        case 12u: { return spec_icmd12; }
        case 13u: { return spec_icmd13; }
        case 14u: { return spec_icmd14; }
        default: { return spec_icmd15; }
    }
}

fn sp_indorder() -> u32 {
    if (spec_generic != 0u) {
        return bpr(0x27u);
    }
    return spec_indorder;
}

fn sp_atest() -> u32 {
    if (spec_generic != 0u) {
        return bpr(0xF3u);
    }
    return spec_atest;
}

fn sp_ztex() -> u32 {
    if (spec_generic != 0u) {
        return bpr(0xF5u);
    }
    return spec_ztex;
}

fn sp_fog() -> u32 {
    if (spec_generic != 0u) {
        return (((bpr(0xF1u) >> 20u) & 15u) | (((bpr(0xE8u) >> 10u) & 1u) << 4u));
    }
    return spec_fog;
}

fn sp_calpha() -> u32 {
    if (spec_generic != 0u) {
        return bpr(0x42u);
    }
    return spec_calpha;
}

// Whether a colour channel (its control word) is lit by any of the game's lights. (One lit by
// none gives its ambient light only, as the levels' second channels do.)
fn chan_has_lights(ctrl: u32) -> bool {
    return (ctrl & 2u) != 0u && (((ctrl >> 2u) & 15u) | ((ctrl >> 11u) & 15u)) != 0u;
}

fn sp_chan(k: u32) -> u32 {
    if (spec_generic != 0u) {
        return xr(0x0Eu + k);
    }
    switch k {
        case 0u: { return spec_chan0; }
        case 1u: { return spec_chan1; }
        case 2u: { return spec_chan2; }
        default: { return spec_chan3; }
    }
}

fn sp_tgcount() -> u32 {
    if (spec_generic != 0u) {
        return min(xr(0x3Fu), 8u);
    }
    return spec_tgcount;
}

fn sp_tginfo(k: u32) -> u32 {
    if (spec_generic != 0u) {
        return xr(0x40u + k);
    }
    switch k {
        case 0u: { return spec_tginfo0; }
        case 1u: { return spec_tginfo1; }
        case 2u: { return spec_tginfo2; }
        case 3u: { return spec_tginfo3; }
        case 4u: { return spec_tginfo4; }
        case 5u: { return spec_tginfo5; }
        case 6u: { return spec_tginfo6; }
        default: { return spec_tginfo7; }
    }
}

fn sp_xmisc() -> u32 {
    if (spec_generic != 0u) {
        return (xr(0x12u) & 1u) | (select(0u, 1u, xr(0x26u) != 0u) << 1u);
    }
    return spec_xmisc;
}

// Whether the post-transform matrix of texture coordinate i normalises its input first.
fn sp_post_norm(i: u32) -> bool {
    if (spec_generic != 0u) {
        return ((xr(0x50u + i) >> 8u) & 1u) != 0u;
    }
    return ((spec_xmisc >> (8u + i)) & 1u) != 0u;
}

fn rgba(w: u32) -> vec4<f32> {
    return vec4<f32>(f32(w >> 24u), f32((w >> 16u) & 255u), f32((w >> 8u) & 255u), f32(w & 255u)) / 255.0;
}

// Unset light registers may contain any bit pattern. Test the exponent
// directly so fast floating-point comparisons cannot turn NaNs into light.
fn finite_light(value: f32) -> bool {
    return (bitcast<u32>(value) & 0x7f800000u) != 0x7f800000u;
}

fn safe_normalize(v: vec3<f32>) -> vec3<f32> {
    let len2 = dot(v, v);
    if (!finite_light(len2) || len2 <= 1e-20) {
        return vec3<f32>(0.0);
    }
    return v * inverseSqrt(len2);
}

// Row r of the matrix starting at row m of position/texture matrix memory.
fn mrow(m: u32, r: u32) -> vec4<f32> {
    let b = pc.matrices + min(m + r, 63u) * 4u;
    return vec4<f32>(float(b), float(b + 1u), float(b + 2u), float(b + 3u));
}

// Row r of the post-transform matrix starting at row m.
fn prow(m: u32, r: u32) -> vec4<f32> {
    let b = pc.post + min(m + r, 63u) * 4u;
    return vec4<f32>(float(b), float(b + 1u), float(b + 2u), float(b + 3u));
}

// Row r of the normal matrix that goes with position matrix row m.
fn nrow(m: u32, r: u32) -> vec3<f32> {
    let b = pc.normals + min((m & 31u) * 3u + r * 3u, 93u);
    return vec3<f32>(float(b), float(b + 1u), float(b + 2u));
}

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) binormal: vec3<f32>,
    @location(3) tangent: vec3<f32>,
    @location(4) color0: vec4<f32>,
    @location(5) color1: vec4<f32>,
    @location(6) tc01: vec4<f32>,
    @location(7) tc23: vec4<f32>,
    @location(8) tc45: vec4<f32>,
    @location(9) tc67: vec4<f32>,
    @location(10) mtx0: vec4<u32>,
    @location(11) mtx1: vec4<u32>,
    @location(12) mtx2: vec4<u32>,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) color0: vec4<f32>,
    @location(1) color1: vec4<f32>,
    @location(2) tc0: vec3<f32>,
    @location(3) tc1: vec3<f32>,
    @location(4) tc2: vec3<f32>,
    @location(5) tc3: vec3<f32>,
    @location(6) tc4: vec3<f32>,
    @location(7) tc5: vec3<f32>,
    @location(8) tc6: vec3<f32>,
    @location(9) tc7: vec3<f32>,
    // Motion vectors: where the vertex is in clip space (x, y and w) without this picture's
    // shift, and where it was in the picture shown before.
    @location(10) here: vec3<f32>,
    @location(11) before: vec3<f32>,
    // A sky's: what its coordinate made from the position is where the eye stands (`round_coord`).
    @location(12) @interpolate(flat) at_eye: vec3<f32>,
}

// The same, for cut-outs: taken within the triangle, not outside it where only part of a pixel is
// covered. Past the triangle's edge a coordinate is past the edge of the texture too, and picks up
// its other side. (Only for them: it upsets how coordinates change from pixel to pixel at edges,
// and with it the mip level, which shows on large smooth surfaces such as skies.)
struct InsideVaryings {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(perspective, centroid) color0: vec4<f32>,
    @location(1) @interpolate(perspective, centroid) color1: vec4<f32>,
    @location(2) @interpolate(perspective, centroid) tc0: vec3<f32>,
    @location(3) @interpolate(perspective, centroid) tc1: vec3<f32>,
    @location(4) @interpolate(perspective, centroid) tc2: vec3<f32>,
    @location(5) @interpolate(perspective, centroid) tc3: vec3<f32>,
    @location(6) @interpolate(perspective, centroid) tc4: vec3<f32>,
    @location(7) @interpolate(perspective, centroid) tc5: vec3<f32>,
    @location(8) @interpolate(perspective, centroid) tc6: vec3<f32>,
    @location(9) @interpolate(perspective, centroid) tc7: vec3<f32>,
    @location(10) @interpolate(perspective, centroid) here: vec3<f32>,
    @location(11) @interpolate(perspective, centroid) before: vec3<f32>,
    @location(12) @interpolate(flat) at_eye: vec3<f32>,
}

// k.x + k.y·c + k.z·c², where a factor of zero leaves its term out whatever c is. The game leaves
// the direction of lights that shine all round unset, so c can be anything, infinite or not a
// number included, which must not put the light out.
fn finite_attenuation(num: f32, den: f32) -> f32 {
    let defined = finite_light(num) && finite_light(den) && abs(den) > 1e-12;
    return select(0.0, num / select(1.0, den, defined), defined);
}

fn attenuation(k: vec3<f32>, c: f32) -> f32 {
    var sum = k.x;
    if (k.y != 0.0) {
        sum += k.y * c;
    }
    if (k.z != 0.0) {
        sum += k.z * c * c;
    }
    return sum;
}

fn whole_viewport() -> bool {
    return abs(xrf(0x1Au)) * 2.0 >= WHOLE_VIEWPORT.x && abs(xrf(0x1Bu)) * 2.0 >= WHOLE_VIEWPORT.y;
}

// VR's full dive, the window from a camera of its own (bit 28 of `Blocks::eye`): the vertex and
// its normal in that camera's space, for the lights that go with the camera.
var<private> own_camera: bool = false;
var<private> own_pos: vec3<f32>;
var<private> own_normal: vec3<f32>;

fn see_own_camera(pos: vec3<f32>, n: vec3<f32>) {
    own_camera = (pc.eye >> 28u & 1u) != 0u && (sp_xmisc() & 2u) == 0u && whole_viewport();
    if (own_camera) {
        let e = pc.eye & 0x0FFFFFFFu;
        own_pos = eye_turned(e, pos);
        own_normal = eye_turned(e, n) - eye_turned(e, vec3<f32>(0.0));
    }
}

// The light i's share of a lighting channel.
fn light_term(i: u32, diffuse: u32, attn_fn: u32, pos: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    return light_factor(i, diffuse, attn_fn, pos, n) * rgba(word(pc.lights + i * 16u + 3u));
}

// What the light i's colour is multiplied by: its attenuation and how it falls on the surface.
fn light_factor(i: u32, diffuse: u32, attn_fn: u32, at: vec3<f32>, facing: vec3<f32>) -> f32 {
    let b = pc.lights + i * 16u;
    // (A light the game marked as going with the camera: see its `second_player::lights`.)
    let own = own_camera && word(b) != 0u;
    let pos = select(at, own_pos, own);
    let n = select(facing, own_normal, own);
    let cosatt = vec3<f32>(float(b + 4u), float(b + 5u), float(b + 6u));
    let distatt = vec3<f32>(float(b + 7u), float(b + 8u), float(b + 9u));
    let lpos = vec3<f32>(float(b + 10u), float(b + 11u), float(b + 12u));
    let ldir = vec3<f32>(float(b + 13u), float(b + 14u), float(b + 15u));
    var dir = lpos - pos;
    var attn = 1.0;
    if (attn_fn == 3u) {
        // Spotlight with distance attenuation.
        let dist2 = dot(dir, dir);
        if (!finite_light(dist2)) {
            return 0.0;
        }
        let dist = sqrt(dist2);
        dir = dir / max(dist, 1e-10);
        let c = max(0.0, dot(dir, ldir));
        let num = max(0.0, attenuation(cosatt, c));
        attn = finite_attenuation(num, attenuation(distatt, dist));
    } else if (attn_fn == 1u) {
        // Specular.
        dir = safe_normalize(dir);
        var c = 0.0;
        if (dot(n, dir) >= 0.0) {
            c = max(0.0, dot(n, ldir));
        }
        var d = distatt;
        if (diffuse != 0u) {
            d = safe_normalize(distatt);
        }
        let num = max(0.0, attenuation(cosatt, c));
        attn = finite_attenuation(num, attenuation(d, c));
    } else {
        dir = safe_normalize(dir);
    }
    var lit = 1.0;
    if (diffuse == 1u) {
        lit = dot(dir, n);
    } else if (diffuse == 2u) {
        lit = max(0.0, dot(dir, n));
    }
    let factor = attn * lit;
    return select(0.0, factor, finite_light(factor));
}

// One lighting channel (colour or alpha control word).
fn light_channel(ctrl: u32, material: vec4<f32>, ambient: vec4<f32>, vcolor: vec4<f32>, pos: vec3<f32>, n: vec3<f32>) -> vec4<f32> {
    var mat = material;
    if ((ctrl & 1u) != 0u) {
        mat = vcolor;
    }
    if ((ctrl & 2u) == 0u) {
        return mat;
    }
    var acc = ambient;
    if ((ctrl & 64u) != 0u) {
        acc = vcolor;
    }
    let mask = ((ctrl >> 2u) & 15u) | (((ctrl >> 11u) & 15u) << 4u);
    let diffuse = (ctrl >> 7u) & 3u;
    let attn_fn = (ctrl >> 9u) & 3u;
    if (spec_generic != 0u) {
        for (var i = 0u; i < 8u; i++) {
            if ((mask & (1u << i)) != 0u) {
                acc += light_term(i, diffuse, attn_fn, pos, n);
            }
        }
    } else {
        if ((mask & 1u) != 0u) {
            acc += light_term(0u, diffuse, attn_fn, pos, n);
        }
        if ((mask & 2u) != 0u) {
            acc += light_term(1u, diffuse, attn_fn, pos, n);
        }
        if ((mask & 4u) != 0u) {
            acc += light_term(2u, diffuse, attn_fn, pos, n);
        }
        if ((mask & 8u) != 0u) {
            acc += light_term(3u, diffuse, attn_fn, pos, n);
        }
        if ((mask & 16u) != 0u) {
            acc += light_term(4u, diffuse, attn_fn, pos, n);
        }
        if ((mask & 32u) != 0u) {
            acc += light_term(5u, diffuse, attn_fn, pos, n);
        }
        if ((mask & 64u) != 0u) {
            acc += light_term(6u, diffuse, attn_fn, pos, n);
        }
        if ((mask & 128u) != 0u) {
            acc += light_term(7u, diffuse, attn_fn, pos, n);
        }
    }
    return mat * clamp(acc, vec4<f32>(0.0), vec4<f32>(1.0));
}

// The vertex's inputs texture coordinate generation reads, and what it makes.
var<private> v_eye: vec3<f32>;
var<private> v_pm: u32;
var<private> v_position: vec3<f32>;
var<private> v_normal: vec3<f32>;
var<private> v_binormal: vec3<f32>;
var<private> v_tangent: vec3<f32>;
var<private> v_color0: vec4<f32>;
var<private> tc: array<vec2<f32>, 8>;
var<private> tm: array<u32, 8>;
var<private> gen: array<vec3<f32>, 8>;
var<private> gen_colors: array<vec4<f32>, 2>;

// Texture coordinate i.
fn texgen(i: u32) {
    var o = vec3<f32>(0.0, 0.0, 1.0);
    let info = sp_tginfo(i);
    let stq = ((info >> 1u) & 1u) != 0u;
    let abc1 = ((info >> 2u) & 1u) != 0u;
    let kind = (info >> 4u) & 7u;
    let row = (info >> 7u) & 31u;
    var src = vec4<f32>(0.0, 0.0, 1.0, 1.0);
    switch row {
        case 0u: { src = vec4<f32>(v_position, 1.0); }
        case 1u: { src = vec4<f32>(v_normal, 1.0); }
        case 2u: { src = v_color0; }
        case 3u: { src = vec4<f32>(v_binormal, 1.0); }
        case 4u: { src = vec4<f32>(v_tangent, 1.0); }
        default: {
            if (row >= 5u && row <= 12u) {
                src = vec4<f32>(tc[row - 5u], 1.0, 1.0);
            }
        }
    }
    if (!abc1) {
        src.z = 1.0;
    }
    if (kind == 0u) {
        let m = tm[i];
        var q = 1.0;
        if (stq) {
            q = dot(mrow(m, 2u), src);
        }
        o = vec3<f32>(dot(mrow(m, 0u), src), dot(mrow(m, 1u), src), q);
        if ((sp_xmisc() & 1u) != 0u) {
            if (sp_post_norm(i)) {
                o = safe_normalize(o);
            }
            let pmx = xr(0x50u + i) & 63u;
            let o4 = vec4<f32>(o, 1.0);
            o = vec3<f32>(dot(prow(pmx, 0u), o4), dot(prow(pmx, 1u), o4), dot(prow(pmx, 2u), o4));
        }
    } else if (kind == 1u) {
        // Emboss (GX_TG_BUMP0 to 7): an earlier coordinate, as it came out of its own
        // generation, moved along the direction to a light as seen in the surface's own frame:
        // s by the binormal's share of that direction and t by the tangent's. Drawn over the
        // unmoved texture and subtracted, that gives the shading of a relief. The two vectors go
        // through the normal matrix and are not made unit length (only the normal is, for
        // lighting): their length, the matrix's scale with it, sets how far the texture moves.
        // (As Dolphin's software renderer and vertex shaders have it, from hardware tests.)
        let lb = pc.lights + ((info >> 15u) & 7u) * 16u;
        let to_light = safe_normalize(vec3<f32>(float(lb + 10u), float(lb + 11u), float(lb + 12u)) - v_eye);
        let binormal = vec3<f32>(dot(nrow(v_pm, 0u), v_binormal), dot(nrow(v_pm, 1u), v_binormal), dot(nrow(v_pm, 2u), v_binormal));
        let tangent = vec3<f32>(dot(nrow(v_pm, 0u), v_tangent), dot(nrow(v_pm, 1u), v_tangent), dot(nrow(v_pm, 2u), v_tangent));
        o = gen[min((info >> 12u) & 7u, 7u)] + vec3<f32>(dot(to_light, binormal), dot(to_light, tangent), 0.0);
    } else if (kind == 2u) {
        o = vec3<f32>(gen_colors[0].x, gen_colors[0].y, 1.0);
    } else {
        o = vec3<f32>(gen_colors[1].x, gen_colors[1].y, 1.0);
    }
    gen[i] = o;
}

// The first coordinate of a sky's draw (bit 21: the eye is at its middle) that is made from the
// vertex's position, if there is one (else 8): a layer of clouds laid over the dome. See
// `as_if_round`.
fn round_coord() -> u32 {
    if ((pc.native_lod & 0x200000u) == 0u || (sp_xmisc() & 2u) != 0u) {
        return 8u;
    }
    let count = min(sp_tgcount(), 8u);
    for (var i = 0u; i < count; i++) {
        let info = sp_tginfo(i);
        if (((info >> 4u) & 7u) == 0u && ((info >> 7u) & 31u) == 0u && !((sp_xmisc() & 1u) != 0u && sp_post_norm(i))) {
            return i;
        }
    }
    return 8u;
}

// A vertex's place in eye space, by position matrix row `pm`.
fn eye_position(position: vec3<f32>, pm: u32) -> vec3<f32> {
    let p4 = vec4<f32>(position, 1.0);
    return vec3<f32>(dot(mrow(pm, 0u), p4), dot(mrow(pm, 1u), p4), dot(mrow(pm, 2u), p4));
}

// Where a place in eye space goes in Vulkan's clip space.
fn clip_position(at: vec3<f32>) -> vec4<f32> {
    // Projection: perspective or orthographic, six parameters.
    var pos = at;
    var p0 = xrf(0x20u);
    var p1 = xrf(0x21u);
    var p2 = xrf(0x22u);
    var p3 = xrf(0x23u);
    var p4p = xrf(0x24u);
    var p5 = xrf(0x25u);
    let perspective = (sp_xmisc() & 2u) == 0u;
    // VR's immersive view (see `Blocks::eye`): the world seen from the eye, through its own lens
    // (the game's depth range kept); the game's interface on a panel in front of the player.
    let e = pc.eye & 0x0FFFFFFFu;
    let panel = pc.eye != 0u && (pc.eye >> 31u) != 0u;
    // (The first player's cursor while it aims at the world: on a panel as wide as the game's own
    // view, so that it is seen where the world it points at is.)
    let panel_words = select(16u, 20u, (pc.eye >> 30u & 1u) != 0u);
    // (Only the world as the picture shows it, over the whole framebuffer: a model drawn into a
    // corner of it to be copied (the file select's planets, Mario's shadow) is drawn as the game
    // draws it, the viewport's half width and height being 0x1A and 0x1B.)
    let whole = whole_viewport();
    if (pc.eye != 0u && perspective && !panel && whole) {
        pos = eye_turned(e, pos);
        p0 = float(e + 12u);
        p1 = float(e + 13u);
        p2 = float(e + 14u);
        p3 = float(e + 15u);
        // The eye's own near plane, the game's far one: the game's near is a metre out, which cut
        // through what is close to the eyes. (p4 = -near / (far - near), p5 = far times that.)
        let near = float(e + 19u);
        if (near > 0.0 && p4p != 0.0) {
            let far = p5 / p4p;
            if (far > near) {
                p4p = -near / (far - near);
                p5 = far * p4p;
            }
        }
    }
    var clip: vec4<f32>;
    if (perspective) {
        clip = vec4<f32>(p0 * pos.x + p1 * pos.z, p2 * pos.y + p3 * pos.z, p4p * pos.z + p5, -pos.z);
        // Parallel off-axis projections for a half-SBS television. Geometry
        // converges at 1200 world units. Orthographic UI remains on the panel.
        let side = (pc.samples >> 12u) & 3u;
        if (side != 0u && whole && clip.w > 0.0) {
            let shift = 3.2 * p0 * (1.0 - clip.w / 1200.0);
            let limit = 0.02 * clip.w;
            clip.x += select(-1.0, 1.0, side == 1u) * clamp(shift, -limit, limit);
        }
    } else {
        clip = vec4<f32>(p0 * pos.x + p1, p2 * pos.y + p3, p4p * pos.z + p5, 1.0);
    }
    // VR's immersive view, a cover (a fade, or a wipe's pieces: bit 30 without the panel's, see
    // `cover_draws` in the renderer): flat over all the eye sees, as the game draws it over all
    // its picture. Its middle is where the eye looks straight ahead, so that the hole of a wipe is
    // in one place for both eyes, whose lenses are off centre each its own way; and it is as
    // round as the game draws it on its picture of 16 by 9, stretched no further than it takes to
    // reach every edge of the eye's own picture from there.
    if (pc.eye != 0u && (pc.eye >> 30u) == 1u && !perspective) {
        let lens = vec4<f32>(float(e + 12u), float(e + 13u), float(e + 14u), float(e + 15u));
        let ahead = vec2<f32>(-lens.y, -lens.w);
        let wider = (16.0 / 9.0) * lens.x / max(lens.z, 1e-6);
        let up = max((1.0 + abs(ahead.x)) / max(wider, 1e-6), 1.0 + abs(ahead.y));
        clip = vec4<f32>(ahead * clip.w + vec2<f32>(wider * up, up) * clip.xy, clip.z, clip.w);
    }
    // Window depth is farZ + zRange * (z / w) in 24-bit units; Vulkan wants 0..1 times w.
    let zrange = xrf(0x1Cu);
    let zfar = xrf(0x1Fu);
    var depth = (zfar * clip.w + zrange * clip.z) / 16777216.0;
    if (panel) {
        // Where it falls on the game's picture (-1 to 1 across and up), at that place on the
        // panel, which stands straight ahead of where the view was put straight.
        let w = select(clip.w, 1e-6, abs(clip.w) < 1e-6);
        var on = clip.xy / w;
        // (The first player's cursor aiming at the world: drawn smaller about where it points.)
        if ((pc.eye >> 29u & 1u) != 0u) {
            let aim = vec2<f32>(float(e + 23u), float(e + 24u));
            on = aim + (on - aim) * float(e + 25u);
        }
        let flat = vec3<f32>(on.x * float(e + panel_words), on.y * float(e + panel_words + 1u), -float(e + panel_words + 2u));
        var seen = eye_turned(e, flat);
        // (Full dive's interface panel goes with the head as it is now: straight ahead of it, seen
        // from the eye's place beside the middle. See `vr::immersive_eye`.)
        if (panel_words == 16u && float(e + 29u) != 0.0) {
            seen = flat - vec3<f32>(float(e + 26u), float(e + 27u), float(e + 28u));
        }
        let lens = vec4<f32>(float(e + 12u), float(e + 13u), float(e + 14u), float(e + 15u));
        let out = vec4<f32>(lens.x * seen.x + lens.y * seen.z, lens.z * seen.y + lens.w * seen.z, 0.0, -seen.z);
        return vec4<f32>(out.x, -out.y, depth / w * out.w, out.w);
    }
    // The game's y axis points up; Vulkan's framebuffer y points down.
    return vec4<f32>(clip.x, -clip.y, depth, clip.w);
}

// VR's immersive view: a viewport this large or larger (framebuffer pixels across and down; the
// picture is 640 by 456) shows the world, and is seen from the eye.
const WHOLE_VIEWPORT: vec2<f32> = vec2<f32>(600.0, 400.0);

// VR's immersive view: a place in the game's view space as the eye sees it (the eye's 3x4
// matrix at `e` in `consts`, by rows).
fn eye_turned(e: u32, p: vec3<f32>) -> vec3<f32> {
    let p4 = vec4<f32>(p, 1.0);
    return vec3<f32>(
        dot(vec4<f32>(float(e), float(e + 1u), float(e + 2u), float(e + 3u)), p4),
        dot(vec4<f32>(float(e + 4u), float(e + 5u), float(e + 6u), float(e + 7u)), p4),
        dot(vec4<f32>(float(e + 8u), float(e + 9u), float(e + 10u), float(e + 11u)), p4),
    );
}

// Where the vertex was in clip space in the picture shown before: through the matrices and
// the projection of then (the kind of projection is this picture's).
// With motion vectors, this picture's jitter (a part of a render-target pixel) in clip space
// over w.
fn jitter_shift() -> vec2<f32> {
    let jitter = vec2<f32>(float(pc.jitter), float(pc.jitter + 1u));
    let view = vec2<f32>(bitcast<f32>(pc.view_x), bitcast<f32>(pc.view_y));
    return jitter / max(abs(view), vec2<f32>(1e-6)) * sign(view);
}

fn clip_position_before(position: vec3<f32>, pm: u32) -> vec4<f32> {
    let p4 = vec4<f32>(position, 1.0);
    let m = pc.prev_matrices + min(pm, 61u) * 4u;
    let row0 = vec4<f32>(float(m), float(m + 1u), float(m + 2u), float(m + 3u));
    let row1 = vec4<f32>(float(m + 4u), float(m + 5u), float(m + 6u), float(m + 7u));
    let row2 = vec4<f32>(float(m + 8u), float(m + 9u), float(m + 10u), float(m + 11u));
    let pos = vec3<f32>(dot(row0, p4), dot(row1, p4), dot(row2, p4));
    let x = pc.prev_xf;
    var clip: vec4<f32>;
    if ((sp_xmisc() & 2u) == 0u) {
        clip = vec4<f32>(float(x + 0x20u) * pos.x + float(x + 0x21u) * pos.z, float(x + 0x22u) * pos.y + float(x + 0x23u) * pos.z, 0.0, -pos.z);
    } else {
        clip = vec4<f32>(float(x + 0x20u) * pos.x + float(x + 0x21u), float(x + 0x22u) * pos.y + float(x + 0x23u), 0.0, 1.0);
    }
    return vec4<f32>(clip.x, -clip.y, 0.0, clip.w);
}

// A vertex's position and colours; its texture coordinates are left in `gen` (see `with_coordinates`).
fn transform(v: VertexIn) -> Varyings {
    let pm = v.mtx0.x;
    let pos = eye_position(v.position, pm);
    let n = safe_normalize(vec3<f32>(dot(nrow(pm, 0u), v.normal), dot(nrow(pm, 1u), v.normal), dot(nrow(pm, 2u), v.normal)));

    var out: Varyings;
    out.position = clip_position(pos);
    out.here = out.position.xyw;
    out.before = out.position.xyw;
    if (pc.motion != 0u) {
        out.before = clip_position_before(v.position, pm).xyw;
        // This picture's shift of a part of a pixel: the upscaler gathers the pictures'
        // different samples of each pixel over time.
        out.position = vec4<f32>(out.position.xy + jitter_shift() * out.position.w, out.position.zw);
    }

    // Lighting: two channels, colour and alpha controlled separately.
    see_own_camera(pos, n);
    var colors: array<vec4<f32>, 2>;
    for (var c = 0u; c < 2u; c++) {
        var vcolor = v.color0;
        if (c == 1u) {
            vcolor = v.color1;
        }
        let mat = rgba(xr(0x0Cu + c));
        let amb = rgba(xr(0x0Au + c));
        let ctrl = sp_chan(c);
        var rgb: vec3<f32>;
        if ((pc.native_lod & 0x80000u) != 0u && chan_has_lights(ctrl)) {
            // Path tracing (bit 19, set by the tracer where a ray meets a surface): a lit
            // channel's colour is the surface's own, which the traced light multiplies; a
            // specular channel gives no highlights there. Alpha is lit as ever.
            rgb = select(select(mat, vcolor, (ctrl & 1u) != 0u).rgb, vec3<f32>(0.0), ((ctrl >> 9u) & 3u) == 1u);
        } else if ((pc.native_lod & 0x800000u) != 0u && chan_has_lights(ctrl) && ((ctrl >> 9u) & 3u) == 1u) {
            // (Bit 23: the path tracer gives the surface its highlights, by what it is made of:
            // none of the console's own, from a specular channel, under them.)
            rgb = vec3<f32>(0.0);
        } else {
            rgb = light_channel(ctrl, mat, amb, vcolor, pos, n).rgb;
        }
        let a = light_channel(sp_chan(2u + c), mat, amb, vcolor, pos, n).a;
        colors[c] = vec4<f32>(rgb, a);
    }
    out.color0 = colors[0];
    out.color1 = colors[1];

    // Texture coordinate generation.
    v_eye = pos;
    v_pm = pm;
    v_position = v.position;
    v_normal = v.normal;
    v_binormal = v.binormal;
    v_tangent = v.tangent;
    v_color0 = v.color0;
    tc = array<vec2<f32>, 8>(v.tc01.xy, v.tc01.zw, v.tc23.xy, v.tc23.zw, v.tc45.xy, v.tc45.zw, v.tc67.xy, v.tc67.zw);
    tm = array<u32, 8>(v.mtx0.y, v.mtx0.z, v.mtx0.w, v.mtx1.x, v.mtx1.y, v.mtx1.z, v.mtx1.w, v.mtx2.x);
    gen_colors = colors;
    let count = sp_tgcount();
    if (spec_generic != 0u) {
        for (var i = 0u; i < count; i++) {
            texgen(i);
        }
    } else {
        if (count > 0u) {
            texgen(0u);
        }
        if (count > 1u) {
            texgen(1u);
        }
        if (count > 2u) {
            texgen(2u);
        }
        if (count > 3u) {
            texgen(3u);
        }
        if (count > 4u) {
            texgen(4u);
        }
        if (count > 5u) {
            texgen(5u);
        }
        if (count > 6u) {
            texgen(6u);
        }
        if (count > 7u) {
            texgen(7u);
        }
    }
    out.at_eye = vec3<f32>(0.0, 0.0, 1.0);
    let round = round_coord();
    if (round < 8u) {
        let made = gen[round];
        v_position = vec3<f32>(0.0);
        texgen(round);
        out.at_eye = gen[round];
        v_position = v.position;
        gen[round] = made;
    }
    // Coordinates not made are 0, 0, 1 (to emboss, those after it were not made yet: zeros).
    for (var i = 0u; i < 8u; i++) {
        if (i >= count) {
            gen[i] = vec3<f32>(0.0, 0.0, 1.0);
        }
    }
    return out;
}

// `v` with the texture coordinates in `gen`.
fn with_coordinates(v: Varyings) -> Varyings {
    var out = v;
    out.tc0 = gen[0];
    out.tc1 = gen[1];
    out.tc2 = gen[2];
    out.tc3 = gen[3];
    out.tc4 = gen[4];
    out.tc5 = gen[5];
    out.tc6 = gen[6];
    out.tc7 = gen[7];
    return out;
}

//#if !PATHTRACE
@vertex
fn vs_main(v: VertexIn) -> Varyings {
    return with_coordinates(transform(v));
}
//#endif

// ---------------------------------------------------------------------------------------------
// Lines and points. The hardware draws a line as a rectangle and a point as a square, whose
// width and size are set in sixths of a pixel (register 0x22), and can give the far side of the
// rectangle, and the right and bottom of the square, texture coordinates a fixed step on from
// the vertex's own, so that a texture lies across them. The command stream sends each as two
// triangles whose vertices all sit on the line or the point, and says in each which corner it
// is (sb4-gx `vertex::primitive`); here the corners are moved apart on screen.
//
// From Dolphin, which has it from hardware tests: a line's ends are cut square to the screen,
// not to the line, so a line that runs more across than down is widened up and down and any
// other left and right, half its width each way; the offset is a share of the texture (a
// sixteenth, eighth, quarter, half or all of it) added to s on the right or lower side of a
// line and to s and t at the right and bottom of a point, for the coordinates whose scale
// register asks for it. (Which side of a line takes it is as Dolphin's hardware backends have it;
// its software renderer takes the side from the line's direction, and no test settles it.)
// ---------------------------------------------------------------------------------------------

// Half of `sixths` sixths of a console pixel, as a step in clip space for w = 1: across (a
// console pixel is narrower than a framebuffer pixel where the picture is stretched wide) and
// down the screen.
fn half_size(sixths: u32) -> vec2<f32> {
    let half = f32(sixths) / 12.0;
    let down = select(1.0, -1.0, xrf(0x1Bu) > 0.0);
    return vec2<f32>(half * bitcast<f32>(pc.pixel_x) / xrf(0x1Au), down * half / abs(xrf(0x1Bu)));
}

// The share of a texture a line's or point's offset field (three bits of register 0x22) stands for.
fn texture_offset(field: u32) -> f32 {
    switch field {
        case 0u: { return 0.0; }
        case 1u: { return 0.0625; }
        case 2u: { return 0.125; }
        case 3u: { return 0.25; }
        case 4u: { return 0.5; }
        default: { return 1.0; }
    }
}

// Adds `step` to the coordinates whose scale register has `bit` (18: lines, 19: points) set.
fn offset_coordinates(bit: u32, step: vec2<f32>) {
    let count = sp_tgcount();
    for (var i = 0u; i < 8u; i++) {
        if (i < count && ((bpr(0x30u + 2u * i) >> bit) & 1u) != 0u) {
            gen[i] = vec3<f32>(gen[i].xy + step, gen[i].z);
        }
    }
}

// `other_position` and `other_mtx` are the vertex after this one in the buffer: the other end
// of the segment.
//#if !PATHTRACE
@vertex
fn vs_line(v: VertexIn, @location(13) other_position: vec3<f32>, @location(14) other_mtx: vec4<u32>) -> Varyings {
    var out = transform(v);
    let size = bpr(0x22u);
    let far_side = (v.mtx2.y & 1u) != 0u;
    if (far_side) {
        offset_coordinates(18u, vec2<f32>(texture_offset((size >> 16u) & 7u), 0.0));
    }
    out = with_coordinates(out);

    // Which way the line runs on the console's screen, between where its ends are seen: an end
    // behind the near plane is brought up to it first, as clipping does before the hardware
    // sets the line up.
    var a = out.position;
    if (pc.motion != 0u) {
        // Both ends without this picture's jitter.
        a = vec4<f32>(a.xy - jitter_shift() * a.w, a.zw);
    }
    var b = clip_position(eye_position(other_position, other_mtx.x));
    if (a.z < 0.0 && b.z > 0.0) {
        a = mix(a, b, a.z / (a.z - b.z));
    } else if (b.z < 0.0 && a.z > 0.0) {
        b = mix(b, a, b.z / (b.z - a.z));
    }
    let run = abs(b.xy / b.w - a.xy / a.w) * vec2<f32>(xrf(0x1Au), abs(xrf(0x1Bu)));
    let half = half_size(size & 255u);
    var step = vec2<f32>(half.x, 0.0);
    if (run.x > run.y) {
        step = vec2<f32>(0.0, half.y);
    }
    let side = select(-1.0, 1.0, far_side);
    out.position = vec4<f32>(out.position.xy + side * step * out.position.w, out.position.zw);
    return out;
}

@vertex
fn vs_point(v: VertexIn) -> Varyings {
    var out = transform(v);
    let size = bpr(0x22u);
    let corner = vec2<f32>(f32(v.mtx2.y & 1u), f32((v.mtx2.y >> 1u) & 1u));
    offset_coordinates(19u, corner * texture_offset((size >> 19u) & 7u));
    out = with_coordinates(out);
    let step = (corner * 2.0 - 1.0) * half_size((size >> 8u) & 255u);
    out.position = vec4<f32>(out.position.xy + step * out.position.w, out.position.zw);
    return out;
}
//#endif

// ---------------------------------------------------------------------------------------------
// Pixel side: TEV.
// ---------------------------------------------------------------------------------------------

var<private> regs: array<vec4<i32>, 4>;
var<private> konst: array<vec4<i32>, 4>;

// HDR: how far over white the framebuffer copy last sampled was, a channel (1 where it was
// not), and the most of that among the copies whose colour the stages took in. The stages
// work on colours up to white, as the hardware's do; what a copy held over white is put back
// on the colour written, so that the picture drawn back from a copy (heat haze, a paused or
// fading screen) keeps its highlights.
var<private> sampled_gain: vec3<f32> = vec3<f32>(1.0);
var<private> hdr_gain: vec3<f32> = vec3<f32>(1.0);

fn project(t: vec3<f32>) -> vec2<f32> {
    let q = select(t.z, 1.0, t.z == 0.0);
    return t.xy / q;
}

// The alpha of map `map` at mip level `lod`.
fn sample_alpha_at(map: u32, uv: vec2<f32>, lod: f32) -> f32 {
//#if PATHTRACE
    return textureSampleLevel(textures[unit_tex_of(map)], samplers[unit_smp_of(map)], uv, lod).a;
//#else
    var a: f32;
    switch map {
        case 0u: { a = textureSampleLevel(tex0, smp0, uv, lod).a; }
        case 1u: { a = textureSampleLevel(tex1, smp1, uv, lod).a; }
        case 2u: { a = textureSampleLevel(tex2, smp2, uv, lod).a; }
        case 3u: { a = textureSampleLevel(tex3, smp3, uv, lod).a; }
        case 4u: { a = textureSampleLevel(tex4, smp4, uv, lod).a; }
        case 5u: { a = textureSampleLevel(tex5, smp5, uv, lod).a; }
        case 6u: { a = textureSampleLevel(tex6, smp6, uv, lod).a; }
        default: { a = textureSampleLevel(tex7, smp7, uv, lod).a; }
    }
    return a;
//#endif
}

// The mip level the console picks for a pixel of its own here. It goes by the texels from a pixel to
// the next, the most along either axis of the texture: to the next across or down, or, if the
// texture's sampling mode says so (bit 8, as nearly all do), diagonally, over the longer of the
// two diagonals. Its logarithm goes in a straight line from each power of two to the next, in
// 16ths rounded down (here half a 16th is taken off instead, so no steps show). Measured on
// Dolphin's software renderer with every level painted its own shade.
fn console_lod(map: u32, ddx: vec2<f32>, ddy: vec2<f32>) -> f32 {
    let size = map_size(map);
    let across = abs(ddx * size * bitcast<f32>(pc.native_x));
    let down = abs(ddy * size * bitcast<f32>(pc.native_y));
    let mode = bpr(select(0xA0u + map - 4u, 0x80u + map, map < 4u));
    let step = select(max(across, down), across + down, ((mode >> 8u) & 1u) != 0u);
    let texels = max(max(step.x, step.y), 1e-6);
    let whole = floor(log2(texels));
    return whole + texels * exp2(-whole) - 1.0 - 1.0 / 32.0;
}

fn sample_map(map: u32, uv: vec2<f32>, ddx: vec2<f32>, ddy: vec2<f32>) -> vec4<f32> {
    // Mip levels painted to change with distance: the level a console pixel would get.
    var dx = ddx;
    var dy = ddy;
    if (((pc.native_lod >> map) & 1u) != 0u) {
        let step = exp2(console_lod(map, ddx, ddy)) / map_size(map);
        dx = vec2<f32>(step.x, 0.0);
        dy = vec2<f32>(0.0, step.y);
    }
    var c: vec4<f32>;
//#if PATHTRACE
    c = textureSampleGrad(textures[unit_tex_of(map)], samplers[unit_smp_of(map)], uv, dx, dy);
//#else
    switch map {
        case 0u: { c = textureSampleGrad(tex0, smp0, uv, dx, dy); }
        case 1u: { c = textureSampleGrad(tex1, smp1, uv, dx, dy); }
        case 2u: { c = textureSampleGrad(tex2, smp2, uv, dx, dy); }
        case 3u: { c = textureSampleGrad(tex3, smp3, uv, dx, dy); }
        case 4u: { c = textureSampleGrad(tex4, smp4, uv, dx, dy); }
        case 5u: { c = textureSampleGrad(tex5, smp5, uv, dx, dy); }
        case 6u: { c = textureSampleGrad(tex6, smp6, uv, dx, dy); }
        default: { c = textureSampleGrad(tex7, smp7, uv, dx, dy); }
    }
//#endif
    if (((pc.native_lod >> (map + 8u)) & 1u) != 0u) {
        // Only the fade follows the console; the colour keeps its detail (and the upscaler's
        // bias, which the level named here does without).
        let take_back = f32(bitcast<i32>(pc.native_lod) >> 24u) / 32.0;
        c.a = sample_alpha_at(map, uv, console_lod(map, ddx, ddy) - take_back);
    }
    if (((pc.hdr_units >> map) & 1u) != 0u) {
        let signal = c.rgb * bitcast<f32>(pc.copy_scale);
        sampled_gain = max(signal, vec3<f32>(1.0));
        c = vec4<f32>(min(signal, vec3<f32>(1.0)), c.a);
    } else {
        sampled_gain = vec3<f32>(1.0);
    }
    return c;
}

// The colour at `uv` of map `map`'s largest level, filtered linearly over the texels that can be
// seen: each counts by its alpha, so what is stored in the see-through ones around a shape does
// not darken its edge. `otherwise` where none can be seen.
fn sample_seen_color(map: u32, uv: vec2<f32>, size: vec2<f32>, otherwise: vec3<f32>) -> vec3<f32> {
    var r: vec4<f32>;
    var g: vec4<f32>;
    var b: vec4<f32>;
    var a: vec4<f32>;
//#if PATHTRACE
    r = textureGather(0, textures[unit_tex_of(map)], samplers[unit_smp_of(map)], uv);
    g = textureGather(1, textures[unit_tex_of(map)], samplers[unit_smp_of(map)], uv);
    b = textureGather(2, textures[unit_tex_of(map)], samplers[unit_smp_of(map)], uv);
    a = textureGather(3, textures[unit_tex_of(map)], samplers[unit_smp_of(map)], uv);
//#else
    switch map {
        case 0u: {
            r = textureGather(0, tex0, smp0, uv);
            g = textureGather(1, tex0, smp0, uv);
            b = textureGather(2, tex0, smp0, uv);
            a = textureGather(3, tex0, smp0, uv);
        }
        case 1u: {
            r = textureGather(0, tex1, smp1, uv);
            g = textureGather(1, tex1, smp1, uv);
            b = textureGather(2, tex1, smp1, uv);
            a = textureGather(3, tex1, smp1, uv);
        }
        case 2u: {
            r = textureGather(0, tex2, smp2, uv);
            g = textureGather(1, tex2, smp2, uv);
            b = textureGather(2, tex2, smp2, uv);
            a = textureGather(3, tex2, smp2, uv);
        }
        case 3u: {
            r = textureGather(0, tex3, smp3, uv);
            g = textureGather(1, tex3, smp3, uv);
            b = textureGather(2, tex3, smp3, uv);
            a = textureGather(3, tex3, smp3, uv);
        }
        case 4u: {
            r = textureGather(0, tex4, smp4, uv);
            g = textureGather(1, tex4, smp4, uv);
            b = textureGather(2, tex4, smp4, uv);
            a = textureGather(3, tex4, smp4, uv);
        }
        case 5u: {
            r = textureGather(0, tex5, smp5, uv);
            g = textureGather(1, tex5, smp5, uv);
            b = textureGather(2, tex5, smp5, uv);
            a = textureGather(3, tex5, smp5, uv);
        }
        case 6u: {
            r = textureGather(0, tex6, smp6, uv);
            g = textureGather(1, tex6, smp6, uv);
            b = textureGather(2, tex6, smp6, uv);
            a = textureGather(3, tex6, smp6, uv);
        }
        default: {
            r = textureGather(0, tex7, smp7, uv);
            g = textureGather(1, tex7, smp7, uv);
            b = textureGather(2, tex7, smp7, uv);
            a = textureGather(3, tex7, smp7, uv);
        }
    }
//#endif
    // The hardware picks the four texels at 1/256 of a texel; a hair more agrees with it.
    let f = fract(uv * size - 0.5 + 1.0 / 512.0);
    let w = a * vec4<f32>((1.0 - f.x) * f.y, f.x * f.y, f.x * (1.0 - f.y), (1.0 - f.x) * (1.0 - f.y));
    let total = dot(w, vec4<f32>(1.0));
    if (total < 0.01) {
        return otherwise;
    }
    return vec3<f32>(dot(r, w), dot(g, w), dot(b, w)) / total;
}

// Set while shading a cut-out.
var<private> cutting_out: bool = false;

// The texel `t` sampled for a cut-out, refined where texels are larger than pixels, as they
// were not on the console. These textures keep alpha in one bit, so drawn large their outline
// follows the texels in steps; a cubic B-spline over the 4×4 texels around (four linear samples)
// gives the curve they trace. The colour leaves the see-through texels out.
fn refine_cutout(map: u32, uv: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>, t: vec4<f32>) -> vec4<f32> {
    let linear = (bpr(select(0xA0u + map - 4u, 0x80u + map, map < 4u)) & 16u) != 0u;
    let size = map_size(map);
    let texels = max(length(dx * size), length(dy * size));
    if (!linear || texels >= 1.0) {
        return t;
    }
    let p = uv * size - 0.5;
    let f = fract(p);
    let i = p - f;
    let g = 1.0 - f;
    let w0 = g * g * g / 6.0;
    let w1 = (4.0 - 6.0 * f * f + 3.0 * f * f * f) / 6.0;
    let w3 = f * f * f / 6.0;
    let low = w0 + w1;
    let high = 1.0 - low;
    let at0 = (i - 0.5 + w1 / low) / size;
    let at1 = (i + 1.5 + w3 / high) / size;
    let smoothed = low.y * (low.x * sample_alpha_at(map, at0, 0.0) + high.x * sample_alpha_at(map, vec2<f32>(at1.x, at0.y), 0.0))
        + high.y * (low.x * sample_alpha_at(map, vec2<f32>(at0.x, at1.y), 0.0) + high.x * sample_alpha_at(map, at1, 0.0));
    let refined = vec4<f32>(sample_seen_color(map, uv, size, t.rgb), smoothed);
    return mix(refined, t, smoothstep(0.5, 1.0, texels));
}

fn swap(c: vec4<i32>, table: u32) -> vec4<i32> {
    let rg = sp_ksel(2u * table);
    let ba = sp_ksel(2u * table + 1u);
    var v = c;
    return vec4<i32>(v[rg & 3u], v[(rg >> 2u) & 3u], v[ba & 3u], v[(ba >> 2u) & 3u]);
}

// Texture map `map`'s size in texels, from its image register.
fn map_size(map: u32) -> vec2<f32> {
    let image0 = bpr(select(0xA8u + map - 4u, 0x88u + map, map < 4u));
    return vec2<f32>(f32((image0 & 1023u) + 1u), f32(((image0 >> 10u) & 1023u) + 1u));
}

// The texel scale the rasterizer gives texture coordinate `tc` (registers 0x30–0x3F).
fn coord_scale(tc: u32) -> vec2<f32> {
    return vec2<f32>(f32((bpr(0x30u + 2u * tc) & 0xFFFFu) + 1u), f32((bpr(0x31u + 2u * tc) & 0xFFFFu) + 1u));
}

// Coordinate `tc` in fixed point: texels times 128.
fn fixed_coord(st: vec2<f32>, tc: u32) -> vec2<i32> {
    return vec2<i32>(st * coord_scale(tc) * 128.0);
}

fn s11(v: u32) -> i32 {
    return i32(v << 21u) >> 21u;
}

// Indirect matrix m (0–2): two rows of signed 1.10 fixed point, and the right shift its
// scale exponent comes to.
struct IndMatrix {
    r0: vec3<i32>,
    r1: vec3<i32>,
    shift: i32,
}

fn ind_matrix(m: u32) -> IndMatrix {
    let a = bpr(0x06u + 3u * m);
    let b = bpr(0x07u + 3u * m);
    let c = bpr(0x08u + 3u * m);
    var out: IndMatrix;
    out.r0 = vec3<i32>(s11(a), s11(b), s11(c));
    out.r1 = vec3<i32>(s11(a >> 11u), s11(b >> 11u), s11(c >> 11u));
    let scale = ((a >> 22u) & 3u) | (((b >> 22u) & 3u) << 2u) | (((c >> 22u) & 3u) << 4u);
    out.shift = 17 - i32(scale);
    return out;
}

fn idot3(a: vec3<i32>, b: vec3<i32>) -> i32 {
    return a.x * b.x + a.y * b.y + a.z * b.z;
}

fn ind_shift(v: vec2<i32>, shift: i32) -> vec2<i32> {
    if (shift >= 0) {
        return v >> vec2<u32>(u32(min(shift, 31)));
    }
    return v << vec2<u32>(u32(min(-shift, 31)));
}

// Indirect wrap of a fixed-point coordinate: off, 256…16 texels, or zero.
fn ind_wrap(v: i32, mode: u32) -> i32 {
    if (mode == 0u) {
        return v;
    }
    if (mode >= 6u) {
        return 0;
    }
    return v & (((512 >> mode) << 7u) - 1);
}

fn fog_float(w: u32) -> f32 {
    return bitcast<f32>((((w >> 19u) & 1u) << 31u) | (((w >> 11u) & 255u) << 23u) | ((w & 2047u) << 12u));
}

// Range-adjustment factor i (0–9), from the centre of the screen out.
fn fog_k(i: u32) -> f32 {
    let w = bpr(0xE9u + i / 2u);
    return f32(select(w & 4095u, (w >> 12u) & 4095u, (i & 1u) != 0u)) / 64.0;
}

// Fog: blends towards the fog colour by how far the pixel is, from its 24-bit depth `z` and
// its x position in native framebuffer pixels.
fn apply_fog(rgb: vec3<i32>, z: u32, x: f32) -> vec3<i32> {
    let fogword = sp_fog();
    let kind = (fogword >> 1u) & 7u;
    if (kind == 0u) {
        return rgb;
    }
    let p3 = bpr(0xF1u);
    let a = fog_float(bpr(0xEEu));
    let c = fog_float(p3);
    var ze: f32;
    if ((fogword & 1u) == 0u) {
        // Perspective: ze = a / (b - (z >> shift)).
        let denom = i32(bpr(0xEFu) & 0xFFFFFFu) - i32(z >> (bpr(0xF0u) & 31u));
        ze = select(a * 16777216.0 / f32(denom), 3.4e38, denom == 0);
    } else {
        ze = a * f32(z) / 16777216.0;
    }
    let range = bpr(0xE8u);
    if ((fogword & 16u) != 0u) {
        let wd = xrf(0x1Au);
        let center = f32(i32(range & 1023u) - 342) / wd - 1.0;
        let offset = x / wd - 1.0 - center;
        let fi = clamp(9.0 - abs(offset) * 9.0, 0.0, 9.0);
        let lo = u32(fi);
        let k = mix(fog_k(lo), fog_k(min(lo + 1u, 9u)), fract(fi));
        ze *= sqrt(offset * offset + k * k) / k;
    }
    var fog = clamp(ze - c, 0.0, 1.0);
    switch kind {
        case 4u: { fog = 1.0 - exp2(-8.0 * fog); }
        case 5u: { fog = 1.0 - exp2(-8.0 * fog * fog); }
        case 6u: { fog = exp2(-8.0 * (1.0 - fog)); }
        case 7u: { fog = exp2(-8.0 * (1.0 - fog) * (1.0 - fog)); }
        default: {}
    }
    let f = i32(round(fog * 256.0));
    let col = bpr(0xF2u);
    let fc = vec3<i32>(i32((col >> 16u) & 255u), i32((col >> 8u) & 255u), i32(col & 255u));
    return (rgb * (256 - f) + fc * f) >> vec3<u32>(8u);
}

fn konst_fraction(sel: u32) -> i32 {
    return (255 * (8 - i32(sel & 7u)) + 4) / 8;
}

fn konst_color(sel: u32) -> vec3<i32> {
    if (sel < 8u) {
        return vec3<i32>(konst_fraction(sel));
    }
    if (sel < 12u) {
        return vec3<i32>(0);
    }
    if (sel < 16u) {
        return konst[sel - 12u].rgb;
    }
    var k = konst[sel & 3u];
    return vec3<i32>(k[(sel - 16u) / 4u]);
}

fn konst_alpha(sel: u32) -> i32 {
    if (sel < 8u) {
        return konst_fraction(sel);
    }
    if (sel < 16u) {
        return 0;
    }
    var k = konst[sel & 3u];
    return k[(sel - 16u) / 4u];
}

fn color_input(sel: u32, tex: vec4<i32>, ras: vec4<i32>, kc: vec3<i32>) -> vec3<i32> {
    var v = vec3<i32>(0);
    switch sel {
        case 0u: { v = regs[0].rgb; }
        case 1u: { v = vec3<i32>(regs[0].a); }
        case 2u: { v = regs[1].rgb; }
        case 3u: { v = vec3<i32>(regs[1].a); }
        case 4u: { v = regs[2].rgb; }
        case 5u: { v = vec3<i32>(regs[2].a); }
        case 6u: { v = regs[3].rgb; }
        case 7u: { v = vec3<i32>(regs[3].a); }
        case 8u: { v = tex.rgb; }
        case 9u: { v = vec3<i32>(tex.a); }
        case 10u: { v = ras.rgb; }
        case 11u: { v = vec3<i32>(ras.a); }
        case 12u: { v = vec3<i32>(255); }
        case 13u: { v = vec3<i32>(128); }
        case 14u: { v = kc; }
        default: {}
    }
    return v;
}

fn alpha_input(sel: u32, tex: vec4<i32>, ras: vec4<i32>, ka: i32) -> i32 {
    var v = 0;
    switch sel {
        case 0u: { v = regs[0].a; }
        case 1u: { v = regs[1].a; }
        case 2u: { v = regs[2].a; }
        case 3u: { v = regs[3].a; }
        case 4u: { v = tex.a; }
        case 5u: { v = ras.a; }
        case 6u: { v = ka; }
        default: {}
    }
    return v;
}

// One combiner: d + lerp(a, b, c) with bias, scale and clamp, or a comparison.
// `ca`/`cb` are the colour a/b inputs, which the packed comparisons use for alpha too.
fn tev_op(a: vec4<i32>, b: vec4<i32>, c: vec4<i32>, d: vec4<i32>, env: u32, ca: vec3<i32>, cb: vec3<i32>) -> vec4<i32> {
    let bias = (env >> 16u) & 3u;
    let sub = ((env >> 18u) & 1u) != 0u;
    let scale = (env >> 20u) & 3u;
    var r: vec4<i32>;
    if (bias != 3u) {
        let c9 = c + (c >> vec4<u32>(7u));
        var shl = 0u;
        if (scale == 1u) {
            shl = 1u;
        } else if (scale == 2u) {
            shl = 2u;
        }
        let rnd = select(128, 127, sub);
        var l = (a << vec4<u32>(8u)) + (b - a) * c9;
        l = ((l << vec4<u32>(shl)) + vec4<i32>(rnd)) >> vec4<u32>(8u);
        var bv = 0;
        if (bias == 1u) {
            bv = 128;
        } else if (bias == 2u) {
            bv = -128;
        }
        let dd = (d + vec4<i32>(bv)) << vec4<u32>(shl);
        r = select(dd + l, dd - l, sub);
        if (scale == 3u) {
            r = r >> vec4<u32>(1u);
        }
    } else {
        let mode = (scale << 1u) | select(0u, 1u, sub);
        let pa = ca & vec3<i32>(255);
        let pb = cb & vec3<i32>(255);
        let a16 = (pa.g << 8u) | pa.r;
        let b16 = (pb.g << 8u) | pb.r;
        let a24 = (pa.b << 16u) | a16;
        let b24 = (pb.b << 16u) | b16;
        var cond = vec4<bool>(false);
        switch mode {
            case 0u: { cond = vec4<bool>(pa.r > pb.r); }
            case 1u: { cond = vec4<bool>(pa.r == pb.r); }
            case 2u: { cond = vec4<bool>(a16 > b16); }
            case 3u: { cond = vec4<bool>(a16 == b16); }
            case 4u: { cond = vec4<bool>(a24 > b24); }
            case 5u: { cond = vec4<bool>(a24 == b24); }
            case 6u: { cond = a > b; }
            default: { cond = a == b; }
        }
        r = d + select(vec4<i32>(0), c, cond);
    }
    if (((env >> 19u) & 1u) != 0u) {
        r = clamp(r, vec4<i32>(0), vec4<i32>(255));
    } else {
        r = clamp(r, vec4<i32>(-1024), vec4<i32>(1023));
    }
    return r;
}

fn alpha_compare(func: u32, a: i32, reference: i32) -> bool {
    switch func {
        case 0u: { return false; }
        case 1u: { return a < reference; }
        case 2u: { return a == reference; }
        case 3u: { return a <= reference; }
        case 4u: { return a > reference; }
        case 5u: { return a != reference; }
        case 6u: { return a >= reference; }
        default: { return true; }
    }
}

//#if !PATHTRACE
struct FragOut {
//#if SINGLE_SOURCE
    @location(0) color: vec4<f32>,
//#else
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) blend: vec4<f32>,
//#endif
}

// The same, with depth from a Z texture.
struct FragOutDepth {
//#if SINGLE_SOURCE
    @location(0) color: vec4<f32>,
//#else
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) blend: vec4<f32>,
//#endif
    @builtin(frag_depth) depth: f32,
}

// The same, for cut-outs (leaves, flowers, hair): the samples of the pixel the shape covers.
struct FragOutCutout {
//#if SINGLE_SOURCE
    @location(0) color: vec4<f32>,
//#else
    @location(0) @blend_src(0) color: vec4<f32>,
    @location(0) @blend_src(1) blend: vec4<f32>,
//#endif
    @builtin(sample_mask) mask: u32,
}

// What a pixel writes: the colour, and what blending takes for the source's alpha (and, with
// an HDR render target, for the source's colour as a factor: see `Builder::build`).
struct Written {
    color: vec4<f32>,
    blend: vec4<f32>,
}

//#if SINGLE_SOURCE
// On a device without a second blend source (e.g. Mali-G615), RGB blending
// and the alpha write must share one value. Preserve the written alpha unless
// RGB actually needs the original factor, in which case favour the visible mix.
fn single_source(w: Written) -> vec4<f32> {
    let b = bpr(0x41u);
    let uses_alpha = ((b >> 9u) & 3u) == 2u || ((b >> 6u) & 3u) == 2u;
    let mix_rgb = (b & 0x809u) == 9u && uses_alpha;
    return vec4<f32>(w.color.rgb, select(w.color.a, w.blend.a, mix_rgb));
}
//#endif

fn outputs(color: vec4<f32>) -> Written {
    var w: Written;
    w.color = written(color);
    // Blending goes by the console's factor for the alpha (`blend_factor`).
    let factor = blend_factor(color.a);
    w.blend = vec4<f32>(factor);
    if (pc.out_scale != 0u) {
        // The colour as written, so that the console's sums (`rounded_down`, six bits) hold in
        // HDR too: they set how bright its glows build up.
        let lit = w.color.rgb * hdr_gain;
        w.color = vec4<f32>(lit * bitcast<f32>(pc.out_scale), w.color.a);
        w.blend = vec4<f32>(min(lit, vec3<f32>(1.0)), factor);
        if ((pc.hdr_units & 0x100u) != 0u) {
            // What is written is a ceiling, which the blend keeps the picture under: the top
            // of the range where the draw before added nothing, white where it added a
            // sixteenth of white or more, so that a screen fading to white ends white, and
            // what was brighter than white comes down to it as the fade begins.
            var added = color.rgb;
            if ((pc.hdr_units & 0x200u) != 0u) {
                added *= color.a;
            }
            let top = bitcast<f32>(pc.copy_scale);
            let ceiling = mix(vec3<f32>(top), vec3<f32>(1.0), clamp(added * 16.0, vec3<f32>(0.0), vec3<f32>(1.0)));
            w.color = vec4<f32>(ceiling / top, w.color.a);
        }
    }
    return w;
}

struct Shaded {
    color: vec4<f32>,
    // Final depth, 0–1: the Z texture's when one is in use.
    depth: f32,
}

// Set for a surface lit by the path tracer (`traced_light`): the `fs_traced` entry points.
var<private> traced: bool = false;
// How much further from the camera the surface is a pixel on, for `traced_light`.
var<private> traced_slope: f32 = 0.0;

fn main_out(in: Varyings) -> FragOut {
    let s = shade(in);
    var out: FragOut;
    let w = outputs(s.color);
//#if SINGLE_SOURCE
    out.color = single_source(w);
//#else
    out.color = w.color;
    out.blend = w.blend;
//#endif
    return out;
}

@fragment
fn fs_main(in: Varyings) -> FragOut {
    return main_out(in);
}

@fragment
fn fs_traced(in: Varyings) -> FragOut {
    traced = true;
    traced_slope = abs(dpdx(in.here.z)) + abs(dpdy(in.here.z));
    return main_out(in);
}

@fragment
fn fs_ztex(in: Varyings) -> FragOutDepth {
    let s = shade(in);
    var out: FragOutDepth;
    let w = outputs(s.color);
//#if SINGLE_SOURCE
    out.color = single_source(w);
//#else
    out.color = w.color;
    out.blend = w.blend;
//#endif
    out.depth = s.depth;
    return out;
}

// For the upscalers that work over time: beside its colour a pixel writes how far what it shows
// has moved since the picture before (location 2: from where it is to where it was, in
// render-target pixels, x right and y down) and how little to trust the pictures before there
// (location 3: 0 to trust them, up to 1 for not at all; the interface, which moves on its own,
// writes `INTERFACE_REACTIVE`). Each with a
// weight in alpha, which the blend mixes them in by: 0 keeps what is there. (Location 1 is left
// empty: see `MOTION_SLOT` in the renderer.)
struct FragOutMotion {
    @location(0) color: vec4<f32>,
    @location(2) motion: vec4<f32>,
    @location(3) reactive: vec4<f32>,
}

struct FragOutMotionDepth {
    @location(0) color: vec4<f32>,
    @location(2) motion: vec4<f32>,
    @location(3) reactive: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

struct MotionOut {
    motion: vec4<f32>,
    reactive: vec4<f32>,
}

// What a draw writes of motion, by bits 1-3 of `pc.motion`: 1, a solid surface in the scene: its
// own movement; 2, a solid flat picture: none; 3, the interface, drawn over the scene with
// alpha: none, and little trust in the pictures before, as much as it covers; 4, glints on water
// and their like (`soft_cut`): what they are over keeps its movement, and has little trust; 5, a
// particle (a spark, a flame, a drop of lava: see `particle` in the renderer): what it is over keeps
// its movement, and where it shows, the pictures before are not to be trusted at all, as it moves
// on its own; else nothing (what is drawn through, added on or multiplied in moves with what it is
// drawn over).
// The interface's mask goes up to 0.9, not 1: FSR's guide finds values near 1 rarely look good
// and asks for about 0.9 at most (XeSS holds its own at 0.8; DLSS takes 1 as no history).
const INTERFACE_REACTIVE: f32 = 0.9;
// That of a solid surface that was not where its motion says (bit 4: it is new, or has jumped, as
// Mario does in a spin): a little more, by which `moved.wgsl` tells it from the interface.
const JUMPED_REACTIVE: f32 = 0.95;
// A particle's mark (see `particle` in the renderer, for why), where its alpha is at least
// `PARTICLE_SHOWS`: no trust at all, by which `moved.wgsl` takes it from the picture drawn, where it
// is now, and also tells where the last picture had one, which has moved on.
// (At least half there: a spark's or a glow's faint rim is left to what it is over, and stays with
// it in a picture moved on. Marked from a tenth, each was a disc many times its bright middle's
// size, and in the pictures moved on the wall behind showed in every disc as it is drawn, not as
// the upscaler makes it: paler and coarser round each spark, in two pictures of three.)
const PARTICLE_REACTIVE: f32 = 1.0;
const PARTICLE_SHOWS: f32 = 0.5;
fn motion_out(in: Varyings, alpha: f32) -> MotionOut {
    var out: MotionOut;
    let mode = (pc.motion >> 1u) & 7u;
    let view = vec2<f32>(bitcast<f32>(pc.view_x), bitcast<f32>(pc.view_y));
    let was = in.before.xy / max(abs(in.before.z), 1e-6) * sign(in.before.z);
    let is = in.here.xy / max(abs(in.here.z), 1e-6) * sign(in.here.z);
    let moved = (was - is) * view;
    let a = clamp(alpha, 0.0, 1.0);
    if (mode == 1u) {
        out.motion = vec4<f32>(moved, 0.0, 1.0);
        out.reactive = vec4<f32>(select(0.0, JUMPED_REACTIVE, (pc.motion & 16u) != 0u), 0.0, 0.0, 1.0);
    } else if (mode == 2u) {
        out.motion = vec4<f32>(0.0, 0.0, 0.0, 1.0);
        out.reactive = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    } else if (mode == 3u) {
        out.motion = vec4<f32>(0.0, 0.0, 0.0, a);
        out.reactive = vec4<f32>(INTERFACE_REACTIVE, 0.0, 0.0, a);
    } else if (mode == 4u) {
        out.motion = vec4<f32>(0.0);
        out.reactive = vec4<f32>(INTERFACE_REACTIVE, 0.0, 0.0, a);
    } else if (mode == 5u) {
        out.motion = vec4<f32>(0.0);
        out.reactive = vec4<f32>(PARTICLE_REACTIVE, 0.0, 0.0, select(0.0, 1.0, a >= PARTICLE_SHOWS));
    } else {
        out.motion = vec4<f32>(0.0);
        out.reactive = vec4<f32>(0.0);
    }
    return out;
}

@fragment
fn fs_main_motion(in: Varyings) -> FragOutMotion {
    return main_motion_out(in);
}

@fragment
fn fs_traced_motion(in: Varyings) -> FragOutMotion {
    traced = true;
    traced_slope = abs(dpdx(in.here.z)) + abs(dpdy(in.here.z));
    return main_motion_out(in);
}

fn main_motion_out(in: Varyings) -> FragOutMotion {
    let s = shade(in);
    var out: FragOutMotion;
    let w = outputs(s.color);
    out.color = w.color;
    let m = motion_out(in, w.blend.a);
    out.motion = m.motion;
    out.reactive = m.reactive;
    return out;
}

@fragment
fn fs_ztex_motion(in: Varyings) -> FragOutMotionDepth {
    let s = shade(in);
    var out: FragOutMotionDepth;
    let w = outputs(s.color);
    out.color = w.color;
    let m = motion_out(in, w.blend.a);
    out.motion = m.motion;
    out.reactive = m.reactive;
    out.depth = s.depth;
    return out;
}

// The interface's draws that blend with the shader's second colour (which leaves no room for
// more outputs) are drawn a second time for their motion alone: the colour is not written.
@fragment
fn fs_motion_pass(in: Varyings) -> FragOutMotion {
    var s: Shaded;
    if (((pc.motion >> 1u) & 7u) == 4u) {
        s = shade_untested(in);
        s.color.a = soft_cut_reactive(s.color.a * 255.0);
    } else {
        s = shade(in);
    }
    var out: FragOutMotion;
    out.color = vec4<f32>(0.0);
    let m = motion_out(in, s.color.a);
    out.motion = m.motion;
    out.reactive = m.reactive;
    return out;
}

// HDR: the game's interface (what it draws flat after its world: the HUD, menus, text, fades) is
// drawn a second time, writing no colour, to mark how much of each pixel it covers, which the
// present pass shows at paper white instead of raising it as it does the world. By bits 10-11 of
// `pc.hdr_units`: 1, drawn solid: all of it; 2, drawn over with alpha: as much as alpha says; 3,
// added on: as bright as what it adds (times alpha with bit 12). The most of all the draws that
// covered a pixel stays, whichever came first. The two by two pixels around each are marked
// together, so the interface's edges are covered too. The depth test comes first: what it turns
// away marks nothing.
@fragment
@early_depth_test(force)
fn fs_cover(in: Varyings) -> @location(0) vec4<f32> {
    let s = shade(in);
    let kind = (pc.hdr_units >> 10u) & 3u;
    var c = 1.0;
    if (kind == 2u) {
        c = s.color.a;
    } else if (kind == 3u) {
        var added = s.color.rgb;
        if ((pc.hdr_units & 0x1000u) != 0u) {
            added *= s.color.a;
        }
        c = max(added.r, max(added.g, added.b));
    }
    let v = u32(round(clamp(c, 0.0, 1.0) * 255.0));
    if (v > 0u) {
        let stride = pc.hdr_units >> 16u;
        // (Drawn half as large, with bit 13: a pixel is a word's then.)
        let at = vec2<u32>(in.position.xy) >> vec2<u32>(select(1u, 0u, (pc.hdr_units & 0x2000u) != 0u));
        let i = at.y * stride + at.x;
        if (at.x < stride && i < arrayLength(&hud_cover)) {
            atomicMax(&hud_cover[i], pc.prev_matrices << 8u | v);
        }
    }
    return vec4<f32>(0.0);
}

// Cut-outs: alpha tested surfaces drawn without blending. The test cuts whole pixels, which
// multisampling cannot smooth, so here it is taken as an edge across the pixel: the shape covers
// as many samples as alpha is past the reference, measured in how much it changes in a pixel.
@fragment
fn fs_cutout(inside: InsideVaryings) -> FragOutCutout {
    return cutout_out(inside);
}

@fragment
fn fs_traced_cutout(inside: InsideVaryings) -> FragOutCutout {
    traced = true;
    traced_slope = abs(dpdx(inside.here.z)) + abs(dpdy(inside.here.z));
    return cutout_out(inside);
}

fn cutout_out(inside: InsideVaryings) -> FragOutCutout {
    let i = inside;
    let in = Varyings(i.position, i.color0, i.color1, i.tc0, i.tc1, i.tc2, i.tc3, i.tc4, i.tc5, i.tc6, i.tc7, i.here, i.before, i.at_eye);
    cutting_out = true;
    let s = shade_untested(in);
    let alpha = s.color.a * 255.0;
    let covered = cutout_coverage(alpha, length(vec2<f32>(dpdx(alpha), dpdy(alpha))));
    let n = pc.samples & 255u;
    let count = u32(round(covered * f32(n)));
    if (count == 0u) {
        discard;
    }
    // Which samples go first turns from pixel to pixel, so a flat edge does not show a pattern.
    let at = vec2<u32>(in.position.xy);
    let turn = (at.x + 2u * at.y) % n;
    let run = (1u << count) - 1u;
    var out: FragOutCutout;
    let w = outputs(s.color);
//#if SINGLE_SOURCE
    out.color = single_source(w);
//#else
    out.color = w.color;
    out.blend = w.blend;
//#endif
    out.mask = ((run << turn) | (run >> (n - turn))) & ((1u << n) - 1u);
    return out;
}
//#endif

// The alpha test register: its comparisons and how they join are the material's shape, the
// reference values are not.
fn alpha_test_word() -> u32 {
    return (sp_atest() & 0xFF0000u) | (bpr(0xF3u) & 0xFFFFu);
}

// How far alpha `a` (0–255) is past one half of the alpha test, in pixels, over each of which
// alpha changes by `slope`, with half a pixel added: 0 and below fails, 1 and above passes.
fn cutout_side(func: u32, a: f32, reference: f32, slope: f32) -> f32 {
    // No wider than lets a solid or an empty pixel beside the edge count as that.
    let wide = clamp(slope, 1.0, max(2.0 * min(reference, 255.0 - reference) - 2.0, 1.0));
    switch func {
        case 0u: { return -1000.0; }
        case 1u: { return (reference - 0.5 - a) / wide + 0.5; }
        case 3u: { return (reference + 0.5 - a) / wide + 0.5; }
        case 4u: { return (a - reference - 0.5) / wide + 0.5; }
        case 6u: { return (a - reference + 0.5) / wide + 0.5; }
        default: { return 1000.0; }
    }
}

fn cutout_coverage(a: f32, slope: f32) -> f32 {
    let at = alpha_test_word();
    let side0 = cutout_side((at >> 16u) & 7u, a, f32(at & 255u), slope);
    let side1 = cutout_side((at >> 19u) & 7u, a, f32((at >> 8u) & 255u), slope);
    // Both halves must pass, or either, or one alone, or both or none (what does not pass by
    // some pixels is past the edge by as many the other way).
    var side = min(side0, side1);
    switch (at >> 22u) & 3u {
        case 1u: { side = max(side0, side1); }
        case 2u: { side = max(min(side0, 1.0 - side1), min(1.0 - side0, side1)); }
        case 3u: { side = max(side, min(1.0 - side0, 1.0 - side1)); }
        default: {}
    }
    return clamp(side, 0.0, 1.0);
}

// Glints on water and their like: shapes the alpha test cuts out of patterns that slide over each
// other, mixed in by their alpha. They are another shape in each of the game's frames, with edges
// a whole pixel hard, which crawl and break up at a window's size, and an upscaler that works over
// time tore them (it is given no word of them, see `motion_out`). So the edge is taken across a
// pixel, as a cut-out's is, and fades the alpha they are mixed in by: a pixel of the console's,
// which is as sharp as its picture of them was, and lets the small ones come and go by fading.
fn soft_cut(alpha: f32) -> f32 {
    return cutout_coverage(alpha, console_slope(alpha));
}

// How much `alpha` changes from one of the console's pixels to the next.
fn console_slope(alpha: f32) -> f32 {
    return length(vec2<f32>(dpdx(alpha) * bitcast<f32>(pc.native_x), dpdy(alpha) * bitcast<f32>(pc.native_y)));
}

// How little an upscaler is to trust the pictures before where such a shape is, or was a picture
// ago: as much as it can be mixed in here, its alpha being this or what it is a few pixels off.
fn soft_cut_reactive(alpha: f32) -> f32 {
    let reach = 2.0 * console_slope(alpha) + 4.0;
    var most = 0.0;
    for (var i = -2; i <= 2; i++) {
        let a = clamp(alpha + reach * 0.5 * f32(i), 0.0, 255.0);
        most = max(most, a * cutout_coverage(a, reach));
    }
    return most / 255.0;
}

// The factor the console blends by for alpha `a`: 0 to 256 in 256ths, 128 and above one more than
// they are. (One less this is its factor for the opposite of `a`, too.)
fn blend_factor(a: f32) -> f32 {
    let n = u32(round(a * 255.0));
    return f32(n + (n >> 7u)) / 256.0;
}

// The colour given to blending so that the sum comes out as the console's, which works in whole
// numbers and drops what is left over, where a GPU rounds to the nearest. One layer differs by up
// to 1 of 255, but a glow is dozens of them over each other.
fn rounded_down(color: vec4<f32>) -> vec4<f32> {
    let factor = blend_factor(color.a);
    if ((pc.native_lod & 0x20000u) != 0u && factor > 0.0) {
        // Added to what is there: the product alone is cut, and is known here.
        return floor(round(color * 255.0) * factor) / (255.0 * factor);
    }
    if ((pc.native_lod & 0x40000u) != 0u && factor > 0.0) {
        // Mixed with what is there, which is not known here: lower by as much as the nearest
        // whole number is above the one below on average, less what the GPU's own precision
        // could turn into one whole number too few.
        return max(color - 0.375 / (255.0 * factor), vec4<f32>(0.0));
    }
    return color;
}

// Constant alpha replaces what is written, not what blending uses.
fn written(color: vec4<f32>) -> vec4<f32> {
    var c = rounded_down(color);
    if ((sp_calpha() & 256u) != 0u) {
        c.a = f32(bpr(0x42u) & 255u) / 255.0;
    }
    if ((pc.native_lod & 0x10000u) != 0u) {
        // Cut to six bits, and read back as the framebuffer gives them: the top two again below.
        let six = vec4<u32>(round(c * 255.0)) >> vec4<u32>(2u);
        c = vec4<f32>((six << vec4<u32>(2u)) | (six >> vec4<u32>(4u))) / 255.0;
    }
    return c;
}

//#if !PATHTRACE
// Colour and depth after the alpha test.
fn shade(in: Varyings) -> Shaded {
    var s = shade_untested(in);
    // Only camera-centred world geometry, never flat UI or offscreen copies.
    if ((pc.samples & 0x800u) != 0u && (sp_xmisc() & 2u) == 0u && whole_viewport()) {
        s.color = vec4<f32>(0.0, 1.0, 0.0, s.color.a);
    }
    if ((pc.samples & 256u) != 0u) {
        let covered = soft_cut(s.color.a * 255.0);
        if (covered <= 0.0) {
            discard;
        }
        s.color.a *= covered;
        return s;
    }
    let a = i32(round(s.color.a * 255.0));
    let at = alpha_test_word();
    let pass0 = alpha_compare((at >> 16u) & 7u, a, i32(at & 255u));
    let pass1 = alpha_compare((at >> 19u) & 7u, a, i32((at >> 8u) & 255u));
    var passed = pass0 && pass1;
    switch (at >> 22u) & 3u {
        case 1u: { passed = pass0 || pass1; }
        case 2u: { passed = pass0 != pass1; }
        case 3u: { passed = pass0 == pass1; }
        default: {}
    }
    if (!passed) {
        discard;
    }
    return s;
}
//#endif

// What the stages share while the pixel is shaded.
var<private> st: array<vec2<f32>, 8>;
var<private> ddx: array<vec2<f32>, 8>;
var<private> ddy: array<vec2<f32>, 8>;
var<private> c0: vec4<i32>;
var<private> c1: vec4<i32>;
var<private> coords: u32;
var<private> ind_stages: u32;
// An (s, t, u) offset per indirect stage, from alpha, blue and green of its lookup.
var<private> ind: array<vec3<i32>, 4>;
// The last texel sampled, before the swap table: the Z texture.
var<private> last_tex: vec4<i32>;
var<private> tevcoord: vec2<i32>;
var<private> bump: i32;
var<private> last_c: u32;
var<private> last_a: u32;

// Indirect lookup i.
fn ind_lookup(i: u32) {
    ind[i] = vec3<i32>(0);
    if (i < ind_stages) {
        let iref = sp_indorder() >> (6u * i);
        let map = iref & 7u;
        var tc = (iref >> 3u) & 7u;
        if (tc >= coords) {
            tc = 0u;
        }
        let sc = bpr(0x25u + i / 2u) >> (8u * (i & 1u));
        let shift = vec2<u32>(sc & 15u, (sc >> 4u) & 15u);
        let size = map_size(map);
        let fixed = fixed_coord(st[tc], tc) >> shift;
        let k = coord_scale(tc) / (size * vec2<f32>(vec2<u32>(1u) << shift));
        let t = vec4<i32>(round(sample_map(map, vec2<f32>(fixed) / (128.0 * size), ddx[tc] * k, ddy[tc] * k) * 255.0));
        ind[i] = vec3<i32>(t.a, t.b, t.g);
    }
}

// TEV stage s.
fn tev_stage(s: u32) {
    let order = (sp_order(s / 2u) >> (12u * (s & 1u))) & 0xFFFu;
    let cenv = sp_cenv(s);
    let aenv = sp_aenv(s);
    let ksel = sp_ksel(s / 2u);
    let kc = (ksel >> (4u + 10u * (s & 1u))) & 31u;
    let ka = (ksel >> (9u + 10u * (s & 1u))) & 31u;
    let tci = (order >> 3u) & 7u;
    let map = order & 7u;

    // Indirect texturing: this stage's coordinate, offset by an indirect lookup.
    let icmd = sp_icmd(s);
    let bt = icmd & 3u;
    let ifmt = (icmd >> 2u) & 3u;
    let fixed = fixed_coord(st[tci], tci);
    // A stage naming a lookup past the enabled ones gets neither offset nor bump alpha; the
    // console gives noise there. Wrapping and adding the previous coordinate still apply.
    let has_lookup = bt < ind_stages;
    let bump_sel = (icmd >> 7u) & 3u;
    if (has_lookup && bump_sel != 0u) {
        // Bump alpha is the lookup's low bits (all eight for the 8-bit format, then 3, 4 and 5),
        // moved to the top: 5 bits at most. (The shifts are worked out, here and below: AMD's
        // driver mixed up two tables of them in pipelines that are not specialised.)
        var off = ind[bt];
        bump = (off[bump_sel - 1u] << select(6u - ifmt, 0u, ifmt == 0u)) & 248;
    }
    let indirect = (icmd & 0x17FE00u) != 0u;
    if (indirect) {
        var trans = vec2<i32>(0);
        let mid = (icmd >> 9u) & 15u;
        if (has_lookup && (mid & 3u) != 0u) {
            // The offset is the lookup's high bits: 8, 5, 4 or 3 of them.
            var off = ind[bt] >> vec3<u32>(select(2u + ifmt, 0u, ifmt == 0u));
            let bias = (icmd >> 4u) & 7u;
            let add = select(1, -128, ifmt == 0u);
            if ((bias & 1u) != 0u) {
                off.x += add;
            }
            if ((bias & 2u) != 0u) {
                off.y += add;
            }
            if ((bias & 4u) != 0u) {
                off.z += add;
            }
            let m = ind_matrix((mid & 3u) - 1u);
            switch mid >> 2u {
                case 0u: { trans = vec2<i32>(idot3(m.r0, off), idot3(m.r1, off)) >> vec2<u32>(3u); }
                case 1u: { trans = (fixed * off.xx) >> vec2<u32>(8u); }
                case 2u: { trans = (fixed * off.yy) >> vec2<u32>(8u); }
                default: {}
            }
            trans = ind_shift(trans, m.shift);
        }
        let wrapped = vec2<i32>(ind_wrap(fixed.x, (icmd >> 13u) & 7u), ind_wrap(fixed.y, (icmd >> 16u) & 7u));
        if (((icmd >> 20u) & 1u) != 0u) {
            tevcoord += wrapped + trans;
        } else {
            tevcoord = wrapped + trans;
        }
        // The coordinate is 24 bits, signed.
        tevcoord = (tevcoord << vec2<u32>(8u)) >> vec2<u32>(8u);
    } else {
        tevcoord = fixed;
    }

    var tex = vec4<i32>(255);
    if (coords == 0u) {
        // With no texture coordinates the texture input reads black (as Dolphin has it).
        tex = vec4<i32>(0);
    } else if (((order >> 6u) & 1u) != 0u) {
        var uv = st[tci];
        var dx = ddx[tci];
        var dy = ddy[tci];
        if (indirect) {
            // Level of detail from the coordinate before the offset.
            let size = map_size(map);
            let k = coord_scale(tci) / size;
            uv = vec2<f32>(tevcoord) / (128.0 * size);
            dx *= k;
            dy *= k;
        }
        var t = sample_map(map, uv, dx, dy);
        if (pc.hdr_units != 0u) {
            // Whether this stage takes the texture's colour in (input 8) at all.
            let inputs = vec4<u32>((cenv >> 12u) & 15u, (cenv >> 8u) & 15u, (cenv >> 4u) & 15u, cenv & 15u);
            if (any(inputs == vec4<u32>(8u))) {
                hdr_gain = max(hdr_gain, sampled_gain);
            }
        }
        if (cutting_out) {
            t = refine_cutout(map, uv, dx, dy, t);
        }
        last_tex = vec4<i32>(round(t * 255.0));
        tex = swap(last_tex, (aenv >> 2u) & 3u);
    }
    var ras = vec4<i32>(0);
    let chan = (order >> 7u) & 7u;
    if (chan == 0u) {
        ras = c0;
    } else if (chan == 1u) {
        ras = c1;
    } else if (chan == 5u) {
        ras = vec4<i32>(bump);
    } else if (chan == 6u) {
        ras = vec4<i32>(bump | (bump >> 5u));
    }
    ras = swap(ras, aenv & 3u);

    let kcol = konst_color(kc);
    let kalp = konst_alpha(ka);
    let ca = color_input((cenv >> 12u) & 15u, tex, ras, kcol);
    let cb = color_input((cenv >> 8u) & 15u, tex, ras, kcol);
    let cc = color_input((cenv >> 4u) & 15u, tex, ras, kcol);
    let cd = color_input(cenv & 15u, tex, ras, kcol);
    let aa = alpha_input((aenv >> 13u) & 7u, tex, ras, kalp);
    let ab = alpha_input((aenv >> 10u) & 7u, tex, ras, kalp);
    let ac = alpha_input((aenv >> 7u) & 7u, tex, ras, kalp);
    let ad = alpha_input((aenv >> 4u) & 7u, tex, ras, kalp);

    let m = vec3<i32>(255);
    let cr = tev_op(vec4<i32>(ca & m, 0), vec4<i32>(cb & m, 0), vec4<i32>(cc & m, 0), vec4<i32>(cd, 0), cenv, ca, cb);
    let ar = tev_op(vec4<i32>(aa & 255), vec4<i32>(ab & 255), vec4<i32>(ac & 255), vec4<i32>(ad), aenv, ca, cb);
    last_c = (cenv >> 22u) & 3u;
    last_a = (aenv >> 22u) & 3u;
    regs[last_c] = vec4<i32>(cr.rgb, regs[last_c].a);
    regs[last_a].a = ar.x;
}

// The stages' result, 0-255 a channel, for the rasterised colours `color0` and `color1`, with
// the coordinates and how they change from pixel to pixel in `st`, `ddx` and `ddy`.
fn tev_combine(color0: vec4<f32>, color1: vec4<f32>) -> vec4<i32> {
    let ex = pc.extra;
    for (var r = 0u; r < 4u; r++) {
        let c = ex + 4u * r;
        let k = ex + 16u + 4u * r;
        regs[r] = vec4<i32>(i32(word(c)), i32(word(c + 1u)), i32(word(c + 2u)), i32(word(c + 3u)));
        konst[r] = vec4<i32>(i32(word(k)), i32(word(k + 1u)), i32(word(k + 2u)), i32(word(k + 3u)));
    }
    // As a pixel starts (the stages may run twice for one: see `traced_light`).
    tevcoord = vec2<i32>(0);
    bump = 0;
    hdr_gain = vec3<f32>(1.0);

    c0 = vec4<i32>(round(clamp(color0, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
    c1 = vec4<i32>(round(clamp(color1, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));

    let genmode = sp_genmode();
    let stages = ((genmode >> 10u) & 15u) + 1u;
    coords = genmode & 15u;
    ind_stages = (genmode >> 16u) & 7u;

    // The loops are written out for the specialised pipelines, where nothing is left to decide. Each
    // call is a copy of the stage in what the driver compiles, which it throws away only after
    // it has taken them all in: so each build of this shader has only what its pipelines run (see
    // `shaders` in tools/shaders). With all of it in every one, a pipeline took AMD's driver
    // 400 MB and two seconds, and the path tracer, which calls this from many places, gigabytes
    // and half a minute.
//#if LOOPS
    for (var i = 0u; i < 4u; i++) {
        ind_lookup(i);
    }
    for (var s = 0u; s < stages; s++) {
        tev_stage(s);
    }
//#else
    ind_lookup(0u);
    ind_lookup(1u);
    ind_lookup(2u);
    ind_lookup(3u);
    if (stages > 0u) {
        tev_stage(0u);
    }
    if (stages > 1u) {
        tev_stage(1u);
    }
    if (stages > 2u) {
        tev_stage(2u);
    }
    if (stages > 3u) {
        tev_stage(3u);
    }
//#if !FEW_STAGES
    if (stages > 4u) {
        tev_stage(4u);
    }
    if (stages > 5u) {
        tev_stage(5u);
    }
    if (stages > 6u) {
        tev_stage(6u);
    }
    if (stages > 7u) {
        tev_stage(7u);
    }
    if (stages > 8u) {
        tev_stage(8u);
    }
    if (stages > 9u) {
        tev_stage(9u);
    }
    if (stages > 10u) {
        tev_stage(10u);
    }
    if (stages > 11u) {
        tev_stage(11u);
    }
    if (stages > 12u) {
        tev_stage(12u);
    }
    if (stages > 13u) {
        tev_stage(13u);
    }
    if (stages > 14u) {
        tev_stage(14u);
    }
    if (stages > 15u) {
        tev_stage(15u);
    }
//#endif
//#endif
    return vec4<i32>(regs[last_c].rgb, regs[last_a].a) & vec4<i32>(255);
}

// The colours light is added up in. The console adds its lights' colours to the colours of its
// surfaces as they are, the display's signal (as the game's artists saw them), with no gamma: the
// light traced is added the same way, so that a surface in the open looks as the game draws it,
// and only what is in the way changes it. (Light added in linear light, the display's signal to
// the power 2.2, made the game's lit surfaces a third darker.)
fn to_linear(signal: vec3<f32>) -> vec3<f32> {
    return max(signal, vec3<f32>(0.0));
}

fn to_signal(light: vec3<f32>) -> vec3<f32> {
    return max(light, vec3<f32>(0.0));
}

// The furthest the pictures of the traced light say their surfaces are (half floats, which go no
// further): what is further is said to be as far. (The sea under the world maps lies further still:
// its distance came out as infinite, which matched no surface's, and it was lit as in the open,
// with no shadow on it.)
const TRACED_FARTHEST: f32 = 65000.0;
// What is further than this is lit less and less by the light traced, and as in the open from 1.6
// times this: the light traced on the far clouds of Cloudy Court (sheets of them one behind another,
// some 200000 off) and on Dig Mine's far layer is noise however it is filtered (averaged over the
// pixels round it, it flashed all the same), and showed as grain on them. (What matched at the clamp
// above was lit as in the open before it, as its distance came out infinite.) Not on a world map
// (bit 9 of `samples`: the game says it is one): the sea under it, which the clamp is for, is up
// to a million off, and lost the traced shadows that the clamp had given it, in the overview and
// the zoomed view alike; its shadows are wide, and no clouds lie behind it.
const TRACED_FADE: f32 = 100000.0;
// How much a surface the game does not light gives light of its own, by its colour (the display's
// signal), 0-1: lava and embers, red to orange to yellow with next to no blue, which nothing that
// is only lit has so bright (wood and sand have a quarter of their red in blue). The crust on
// it, a darker red with next to no green either, does so mostly: shaded, it lay black between
// the cracks. (Pure red counts too, with no green at all: Bowser's lava walls are that, and the
// shadow of a tower lay on them in black, as on stone.)
fn glows_by_color(c: vec3<f32>) -> f32 {
    let green = c.g / max(c.r, 1e-3);
    let blue = c.b / max(c.r, 1e-3);
    let bright = smoothstep(0.7, 0.92, c.r);
    let crust = 0.85 * smoothstep(0.15, 0.4, c.r) * (1.0 - smoothstep(0.35, 0.5, green));
    // Saturated yellow centres on a moving incandescent surface must
    // retain their emission as the cooler, orange edges do. Keep the
    // restriction to flowing unlit materials in traced_light.
    let hot = bright * smoothstep(0.85, 0.98, c.g) * (1.0 - smoothstep(0.04, 0.12, blue));
    let ember = max(bright, crust) * (1.0 - smoothstep(0.1, 0.22, blue)) * (1.0 - smoothstep(0.88, 0.98, green));
    return max(ember, hot);
}

// How near (in the game's units: Mario is some 150 tall) a surface seen through must be to the
// nearest one at its pixel, or to the solid surface behind it, to be lit as that is: see
// `traced_light`.
const SEEN_THROUGH_NEAR: f32 = 120.0;

//#if !PATHTRACE
// Path tracing: the surface's colour `a` as the console lights it, times the part of the light
// there would be in the open that reaches it, as traced (see `cs_direct`), plus what it reflects.
// The colour of a surface the game does not light is its light (baked into it), all of it
// multiplied; run again with the lit channels black, the stages give what a lit surface shows
// of itself (a glow, a constant colour added), which the light does not multiply. Light adds up
// as the console adds it (see `to_linear`).
fn traced_light(in: Varyings, a: vec4<i32>) -> vec4<i32> {
    var b = vec4<i32>(0);
    let lit0 = chan_has_lights(sp_chan(0u));
    let lit1 = chan_has_lights(sp_chan(1u));
    if (lit0 || lit1) {
        let dark0 = select(in.color0, vec4<f32>(0.0, 0.0, 0.0, in.color0.a), lit0);
        let dark1 = select(in.color1, vec4<f32>(0.0, 0.0, 0.0, in.color1.a), lit1);
        b = tev_combine(dark0, dark1);
    }
    // The light traced at the pixel is that of what its centre shows; at the edge of a thing (one
    // sample of several, or a picture moved a little since it was traced) that is another, or the
    // sky, with no light at all: its edge came out with specks and dark or bright steps. So the
    // light says how far away its surface is, and where that is not this one, the nearest to it of
    // the pixels round it is taken; with none like it, the surface is lit as in the open.
    var at = vec2<i32>(in.position.xy);
    var far = in.here.z;
    if ((pc.motion & 32u) != 0u) {
        // (Bit 5: the light is that of the picture before, which this one goes on from: it is
        // taken where the surface was then.)
        let was = in.before.xy / max(abs(in.before.z), 1e-6) * sign(in.before.z);
        let is = in.here.xy / max(abs(in.here.z), 1e-6) * sign(in.here.z);
        at = vec2<i32>(floor(in.position.xy + (was - is) * vec2<f32>(bitcast<f32>(pc.view_x), bitcast<f32>(pc.view_y))));
        far = in.before.z;
    }
    // (The pictures of the light have the rows the scene's camera drew on when it was traced, which
    // may be fewer than another camera draws on.)
    at = clamp(at, vec2<i32>(0), vec2<i32>(textureDimensions(traced_diffuse)) - 1);
    // (How far it is, whatever the pictures say: see `TRACED_FADE`.)
    let afar = select(smoothstep(TRACED_FADE, TRACED_FADE * 1.6, far), 0.0, (pc.samples & 0x200u) != 0u);
    far = min(far, TRACED_FARTHEST);
    let place = at;
    var light = textureLoad(traced_diffuse, at, 0);
    let give = far * 0.01 + 2.0 * min(traced_slope, far * 0.1) + 0.5;
    if ((pc.native_lod & 0x100000u) == 0u && (light.a <= 0.0 || abs(light.a - far) > give)) {
        let middle = at;
        light = vec4<f32>(1.0);
        at = vec2<i32>(-1);
        // (Right beside it first, then a few pixels off, where what was in front has only just
        // moved away: lit as in the open, the ground there flashed in the shadow it is in.)
        for (var apart = 1; apart <= 16 && at.x < 0; apart *= 4) {
            var best = far * 0.006 + 0.5 + min(traced_slope, far * 0.02) * f32(1 + apart);
            for (var i = 0; i < 9; i++) {
                let q = clamp(middle + vec2<i32>(i % 3 - 1, i / 3 - 1) * apart, vec2<i32>(0), vec2<i32>(textureDimensions(traced_diffuse)) - 1);
                let l = textureLoad(traced_diffuse, q, 0);
                if (l.a > 0.0 && abs(l.a - far) < best) {
                    best = abs(l.a - far);
                    light = l;
                    at = q;
                }
            }
        }
    }
    var diffuse = light.rgb;
    var specular = vec3<f32>(0.0);
    if (at.x >= 0) {
        specular = textureLoad(traced_specular, at, 0).rgb;
    }
    if ((pc.native_lod & 0x100000u) != 0u) {
        // Seen through (bit 20): lit as the nearest surface seen through there, if this is it
        // (as far in front of the camera: `here.z` is w), else as in the open.
        // (Not where it shows a copy of the screen, water or ice, which is given what it
        // reflects alone: bit 22.)
        // The light of a surface seen through is smooth, and not denoised, so it is gathered here
        // from the traced pixels round this one that show the same surface (as far in front of the
        // camera), the nearer the more. The stipple of the edges of shadows on it (a sea of clouds
        // under floating planks: each picture's was another) is a smooth edge that way. Not every
        // pixel is traced (see `cs_layer`): one in four, and the others where the four round them
        // do not agree; the rest of them have none (alpha 0) and are given what is round them, as
        // those that are traced take their own and that of the pixels beside them.
        let size = vec2<i32>(textureDimensions(traced_diffuse));
        // (No more than the 3% for a surface seen edge-on, whose rows are further apart than that.
        // Given what its slant puts between two rows as well, the light of other sheets came in.)
        let near = far * 0.03 + 0.5;
        // (How near the nearest surface seen through another behind it must be to be lit as that
        // one is: gathered alongside, for the surfaces that are not the nearest. See below.)
        let nearby = SEEN_THROUGH_NEAR + far * 0.05;
        var sum = vec3<f32>(0.0);
        var weights = 0.0;
        var sum_nearby = vec3<f32>(0.0);
        var weights_nearby = 0.0;
        for (var i = 0; i < 9; i++) {
            let q = place + vec2<i32>(i % 3 - 1, i / 3 - 1);
            if (any(q < vec2<i32>(0)) || any(q >= size)) {
                continue;
            }
            let l = textureLoad(traced_see_through, q, 0);
            if (l.a > 0.0 && abs(l.a - far) <= nearby) {
                let d = vec2<f32>(q - place);
                let w = exp(-0.35 * dot(d, d));
                sum_nearby += l.rgb * w;
                weights_nearby += w;
                if (abs(l.a - far) <= near) {
                    sum += l.rgb * w;
                    weights += w;
                }
            }
        }
        let lit_here = (pc.native_lod & 0x400000u) == 0u;
        let same = weights > 0.0 && lit_here;
        diffuse = select(vec3<f32>(1.0), sum / max(weights, 1e-6), same);
        if (!same && lit_here) {
            // Another surface seen through, behind the nearest: no light was traced for it. One
            // that is near the nearest (a blade of grass behind another, a puff of smoke in a
            // cloud of them) is lit as that one; or, near the solid surface behind it (grass on
            // the ground), half as that is, as the light traced for such a surface is (see
            // `see_through_light`). Else as in the open. (All of them as in the open, grass in
            // the shadow of a wall was lit but for its nearest blades.) The nearest one's light
            // is gathered from the traced pixels round this one as that surface's own is above,
            // with more room in how far in front of the camera it may be.
            if (weights_nearby > 0.0) {
                diffuse = sum_nearby / weights_nearby;
            } else if (light.a > 0.0 && light.a - far >= -give && light.a - far <= nearby) {
                // (Behind it: one in front of it at the pixel's middle is another thing's.)
                diffuse = mix(vec3<f32>(1.0), light.rgb, 0.5);
            }
        }
        specular = vec3<f32>(0.0);
        // And what it reflects, if it is the surface that does (as far in front of the camera),
        // as much as its alpha lets it cover what is behind (as smoke does: divided by the
        // alpha, faint water and spray came out milky). Its own where this pixel was traced (its
        // alpha is not 0: negative where it reflects nothing); else between those round it.
        let across = textureDimensions(traced_see_through).x / 2u;
        if (across >= textureDimensions(traced_diffuse).x) {
            let own = textureLoad(traced_see_through, place + vec2<i32>(i32(across), 0), 0);
            if (own.a != 0.0) {
                if (own.a > 0.0 && abs(own.a - far) <= near) {
                    specular = own.rgb;
                }
            } else {
                var shine = vec3<f32>(0.0);
                var shine_weights = 0.0;
                for (var i = 0; i < 9; i++) {
                    let q = place + vec2<i32>(i % 3 - 1, i / 3 - 1);
                    if (i == 4 || any(q < vec2<i32>(0)) || any(q >= size)) {
                        continue;
                    }
                    let l = textureLoad(traced_see_through, q + vec2<i32>(i32(across), 0), 0);
                    if (l.a > 0.0 && abs(l.a - far) <= near) {
                        let d = vec2<f32>(q - place);
                        let w = exp(-0.35 * dot(d, d));
                        shine += l.rgb * w;
                        shine_weights += w;
                    }
                }
                specular = shine / max(shine_weights, 1e-6);
            }
        }
    }
    diffuse = mix(diffuse, vec3<f32>(1.0), afar);
    specular *= 1.0 - afar;
    let unshaded_signal = vec3<f32>(a.rgb) / 255.0;
    let lit = to_linear(unshaded_signal);
    if (!lit0 && !lit1 && (pc.native_lod & 0x100000u) == 0u && (pc.samples & 0x400u) != 0u) {
        // (What glows is not shaded: lava under a bridge went dark. Only what flows, its
        // textures moving over it, or is seen through: told by its colour alone, a machine's
        // deck painted yellow took no shadow at all, as lava takes none.)
        // The thresholds describe encoded colour. Linearisation had pushed
        // mid-red texels below the crust cutoff, especially under a shadow.
        diffuse = mix(diffuse, max(diffuse, vec3<f32>(1.0)), glows_by_color(unshaded_signal));
    }
    let own = to_linear(vec3<f32>(b.rgb) / 255.0);
    let shaded = own + max(lit - own, vec3<f32>(0.0)) * diffuse;
    if ((pc.native_lod & 0x100000u) != 0u) {
        // What water reflects takes the place of its own colour, it does not come on top: added to
        // a bright shallow sea, the palm and the flowers on its shore were white cut-outs in it. So
        // it counts as far as there is room to white, all of it on dark water.
        specular *= clamp(vec3<f32>(1.0) - shaded, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let signal = to_signal(shaded + specular);
    // What is over white stays with an HDR target, as a framebuffer copy's does (see `outputs`).
    hdr_gain = max(signal, vec3<f32>(1.0));
    return vec4<i32>(vec3<i32>(round(min(signal, vec3<f32>(1.0)) * 255.0)), a.a);
}

// How a sky's cloud layer changes from pixel to pixel, as if its dome were round and not made of flat
// triangles. (What a triangle adds is how it slants towards the eye or away, which jumps at its edges,
// and with it the mip level the layer is picked from: where each is painted its own way, as a sky's
// clouds are, the sky had straight lines across it, sharper clouds on one side than on the other. The
// console has them too, at a size where they cannot be seen.) Takes away that slant: the part of the
// change that goes straight away from the eye. `t` is the coordinate with its divisor, `at_eye` what
// it is at the eye; it changes evenly with the place, whose own change comes from the projection.
fn as_if_round(in: Varyings, i: u32, t: vec3<f32>) {
    let q = t.z;
    let place = vec3<f32>((in.here.x + xrf(0x21u) * in.here.z) / xrf(0x20u), (-in.here.y + xrf(0x23u) * in.here.z) / xrf(0x22u), -in.here.z);
    let far2 = dot(place, place);
    let away = (t - in.at_eye) / far2;
    let tx = dpdx(t) - away * dot(place, dpdx(place));
    let ty = dpdy(t) - away * dot(place, dpdy(place));
    if (abs(q) > 0.0 && far2 > 0.0) {
        ddx[i] = (tx.xy - t.xy / q * tx.z) / q;
        ddy[i] = (ty.xy - t.xy / q * ty.z) / q;
    }
}

fn shade_untested(in: Varyings) -> Shaded {
    // Coordinates and their screen-space derivatives, taken here in uniform control flow so
    // the stages can sample any unit with explicit gradients.
    st[0] = project(in.tc0);
    st[1] = project(in.tc1);
    st[2] = project(in.tc2);
    st[3] = project(in.tc3);
    st[4] = project(in.tc4);
    st[5] = project(in.tc5);
    st[6] = project(in.tc6);
    st[7] = project(in.tc7);
    ddx[0] = dpdx(st[0]);
    ddy[0] = dpdy(st[0]);
    ddx[1] = dpdx(st[1]);
    ddy[1] = dpdy(st[1]);
    ddx[2] = dpdx(st[2]);
    ddy[2] = dpdy(st[2]);
    ddx[3] = dpdx(st[3]);
    ddy[3] = dpdy(st[3]);
    ddx[4] = dpdx(st[4]);
    ddy[4] = dpdy(st[4]);
    ddx[5] = dpdx(st[5]);
    ddy[5] = dpdy(st[5]);
    ddx[6] = dpdx(st[6]);
    ddy[6] = dpdy(st[6]);
    ddx[7] = dpdx(st[7]);
    ddy[7] = dpdy(st[7]);
    let round = round_coord();
    if (round < 8u) {
        let made = array<vec3<f32>, 8>(in.tc0, in.tc1, in.tc2, in.tc3, in.tc4, in.tc5, in.tc6, in.tc7);
        as_if_round(in, round, made[round]);
    }

    var result = tev_combine(in.color0, in.color1);
    if (traced) {
        result = traced_light(in, result);
    }
    // Depth in the hardware's 24-bit units; a Z texture (the last texel sampled, before the swap
    // table) replaces it or is added to it.
    var z = u32(clamp(in.position.z * 16777216.0, 0.0, 16777215.0));
    let ztex = sp_ztex();
    let zop = (ztex >> 2u) & 3u;
    if (zop != 0u) {
        let t = vec4<u32>(last_tex & vec4<i32>(255));
        var zt: u32;
        switch ztex & 3u {
            case 0u: { zt = t.a; }
            case 1u: { zt = (t.a << 8u) | t.r; }
            default: { zt = (t.r << 16u) | (t.g << 8u) | t.b; }
        }
        zt += bpr(0xF4u) & 0xFFFFFFu;
        if (zop == 1u) {
            zt += z;
        }
        z = zt & 0xFFFFFFu;
    }

    let rgb = apply_fog(result.rgb, z, in.position.x / max(bitcast<f32>(pc.x_scale), 0.01));
    var out: Shaded;
    out.color = vec4<f32>(vec4<i32>(rgb, result.a)) / 255.0;
    out.depth = f32(z) / 16777216.0;
    return out;
}
//#endif
